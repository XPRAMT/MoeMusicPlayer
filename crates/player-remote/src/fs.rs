//! The remote file abstraction every protocol client implements (ADR 0026), and the cached range reader that turns an
//! opened remote file into the plain `Read + Seek` every decoder, tag reader and the spectrogram already work with.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// The server's modified time in UTC Unix milliseconds, when it gave one.
    pub modified_ms: Option<i64>,
    /// The creation time in 100 ns steps since the Unix epoch, when the protocol exposes it.
    pub created_utc_100ns: Option<i64>,
}

impl RemoteEntry {
    /// The creation time in UTC Unix milliseconds (rounded down, like the local scanners), when the protocol exposes
    /// it. The library's 新增時間 is this value, so a scan has it from the listing without asking the server again.
    pub fn created_ms(&self) -> Option<i64> {
        self.created_utc_100ns.map(|ticks| ticks.div_euclid(10_000))
    }
}

/// Why a remote operation failed. The kind decides what the user is told and whether a retry makes sense.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteError {
    /// The server refused the account name or password.
    Auth,
    NotFound,
    /// The server could not be reached or the link broke (a retry may help).
    Network(String),
    /// The file is not what it was when it was read: it was changed (or replaced) on the server meanwhile.
    Changed,
    /// This protocol or server cannot write.
    Unsupported(String),
    /// The certificate is not trusted.
    Tls(String),
    /// The server answered something this client does not understand.
    Protocol(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth => write!(f, "帳號或密碼不正確，或沒有權限。"),
            Self::NotFound => write!(f, "找不到這個檔案或資料夾。"),
            Self::Network(message) => write!(f, "無法連線到伺服器：{message}"),
            Self::Changed => write!(f, "檔案在伺服器上已被改動，請重新開啟後再試。"),
            Self::Unsupported(message) => write!(f, "伺服器不支援這個操作：{message}"),
            Self::Tls(message) => write!(f, "憑證不受信任：{message}"),
            Self::Protocol(message) => write!(f, "伺服器的回應無法理解：{message}"),
        }
    }
}

impl std::error::Error for RemoteError {}

impl From<RemoteError> for io::Error {
    fn from(error: RemoteError) -> Self {
        let kind = match &error {
            RemoteError::Auth => io::ErrorKind::PermissionDenied,
            RemoteError::NotFound => io::ErrorKind::NotFound,
            RemoteError::Network(_) => io::ErrorKind::ConnectionAborted,
            RemoteError::Changed => io::ErrorKind::InvalidInput,
            RemoteError::Unsupported(_) => io::ErrorKind::Unsupported,
            RemoteError::Tls(_) | RemoteError::Protocol(_) => io::ErrorKind::InvalidData,
        };
        io::Error::new(kind, error)
    }
}

/// What a file looked like when it was read: its size and the server's modified time. Writing back checks it first, so
/// a file that someone else changed meanwhile is never overwritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified_ms: Option<i64>,
    pub created_utc_100ns: Option<i64>,
}

impl FileStamp {
    pub fn of(entry: &RemoteEntry) -> Self {
        Self {
            len: entry.size,
            modified_ms: entry.modified_ms,
            created_utc_100ns: entry.created_utc_100ns,
        }
    }
}

/// The name of the temporary file a replacement is written to before it takes the place of the original (beside it, so
/// the rename stays inside one folder).
pub fn replacement_temp_path(path: &str) -> String {
    let path = path.trim_matches('/');
    match path.rsplit_once('/') {
        Some((folder, name)) => format!("{folder}/.moetmp-{name}"),
        None => format!(".moetmp-{path}"),
    }
}

/// How many bytes are written per request when a file is sent.
pub const WRITE_CHUNK: usize = 1024 * 1024;

/// An open remote file: its length and ranged reads. One value belongs to one reader (a protocol client may keep a
/// connection inside it); it is moved between threads, never shared.
#[allow(clippy::len_without_is_empty)]
pub trait RemoteFile: Send {
    fn len(&self) -> u64;

    /// Read up to `buf.len()` bytes starting at `offset`; fewer only at the end of the file, 0 past it.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, RemoteError>;
}

/// A remote file tree. `path` is relative to the account's root, `/`-separated, without a leading slash (`""` is the
/// root).
pub trait RemoteFs: Send + Sync {
    fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>, RemoteError>;
    fn stat(&self, path: &str) -> Result<RemoteEntry, RemoteError>;
    fn open(&self, path: &str) -> Result<Box<dyn RemoteFile>, RemoteError>;

