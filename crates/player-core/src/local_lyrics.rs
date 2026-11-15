//! The one rule for reading a track's local lyrics, the same on every platform (ADR 0040, 0041).
//!
//! What is read, in which order, which sidecar names count, how large a text may be and when a server is given up on is
//! decided here only. How a file is reached is the platform's part, given through [`LyricFiles`]: opening a local file
//! without following links (Windows reparse points, Unix symlinks), listing a folder, a legacy Android `content://`
//! track, and the tag reader (`player-tags`, which this crate cannot depend on).
//!
//! The rule:
//! - Embedded lyrics first, then the sidecar beside the song (each kind only when [`LocalLyricsKinds`] lets it be read;
//!   a kind that is off is not opened at all). Within a kind the track's local files come before its remote ones; a
//!   `content://` locator is read only when no local file of the track could be opened.
//! - Sidecars: every file in the song's folder whose stem equals the song's stem without regard to case (Unicode
//!   lowercase, as the sync compares them) and whose extension is one of [`LYRIC_SIDECAR_EXTENSIONS`] (any case), plus
//!   the file the sync recorded when it is in the same folder. Ordered by extension rank, then a stem of exactly the
//!   song's case before other cases, then by name; the first one that parses wins. So a folder gives the same sidecar on
//!   a case-insensitive file system (Windows) and a case-sensitive one (Android). When the folder cannot be listed, the
//!   four `<stem>.<ext>` names and the recorded file are tried as they are.
//! - On a server the four `<stem>.<ext>` names and the recorded file (same source, same folder) are asked for, without
//!   a listing: the disk cache serves them when the server is away, a listing would not be.
//! - A text larger than [`MAX_LYRIC_PAYLOAD_BYTES`] is skipped unread. [`LocalLyrics::oversized`] is set only when
//!   nothing usable was found: then it is the reason there are no lyrics; with lyrics found nothing needs saying.
//! - Sidecar bytes must be UTF-8 (a BOM is dropped); a text that does not parse, or looks like a subtitle but is broken,
//!   counts as none and the next candidate is tried.
//! - A remote network error ends every further request to servers in this lookup (local files are read first and are
//!   never affected). The lookup is blocking I/O: callers run it on a blocking worker, never on an async thread or
//!   inside a database lock (ADR 0026).

use std::{
    ffi::OsString,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    is_remote_network_error, lyric_sidecar_rank, parse_any_lyrics, remember_remote_tag_lyrics,
    remembered_remote_tag_lyrics, remote_sibling, remote_with_extension, LocalLyricsKinds,
    LyricProvider, LyricSidecarLookup, LyricsContent, MediaLocator, ParsedLyrics, RemoteContent,
    RemoteStream, SourceId, LYRIC_SIDECAR_EXTENSIONS, MAX_LYRIC_PAYLOAD_BYTES,
};

/// How a lookup reaches files. The platform implements it; the rule above never touches a file itself.
pub trait LyricFiles {
    /// The raw lyric texts in the tags of an audio file (`player_tags::embedded::read_embedded_lyric_texts`). `name`
    /// gives the file's extension (the format).
    fn tag_lyric_texts(&self, reader: Box<dyn RemoteStream>, name: &Path) -> Vec<String>;

    /// Open a local audio file to read its tags: a regular file, not a link.
    fn open_audio(&self, path: &Path) -> io::Result<Box<dyn RemoteStream>>;

    /// Open a legacy `content://` track to read its tags, with a name that carries its extension. Only Android has them.
    fn open_content_uri(&self, _uri: &str) -> io::Result<(Box<dyn RemoteStream>, PathBuf)> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The names of the entries in `folder`.
    fn folder_file_names(&self, folder: &Path) -> io::Result<Vec<OsString>>;

    /// Open the sidecar `candidate` of `audio`: its length and a reader. Only a regular file that really is in the audio
    /// file's folder (no link, no redirection out of it) is opened.
    fn open_sidecar(&self, audio: &Path, candidate: &Path) -> io::Result<(u64, Box<dyn Read>)>;

    /// The remote content provider (ADR 0026).
    fn remote(&self) -> Option<Arc<dyn RemoteContent>> {
        crate::remote_content()
    }
}

/// One local lyric source of a track as its file holds it now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoundLocalLyrics {
    pub provider: LyricProvider,
    pub lyrics: ParsedLyrics,
}

