//! Covers and lyrics of remote tracks for Android (ADR 0026), read through the shared `RemoteContent` provider. Windows
//! has the same lookups in `player-platform-windows`; this is the platform-neutral version the Android code uses (the
//! platform crate cannot be built for Android).

use std::path::Path;

use player_core::{
    is_remote_network_error, read_remote_file_capped_checked, read_remote_sidecar_checked,
    remember_remote_tag_lyrics, remembered_remote_tag_lyrics, remote_content, remote_sibling,
    remote_with_extension, LocalLyricsKinds, LyricSidecarLookup, MediaLocator, RemoteStream,
    SourceId, MAX_ARTWORK_BYTES, MAX_LYRIC_PAYLOAD_BYTES,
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

/// The lyric texts of a remote track, read now (ADR 0040): the ones embedded in its tags (shared with a cover lookup of
/// the same file that just read them), and its sidecar (each raw, not yet parsed). `sidecar` is what the library knows of
/// the sidecar; every lookup tries `.lrc`, `.qrc`, `.ass`, `.srt` beside the song and the file it names, whatever it says;
/// sidecars are read through the disk cache, so a song that plays without its server has its sidecar too. After a network error
/// nothing else on the server is tried. Texts larger than the lyric limit are dropped and reported through the last value.
pub(crate) fn remote_lyric_texts(
    source_id: SourceId,
    path: &str,
    sidecar: &LyricSidecarLookup,
    kinds: LocalLyricsKinds,
) -> (Vec<String>, Vec<String>, bool) {
    let mut oversized = false;
    let mut unreachable = false;
    let mut embedded = Vec::new();
    // A kind that is off is not read at all: no tag read of the file, no sidecar file.
    match kinds
        .embedded
        .then(|| remote_content().map(|content| content.open(source_id, path)))
        .flatten()
    {
        Some(Ok(handle)) => {
            let len = handle.len;
            let texts = remembered_remote_tag_lyrics(source_id, path, len).unwrap_or_else(|| {
                let texts = player_tags::embedded::read_embedded_lyric_texts(
                    handle.reader,
                    Path::new(path),
                );
                remember_remote_tag_lyrics(source_id, path, len, texts.clone());
                texts
            });
            for raw in texts {
                if raw.len() > MAX_LYRIC_PAYLOAD_BYTES {
                    oversized = true;
                } else {
                    embedded.push(raw);
                }
            }
        }
        Some(Err(error)) => unreachable = is_remote_network_error(&error),
        None => {}
    }
    // Only the song that plays is looked at, so every lookup asks the server for each kind of sidecar beside it (four small
    // requests, the same as for a source never scanned) whatever the sync recorded (ADR 0040: the file is the truth);
    // the recorded file joins them (its name may differ in case). Candidates are in the order of
    // `LYRIC_SIDECAR_EXTENSIONS`. The lookup runs on the lyrics' own worker: playback never waits for it, and an
    // unreachable server fails at once (`GuardedFs`) and ends the loop below at the first network error.
    let candidates: Vec<String> = if !kinds.sidecar {
        Vec::new()
    } else {
        let mut ranked: Vec<(usize, String)> = player_core::LYRIC_SIDECAR_EXTENSIONS
            .iter()
            .enumerate()
            .map(|(rank, extension)| (rank, remote_with_extension(path, extension)))
            .collect();
        if let Some(MediaLocator::Remote { path: recorded, .. }) = sidecar.sidecar_locator() {
            let rank = recorded
                .rsplit_once('.')
                .and_then(|(_, extension)| {
                    player_core::LYRIC_SIDECAR_EXTENSIONS
                        .iter()
                        .position(|known| known.eq_ignore_ascii_case(extension))
                })
                .unwrap_or(usize::MAX);
            if !ranked
                .iter()
                .any(|(r, candidate)| *r == rank && candidate.eq_ignore_ascii_case(&recorded))
            {
                ranked.push((rank, recorded));
            }
        }
        ranked.sort_by_key(|(rank, _)| *rank);
        ranked.into_iter().map(|(_, candidate)| candidate).collect()
    };
    let mut sidecars = Vec::new();
    for sidecar_path in candidates.iter().filter(|_| !unreachable) {
        match read_remote_sidecar_checked(source_id, sidecar_path, MAX_LYRIC_PAYLOAD_BYTES as u64) {
            Ok(Some(bytes)) => sidecars.push(
                String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
                    .into_owned(),
            ),
            Ok(None) => {
                if let Some(handle) =
                    remote_content().and_then(|c| c.open(source_id, sidecar_path).ok())
                {
                    oversized |= handle.len > MAX_LYRIC_PAYLOAD_BYTES as u64;
                }
            }
            // The server cannot be reached: the other files fail the same way.
            Err(error) if is_remote_network_error(&error) => break,
            Err(_) => {}
        }
    }
    (sidecars, embedded, oversized)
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
    fn remote_covers_and_lyrics_are_read_beside_and_inside_the_track() {
        let root = std::env::temp_dir().join(format!("moe-remote-android-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/player-wavpack/tests/fixtures");
        std::fs::copy(fixtures.join("s16_lyrics.wv"), root.join("a/song.wv")).unwrap();
        std::fs::write(root.join("a/song.lrc"), "\u{feff}[00:01.00]line\n").unwrap();
        std::fs::write(root.join("a/cover.jpg"), b"not really a jpeg").unwrap();
        let source = SourceId::new();
        player_core::set_remote_content(Arc::new(Folder(root.clone(), source)));

        let search = LyricSidecarLookup::NotScanned;
        let (sidecar, embedded, oversized) =
            remote_lyric_texts(source, "a/song.wv", &search, LocalLyricsKinds::ALL);
        assert_eq!(
            sidecar.first().map(String::as_str),
            Some("[00:01.00]line\n"),
            "the BOM is dropped"
        );
        assert!(!embedded.is_empty(), "the APEv2 lyrics of the WavPack file");
        assert!(!oversized);
        // No cover is embedded in the fixture, so the sidecar bytes are returned for the caller to validate.
        assert_eq!(
            remote_cover_bytes(source, "a/song.wv").as_deref(),
            Some(&b"not really a jpeg"[..])
        );
        assert_eq!(
            remote_cover_bytes(source, "a/missing.wv"),
            Some(b"not really a jpeg".to_vec())
        );
        let (none, empty, _) =
            remote_lyric_texts(source, "a/missing.wv", &search, LocalLyricsKinds::ALL);
        assert!(none.is_empty());
        assert!(empty.is_empty());
        // Every lookup tries the four kinds beside the song and the file the sync recorded, in the order of the kinds,
        // with their current content, whatever the sync knows (the file is the truth).
        std::fs::write(
            root.join("a/other.srt"),
            "1\n00:00:01,000 --> 00:00:02,000\nsrt\n",
        )
        .unwrap();
        let known = LyricSidecarLookup::Present {
            audio: MediaLocator::Remote {
                source_id: source,
                path: "a/song.wv".to_owned(),
            },
            name: "other.srt".to_owned(),
        };
        let (sidecar, _, _) =
            remote_lyric_texts(source, "a/song.wv", &known, LocalLyricsKinds::ALL);
        assert_eq!(
            sidecar,
            [
                "[00:01.00]line\n".to_owned(),
                "1\n00:00:01,000 --> 00:00:02,000\nsrt\n".to_owned()
            ],
            "the .lrc beside the song, then the recorded .srt"
        );
        let (sidecar, embedded, _) = remote_lyric_texts(
            source,
            "a/song.wv",
            &LyricSidecarLookup::Absent,
            LocalLyricsKinds::ALL,
        );
        assert_eq!(
            sidecar,
            ["[00:01.00]line\n"],
            "a recorded absence does not hide a sidecar that is there now"
        );
        assert!(!embedded.is_empty());
        // A kind that is switched off is not read; the other one still is.
        let (sidecar, embedded, _) = remote_lyric_texts(
            source,
            "a/song.wv",
            &search,
            LocalLyricsKinds {
                embedded: false,
                sidecar: true,
            },
        );
        assert!(!sidecar.is_empty() && embedded.is_empty());
        let (sidecar, embedded, _) = remote_lyric_texts(
            source,
            "a/song.wv",
            &search,
            LocalLyricsKinds {
                embedded: true,
                sidecar: false,
            },
        );
        assert!(sidecar.is_empty() && !embedded.is_empty());
        let (sidecar, embedded, _) =
            remote_lyric_texts(source, "a/song.wv", &search, LocalLyricsKinds::NONE);
        assert!(sidecar.is_empty() && embedded.is_empty());
        let _ = std::fs::remove_dir_all(root);

        // A server that cannot be reached: the lookups stop after the first network error instead of trying every file.
        let down = Arc::new(Down(std::sync::atomic::AtomicUsize::new(0)));
        player_core::set_remote_content(down.clone());
        assert_eq!(remote_cover_bytes(source, "a/song.wv"), None);
        assert_eq!(down.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        down.0.store(0, std::sync::atomic::Ordering::SeqCst);
        let (sidecars, embedded, _) = remote_lyric_texts(
            source,
            "a/song.wv",
            &LyricSidecarLookup::NotScanned,
            LocalLyricsKinds::ALL,
        );
        assert!(sidecars.is_empty() && embedded.is_empty());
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