    /// Replace the file at `path` with the `len` bytes `source` yields. The bytes are written to a temporary file beside it
    /// first and take the place of the original only when all of them arrived (their count is checked); the original is
    /// untouched by a failure. With `expected`, nothing is written when the file on the server is not as it was read
    /// ([`RemoteError::Changed`]). Returns what the file looks like afterwards.
    fn replace_file(
        &self,
        path: &str,
        source: &mut dyn Read,
        len: u64,
        expected: Option<FileStamp>,
    ) -> Result<RemoteEntry, RemoteError> {
        let _ = (path, source, len, expected);
        Err(RemoteError::Unsupported("這個協定目前不能寫入".to_owned()))
    }

    /// Delete a file (used to remove what a failed write left behind).
    fn remove_file(&self, path: &str) -> Result<(), RemoteError> {
        let _ = path;
        Err(RemoteError::Unsupported("這個協定目前不能刪除".to_owned()))
    }

    /// Rename a file within the tree. The destination must not exist (nothing is replaced).
    fn rename_file(&self, from: &str, to: &str) -> Result<(), RemoteError> {
        let _ = (from, to);
        Err(RemoteError::Unsupported("這個協定目前不能改名".to_owned()))
    }

    /// As [`replace_file`](Self::replace_file), but the version being replaced is kept as `backup` (beside it): at the
    /// end `path` holds the new bytes and `backup` the old ones, and an older `backup` is gone, so there is only ever one.
    /// The order is safe: the new bytes are sent to a temporary file first and checked, then the old backup is deleted, the
    /// original is renamed to `backup`, and the temporary file takes the original's name; when one of the last renames
    /// fails, everything is put back, so the original is never left missing. A file that does not exist yet has nothing
    /// to back up.
    fn replace_file_keeping_backup(
        &self,
        path: &str,
        source: &mut dyn Read,
        len: u64,
        expected: Option<FileStamp>,
        backup: &str,
    ) -> Result<RemoteEntry, RemoteError> {
        let original = match self.stat(path) {
            Ok(entry) => Some(entry),
            Err(RemoteError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let Some(original) = original else {
            if expected.is_some() {
                return Err(RemoteError::Changed);
            }
            return self.replace_file(path, source, len, None);
        };
        if let Some(expected) = expected {
            if FileStamp::of(&original) != expected {
                return Err(RemoteError::Changed);
            }
        }
        // 1. The new bytes, in a file beside the original; `replace_file` checks that all of them arrived.
        let temp = replacement_temp_path(path);
        self.replace_file(&temp, source, len, None)?;
        let result = (|| {
            // Nothing may have happened to the original meanwhile.
            let now = self.stat(path)?;
            if FileStamp::of(&now) != FileStamp::of(&original) {
                return Err(RemoteError::Changed);
            }
            // 2. The older backup goes.
            match self.stat(backup) {
                Ok(_) => self.remove_file(backup)?,
                Err(RemoteError::NotFound) => {}
                Err(error) => return Err(error),
            }
            // 3. The original becomes the backup.
            self.rename_file(path, backup)?;
            // 4. The new bytes take its name; on failure the original comes back.
            if let Err(error) = self.rename_file(&temp, path) {
                let _ = self.rename_file(backup, path);
                return Err(error);
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = self.remove_file(&temp);
        }
        result?;
        self.stat(path)
    }

    /// Blocks a sequential reader should fetch per request on this protocol (see [`RangeReader::with_read_ahead`]).
    fn read_ahead_blocks(&self) -> u64 {
        READ_AHEAD_BLOCKS
    }
}

/// A remote file that someone else can let go of: [`FileRelease::release`] closes the open handle at once, from any
/// thread, and every later read fails. Playback holds such a file while it plays (with its read-ahead thread); the
/// panel that edits the song releases it so the server can replace the file.
pub struct ReleasableFile {
    slot: std::sync::Arc<std::sync::Mutex<Option<Box<dyn RemoteFile>>>>,
    len: u64,
}

/// The way to let go of a [`ReleasableFile`] (it does not keep the file alive).
#[derive(Clone)]
pub struct FileRelease {
    slot: std::sync::Weak<std::sync::Mutex<Option<Box<dyn RemoteFile>>>>,
}

impl FileRelease {
    /// Close the file's handle. A read that is in flight finishes first.
    pub fn release(&self) {
        if let Some(slot) = self.slot.upgrade() {
            let taken = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            drop(taken);
        }
    }

    /// The file is gone or was released.
    pub fn is_finished(&self) -> bool {
        match self.slot.upgrade() {
            None => true,
            Some(slot) => slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none(),
        }
    }
}

/// Make `file` releasable.
pub fn releasable(file: Box<dyn RemoteFile>) -> (ReleasableFile, FileRelease) {
    let len = file.len();
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(file)));
    let release = FileRelease {
        slot: std::sync::Arc::downgrade(&slot),
    };
    (ReleasableFile { slot, len }, release)
}

impl RemoteFile for ReleasableFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, RemoteError> {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match slot.as_mut() {
            Some(file) => file.read_at(offset, buf),
            None => Err(RemoteError::Protocol("the file was released".to_owned())),
        }
    }
}

/// A remote file that opens itself again when the link broke under it: a phone that changed network or slept leaves the
/// open handle dead, and every later read on it fails. One failed read of the `Network` kind reconnects (the file system
/// connects again by itself) and is tried once more on a fresh handle; any other error is passed on.
pub struct ReopeningFile {
    fs: std::sync::Arc<dyn RemoteFs>,
    path: String,
    /// `None` until the first read that needs the server (see [`ReopeningFile::lazy`]).
    file: Option<Box<dyn RemoteFile>>,
    len: u64,
}

impl ReopeningFile {
    pub fn new(fs: std::sync::Arc<dyn RemoteFs>, path: String, file: Box<dyn RemoteFile>) -> Self {
        let len = file.len();
        Self {
            fs,
            path,
            file: Some(file),
            len,
        }
    }

