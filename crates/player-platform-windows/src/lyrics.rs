//! The Windows file access of the shared local-lyrics rule (`player_core::find_local_lyrics`, ADR 0040, 0041).
//!
//! Only how a file is reached is here: extended-length paths, and no reparse point is followed (a symlink, a junction or
//! a cloud placeholder is not opened). What is read, in which order, and how sidecars are matched is the shared rule.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::Path,
};

use player_core::{
    find_local_lyrics, FoundLocalLyrics, LocalLyrics, LocalLyricsKinds, LyricFiles,
    LyricSidecarLookup, MediaLocator, RemoteStream,
};

use crate::windows::to_extended_path;

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// The local lyrics files of a track as Windows reaches them.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsLyricFiles;

impl LyricFiles for WindowsLyricFiles {
    fn tag_lyric_texts(&self, reader: Box<dyn RemoteStream>, name: &Path) -> Vec<String> {
        // The reader every platform and every remote source uses (DSF and APE-family tags included).
        player_tags::embedded::read_embedded_lyric_texts(reader, name)
    }

    fn open_audio(&self, path: &Path) -> io::Result<Box<dyn RemoteStream>> {
        let native = to_extended_path(path)?;
        Ok(Box::new(
            open_regular_file_without_following_reparse_points(&native)?,
        ))
    }

    fn folder_file_names(&self, folder: &Path) -> io::Result<Vec<OsString>> {
        fs::read_dir(to_extended_path(folder)?)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    }

    fn open_sidecar(&self, audio: &Path, candidate: &Path) -> io::Result<(u64, Box<dyn Read>)> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let audio_parent = audio.parent().ok_or_else(invalid)?;
        let canonical_parent = fs::canonicalize(to_extended_path(audio_parent)?)?;
        let native_candidate = to_extended_path(candidate)?;
        let file = open_regular_file_without_following_reparse_points(&native_candidate)?;
        // Sidecars must stay beside their audio file. Symlinks and reparse points are rejected above; the canonical
        // parent is checked again to catch a redirection between the two operations.
        if fs::canonicalize(&native_candidate)?.parent() != Some(canonical_parent.as_path()) {
            return Err(invalid());
        }
        let len = file.metadata()?.len();
        Ok((len, Box::new(file)))
    }
}

/// One local lyric source of a track.
pub type FoundLyrics = FoundLocalLyrics;

/// The playback lookup's answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LyricsLookup {
    Found(FoundLyrics),
    Missing,
    Oversized,
}

/// The playback lookup of a track through the shared rule: the first local lyrics in the playback order. A content URI
/// is never read on Windows.
pub fn find_lyrics(locators: &[MediaLocator], sidecar: &LyricSidecarLookup) -> LyricsLookup {
    let LocalLyrics { found, oversized } = find_local_lyrics(
        &WindowsLyricFiles,
        locators,
        sidecar,
        LocalLyricsKinds::ALL,
        true,
    );
    match found.into_iter().next() {
        Some(found) => LyricsLookup::Found(found),
        None if oversized => LyricsLookup::Oversized,
        None => LyricsLookup::Missing,
    }
}

/// Embedded and sidecar lyrics of a track through the shared rule, in the playback order.
pub fn find_all_lyrics(
    locators: &[MediaLocator],
    sidecar: &LyricSidecarLookup,
) -> Vec<FoundLyrics> {
    find_local_lyrics(
        &WindowsLyricFiles,
        locators,
        sidecar,
        LocalLyricsKinds::ALL,
        false,
    )
    .found
}

fn open_regular_file_without_following_reparse_points(path: &Path) -> io::Result<File> {
    let not_regular = || io::Error::from(io::ErrorKind::InvalidInput);
    let initial_metadata = fs::symlink_metadata(path)?;
    if !initial_metadata.is_file()
        || initial_metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(not_regular());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let opened_metadata = file.metadata()?;
    if !opened_metadata.is_file()
        || opened_metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(not_regular());
    }
    Ok(file)
}