/// What a lookup found.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LocalLyrics {
    /// In the playback order: embedded, then sidecar. At most one of each; only the first with `first_only`.
    pub found: Vec<FoundLocalLyrics>,
    /// Nothing was found and a lyric text was skipped for being larger than [`MAX_LYRIC_PAYLOAD_BYTES`].
    pub oversized: bool,
}

/// Read a track's local lyrics now (see the module documentation for the rule). `sidecar` is what the library knows of
/// the sidecar (`Database::track_lyric_sidecar`); `first_only` stops at the first hit (the playback lookup).
pub fn find_local_lyrics(
    files: &dyn LyricFiles,
    locators: &[MediaLocator],
    sidecar: &LyricSidecarLookup,
    kinds: LocalLyricsKinds,
    first_only: bool,
) -> LocalLyrics {
    let mut lookup = Lookup {
        files,
        remote: None,
        remote_asked: false,
        oversized: false,
        unreachable: false,
    };
    let mut found = Vec::new();
    if kinds.embedded {
        if let Some(lyrics) = lookup.embedded(locators) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Embedded,
                lyrics,
            });
        }
    }
    if kinds.sidecar && (!first_only || found.is_empty()) {
        if let Some(lyrics) = lookup.sidecar(locators, sidecar) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Sidecar,
                lyrics,
            });
        }
    }
    let oversized = lookup.oversized && found.is_empty();
    LocalLyrics { found, oversized }
}

/// The sidecar candidates of the local audio file `audio`, in the order they are tried. `folder_names` is the listing of
/// its folder (`None` when it could not be listed); `recorded` is the file the sync recorded.
pub fn local_sidecar_candidates(
    audio: &Path,
    folder_names: Option<&[OsString]>,
    recorded: Option<&Path>,
) -> Vec<PathBuf> {
    let (Some(folder), Some(stem)) = (audio.parent(), audio.file_stem()) else {
        return Vec::new();
    };
    let stem = stem.to_string_lossy();
    let folded_stem = stem.to_lowercase();
    let audio_name = audio.file_name();
    let mut names: Vec<OsString> = match folder_names {
        Some(listing) => listing
            .iter()
            .filter(|name| Some(name.as_os_str()) != audio_name)
            .filter(|name| {
                let name = name.to_string_lossy();
                lyric_sidecar_rank(&name).is_some()
                    && name
                        .rsplit_once('.')
                        .is_some_and(|(name_stem, _)| name_stem.to_lowercase() == folded_stem)
            })
            .cloned()
            .collect(),
        None => LYRIC_SIDECAR_EXTENSIONS
            .iter()
            .map(|extension| OsString::from(format!("{stem}.{extension}")))
            .collect(),
    };
    if let Some(recorded) = recorded.filter(|recorded| recorded.parent() == Some(folder)) {
        if let Some(name) = recorded.file_name() {
            // Exact names: where names are case-sensitive, a recorded `Song.SRT` is not the probed `song.srt`.
            if !names.iter().any(|known| known == name)
                && lyric_sidecar_rank(&name.to_string_lossy()).is_some()
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort_by_cached_key(|name| {
        let text = name.to_string_lossy().into_owned();
        let rank = lyric_sidecar_rank(&text).unwrap_or(usize::MAX);
        let other_case = text.rsplit_once('.').map(|(s, _)| s) != Some(stem.as_ref());
        (rank, other_case, text)
    });
    names.into_iter().map(|name| folder.join(name)).collect()
}

/// The sidecar candidates of the remote track `path`, in the order they are tried: the four `<stem>.<ext>` names and the
/// recorded file `recorded` (a path on the same server) when it is in the same folder and not one of them.
pub fn remote_sidecar_candidates(path: &str, recorded: Option<&str>) -> Vec<String> {
    let mut ranked: Vec<(usize, String)> = LYRIC_SIDECAR_EXTENSIONS
        .iter()
        .enumerate()
        .map(|(rank, extension)| (rank, remote_with_extension(path, extension)))
        .collect();
    if let Some(recorded) = recorded {
        let name = recorded.rsplit_once('/').map_or(recorded, |(_, name)| name);
        let same_folder = remote_sibling(path, name) == recorded;
        if let Some(rank) = lyric_sidecar_rank(name).filter(|_| same_folder) {
            // Exact names: a case-sensitive server (WebDAV) may hold `Song.LRC` where `song.lrc` is not.
            if !ranked.iter().any(|(_, known)| known == recorded) {
                ranked.push((rank, recorded.to_owned()));
            }
        }
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, candidate)| candidate).collect()
}

/// A lyric text read by its content (ADR 0041). Broken subtitles are none.
pub fn parse_local_lyric_text(text: &str) -> Option<ParsedLyrics> {
    parse_any_lyrics(text).ok().and_then(LyricsContent::usable)
}

/// The bytes of a sidecar as lyrics: UTF-8, a BOM dropped.
fn parse_sidecar_bytes(bytes: &[u8]) -> Option<ParsedLyrics> {
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).ok()?;
    parse_local_lyric_text(text)
}