    /// A file whose size is already known and which is not opened until a read needs the server: a song whose chunks are
    /// all in the disk cache never touches the network.
    pub fn lazy(fs: std::sync::Arc<dyn RemoteFs>, path: String, len: u64) -> Self {
        Self {
            fs,
            path,
            file: None,
            len,
        }
    }

    fn open_now(&mut self) -> Result<&mut Box<dyn RemoteFile>, RemoteError> {
        if self.file.is_none() {
            let fresh = self.fs.open(&self.path)?;
            if fresh.len() != self.len {
                return Err(RemoteError::Protocol(
                    "the file changed on the server".to_owned(),
                ));
            }
            self.file = Some(fresh);
        }
        Ok(self.file.as_mut().expect("opened above"))
    }
}

impl RemoteFile for ReopeningFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, RemoteError> {
        match self.open_now()?.read_at(offset, buf) {
            Err(RemoteError::Network(_)) => {
                // The link broke under the open handle: open again (the file system connects again by itself).
                self.file = None;
                self.open_now()?.read_at(offset, buf)
            }
            other => other,
        }
    }
}

/// A cached `Read + Seek` over a remote file, with the read-ahead that suits the protocol.
pub fn open_reader(fs: &dyn RemoteFs, path: &str) -> Result<RangeReader, RemoteError> {
    Ok(RangeReader::new(fs.open(path)?).with_read_ahead(fs.read_ahead_blocks()))
}

/// Block size of the range reader's cache.
pub const BLOCK_SIZE: usize = 256 * 1024;

