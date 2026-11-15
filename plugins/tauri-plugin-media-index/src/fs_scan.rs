//! Real-path library scanning on Android under All files access (ADR 0014). Folder sources and
//! playlist media are plain directories and files, like desktop folder sources, with no SAF document tree and no
//! permission other than All files access. The scan does not query MediaStore today (it may: All files access is enough
//! to query it). Item IDs and locator keys are `player_core::unix_path_key`.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use player_core::{
    FileFingerprint, LibraryRoot, MediaLocator, MediaScanProgress, MediaScanProgressUnit,
    MediaSourceError, MediaTrackRecord, SourceId, SourceScan, SourceScanState, SyncCancellation,
    TrackIdentity,
    folder_scan::{self, FolderScan, FolderScanPlatform},
    unix_path_key,
};

/// Whether Android's library scanner accepts the path. The set lives in `player-formats` (`.mp4` stays excluded
/// like the desktop scanner: video).
pub fn is_supported_audio_path(path: &Path) -> bool {
    player_formats::is_android_library_audio(path)
}

/// What the shared folder walk (`player_core::folder_scan`) takes from Android: its identity key, its hidden-file
/// convention (a name starting with `.`), the `Android/` app-data tree of a storage volume it never lists, and the
/// formats its library decodes.
pub const ANDROID_FOLDER_SCAN: FolderScanPlatform = FolderScanPlatform {
    path_key: unix_path_key,
    is_hidden: folder_scan::dot_names_are_hidden,
    skips_subfolder: folder_scan::is_storage_volume_app_data,
    is_library_audio: is_supported_audio_path,
};

fn record(
    source_id: SourceId,
    item_id: String,
    path: PathBuf,
    metadata: &fs::Metadata,
) -> MediaTrackRecord {
    let locator_key = unix_path_key(&path);
    MediaTrackRecord {
        identity: TrackIdentity {
            source_id,
            source_item_id: item_id,
            locator_key: Some(locator_key),
        },
        locator: MediaLocator::FileSystem(path),
        fingerprint: FileFingerprint {
            size_bytes: metadata.len(),
            modified_at_utc_ms: metadata
                .modified()
                .ok()
                .and_then(folder_scan::system_time_utc_ms),
            created_at_utc_ms: metadata
                .created()
                .ok()
                .and_then(folder_scan::system_time_utc_ms),
        },
        metadata: None,
    }
}

/// Walk a folder source with the shared folder walk (`player_core::folder_scan::scan_folder`): `.nomedia` folders,
/// hidden entries, links and a storage volume's `Android/` tree are skipped, and so are the folders in `excluded`
/// (canonical real paths, 「排除資料夾」) and everything below them. Returns the scan and the lyric sidecars beside its
/// audio files.
pub fn scan_directory(
    root: &LibraryRoot,
    excluded: &[PathBuf],
    progress: &mut dyn FnMut(MediaScanProgress),
    cancellation: &SyncCancellation,
) -> FolderScan {
    let MediaLocator::FileSystem(configured) = &root.locator else {
        return FolderScan {
            scan: SourceScan {
                source_id: root.id,
                state: SourceScanState::Unavailable {
                    reason: "Android folder source has no filesystem path".to_owned(),
                },
                tracks: Vec::new(),
                errors: Vec::new(),
            },
            sidecars: Vec::new(),
        };
    };
    folder_scan::scan_folder(
        root,
        configured,
        excluded,
        &ANDROID_FOLDER_SCAN,
        progress,
        cancellation,
    )
}

/// Inspect the unique audio files referenced by a playlist. One missing song is reported by its
/// lexical item ID so reconciliation preserves only that old mapping.
pub fn scan_paths(source_id: SourceId, paths: &[PathBuf]) -> SourceScan {
    scan_paths_with_progress(source_id, paths, &mut |_| {})
}

/// As [`scan_paths`], reporting how many of the listed files are checked (the same report a folder scan and a remote
/// playlist give, so the sync banner treats them alike).
pub fn scan_paths_with_progress(
    source_id: SourceId,
    paths: &[PathBuf],
    progress: &mut dyn FnMut(MediaScanProgress),
) -> SourceScan {
    let total = paths.len() as u64;
    let mut report = |done: u64| {
        progress(MediaScanProgress {
            processed: done,
            total: Some(total),
            unit: MediaScanProgressUnit::Tracks,
        });
    };
    report(0);
    let mut scan = SourceScan {
        source_id,
        state: SourceScanState::Complete,
        tracks: Vec::with_capacity(paths.len()),
        errors: Vec::new(),
    };
    let mut seen = HashSet::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        report(index as u64);
        if !is_supported_audio_path(path) {
            continue;
        }
        let item_id = unix_path_key(path);
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let canonical = match fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) => {
                scan.errors.push(MediaSourceError {
                    kind: player_core::MediaSourceErrorKind::for_unopenable_file(path, &error),
                    source_item_id: Some(item_id),
                    message: format!("playlist media file is unavailable: {error}"),
                });
                continue;
            }
        };
        match fs::metadata(&canonical) {
            Ok(metadata) if metadata.is_file() => {
                scan.tracks
                    .push(record(source_id, item_id, canonical, &metadata));
            }
            Ok(_) => {}
            Err(error) => scan.errors.push(MediaSourceError {
                kind: player_core::MediaSourceErrorKind::for_unopenable_file(path, &error),
                source_item_id: Some(item_id),
                message: format!("could not inspect playlist media file: {error}"),
            }),
        }
    }
    report(total);
    scan
}

/// Sibling file with the same stem and a different extension (e.g. `song.lrc` for `song.flac`).
pub fn sibling_with_extension(path: &Path, extension: &str) -> Option<PathBuf> {
    let candidate = path.with_extension(extension);
    candidate.is_file().then_some(candidate)
}