trait WindowsFileMetadataExt {
    fn file_attributes(&self) -> u32;
}

impl WindowsFileMetadataExt for std::fs::Metadata {
    fn file_attributes(&self) -> u32 {
        use std::os::windows::fs::MetadataExt;
        MetadataExt::file_attributes(self)
    }
}

trait WindowsOpenOptionsExt {
    fn custom_flags(&mut self, flags: u32) -> &mut Self;
}

impl WindowsOpenOptionsExt for OpenOptions {
    fn custom_flags(&mut self, flags: u32) -> &mut Self {
        use std::os::windows::fs::OpenOptionsExt;
        OpenOptionsExt::custom_flags(self, flags)
    }
}

#[cfg(test)]
mod tests {
    use super::{FoundLyrics, LyricsLookup};
    use player_core::{LocalLyricsKinds, LyricProvider, LyricSidecarLookup, MediaLocator};

    /// The lookups of a track whose source was never scanned for sidecars: they look beside the file.
    fn find_lyrics(locators: &[MediaLocator]) -> LyricsLookup {
        super::find_lyrics(locators, &LyricSidecarLookup::NotScanned)
    }

    fn find_all_lyrics(locators: &[MediaLocator]) -> Vec<FoundLyrics> {
        super::find_all_lyrics(locators, &LyricSidecarLookup::NotScanned)
    }
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("moe-lyrics-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn only_path(path: PathBuf) -> Vec<MediaLocator> {
        vec![MediaLocator::FileSystem(path)]
    }

    fn write_id3v2_unsynced_lyrics(path: &Path, lyrics: &str) {
        let mut content = vec![3, b'e', b'n', b'g', 0];
        content.extend(lyrics.as_bytes());
        content.push(0);
        let frame_size = u32::try_from(content.len()).expect("small fixture");
        let mut frame = b"USLT".to_vec();
        frame.extend([
            ((frame_size >> 21) & 0x7f) as u8,
            ((frame_size >> 14) & 0x7f) as u8,
            ((frame_size >> 7) & 0x7f) as u8,
            (frame_size & 0x7f) as u8,
            0,
            0,
        ]);
        frame.extend(content);
        let tag_size = u32::try_from(frame.len()).expect("small fixture");
        let mut tag = b"ID3\x04\0\0".to_vec();
        tag.extend([
            ((tag_size >> 21) & 0x7f) as u8,
            ((tag_size >> 14) & 0x7f) as u8,
            ((tag_size >> 7) & 0x7f) as u8,
            (tag_size & 0x7f) as u8,
        ]);
        tag.extend(frame);
        for _ in 0..3 {
            tag.extend([0xff, 0xfb, 0x90, 0x64]);
            tag.resize(tag.len() + 413, 0);
        }
        fs::write(path, tag).expect("write synthetic ID3 USLT frame");
    }

    #[test]
    fn local_lrc_sidecar_is_returned_without_reading_audio_tags() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("曲目.mp3");
        fs::write(&audio, b"not audio, sidecar is enough").expect("write placeholder track");
        fs::write(
            dir.path().join("曲目.lrc"),
            "[00:01.25]第一行\n[00:02.50]第二行",
        )
        .expect("write LRC sidecar");