/// Reading a song's tags in a scan: the tags are in the first few tens of kilobytes (or the last), so a scan reads in small
/// pieces: a library of thousands of songs would otherwise pull a megabyte from the server for each.
pub const METADATA_BLOCK_SIZE: usize = 16 * 1024;
thread_local! {
    static FETCHED_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Bytes the range readers of this thread asked the server for so far (a lookup reads the difference before and after).
pub fn fetched_bytes_on_thread() -> u64 {
    FETCHED_BYTES.with(std::cell::Cell::get)
}

/// The most blocks (1 MiB) one request of a tag read may grow to.
const METADATA_GROWTH_LIMIT_BLOCKS: u64 = 64;

/// The one reader for reading tags, covers and lyrics out of a file (a library scan, an album cover, a lyrics lookup, local
/// or remote): small blocks and a short read-ahead, because the tag is at the start (or the end) of a file and a song is
/// never read through for it. A tag with a megabyte-sized picture in it is read through by the parser (MP3 and DSF `APIC`,
/// MP4 `ilst`, the Ogg/Opus comment packet): the read-ahead then grows with the run, so that is a few big requests instead
/// of one per 32 KiB. Ordinary files never reach the growth.
pub fn metadata_reader(file: Box<dyn RemoteFile>) -> RangeReader {
    RangeReader::with_geometry(file, METADATA_BLOCK_SIZE, 64)
        .with_read_ahead(2)
        .with_growing_read_ahead(METADATA_GROWTH_LIMIT_BLOCKS)
}

/// Blocks kept in memory (16 MiB).
const DEFAULT_CACHED_BLOCKS: usize = 64;
/// A sequential reader fetches this many blocks per request, so a long track is a few big requests, not thousands of
/// small ones.
const READ_AHEAD_BLOCKS: u64 = 4;

/// `Read + Seek` over a remote file with an in-memory block cache.
///
/// A read that misses the cache fetches the block(s) it needs; when it continues right after the previous read the
/// fetch is [`READ_AHEAD_BLOCKS`] blocks long. Seeking only moves the position (nothing is fetched until a read), and a
/// jump back to a place still in the cache (a decoder re-reading a header or a tag at the end of the file) costs
/// nothing. Memory is bounded: the oldest block is dropped first.
pub struct RangeReader {
    file: Box<dyn RemoteFile>,
    len: u64,
    position: u64,
    block_size: usize,
    capacity: usize,
    blocks: HashMap<u64, Vec<u8>>,
    /// Block numbers, oldest first.
    order: VecDeque<u64>,
    /// The offset right after the last fetch, to recognise a sequential reader.
    next_sequential: u64,
    /// Number of requests made to the server (for tests and diagnostics).
    requests: u64,
    /// Blocks fetched per request by a sequential reader.
    read_ahead: u64,
    /// Upper bound of the growing read-ahead (see [`RangeReader::with_growing_read_ahead`]); 0 = fixed read-ahead.
    growth_limit: u64,
    /// Sequential fetches in a row since the last jump.
    sequential_run: u32,
}

impl RangeReader {
    pub fn new(file: Box<dyn RemoteFile>) -> Self {
        Self::with_geometry(file, BLOCK_SIZE, DEFAULT_CACHED_BLOCKS)
    }

    pub fn with_geometry(file: Box<dyn RemoteFile>, block_size: usize, capacity: usize) -> Self {
        let len = file.len();
        Self {
            file,
            len,
            position: 0,
            block_size: block_size.max(1),
            capacity: capacity.max(READ_AHEAD_BLOCKS as usize),
            blocks: HashMap::new(),
            order: VecDeque::new(),
            next_sequential: 0,
            requests: 0,
            read_ahead: READ_AHEAD_BLOCKS,
            growth_limit: 0,
            sequential_run: 0,
        }
    }

    /// Fetch `blocks` blocks per request when reading sequentially. A link with a long round trip (a server on the
    /// internet) needs bigger requests to keep its throughput; the cache grows so a fetch always fits twice.
    pub fn with_read_ahead(mut self, blocks: u64) -> Self {
        self.read_ahead = blocks.max(1);
        self.capacity = self.capacity.max(self.read_ahead as usize * 2);
        self
    }

    /// A long sequential run (a tag that holds a megabyte-sized picture the parser has to read through) fetches more
    /// and more per request: the first sequential fetch is the normal read-ahead, every further one in the same run
    /// doubles, up to `max_blocks`. A reader that only jumps around, or reads one short stretch, never grows, so a
    /// tag-sized read stays as small as it was. A fetch also stops where the cache already holds the next block.
    pub fn with_growing_read_ahead(mut self, max_blocks: u64) -> Self {
        self.growth_limit = max_blocks.max(self.read_ahead);
        self.capacity = self.capacity.max(self.growth_limit as usize * 2);
        self
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn requests(&self) -> u64 {
        self.requests
    }

    fn block_len(&self, block: u64) -> usize {
        let start = block * self.block_size as u64;
        (self.len.saturating_sub(start)).min(self.block_size as u64) as usize
    }

    /// Make sure `block` is cached, fetching it (and read-ahead blocks after it) when it is not.
    fn ensure(&mut self, block: u64) -> io::Result<()> {
        if self.blocks.contains_key(&block) {
            return Ok(());
        }
        // A reader whose work was cancelled (the album page was left) asks the server for nothing more.
        player_core::check_read_cancel()?;
        let last_block = self.len.saturating_sub(1) / self.block_size as u64;
        let sequential = block * self.block_size as u64 == self.next_sequential && block > 0;
        self.sequential_run = if sequential {
            self.sequential_run.saturating_add(1)
        } else {
            0
        };
        let mut count = if sequential { self.read_ahead } else { 1 };
        if self.growth_limit > 0 && self.sequential_run > 1 {
            let doublings = (self.sequential_run - 1).min(16);
            count = (self.read_ahead << doublings).min(self.growth_limit);
        }
        let mut count = count.min(last_block + 1 - block);
        if self.growth_limit > 0 {
            // Do not fetch again what is already in the cache.
            if let Some(cached) =
                (1..count).find(|index| self.blocks.contains_key(&(block + index)))
            {
                count = cached;
            }
        }
        let start = block * self.block_size as u64;
        let wanted = (0..count)
            .map(|index| self.block_len(block + index))
            .sum::<usize>();
        let mut buffer = vec![0_u8; wanted];
        let mut filled = 0;
        while filled < wanted {
            let read = self
                .file
                .read_at(start + filled as u64, &mut buffer[filled..])?;
            self.requests += 1;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the server's file is shorter than it said",
                ));
            }
            filled += read;
        }
        let mut offset = 0;
        for index in 0..count {
            let length = self.block_len(block + index);
            self.insert(block + index, buffer[offset..offset + length].to_vec());
            offset += length;
        }
        self.next_sequential = start + wanted as u64;
        FETCHED_BYTES.with(|total| total.set(total.get() + wanted as u64));
        Ok(())
    }

    fn insert(&mut self, block: u64, data: Vec<u8>) {
        while self.blocks.len() >= self.capacity {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.blocks.remove(&oldest);
                }
                None => break,
            }
        }
        if self.blocks.insert(block, data).is_none() {
            self.order.push_back(block);
        }
    }
}