struct Lookup<'a> {
    files: &'a dyn LyricFiles,
    remote: Option<Arc<dyn RemoteContent>>,
    remote_asked: bool,
    oversized: bool,
    /// A server could not be reached: nothing else on a server is tried in this lookup.
    unreachable: bool,
}

impl Lookup<'_> {
    fn remote(&mut self) -> Option<Arc<dyn RemoteContent>> {
        if !self.remote_asked {
            self.remote_asked = true;
            self.remote = self.files.remote();
        }
        self.remote.clone()
    }

    /// The first text that holds usable lyrics; a text over the limit is skipped and noted.
    fn lyrics_in_texts(&mut self, texts: &[String]) -> Option<ParsedLyrics> {
        for raw in texts {
            if raw.len() > MAX_LYRIC_PAYLOAD_BYTES {
                self.oversized = true;
                continue;
            }
            if let Some(lyrics) = parse_local_lyric_text(raw) {
                return Some(lyrics);
            }
        }
        None
    }

    fn embedded(&mut self, locators: &[MediaLocator]) -> Option<ParsedLyrics> {
        let mut opened_local = false;
        for path in filesystem_paths(locators) {
            let Ok(reader) = self.files.open_audio(path) else {
                continue;
            };
            opened_local = true;
            let texts = self.files.tag_lyric_texts(reader, path);
            if let Some(lyrics) = self.lyrics_in_texts(&texts) {
                return Some(lyrics);
            }
        }
        if !opened_local {
            for uri in content_uris(locators) {
                let Ok((reader, name)) = self.files.open_content_uri(uri) else {
                    continue;
                };
                let texts = self.files.tag_lyric_texts(reader, &name);
                if let Some(lyrics) = self.lyrics_in_texts(&texts) {
                    return Some(lyrics);
                }
                break;
            }
        }
        for (source_id, path) in remote_tracks(locators) {
            if self.unreachable {
                return None;
            }
            match self.remote_tag_lyric_texts(source_id, path) {
                Ok(texts) => {
                    if let Some(lyrics) = self.lyrics_in_texts(&texts) {
                        return Some(lyrics);
                    }
                }
                Err(error) => self.unreachable |= is_remote_network_error(&error),
            }
        }
        None
    }

    /// The lyric texts in a remote track's tags: the ones a cover lookup of the same file just saw when there are any (the
    /// tags are read over the network once per song), else read from the file now.
    fn remote_tag_lyric_texts(
        &mut self,
        source_id: SourceId,
        path: &str,
    ) -> io::Result<Vec<String>> {
        let content = self.remote().ok_or(io::ErrorKind::NotFound)?;
        let handle = content.open(source_id, path)?;
        let len = handle.len;
        if let Some(texts) = remembered_remote_tag_lyrics(source_id, path, len) {
            return Ok(texts);
        }
        let texts = self.files.tag_lyric_texts(handle.reader, Path::new(path));
        remember_remote_tag_lyrics(source_id, path, len, texts.clone());
        Ok(texts)
    }

    fn sidecar(
        &mut self,
        locators: &[MediaLocator],
        sidecar: &LyricSidecarLookup,
    ) -> Option<ParsedLyrics> {
        let recorded = sidecar.sidecar_locator();
        for path in filesystem_paths(locators) {
            let Some(folder) = path.parent() else {
                continue;
            };
            let listing = self.files.folder_file_names(folder).ok();
            let recorded = match &recorded {
                Some(MediaLocator::FileSystem(file)) => Some(file.as_path()),
                _ => None,
            };
            for candidate in local_sidecar_candidates(path, listing.as_deref(), recorded) {
                if let Some(lyrics) = self.local_sidecar_file(path, &candidate) {
                    return Some(lyrics);
                }
            }
        }
        for (source_id, path) in remote_tracks(locators) {
            let recorded = match &recorded {
                Some(MediaLocator::Remote {
                    source_id: recorded_source,
                    path: file,
                }) if *recorded_source == source_id => Some(file.as_str()),
                _ => None,
            };
            for candidate in remote_sidecar_candidates(path, recorded) {
                if self.unreachable {
                    return None;
                }
                if let Some(lyrics) = self.remote_sidecar_file(source_id, &candidate) {
                    return Some(lyrics);
                }
            }
        }
        None
    }

    fn local_sidecar_file(&mut self, audio: &Path, candidate: &Path) -> Option<ParsedLyrics> {
        let (len, reader) = self.files.open_sidecar(audio, candidate).ok()?;
        self.capped_sidecar(len, reader).ok().flatten()
    }

    /// A sidecar on a server, read through the disk cache (so a song that plays without its server has it too).
    fn remote_sidecar_file(&mut self, source_id: SourceId, path: &str) -> Option<ParsedLyrics> {
        let content = self.remote()?;
        let read = content
            .open_cached(source_id, path)
            .and_then(|handle| self.capped_sidecar(handle.len, Box::new(handle.reader)));
        match read {
            Ok(lyrics) => lyrics,
            Err(error) => {
                self.unreachable |= is_remote_network_error(&error);
                None
            }
        }
    }

    /// Read a sidecar of `len` bytes, never more than the limit: an empty one is none, a larger one is noted and skipped.
    fn capped_sidecar(
        &mut self,
        len: u64,
        reader: Box<dyn Read + '_>,
    ) -> io::Result<Option<ParsedLyrics>> {
        let limit = MAX_LYRIC_PAYLOAD_BYTES as u64;
        if len == 0 {
            return Ok(None);
        }
        if len > limit {
            self.oversized = true;
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(len as usize);
        reader.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            self.oversized = true;
            return Ok(None);
        }
        Ok(parse_sidecar_bytes(&bytes))
    }
}