        match find_lyrics(&only_path(audio)) {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Sidecar);
                assert!(found.lyrics.synced);
                assert_eq!(found.lyrics.lines[0].text, "第一行");
            }
            other => panic!("expected sidecar lyrics, got {other:?}"),
        }
    }

    #[test]
    fn sidecar_and_embedded_lyrics_are_both_listed() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("both.mp3");
        write_id3v2_unsynced_lyrics(&audio, "[00:03.00]嵌入式歌詞");
        fs::write(dir.path().join("both.lrc"), "[00:01.00]同名歌詞").expect("write LRC sidecar");

        let found = find_all_lyrics(&only_path(audio.clone()));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].provider, LyricProvider::Embedded);
        assert_eq!(found[0].lyrics.lines[0].text, "嵌入式歌詞");
        assert_eq!(found[1].provider, LyricProvider::Sidecar);
        assert_eq!(found[1].lyrics.lines[0].text, "同名歌詞");

        match find_lyrics(&only_path(audio)) {
            LyricsLookup::Found(found) => assert_eq!(found.provider, LyricProvider::Embedded),
            other => panic!("playback lookup puts embedded lyrics first, got {other:?}"),
        }
    }

    #[test]
    fn sidecars_are_tried_lrc_then_ass_then_srt_and_broken_ones_are_skipped() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("song.mp3");
        fs::write(&audio, b"not audio").expect("placeholder");
        fs::write(
            dir.path().join("song.srt"),
            "1\n00:00:01,000 --> 00:00:02,000\nfrom srt\n",
        )
        .unwrap();
        let lookup = |audio: &Path| match find_lyrics(&only_path(audio.to_path_buf())) {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Sidecar);
                found.lyrics.lines[0].text.clone()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(lookup(&audio), "from srt");
        fs::write(
            dir.path().join("song.ass"),
            "[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:01.00,0:00:02.00,D,from ass\n",
        )
        .unwrap();
        assert_eq!(lookup(&audio), "from ass");
        // A sidecar that looks like a subtitle but does not parse is passed over.
        fs::write(dir.path().join("song.lrc"), "1\n00:00:xx --> broken\n").unwrap();
        assert_eq!(lookup(&audio), "from ass");
        fs::write(dir.path().join("song.lrc"), "[00:01.00]from lrc").unwrap();
        assert_eq!(lookup(&audio), "from lrc");
    }

    #[test]
    fn every_lookup_tries_the_sidecars_beside_the_song_whatever_the_sync_knows() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("song.mp3");
        fs::write(&audio, b"not audio").expect("placeholder");
        fs::write(dir.path().join("song.lrc"), "[00:01.00]from lrc").unwrap();
        fs::write(
            dir.path().join("song.srt"),
            "1
00:00:01,000 --> 00:00:02,000
from srt
",
        )
        .unwrap();
        let known = |name: &str| LyricSidecarLookup::Present {
            audio: MediaLocator::FileSystem(audio.clone()),
            name: name.to_owned(),
        };
        let text = |lookup: LyricsLookup| match lookup {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Sidecar);
                found.lyrics.lines[0].text.clone()
            }
            other => panic!("{other:?}"),
        };
        // The file is the truth (ADR 0040): the pointer names the .srt, but a .lrc (the better kind) is beside the song.
        assert_eq!(
            text(super::find_lyrics(
                &only_path(audio.clone()),
                &known("song.srt")
            )),
            "from lrc"
        );
        // A recorded absence does not hide a sidecar that is there now.
        assert_eq!(
            text(super::find_lyrics(
                &only_path(audio.clone()),
                &LyricSidecarLookup::Absent
            )),
            "from lrc"
        );
        // Without the .lrc the pointed .srt is read, with its current content, whatever it was at the sync.
        fs::remove_file(dir.path().join("song.lrc")).unwrap();
        fs::write(
            dir.path().join("song.srt"),
            "1
00:00:01,000 --> 00:00:02,000
edited
",
        )
        .unwrap();
        assert_eq!(
            text(super::find_lyrics(
                &only_path(audio.clone()),
                &known("song.srt")
            )),
            "edited"
        );
        // A pointer cannot leave the song's folder.
        fs::remove_file(dir.path().join("song.srt")).unwrap();
        let outside = dir.path().join("sub");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.lrc"), "[00:01.00]outside").unwrap();
        assert_eq!(
            super::find_lyrics(&only_path(audio.clone()), &known("sub/x.lrc")),
            LyricsLookup::Missing
        );
        assert_eq!(
            super::find_lyrics(&only_path(audio.clone()), &LyricSidecarLookup::Absent),
            LyricsLookup::Missing
        );
        // Embedded lyrics still come first.
        write_id3v2_unsynced_lyrics(&audio, "[00:03.00]嵌入式歌詞");
        match super::find_lyrics(&only_path(audio.clone()), &known("song.lrc")) {
            LyricsLookup::Found(found) => assert_eq!(found.provider, LyricProvider::Embedded),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn embedded_subtitle_text_that_does_not_parse_falls_through_to_the_sidecar() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("broken.mp3");
        write_id3v2_unsynced_lyrics(&audio, "[Events]\nDialogue: garbage");
        fs::write(dir.path().join("broken.lrc"), "[00:01.00]sidecar").unwrap();
        match find_lyrics(&only_path(audio)) {
            LyricsLookup::Found(found) => assert_eq!(found.provider, LyricProvider::Sidecar),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn embedded_id3_unsynced_lyrics_are_read_only_on_demand() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("embedded.mp3");
        write_id3v2_unsynced_lyrics(&audio, "[00:03.00]嵌入式歌詞");
        match find_lyrics(&only_path(audio)) {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Embedded);
                assert!(found.lyrics.synced);
                assert_eq!(found.lyrics.lines[0].text, "嵌入式歌詞");
            }
            other => panic!("expected embedded lyrics, got {other:?}"),
        }
    }

    #[test]
    fn oversized_local_sidecar_is_reported_and_never_read_into_a_large_buffer() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("track.mp3");
        fs::write(&audio, b"unused").expect("write placeholder track");
        let sidecar = dir.path().join("track.lrc");
        let file = fs::File::create(&sidecar).expect("create oversized LRC");
        file.set_len((player_core::MAX_LYRIC_PAYLOAD_BYTES + 1) as u64)
            .expect("sparsely grow LRC");

        assert_eq!(find_lyrics(&only_path(audio)), LyricsLookup::Oversized);
    }

    #[test]
    fn content_uri_is_not_treated_as_a_windows_file_path() {
        assert_eq!(
            find_lyrics(&[MediaLocator::ContentUri("content://media/1".into())]),
            LyricsLookup::Missing
        );
    }

    fn wavpack_fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../player-wavpack/tests/fixtures")
            .join(name)
    }

    /// A WavPack file whose APEv2 `Lyrics` item was written by the official `wvtag` (ADR 0025).
    #[test]
    fn embedded_apev2_lyrics_of_a_wavpack_file_are_found_and_win_over_the_sidecar() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("曲目.wv");
        fs::copy(wavpack_fixture("s16_lyrics.wv"), &audio).expect("copy the WavPack fixture");
        match find_lyrics(&only_path(audio.clone())) {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Embedded);
                assert!(found.lyrics.synced);
                let texts: Vec<&str> = found
                    .lyrics
                    .lines
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect();
                assert_eq!(texts, ["第一行歌詞", "Second line", "第三行 ♪"]);
            }
            other => panic!("expected embedded lyrics, got {other:?}"),
        }
        fs::write(dir.path().join("曲目.lrc"), "[00:01.00]同名歌詞").expect("write LRC sidecar");
        let found = find_all_lyrics(&only_path(audio.clone()));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].provider, LyricProvider::Embedded);
        assert_eq!(found[1].provider, LyricProvider::Sidecar);
        match find_lyrics(&only_path(audio)) {
            LyricsLookup::Found(found) => assert_eq!(found.provider, LyricProvider::Embedded),
            other => panic!("playback lookup puts embedded lyrics first, got {other:?}"),
        }
    }

    /// A kind that is switched off is not read: the other one is still found, and with both off nothing is.
    #[test]
    fn kinds_that_are_off_are_not_read() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("曲目.wv");
        fs::copy(wavpack_fixture("s16_lyrics.wv"), &audio).expect("copy the WavPack fixture");
        fs::write(dir.path().join("曲目.lrc"), "[00:01.00]同名歌詞").expect("write LRC sidecar");
        let locators = only_path(audio);
        let search = &LyricSidecarLookup::NotScanned;
        let kinds = |embedded, sidecar| LocalLyricsKinds { embedded, sidecar };
        let lookup = |kinds, first_only| {
            player_core::find_local_lyrics(
                &super::WindowsLyricFiles,
                &locators,
                search,
                kinds,
                first_only,
            )
            .found
            .into_iter()
            .map(|item| item.provider)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            lookup(kinds(true, true), false),
            [LyricProvider::Embedded, LyricProvider::Sidecar]
        );
        assert_eq!(lookup(kinds(false, true), false), [LyricProvider::Sidecar]);
        assert_eq!(lookup(kinds(true, false), false), [LyricProvider::Embedded]);
        assert!(lookup(LocalLyricsKinds::NONE, false).is_empty());
        assert_eq!(lookup(kinds(false, true), true), [LyricProvider::Sidecar]);
        assert_eq!(lookup(kinds(true, false), true), [LyricProvider::Embedded]);
        assert!(lookup(LocalLyricsKinds::NONE, true).is_empty());
    }

    /// What the song-details panel writes into a `.wv` is what the lyrics lookup reads back.
    #[test]
    fn lyrics_written_by_the_details_panel_into_a_wavpack_file_are_read_back() {
        let dir = TestDirectory::new();
        let audio = dir.path().join("edited.wv");
        fs::copy(wavpack_fixture("s16.wv"), &audio).expect("copy the WavPack fixture");
        assert_eq!(
            find_lyrics(&only_path(audio.clone())),
            LyricsLookup::Missing
        );

        let details = player_tags::read_details(&audio).expect("details");
        let mut edit = player_tags::TagEdit {
            fields: details.fields.clone(),
            ..player_tags::TagEdit::default()
        };
        edit.fields.lyrics = "[00:02.00]編輯後的歌詞\n[00:05.00]Another line".to_owned();
        player_tags::write_edit(&audio, &edit).expect("write the tag");
        match find_lyrics(&only_path(audio.clone())) {
            LyricsLookup::Found(found) => {
                assert_eq!(found.provider, LyricProvider::Embedded);
                assert_eq!(found.lyrics.lines[0].text, "編輯後的歌詞");
                assert_eq!(found.lyrics.lines.len(), 2);
            }
            other => panic!("expected the lyrics written by the panel, got {other:?}"),
        }

        // Clearing the field removes the lyrics again.
        let details = player_tags::read_details(&audio).expect("details");
        let mut edit = player_tags::TagEdit {
            fields: details.fields.clone(),
            ..player_tags::TagEdit::default()
        };
        edit.fields.lyrics.clear();
        player_tags::write_edit(&audio, &edit).expect("clear the lyrics");
        assert_eq!(find_lyrics(&only_path(audio)), LyricsLookup::Missing);
    }

    /// Whole songs from the official encoder, each with an LRC in its `Lyrics` item (`MOE_WV_MANIFEST`; run by hand).
    #[test]
    #[ignore = "needs MOE_WV_MANIFEST"]
    fn official_encoder_files_carry_readable_embedded_lyrics() {
        let manifest = fs::read_to_string(std::env::var("MOE_WV_MANIFEST").unwrap()).unwrap();
        let mut checked = 0;
        for line in manifest.lines().filter(|line| !line.trim().is_empty()) {
            let wv = PathBuf::from(line.split('\t').nth(1).unwrap().replace('/', "\\"));
            match find_lyrics(&only_path(wv.clone())) {
                LyricsLookup::Found(found) => {
                    assert_eq!(found.provider, LyricProvider::Embedded, "{wv:?}");
                    assert!(found.lyrics.synced, "{wv:?}");
                    assert_eq!(found.lyrics.lines.len(), 4, "{wv:?}");
                    assert_eq!(found.lyrics.lines[0].text, "第一行：官方編碼器", "{wv:?}");
                    assert_eq!(found.lyrics.lines[3].text, "Fourth line ♪", "{wv:?}");
                }
                other => panic!("{wv:?}: expected embedded lyrics, got {other:?}"),
            }
            checked += 1;
        }
        println!("{checked} official-encoder files with readable embedded lyrics");
        assert!(checked > 0);
    }
}