impl Read for RangeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.len {
            return Ok(0);
        }
        let block = self.position / self.block_size as u64;
        self.ensure(block)?;
        let data = &self.blocks[&block];
        let start = (self.position - block * self.block_size as u64) as usize;
        let count = (data.len() - start).min(out.len());
        out[..count].copy_from_slice(&data[start..start + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let next = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        match next {
            Some(position) => {
                self.position = position;
                Ok(position)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            )),
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// A remote file in memory that counts requests and can fail on demand.
    pub struct MemoryFile {
        pub data: Arc<Vec<u8>>,
        pub requests: Arc<AtomicU64>,
        pub fail_after: Option<u64>,
        pub max_per_request: usize,
    }

    impl MemoryFile {
        pub fn new(data: Vec<u8>) -> (Self, Arc<AtomicU64>) {
            let requests = Arc::new(AtomicU64::new(0));
            (
                Self {
                    data: Arc::new(data),
                    requests: Arc::clone(&requests),
                    fail_after: None,
                    max_per_request: usize::MAX,
                },
                requests,
            )
        }
    }

    impl RemoteFile for MemoryFile {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }

        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, RemoteError> {
            let made = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_after.is_some_and(|limit| made > limit) {
                return Err(RemoteError::Network("the link dropped".to_owned()));
            }
            let start = (offset as usize).min(self.data.len());
            let count = buf
                .len()
                .min(self.data.len() - start)
                .min(self.max_per_request);
            buf[..count].copy_from_slice(&self.data[start..start + count]);
            Ok(count)
        }
    }

    pub fn pattern(len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| (index.wrapping_mul(31) ^ (index >> 8)) as u8)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_network_error_reads_as_unreachable_to_the_players() {
        let error = io::Error::from(RemoteError::Network("No route to host".to_owned()));
        assert!(player_core::is_remote_network_error(&error));
        assert!(player_core::is_remote_unreachable(&error.to_string()));
        assert!(!player_core::is_remote_unreachable(
            &RemoteError::NotFound.to_string()
        ));
    }

    use super::testing::*;
    use super::*;

    #[test]
    fn reads_the_whole_file_identically_whatever_the_chunk_size() {
        let data = pattern(1_000_003);
        for chunk in [1usize, 7, 4096, 65_536, 300_000] {
            let (file, _) = MemoryFile::new(data.clone());
            let mut reader = RangeReader::with_geometry(Box::new(file), 4096, 16);
            let mut out = Vec::new();
            let mut buffer = vec![0u8; chunk];
            loop {
                let count = reader.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                out.extend_from_slice(&buffer[..count]);
            }
            assert_eq!(out, data, "chunk {chunk}");
        }
    }

    #[test]
    fn handles_of_a_shared_reader_have_their_own_position_and_fetch_a_block_only_once() {
        let data = pattern(200_000);
        let (file, requests) = MemoryFile::new(data.clone());
        let shared = SharedRangeReader::new(
            RangeReader::with_geometry(Box::new(file), 16 * 1024, 64).with_read_ahead(1),
        );
        let mut first = shared.handle();
        let mut second = shared.handle();
        let mut head = [0u8; 100];
        first.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], &data[..100]);
        // The second handle starts at the beginning again, and its read comes from the cache.
        let mut again = [0u8; 100];
        second.read_exact(&mut again).unwrap();
        assert_eq!(&again[..], &data[..100]);
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Moving one handle does not move the other.
        first.seek(SeekFrom::End(-50)).unwrap();
        let mut tail = [0u8; 50];
        first.read_exact(&mut tail).unwrap();
        assert_eq!(&tail[..], &data[data.len() - 50..]);
        let mut next = [0u8; 100];
        second.read_exact(&mut next).unwrap();
        assert_eq!(&next[..], &data[100..200]);
    }

    #[test]
    fn a_sequential_read_is_a_few_big_requests_not_one_per_block() {
        let data = pattern(8 * 1024 * 1024);
        let (file, requests) = MemoryFile::new(data.clone());
        let mut reader = RangeReader::new(Box::new(file));
        let mut sink = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let count = reader.read(&mut sink).unwrap();
            if count == 0 {
                break;
            }
            total += count as u64;
        }
        assert_eq!(total, data.len() as u64);
        // 8 MiB = 32 blocks; the first request is one block, the rest are four blocks each: about 9 requests.
        let made = requests.load(std::sync::atomic::Ordering::SeqCst);
        assert!(made <= 12, "{made} requests for 8 MiB");
    }

    fn metadata_like(data: &[u8]) -> (RangeReader, std::sync::Arc<std::sync::atomic::AtomicU64>) {
        let (file, requests) = MemoryFile::new(data.to_vec());
        let reader = RangeReader::with_geometry(Box::new(file), 16 * 1024, 64)
            .with_read_ahead(2)
            .with_growing_read_ahead(64);
        (reader, requests)
    }

    #[test]
    fn a_long_sequential_run_of_a_tag_read_grows_its_requests() {
        // A 2.9 MiB comment packet read from the start: 16 KiB blocks, 2 per request would be about 92 requests.
        let data = pattern(6 * 1024 * 1024);
        let (mut reader, requests) = metadata_like(&data);
        let mut out = vec![0u8; 3_000_000];
        reader.read_exact(&mut out).unwrap();
        assert_eq!(out[..], data[..3_000_000]);
        let made = requests.load(std::sync::atomic::Ordering::SeqCst);
        assert!(made <= 10, "{made} requests for 3 MB");
    }

    #[test]
    fn the_common_tag_read_is_not_changed_by_the_growth() {
        // Head block, then one block after a skipped picture: two requests of one block each.
        let data = pattern(1024 * 1024);
        let (mut reader, requests) = metadata_like(&data);
        let mut head = vec![0u8; 4096];
        reader.read_exact(&mut head).unwrap();
        reader.seek(SeekFrom::Start(65_536)).unwrap();
        reader.read_exact(&mut head).unwrap();
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 2);
        // A short sequential stretch (a 40 KiB tag): the first sequential fetch is still the 2-block read-ahead.
        let (mut reader, requests) = metadata_like(&data);
        let mut tag = vec![0u8; 40 * 1024];
        reader.read_exact(&mut tag).unwrap();
        assert_eq!(tag[..], data[..40 * 1024]);
        // blocks 0 (1), 1-2 (2): 2 requests, 48 KiB, exactly as before.
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn growth_stops_at_blocks_already_cached_and_resets_after_a_jump() {
        let data = pattern(4 * 1024 * 1024);
        let (mut reader, requests) = metadata_like(&data);
        // Cache a block far ahead first (the audio frame after a tag), then read the tag through.
        reader.seek(SeekFrom::Start(400 * 1024)).unwrap();
        let mut one = [0u8; 8];
        reader.read_exact(&mut one).unwrap();
        let mut out = vec![0u8; 420 * 1024];
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_exact(&mut out).unwrap();
        assert_eq!(out[..], data[..420 * 1024]);
        // Everything up to the cached block was fetched once: no byte is requested twice.
        let fetched_blocks_bound = 420 * 1024 / (16 * 1024) + 1;
        let made = requests.load(std::sync::atomic::Ordering::SeqCst) as usize;
        assert!(made <= 8, "{made} requests, {fetched_blocks_bound} blocks");
        // A jump resets the run: the next sequential fetch is the plain read-ahead again.
        reader.seek(SeekFrom::Start(3 * 1024 * 1024)).unwrap();
        let before = requests.load(std::sync::atomic::Ordering::SeqCst);
        reader.read_exact(&mut one).unwrap();
        reader
            .seek(SeekFrom::Start(3 * 1024 * 1024 + 16 * 1024))
            .unwrap();
        reader.read_exact(&mut one).unwrap();
        assert_eq!(
            requests.load(std::sync::atomic::Ordering::SeqCst) - before,
            2
        );
    }

    #[test]
    fn a_tag_at_the_end_and_a_seek_back_to_the_start_are_served_from_the_cache() {
        let data = pattern(3 * 1024 * 1024);
        let (file, requests) = MemoryFile::new(data.clone());
        let mut reader = RangeReader::new(Box::new(file));
        let mut head = vec![0u8; 1000];
        reader.read_exact(&mut head).unwrap();
        reader.seek(SeekFrom::End(-500)).unwrap();
        let mut tail = vec![0u8; 500];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(tail, data[data.len() - 500..]);
        let before = requests.load(std::sync::atomic::Ordering::SeqCst);
        // Back to the start (the first block is still cached) and the tail again: no new requests.
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_exact(&mut head).unwrap();
        assert_eq!(head, data[..1000]);
        reader.seek(SeekFrom::End(-500)).unwrap();
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), before);
    }

    #[test]
    fn seeking_is_lazy_and_follows_the_standard_rules() {
        let data = pattern(100_000);
        let (file, requests) = MemoryFile::new(data.clone());
        let mut reader = RangeReader::with_geometry(Box::new(file), 1000, 8);
        assert_eq!(reader.seek(SeekFrom::Start(50_000)).unwrap(), 50_000);
        assert_eq!(reader.seek(SeekFrom::Current(-100)).unwrap(), 49_900);
        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 100_000);
        assert_eq!(
            requests.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "seeking fetches nothing"
        );
        let mut byte = [0u8; 1];
        assert_eq!(reader.read(&mut byte).unwrap(), 0, "at the end");
        reader.seek(SeekFrom::Start(200_000)).unwrap();
        assert_eq!(reader.read(&mut byte).unwrap(), 0, "past the end");
        assert!(
            reader.seek(SeekFrom::Current(-300_000)).is_err(),
            "before the start"
        );
        reader.seek(SeekFrom::Start(99_999)).unwrap();
        assert_eq!(reader.read(&mut byte).unwrap(), 1);
        assert_eq!(byte[0], data[99_999]);
    }

    #[test]
    fn memory_stays_bounded_and_evicted_blocks_are_fetched_again() {
        let data = pattern(256 * 1024);
        let (file, requests) = MemoryFile::new(data.clone());
        let mut reader = RangeReader::with_geometry(Box::new(file), 1024, 8);
        let mut byte = [0u8; 1];
        for block in 0..64u64 {
            reader.seek(SeekFrom::Start(block * 4096 + 5)).unwrap();
            reader.read_exact(&mut byte).unwrap();
            assert!(
                reader.blocks.len() <= 8,
                "the cache grew to {}",
                reader.blocks.len()
            );
        }
        let before = requests.load(std::sync::atomic::Ordering::SeqCst);
        reader.seek(SeekFrom::Start(5)).unwrap();
        reader.read_exact(&mut byte).unwrap();
        assert_eq!(byte[0], data[5]);
        assert!(
            requests.load(std::sync::atomic::Ordering::SeqCst) > before,
            "block 0 was evicted"
        );
    }

    #[test]
    fn a_server_that_answers_in_small_pieces_and_a_broken_link_are_handled() {
        let data = pattern(50_000);
        let (mut file, _) = MemoryFile::new(data.clone());
        file.max_per_request = 777;
        let mut reader = RangeReader::with_geometry(Box::new(file), 4096, 8);
        let mut out = Vec::new();
        reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, data, "short answers are completed");

        let (mut file, _) = MemoryFile::new(data);
        file.fail_after = Some(2);
        let mut reader = RangeReader::with_geometry(Box::new(file), 4096, 8);
        let error = reader.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert!(error.to_string().contains("無法連線"), "{error}");
    }

    #[test]
    fn an_empty_remote_file_reads_as_empty() {
        let (file, _) = MemoryFile::new(Vec::new());
        let mut reader = RangeReader::new(Box::new(file));
        assert!(reader.is_empty());
        let mut out = Vec::new();
        assert_eq!(reader.read_to_end(&mut out).unwrap(), 0);
    }
}