fn filesystem_paths(locators: &[MediaLocator]) -> impl Iterator<Item = &PathBuf> {
    locators.iter().filter_map(|locator| match locator {
        MediaLocator::FileSystem(path) => Some(path),
        _ => None,
    })
}

fn content_uris(locators: &[MediaLocator]) -> impl Iterator<Item = &str> {
    locators.iter().filter_map(|locator| match locator {
        MediaLocator::ContentUri(uri) => Some(uri.as_str()),
        _ => None,
    })
}

fn remote_tracks(locators: &[MediaLocator]) -> Vec<(SourceId, &str)> {
    locators
        .iter()
        .filter_map(|locator| match locator {
            MediaLocator::Remote { source_id, path } => Some((*source_id, path.as_str())),
            _ => None,
        })
        .collect()
}

/// The file access every platform without its own rules for links uses (Android, and any Unix): `std::fs`, a link is never
/// followed for the last component, and a sidecar must canonicalize into the audio file's folder. The tag reader is
/// given by the caller. Windows has its own (reparse points, extended paths).
pub mod std_files {
    use std::{
        ffi::OsString,
        fs::{self, File},
        io,
        path::Path,
    };

    /// Open a regular file that is not a link.
    pub fn open_regular_file(path: &Path) -> io::Result<File> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }

    /// The names of the entries in `folder`.
    pub fn folder_file_names(folder: &Path) -> io::Result<Vec<OsString>> {
        fs::read_dir(folder)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    }

    /// Open `candidate`, a sidecar of `audio`: a regular file, not a link, whose canonical folder is the audio file's.
    pub fn open_sidecar(audio: &Path, candidate: &Path) -> io::Result<(u64, File)> {
        let folder = fs::canonicalize(audio.parent().ok_or(io::ErrorKind::NotFound)?)?;
        let file = open_regular_file(candidate)?;
        if fs::canonicalize(candidate)?.parent() != Some(folder.as_path()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let len = file.metadata()?.len();
        Ok((len, file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemoteFileHandle;
    use std::{
        collections::HashMap,
        io::Cursor,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        },
    };

    const LRC: &str = "[00:01.00]from lrc";
    const SRT: &str = "1\n00:00:01,000 --> 00:00:02,000\nfrom srt\n";

    /// A fake folder tree and server. Embedded tags are stored as the "content" of an audio file: each line one text.
    #[derive(Default)]
    struct Fake {
        /// Local files by path; a `None` content is a file that cannot be opened (a link, say).
        local: HashMap<PathBuf, Option<Vec<u8>>>,
        /// Whether names compare without regard to case when opened (Windows) or exactly (Android).
        case_insensitive: bool,
        /// Folders that cannot be listed.
        unlistable: bool,
        remote: Option<Arc<FakeServer>>,
        content_uris: HashMap<String, Vec<u8>>,
        opened_content_uri: AtomicUsize,
    }

    impl Fake {
        fn with(files: &[(&str, &[u8])]) -> Self {
            Self {
                local: files
                    .iter()
                    .map(|(path, bytes)| (PathBuf::from(path), Some(bytes.to_vec())))
                    .collect(),
                ..Self::default()
            }
        }

        fn find(&self, path: &Path) -> io::Result<Vec<u8>> {
            let found = if self.case_insensitive {
                self.local
                    .iter()
                    .find(|(known, _)| {
                        let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
                        text(known).eq_ignore_ascii_case(&text(path))
                    })
                    .map(|(_, bytes)| bytes)
            } else {
                self.local.get(path)
            };
            match found {
                Some(Some(bytes)) => Ok(bytes.clone()),
                Some(None) => Err(io::ErrorKind::InvalidInput.into()),
                None => Err(io::ErrorKind::NotFound.into()),
            }
        }
    }

    fn tag_texts(mut reader: Box<dyn RemoteStream>) -> Vec<String> {
        let mut text = String::new();
        let _ = reader.read_to_string(&mut text);
        text.strip_prefix("TAGS:")
            .map(|tags| tags.split('\u{1}').map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn tagged(texts: &[&str]) -> Vec<u8> {
        format!("TAGS:{}", texts.join("\u{1}")).into_bytes()
    }

    impl LyricFiles for Fake {
        fn tag_lyric_texts(&self, reader: Box<dyn RemoteStream>, _name: &Path) -> Vec<String> {
            tag_texts(reader)
        }

        fn open_audio(&self, path: &Path) -> io::Result<Box<dyn RemoteStream>> {
            Ok(Box::new(Cursor::new(self.find(path)?)))
        }

        fn open_content_uri(&self, uri: &str) -> io::Result<(Box<dyn RemoteStream>, PathBuf)> {
            self.opened_content_uri.fetch_add(1, Ordering::SeqCst);
            let bytes = self.content_uris.get(uri).ok_or(io::ErrorKind::NotFound)?;
            Ok((Box::new(Cursor::new(bytes.clone())), PathBuf::from("a.mp3")))
        }

        fn folder_file_names(&self, folder: &Path) -> io::Result<Vec<OsString>> {
            if self.unlistable {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(self
                .local
                .keys()
                .filter(|path| path.parent() == Some(folder))
                .filter_map(|path| path.file_name().map(ToOwned::to_owned))
                .collect())
        }

        fn open_sidecar(
            &self,
            _audio: &Path,
            candidate: &Path,
        ) -> io::Result<(u64, Box<dyn Read>)> {
            let bytes = self.find(candidate)?;
            Ok((bytes.len() as u64, Box::new(Cursor::new(bytes))))
        }

        fn remote(&self) -> Option<Arc<dyn RemoteContent>> {
            self.remote
                .clone()
                .map(|server| server as Arc<dyn RemoteContent>)
        }
    }

    #[derive(Default)]
    struct FakeServer {
        files: HashMap<String, Vec<u8>>,
        down: bool,
        /// Files whose length is reported but whose content never arrives (too large to send).
        huge: Vec<String>,
        requests: Mutex<Vec<String>>,
    }

    impl RemoteContent for FakeServer {
        fn open(&self, _source_id: SourceId, path: &str) -> io::Result<RemoteFileHandle> {
            self.requests.lock().unwrap().push(path.to_owned());
            if self.down {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if self.huge.iter().any(|huge| huge == path) {
                return Ok(RemoteFileHandle {
                    reader: Box::new(Cursor::new(Vec::new())),
                    len: MAX_LYRIC_PAYLOAD_BYTES as u64 + 1,
                });
            }
            let bytes = self.files.get(path).ok_or(io::ErrorKind::NotFound)?.clone();
            Ok(RemoteFileHandle {
                len: bytes.len() as u64,
                reader: Box::new(Cursor::new(bytes)),
            })
        }
    }

    fn local(path: &str) -> Vec<MediaLocator> {
        vec![MediaLocator::FileSystem(PathBuf::from(path))]
    }

    fn texts(result: &LocalLyrics) -> Vec<(LyricProvider, String)> {
        result
            .found
            .iter()
            .map(|item| (item.provider, item.lyrics.lines[0].text.clone()))
            .collect()
    }

    fn all(files: &Fake, locators: &[MediaLocator]) -> LocalLyrics {
        find_local_lyrics(
            files,
            locators,
            &LyricSidecarLookup::NotScanned,
            LocalLyricsKinds::ALL,
            false,
        )
    }

    fn first(files: &Fake, locators: &[MediaLocator]) -> LocalLyrics {
        find_local_lyrics(
            files,
            locators,
            &LyricSidecarLookup::NotScanned,
            LocalLyricsKinds::ALL,
            true,
        )
    }

    #[test]
    fn embedded_comes_first_then_the_sidecar_and_kinds_that_are_off_are_not_read() {
        let files = Fake::with(&[
            ("/m/song.flac", &tagged(&["[00:01.00]embedded"])),
            ("/m/song.lrc", LRC.as_bytes()),
        ]);
        let locators = local("/m/song.flac");
        assert_eq!(
            texts(&all(&files, &locators)),
            [
                (LyricProvider::Embedded, "embedded".to_owned()),
                (LyricProvider::Sidecar, "from lrc".to_owned())
            ]
        );
        assert_eq!(
            texts(&first(&files, &locators)),
            [(LyricProvider::Embedded, "embedded".to_owned())]
        );
        let only = |kinds| {
            texts(&find_local_lyrics(
                &files,
                &locators,
                &LyricSidecarLookup::NotScanned,
                kinds,
                true,
            ))
        };
        assert_eq!(
            only(LocalLyricsKinds {
                embedded: false,
                sidecar: true
            }),
            [(LyricProvider::Sidecar, "from lrc".to_owned())]
        );
        assert!(only(LocalLyricsKinds::NONE).is_empty());
    }

    #[test]
    fn sidecars_go_by_extension_rank_and_a_broken_one_is_passed_over() {
        let mut files = Fake::with(&[
            ("/m/song.flac", b"no tags"),
            ("/m/song.srt", SRT.as_bytes()),
            ("/m/song.lrc", b"1\n00:00:xx --> broken\n"),
        ]);
        assert_eq!(
            texts(&first(&files, &local("/m/song.flac"))),
            [(LyricProvider::Sidecar, "from srt".to_owned())]
        );
        files
            .local
            .insert("/m/song.lrc".into(), Some(LRC.as_bytes().to_vec()));
        assert_eq!(
            texts(&first(&files, &local("/m/song.flac"))),
            [(LyricProvider::Sidecar, "from lrc".to_owned())]
        );
    }

    /// The same folder gives the same sidecar whether the file system compares names with or without regard to case.
    #[test]
    fn sidecar_names_match_without_regard_to_case_on_every_file_system() {
        for case_insensitive in [false, true] {
            let mut files = Fake::with(&[
                ("/m/Song.flac", b"no tags"),
                ("/m/SONG.LRC", LRC.as_bytes()),
            ]);
            files.case_insensitive = case_insensitive;
            assert_eq!(
                texts(&first(&files, &local("/m/Song.flac"))),
                [(LyricProvider::Sidecar, "from lrc".to_owned())],
                "case-insensitive file system: {case_insensitive}"
            );
        }
    }

    /// Two names that differ only in case (possible only where names are case-sensitive): the one with the song's exact
    /// stem wins, then the order of the names.
    #[test]
    fn of_two_names_differing_in_case_the_exact_stem_wins() {
        let names: Vec<OsString> = [
            "SONG.lrc",
            "Song.LRC",
            "Song.lrc",
            "song.srt",
            "Song.flac",
            "other.lrc",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let order = local_sidecar_candidates(Path::new("/m/Song.flac"), Some(&names), None);
        assert_eq!(
            order,
            [
                PathBuf::from("/m/Song.LRC"),
                PathBuf::from("/m/Song.lrc"),
                PathBuf::from("/m/SONG.lrc"),
                PathBuf::from("/m/song.srt"),
            ]
        );
    }

    #[test]
    fn an_unlistable_folder_falls_back_to_the_four_names_and_the_recorded_file() {
        let mut files = Fake::with(&[
            ("/m/song.flac", b"no tags"),
            ("/m/Song.SRT", SRT.as_bytes()),
        ]);
        files.unlistable = true;
        assert!(first(&files, &local("/m/song.flac")).found.is_empty());
        let recorded = LyricSidecarLookup::Present {
            audio: MediaLocator::FileSystem("/m/song.flac".into()),
            name: "Song.SRT".to_owned(),
        };
        let found = find_local_lyrics(
            &files,
            &local("/m/song.flac"),
            &recorded,
            LocalLyricsKinds::ALL,
            true,
        );
        assert_eq!(
            texts(&found),
            [(LyricProvider::Sidecar, "from srt".to_owned())]
        );
        // A recorded file outside the song's folder is never read.
        let outside = LyricSidecarLookup::Present {
            audio: MediaLocator::FileSystem("/m/song.flac".into()),
            name: "sub/x.lrc".to_owned(),
        };
        assert!(local_sidecar_candidates(
            Path::new("/m/song.flac"),
            None,
            outside.sidecar_locator().as_ref().and_then(|l| match l {
                MediaLocator::FileSystem(p) => Some(p.as_path()),
                _ => None,
            })
        )
        .iter()
        .all(|candidate| candidate.parent() == Some(Path::new("/m"))));
    }

    #[test]
    fn oversized_is_reported_only_when_nothing_was_found() {
        let huge = vec![b'x'; MAX_LYRIC_PAYLOAD_BYTES + 1];
        let huge_text = "x".repeat(MAX_LYRIC_PAYLOAD_BYTES + 1);
        let files = Fake::with(&[("/m/song.flac", b"no tags"), ("/m/song.lrc", &huge)]);
        let result = first(&files, &local("/m/song.flac"));
        assert!(result.found.is_empty() && result.oversized);
        // Oversized embedded text, usable sidecar: lyrics are found, nothing to report.
        let files = Fake::with(&[
            ("/m/song.flac", &tagged(&[&huge_text])),
            ("/m/song.srt", SRT.as_bytes()),
        ]);
        let result = all(&files, &local("/m/song.flac"));
        assert_eq!(
            texts(&result),
            [(LyricProvider::Sidecar, "from srt".to_owned())]
        );
        assert!(!result.oversized);
    }

    #[test]
    fn no_lyrics_anywhere_is_missing_and_non_utf8_sidecars_count_as_none() {
        let files = Fake::with(&[
            ("/m/song.flac", b"no tags"),
            ("/m/song.lrc", b"[00:01.00]\xb8\xe8"),
        ]);
        assert_eq!(
            first(&files, &local("/m/song.flac")),
            LocalLyrics::default()
        );
        assert_eq!(
            first(&files, &local("/m/missing.flac")),
            LocalLyrics::default()
        );
        let bom = Fake::with(&[
            ("/m/a.flac", b""),
            ("/m/a.lrc", b"\xEF\xBB\xBF[00:01.00]bom"),
        ]);
        assert_eq!(texts(&first(&bom, &local("/m/a.flac")))[0].1, "bom");
    }

    #[test]
    fn a_content_uri_is_read_only_when_no_local_file_opened() {
        let mut files = Fake::with(&[("/m/song.flac", b"no tags")]);
        files
            .content_uris
            .insert("content://1".into(), tagged(&["[00:01.00]via uri"]));
        let both = vec![
            MediaLocator::FileSystem("/m/song.flac".into()),
            MediaLocator::ContentUri("content://1".into()),
        ];
        assert!(first(&files, &both).found.is_empty());
        assert_eq!(files.opened_content_uri.load(Ordering::SeqCst), 0);
        let uri_only = vec![MediaLocator::ContentUri("content://1".into())];
        assert_eq!(
            texts(&first(&files, &uri_only)),
            [(LyricProvider::Embedded, "via uri".to_owned())]
        );
    }

    fn remote_track(source: SourceId, path: &str) -> Vec<MediaLocator> {
        vec![MediaLocator::Remote {
            source_id: source,
            path: path.to_owned(),
        }]
    }

    #[test]
    fn remote_tracks_follow_the_same_order_and_recorded_file() {
        let source = SourceId::new();
        let mut server = FakeServer::default();
        server
            .files
            .insert("a/song.wv".into(), tagged(&["[00:01.00]remote embedded"]));
        server
            .files
            .insert("a/song.lrc".into(), LRC.as_bytes().to_vec());
        server
            .files
            .insert("a/Other.SRT".into(), SRT.as_bytes().to_vec());
        server.huge.push("a/big.lrc".into());
        let files = Fake {
            remote: Some(Arc::new(server)),
            ..Fake::default()
        };
        assert_eq!(
            texts(&all(&files, &remote_track(source, "a/song.wv"))),
            [
                (LyricProvider::Embedded, "remote embedded".to_owned()),
                (LyricProvider::Sidecar, "from lrc".to_owned())
            ]
        );
        let recorded = |source_id, name: &str| LyricSidecarLookup::Present {
            audio: MediaLocator::Remote {
                source_id,
                path: "a/x.wv".to_owned(),
            },
            name: name.to_owned(),
        };
        let sidecar_of = |path: &str, sidecar: &LyricSidecarLookup| {
            texts(&find_local_lyrics(
                &files,
                &remote_track(source, path),
                sidecar,
                LocalLyricsKinds {
                    embedded: false,
                    sidecar: true,
                },
                true,
            ))
        };
        assert_eq!(
            sidecar_of("a/x.wv", &recorded(source, "Other.SRT")),
            [(LyricProvider::Sidecar, "from srt".to_owned())]
        );
        // A file recorded on another server is not asked for here.
        assert!(sidecar_of("a/x.wv", &recorded(SourceId::new(), "Other.SRT")).is_empty());
        let big = find_local_lyrics(
            &files,
            &remote_track(source, "a/big.wv"),
            &LyricSidecarLookup::NotScanned,
            LocalLyricsKinds::ALL,
            true,
        );
        assert!(big.found.is_empty() && big.oversized);
    }

    /// A server that cannot be reached is asked once in a lookup; the local file of the same track is still read.
    #[test]
    fn an_unreachable_server_ends_the_remote_lookup_and_local_files_are_unaffected() {
        let source = SourceId::new();
        let server = Arc::new(FakeServer {
            down: true,
            ..FakeServer::default()
        });
        let mut files = Fake::with(&[
            ("/m/song.flac", b"no tags"),
            ("/m/song.lrc", LRC.as_bytes()),
        ]);
        files.remote = Some(server.clone());
        let mut locators = remote_track(source, "a/song.wv");
        assert!(all(&files, &locators).found.is_empty());
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        server.requests.lock().unwrap().clear();
        locators.push(MediaLocator::FileSystem("/m/song.flac".into()));
        assert_eq!(
            texts(&all(&files, &locators)),
            [(LyricProvider::Sidecar, "from lrc".to_owned())]
        );
        assert_eq!(
            server.requests.lock().unwrap().len(),
            1,
            "only the tag read was tried"
        );
    }

    #[test]
    fn remote_candidates_keep_the_recorded_file_only_in_the_song_folder() {
        assert_eq!(
            remote_sidecar_candidates("a/song.wv", Some("a/song.lrc")),
            ["a/song.lrc", "a/song.qrc", "a/song.ass", "a/song.srt"]
        );
        assert_eq!(
            remote_sidecar_candidates("a/song.wv", Some("a/Song.LRC")),
            [
                "a/song.lrc",
                "a/Song.LRC",
                "a/song.qrc",
                "a/song.ass",
                "a/song.srt"
            ]
        );
        assert_eq!(
            remote_sidecar_candidates("a/song.wv", Some("a/other.srt")),
            [
                "a/song.lrc",
                "a/song.qrc",
                "a/song.ass",
                "a/song.srt",
                "a/other.srt"
            ]
        );
        assert_eq!(
            remote_sidecar_candidates("a/song.wv", Some("b/song.srt")).len(),
            4
        );
    }

    #[test]
    fn std_files_refuse_links_and_files_outside_the_folder() {
        let root = std::env::temp_dir().join(format!(
            "moe-std-lyrics-{}-{}",
            std::process::id(),
            SourceId::new()
        ));
        fs_create(&root.join("sub"));
        std::fs::write(root.join("song.flac"), b"x").unwrap();
        std::fs::write(root.join("song.lrc"), LRC).unwrap();
        std::fs::write(root.join("sub/song.lrc"), LRC).unwrap();
        let audio = root.join("song.flac");
        let (len, _) = std_files::open_sidecar(&audio, &root.join("song.lrc")).unwrap();
        assert_eq!(len, LRC.len() as u64);
        assert!(std_files::open_sidecar(&audio, &root.join("sub/song.lrc")).is_err());
        assert!(std_files::open_regular_file(&root.join("sub")).is_err());
        let names = std_files::folder_file_names(&root).unwrap();
        assert!(names.iter().any(|name| name == "song.lrc"));
        let _ = std::fs::remove_dir_all(root);
    }

    fn fs_create(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
    }
}
