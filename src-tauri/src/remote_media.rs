//! Covers of remote tracks for Android (ADR 0026), read through the shared `RemoteContent` provider. Windows has the
//! same lookup in `player-platform-windows`; this is the platform-neutral version the Android code uses (the platform
//! crate cannot be built for Android). Lyrics of remote tracks go through the shared local-lyrics rule
//! (`player_core::find_local_lyrics`) on both platforms.

use std::path::Path;

use player_core::{
    is_remote_network_error, read_remote_file_capped_checked, remember_remote_tag_lyrics,
    remote_content, remote_sibling, RemoteStream, SourceId, MAX_ARTWORK_BYTES,
};

const SIDECAR_COVERS: [&str; 2] = ["cover.jpg", "folder.jpg"];

/// The raw bytes of a cover for a remote track: the picture embedded in the file (the front cover first), else the
/// `cover.jpg` / `folder.jpg` beside it. The caller checks that the bytes are a supported image.
/// How many covers are looked up on servers at the same time. Many at once on one connection only make every one of them
/// slow (a page of albums asks for dozens), so the rest wait their turn. Two lines: what a person is waiting for (one
/// track's cover, a notification) and the bulk work of picking album covers, which must not starve the first.
const MAX_CONCURRENT_COVER_LOOKUPS: usize = 3;
const MAX_CONCURRENT_BULK_COVER_LOOKUPS: usize = 2;

static COVER_LOOKUPS: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());
static BULK_COVER_LOOKUPS: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

thread_local! {
    static BULK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `work` (on the calling thread) as bulk cover work: its lookups wait in the bulk line.
pub(crate) fn as_bulk_cover_work<T>(work: impl FnOnce() -> T) -> T {
    BULK.with(|flag| flag.set(true));
    let result = work();
    BULK.with(|flag| flag.set(false));
    result
}

struct CoverLookupTurn(&'static (std::sync::Mutex<usize>, std::sync::Condvar));

impl CoverLookupTurn {
    fn wait() -> Self {
        let (line, limit) = if BULK.with(std::cell::Cell::get) {
            (&BULK_COVER_LOOKUPS, MAX_CONCURRENT_BULK_COVER_LOOKUPS)
        } else {
            (&COVER_LOOKUPS, MAX_CONCURRENT_COVER_LOOKUPS)
        };
        let (count, turn) = line;
        let mut running = count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *running >= limit {
            running = turn
                .wait(running)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *running += 1;
        Self(line)
    }
}

impl Drop for CoverLookupTurn {
    fn drop(&mut self) {
        let (count, turn) = self.0;
        *count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        turn.notify_one();
    }
}

pub(crate) fn remote_cover_bytes(source_id: SourceId, path: &str) -> Option<Vec<u8>> {
    let content = remote_content()?;
    let _turn = CoverLookupTurn::wait();
    // The album page that asked for this cover was left while it waited its turn.
    if player_core::read_cancelled() {
        return None;
    }
    let started = std::time::Instant::now();
    let opened = content.open(source_id, path);
    let opened_in = started.elapsed().as_millis();
    match opened {
        Ok(handle) => {
            let len = handle.len;
            let read_started = std::time::Instant::now();
            // The lyrics lookup of the song that starts needs the same tags: it finds them here.
            let mut lyrics = None;
            let found = embedded_cover(handle.reader, path, &mut lyrics);
            if let Some(texts) = lyrics {
                remember_remote_tag_lyrics(source_id, path, len, texts);
            }
            eprintln!(
                "[remote] cover stages: open {opened_in} ms, tags of {len} bytes {} ms (embedded: {})",
                read_started.elapsed().as_millis(),
                found.is_some()
            );
            if let Some(bytes) = found {
                return Some(bytes);
            }
        }
        Err(error) => {
            eprintln!("[remote] cover stages: open failed after {opened_in} ms");
            // The server cannot be reached: trying the sidecars would only fail the same way, slowly.
            if is_remote_network_error(&error) {
                return None;
            }
        }
    }
    for name in SIDECAR_COVERS {
        if player_core::read_cancelled() {
            return None;
        }
        let sidecar_started = std::time::Instant::now();
        let read = read_remote_file_capped_checked(
            source_id,
            &remote_sibling(path, name),
            MAX_ARTWORK_BYTES as u64,
        );
        eprintln!(
            "[remote] cover stages: {name} {} ms (found: {})",
            sidecar_started.elapsed().as_millis(),
            matches!(read, Ok(Some(_)))
        );
        match read {
            Ok(Some(bytes)) => return Some(bytes),
            Err(error) if is_remote_network_error(&error) => return None,
            _ => {}
        }
    }
    None
}

/// The cover in a remote track's tags; `lyrics` gets the lyric texts of the same tags when they were read the way the
/// lyrics lookup reads them (lofty's generic tags).
fn embedded_cover(
    reader: Box<dyn RemoteStream>,
    path: &str,
    lyrics: &mut Option<Vec<String>>,
) -> Option<Vec<u8>> {
    // The same reader the local lookups use.
    let embedded = player_tags::embedded::read_embedded_tags(reader, Path::new(path))?;
    *lyrics = Some(embedded.lyric_texts());
    embedded
        .front_cover()
        .map(|picture| picture.data().to_vec())
        .filter(|bytes| !bytes.is_empty() && bytes.len() <= MAX_ARTWORK_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_core::{RemoteContent, RemoteFileHandle};
    use std::path::PathBuf;
    use std::sync::Arc;

    struct Folder(PathBuf, SourceId);

    impl RemoteContent for Folder {
        fn open(&self, source_id: SourceId, path: &str) -> std::io::Result<RemoteFileHandle> {
            if source_id != self.1 {
                return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "unknown"));
            }
            let file = std::fs::File::open(self.0.join(path))?;
            let len = file.metadata()?.len();
            Ok(RemoteFileHandle {
                reader: Box::new(file),
                len,
            })
        }
    }

    #[test]
    fn remote_covers_are_read_inside_and_beside_the_track() {
        let root = std::env::temp_dir().join(format!("moe-remote-android-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/player-wavpack/tests/fixtures");
        std::fs::copy(fixtures.join("s16_lyrics.wv"), root.join("a/song.wv")).unwrap();
        std::fs::write(root.join("a/cover.jpg"), b"not really a jpeg").unwrap();
        let source = SourceId::new();
        player_core::set_remote_content(Arc::new(Folder(root.clone(), source)));

        // No cover is embedded in the fixture, so the sidecar bytes are returned for the caller to validate.
        assert_eq!(
            remote_cover_bytes(source, "a/song.wv").as_deref(),
            Some(&b"not really a jpeg"[..])
        );
        assert_eq!(
            remote_cover_bytes(source, "a/missing.wv"),
            Some(b"not really a jpeg".to_vec())
        );
        let _ = std::fs::remove_dir_all(root);

        // A server that cannot be reached: the lookups stop after the first network error instead of trying every file.
        let down = Arc::new(Down(std::sync::atomic::AtomicUsize::new(0)));
        player_core::set_remote_content(down.clone());
        assert_eq!(remote_cover_bytes(source, "a/song.wv"), None);
        assert_eq!(down.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Every open fails on the network; counts the opens.
    struct Down(std::sync::atomic::AtomicUsize);

    impl RemoteContent for Down {
        fn open(&self, _: SourceId, _: &str) -> std::io::Result<RemoteFileHandle> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(std::io::Error::from(
                player_remote::fs::RemoteError::Network("No route to host".to_owned()),
            ))
        }
    }
}