#[cfg(test)]
mod reopening_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Bytes {
        data: Vec<u8>,
        /// Reads that still fail with a network error.
        failures: Arc<AtomicUsize>,
    }

    impl RemoteFile for Bytes {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, RemoteError> {
            if self.failures.load(Ordering::SeqCst) > 0 {
                self.failures.fetch_sub(1, Ordering::SeqCst);
                return Err(RemoteError::Network("broken".to_owned()));
            }
            let start = (offset as usize).min(self.data.len());
            let count = buf.len().min(self.data.len() - start);
            buf[..count].copy_from_slice(&self.data[start..start + count]);
            Ok(count)
        }
    }

    struct Server {
        opens: AtomicUsize,
        len: usize,
    }

    impl RemoteFs for Server {
        fn list(&self, _: &str) -> Result<Vec<RemoteEntry>, RemoteError> {
            Ok(Vec::new())
        }
        fn stat(&self, _: &str) -> Result<RemoteEntry, RemoteError> {
            Err(RemoteError::NotFound)
        }
        fn open(&self, _: &str) -> Result<Box<dyn RemoteFile>, RemoteError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Bytes {
                data: (0..self.len).map(|n| n as u8).collect(),
                failures: Arc::new(AtomicUsize::new(0)),
            }))
        }
    }

    #[test]
    fn a_broken_link_is_healed_by_opening_the_file_again() {
        let server = Arc::new(Server {
            opens: AtomicUsize::new(0),
            len: 100,
        });
        let dead = Box::new(Bytes {
            data: (0..100).map(|n| n as u8).collect(),
            failures: Arc::new(AtomicUsize::new(1)),
        });
        let mut file = ReopeningFile::new(server.clone(), "a".to_owned(), dead);
        let mut buffer = [0_u8; 4];
        assert_eq!(file.read_at(10, &mut buffer).unwrap(), 4);
        assert_eq!(buffer, [10, 11, 12, 13]);
        assert_eq!(server.opens.load(Ordering::SeqCst), 1);
        // Later reads use the new handle.
        assert_eq!(file.read_at(20, &mut buffer).unwrap(), 4);
        assert_eq!(server.opens.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_lazy_file_opens_only_when_a_read_needs_the_server() {
        let server = Arc::new(Server {
            opens: AtomicUsize::new(0),
            len: 100,
        });
        let mut file = ReopeningFile::lazy(server.clone(), "a".to_owned(), 100);
        assert_eq!(file.len(), 100);
        assert_eq!(server.opens.load(Ordering::SeqCst), 0);
        let mut buffer = [0_u8; 3];
        assert_eq!(file.read_at(5, &mut buffer).unwrap(), 3);
        assert_eq!(buffer, [5, 6, 7]);
        assert_eq!(server.opens.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_file_that_changed_meanwhile_is_not_spliced() {
        let server = Arc::new(Server {
            opens: AtomicUsize::new(0),
            len: 50,
        });
        let dead = Box::new(Bytes {
            data: vec![0; 100],
            failures: Arc::new(AtomicUsize::new(1)),
        });
        let mut file = ReopeningFile::new(server, "a".to_owned(), dead);
        assert!(file.read_at(0, &mut [0_u8; 4]).is_err());
    }

    #[test]
    fn a_released_file_closes_its_handle_and_every_later_read_fails() {
        use super::testing::{pattern, MemoryFile};
        let (file, _) = MemoryFile::new(pattern(1000));
        let (mut file, release) = releasable(Box::new(file));
        let mut buffer = [0u8; 10];
        assert_eq!(file.read_at(0, &mut buffer).unwrap(), 10);
        assert!(!release.is_finished());
        release.release();
        assert!(release.is_finished());
        assert!(matches!(
            file.read_at(0, &mut buffer),
            Err(RemoteError::Protocol(_))
        ));
        // Releasing twice is harmless.
        release.release();
    }

    #[test]
    fn a_release_does_not_keep_the_file_alive() {
        use super::testing::{pattern, MemoryFile};
        let (file, _) = MemoryFile::new(pattern(10));
        let (file, release) = releasable(Box::new(file));
        assert!(!release.is_finished());
        drop(file);
        assert!(release.is_finished());
        release.release();
    }
}

/// One remote file read by several readers one after another (the type probe, the tag parser, a second look at one frame):
/// they share the open file and its cached blocks, so the file is opened once and no block is fetched twice. Each handle
/// has its own position.
#[derive(Clone)]
pub struct SharedRangeReader {
    inner: std::sync::Arc<std::sync::Mutex<RangeReader>>,
    position: u64,
}

impl SharedRangeReader {
    pub fn new(reader: RangeReader) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(reader)),
            position: 0,
        }
    }

    /// A handle on the same file and cache, positioned at the start.
    pub fn handle(&self) -> Self {
        Self {
            inner: std::sync::Arc::clone(&self.inner),
            position: 0,
        }
    }
}

impl Read for SharedRangeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut reader = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reader.seek(SeekFrom::Start(self.position))?;
        let read = reader.read(buf)?;
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for SharedRangeReader {
    fn seek(&mut self, target: SeekFrom) -> std::io::Result<u64> {
        let mut reader = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reader.seek(SeekFrom::Start(self.position))?;
        self.position = reader.seek(target)?;
        Ok(self.position)
    }
}