/// Folder artwork next to an audio file, in desktop/SAF priority order.
pub fn folder_artwork(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    ["cover.jpg", "folder.jpg", "cover.png", "folder.png"]
        .iter()
        .map(|name| parent.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_core::MediaSourceKind;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("moe-fs-scan-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn root_for(path: &Path) -> LibraryRoot {
        LibraryRoot {
            id: SourceId::new(),
            kind: MediaSourceKind::AndroidFilesystem,
            display_name: "Music".into(),
            locator: MediaLocator::FileSystem(path.to_path_buf()),
            enabled: true,
        }
    }

    #[test]
    fn directory_scan_finds_audio_and_skips_hidden_nomedia_and_video() {
        let dir = temp_dir("walk");
        fs::create_dir_all(dir.join("Album/Disc 1")).unwrap();
        fs::create_dir_all(dir.join(".thumbnails")).unwrap();
        fs::create_dir_all(dir.join("Private")).unwrap();
        fs::write(dir.join("Album/Disc 1/春.flac"), b"x").unwrap();
        fs::write(dir.join("Album/Disc 1/春.lrc"), b"x").unwrap();
        fs::write(dir.join("Album/cover.jpg"), b"x").unwrap();
        fs::write(dir.join("clip.mp4"), b"x").unwrap();
        fs::write(dir.join(".hidden.mp3"), b"x").unwrap();
        fs::write(dir.join(".thumbnails/a.mp3"), b"x").unwrap();
        fs::write(dir.join("Private/.nomedia"), b"").unwrap();
        fs::write(dir.join("Private/b.mp3"), b"x").unwrap();
        let root = root_for(&dir);
        let result = scan_directory(&root, &[], &mut |_| {}, &SyncCancellation::default());
        let scan = &result.scan;
        assert_eq!(scan.state, SourceScanState::Complete);
        assert_eq!(scan.tracks.len(), 1);
        let track = &scan.tracks[0];
        let expected = dir.join("Album/Disc 1/春.flac");
        assert_eq!(track.locator, MediaLocator::FileSystem(expected.clone()));
        assert_eq!(track.identity.source_item_id, unix_path_key(&expected));
        assert_eq!(
            track.identity.locator_key.as_deref(),
            Some(unix_path_key(&expected).as_str())
        );
        assert_eq!(
            result.sidecars,
            vec![player_core::LyricSidecar {
                track_item_id: unix_path_key(&expected),
                name: "春.lrc".to_owned(),
            }]
        );
        assert_eq!(
            folder_artwork(&expected),
            None,
            "cover.jpg is in the parent of Disc 1, not next to the file"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn excluded_folders_and_their_subfolders_are_skipped() {
        let dir = temp_dir("excluded");
        fs::create_dir_all(dir.join("Keep")).unwrap();
        fs::create_dir_all(dir.join("Skip/Deeper")).unwrap();
        fs::create_dir_all(dir.join("SkipNot")).unwrap();
        fs::write(dir.join("Keep/a.mp3"), b"x").unwrap();
        fs::write(dir.join("Skip/b.mp3"), b"x").unwrap();
        fs::write(dir.join("Skip/Deeper/c.mp3"), b"x").unwrap();
        fs::write(dir.join("SkipNot/d.mp3"), b"x").unwrap();
        let root = root_for(&dir);
        let excluded = vec![dir.join("Skip")];
        let scan = scan_directory(&root, &excluded, &mut |_| {}, &SyncCancellation::default()).scan;
        assert_eq!(scan.state, SourceScanState::Complete);
        let mut names = scan
            .tracks
            .iter()
            .map(|track| match &track.locator {
                MediaLocator::FileSystem(path) => {
                    path.file_name().unwrap().to_string_lossy().into_owned()
                }
                other => panic!("unexpected locator {other:?}"),
            })
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, vec!["a.mp3".to_owned(), "d.mp3".to_owned()]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_root_is_unavailable_and_never_complete() {
        let root = root_for(Path::new("/definitely/not/here"));
        let scan = scan_directory(&root, &[], &mut |_| {}, &SyncCancellation::default()).scan;
        assert!(matches!(scan.state, SourceScanState::Unavailable { .. }));
    }

    #[test]
    fn the_android_platform_skips_a_volumes_app_data_tree_and_dot_names() {
        let volume = Path::new("/storage/emulated/0");
        assert!(!ANDROID_FOLDER_SCAN.walks_subfolder(volume, std::ffi::OsStr::new("Android")));
        assert!(ANDROID_FOLDER_SCAN.walks_subfolder(volume, std::ffi::OsStr::new("Music")));
        assert!(!ANDROID_FOLDER_SCAN.lists_audio_file(Path::new("/m/.a.flac")));
        assert!(ANDROID_FOLDER_SCAN.lists_audio_file(Path::new("/m/a.flac")));
        assert!(!ANDROID_FOLDER_SCAN.lists_audio_file(Path::new("/m/clip.mp4")));
    }

    #[test]
    fn playlist_paths_report_missing_entries_and_dedupe() {
        let dir = temp_dir("paths");
        fs::write(dir.join("a.mp3"), b"x").unwrap();
        fs::write(dir.join("song.lrc"), b"x").unwrap();
        fs::write(dir.join("song.flac"), b"x").unwrap();
        let scan = scan_paths(
            SourceId::new(),
            &[
                dir.join("a.mp3"),
                dir.join("a.mp3"),
                dir.join("gone.mp3"),
                dir.join("x.txt"),
            ],
        );
        assert_eq!(scan.tracks.len(), 1);
        assert_eq!(scan.errors.len(), 1);
        assert_eq!(
            sibling_with_extension(&dir.join("song.flac"), "lrc"),
            Some(dir.join("song.lrc"))
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
