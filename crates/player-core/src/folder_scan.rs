//! The one folder walk of the library, shared by the Windows and Android folder sources, and the listing rules the
//! temporary library's folder queue shares with it (so a folder lists the same files in both).
//!
//! The rules are common: a folder holding `.nomedia` (and everything under it) is not listed, except the root the user
//! added; links are not followed; excluded folders are skipped; a hidden entry is skipped; an entry whose type,
//! metadata or modified time cannot be read is reported as an error naming its path and makes the scan `Incomplete`
//! (so nothing is removed from the library on that scan). What differs between platforms is injected, in
//! [`FolderScanPlatform`] only: how a path becomes its identity key, what the platform calls hidden, which subfolders
//! it never lists, and which formats its library decodes.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    lyric_sidecar_rank, FileFingerprint, LibraryRoot, LyricSidecar, MediaLocator,
    MediaScanProgress, MediaScanProgressUnit, MediaSourceError, MediaTrackRecord, SourceScan,
    SourceScanState, SyncCancellation, TrackIdentity,
};

/// The name of the file that marks a folder as holding no media (the Android MediaStore convention; honored on every
/// platform).
pub const NOMEDIA_FILE_NAME: &str = ".nomedia";

/// What a platform supplies to the shared folder walk. Every field is the single place of that platform rule.
#[derive(Clone, Copy, Debug)]
pub struct FolderScanPlatform {
    /// The source item ID and locator key of a path (`windows_locator_key`, `unix_path_key`).
    pub path_key: fn(&Path) -> String,
    /// The platform's hidden-entry convention, by entry name ([`dot_names_are_hidden`] on Android and Unix,
    /// [`nothing_is_hidden`] on Windows, which marks hidden files with an attribute the scan does not read).
    pub is_hidden: fn(&OsStr) -> bool,
    /// Subfolders the platform never lists, by parent folder and name ([`is_storage_volume_app_data`] on Android).
    pub skips_subfolder: fn(&Path, &OsStr) -> bool,
    /// The audio formats this platform's library decodes (`player-formats`).
    pub is_library_audio: fn(&Path) -> bool,
}

/// Android and Unix: a name starting with `.` is hidden.
pub fn dot_names_are_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

/// Windows: no name is hidden (Windows hides files with an attribute; the scan does not skip them).
pub fn nothing_is_hidden(_name: &OsStr) -> bool {
    false
}

/// No subfolder is skipped for its place.
pub fn no_subfolder_is_skipped(_parent: &Path, _name: &OsStr) -> bool {
    false
}

/// Android: the `Android/` app-data tree of a storage volume (`/storage/emulated/<user>/Android`,
/// `/storage/<volume>/Android`).
pub fn is_storage_volume_app_data(parent: &Path, name: &OsStr) -> bool {
    name == "Android" && is_storage_volume_root(parent)
}

/// `/storage/emulated/<user>` or `/storage/<volume>`.
pub fn is_storage_volume_root(path: &Path) -> bool {
    let mut components = path.components().skip(1);
    match (
        components.next().and_then(|item| item.as_os_str().to_str()),
        components.next().and_then(|item| item.as_os_str().to_str()),
        components.next().and_then(|item| item.as_os_str().to_str()),
        components.next(),
    ) {
        (Some("storage"), Some("emulated"), Some(user), None) => {
            user.chars().all(|value| value.is_ascii_digit())
        }
        (Some("storage"), Some(volume), None, None) => volume != "emulated" && volume != "self",
        _ => false,
    }
}

/// Whether `folder` holds a `.nomedia` marker.
pub fn holds_nomedia(folder: &Path) -> bool {
    folder.join(NOMEDIA_FILE_NAME).try_exists().unwrap_or(false)
}

/// Milliseconds since the UTC epoch (negative before 1970); `None` outside `i64`.
pub fn system_time_utc_ms(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).ok(),
        Err(error) => i64::try_from(error.duration().as_millis())
            .ok()
            .and_then(i64::checked_neg),
    }
}

impl FolderScanPlatform {
    /// Whether a directory entry at `path` is a listed audio file by its name: not hidden and a library format.
    pub fn lists_audio_file(&self, path: &Path) -> bool {
        path.file_name().is_some_and(|name| !(self.is_hidden)(name))
            && (self.is_library_audio)(path)
    }

    /// Whether a subfolder `name` of `parent` is walked: not hidden and not one the platform skips.
    pub fn walks_subfolder(&self, parent: &Path, name: &OsStr) -> bool {
        !(self.is_hidden)(name) && !(self.skips_subfolder)(parent, name)
    }

    /// Whether the files of `folder` are listed when the walk reaches it from any parent: neither it nor a parent
    /// holds `.nomedia`, has a hidden name or is a subfolder the platform skips. The temporary library's folder queue
    /// uses this, so a folder it lists is one a library walk lists too (a library root itself is the one exception:
    /// the user chose it, so its own `.nomedia` and name are not checked).
    pub fn lists_folder(&self, folder: &Path) -> bool {
        folder.ancestors().all(|current| {
            if holds_nomedia(current) {
                return false;
            }
            match (current.parent(), current.file_name()) {
                (Some(parent), Some(name)) => self.walks_subfolder(parent, name),
                _ => true,
            }
        })
    }
}

/// The result of a folder walk: the scan, and the lyric sidecars found beside its audio files.
#[derive(Clone, Debug)]
pub struct FolderScan {
    pub scan: SourceScan,
    pub sidecars: Vec<LyricSidecar>,
}

fn unavailable(root: &LibraryRoot, reason: impl Into<String>) -> FolderScan {
    FolderScan {
        scan: SourceScan {
            source_id: root.id,
            state: SourceScanState::Unavailable {
                reason: reason.into(),
            },
            tracks: Vec::new(),
            errors: Vec::new(),
        },
        sidecars: Vec::new(),
    }
}

fn error(platform: &FolderScanPlatform, path: Option<&Path>, message: String) -> MediaSourceError {
    MediaSourceError {
        kind: Default::default(),
        source_item_id: path.map(platform.path_key),
        message,
    }
}

fn is_excluded(path: &Path, excluded: &[PathBuf]) -> bool {
    excluded.iter().any(|folder| path.starts_with(folder))
}

/// Walk the folder source `root`, whose folder is `root_path` (already resolved by the platform, for example to a
/// Windows extended-length path). The caller checks that the source kind is its own.
///
/// An unreadable root is `Unavailable`; an unreadable subfolder or entry is an error and makes the scan `Incomplete`;
/// neither ever lets the sync delete mappings. Folders in `excluded` (canonical paths, 「排除資料夾」) and everything
/// below them are skipped, so their tracks leave the library on a complete scan.
pub fn scan_folder(
    root: &LibraryRoot,
    root_path: &Path,
    excluded: &[PathBuf],
    platform: &FolderScanPlatform,
    progress: &mut dyn FnMut(MediaScanProgress),
    cancellation: &SyncCancellation,
) -> FolderScan {
    if cancellation.is_cancelled() {
        let mut result = unavailable(root, "");
        result.scan.state = SourceScanState::Incomplete {
            reason: "filesystem scan cancelled before traversal started".to_owned(),
        };
        return result;
    }
    if !root.enabled {
        return unavailable(root, "library root is disabled");
    }
    let canonical_root = match fs::canonicalize(root_path) {
        Ok(path) if path.is_dir() => path,
        Ok(_) => return unavailable(root, "library root is not a directory"),
        Err(error) => return unavailable(root, format!("library root is unavailable: {error}")),
    };
    let mut scan = SourceScan {
        source_id: root.id,
        state: SourceScanState::Complete,
        tracks: Vec::new(),
        errors: Vec::new(),
    };
    if is_excluded(&canonical_root, excluded) {
        return FolderScan {
            scan,
            sidecars: Vec::new(),
        };
    }

    let cancelled = |mut scan: SourceScan| {
        scan.state = SourceScanState::Incomplete {
            reason: "filesystem scan cancelled before traversal completed".to_owned(),
        };
        scan.errors.push(MediaSourceError {
            kind: Default::default(),
            source_item_id: None,
            message: "filesystem scan cancelled".to_owned(),
        });
        FolderScan {
            scan,
            sidecars: Vec::new(),
        }
    };

    // One sidecar per song: `.lrc` over `.qrc` over `.ass` over `.srt` (ADR 0041), keyed by folder and lower-case stem.
    let mut lyric_files: HashMap<(PathBuf, String), PathBuf> = HashMap::new();
    let mut directories = vec![canonical_root.clone()];
    let mut complete = true;
    let mut processed = 0_u64;
    while let Some(directory) = directories.pop() {
        if cancellation.is_cancelled() {
            return cancelled(scan);
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if directory == canonical_root => {
                return unavailable(root, format!("could not enumerate library root: {error}"));
            }
            Err(read_error) => {
                complete = false;
                scan.errors.push(error(
                    platform,
                    Some(&directory),
                    format!("could not enumerate a subdirectory: {read_error}"),
                ));
                continue;
            }
        };
        if directory != canonical_root && holds_nomedia(&directory) {
            continue;
        }
        for entry in entries {
            processed = processed.saturating_add(1);
            progress(MediaScanProgress {
                processed,
                total: None,
                unit: MediaScanProgressUnit::FilesystemEntries,
            });
            if cancellation.is_cancelled() {
                return cancelled(scan);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(read_error) => {
                    complete = false;
                    scan.errors.push(error(
                        platform,
                        Some(&directory),
                        format!("could not read a directory entry: {read_error}"),
                    ));
                    continue;
                }
            };
            let name = entry.file_name();
            if (platform.is_hidden)(&name) {
                continue;
            }
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(read_error) => {
                    complete = false;
                    scan.errors.push(error(
                        platform,
                        Some(&path),
                        format!("could not inspect a filesystem entry: {read_error}"),
                    ));
                    continue;
                }
            };
            // Links are not followed: they can lead outside the root or make cycles. Their targets can be added as
            // roots of their own.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if platform.walks_subfolder(&directory, &name) && !is_excluded(&path, excluded) {
                    directories.push(path);
                }
                continue;
            }
            if !file_type.is_file() || is_excluded(&path, excluded) {
                continue;
            }
            let sidecar_rank = lyric_sidecar_rank(&name.to_string_lossy());
            if sidecar_rank.is_some() {
                if let Some(stem) = path.file_stem() {
                    let key = (directory.clone(), stem.to_string_lossy().to_lowercase());
                    let better = lyric_files.get(&key).is_none_or(|kept| {
                        kept.file_name()
                            .and_then(|kept| lyric_sidecar_rank(&kept.to_string_lossy()))
                            > sidecar_rank
                    });
                    if better {
                        lyric_files.insert(key, path);
                    }
                }
                continue;
            }
            if !(platform.is_library_audio)(&path) {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(read_error) => {
                    complete = false;
                    scan.errors.push(error(
                        platform,
                        Some(&path),
                        format!("could not inspect audio file: {read_error}"),
                    ));
                    continue;
                }
            };
            let modified_at_utc_ms = match metadata.modified() {
                Ok(modified) => match system_time_utc_ms(modified) {
                    Some(value) => Some(value),
                    None => {
                        complete = false;
                        scan.errors.push(error(
                            platform,
                            Some(&path),
                            "file modification time is outside the supported UTC epoch range"
                                .to_owned(),
                        ));
                        None
                    }
                },
                Err(read_error) => {
                    complete = false;
                    scan.errors.push(error(
                        platform,
                        Some(&path),
                        format!("could not read file modification time: {read_error}"),
                    ));
                    None
                }
            };
            let key = (platform.path_key)(&path);
            scan.tracks.push(MediaTrackRecord {
                identity: TrackIdentity {
                    source_id: root.id,
                    source_item_id: key.clone(),
                    locator_key: Some(key),
                },
                locator: MediaLocator::FileSystem(path),
                fingerprint: FileFingerprint {
                    size_bytes: metadata.len(),
                    modified_at_utc_ms,
                    created_at_utc_ms: metadata.created().ok().and_then(system_time_utc_ms),
                },
                metadata: None,
            });
        }
    }

    if !complete {
        scan.state = SourceScanState::Incomplete {
            reason: "one or more filesystem entries could not be enumerated or fingerprinted"
                .to_owned(),
        };
    }
    let sidecars = pair_sidecars(&scan.tracks, &lyric_files);
    FolderScan { scan, sidecars }
}

/// Pair every sidecar with the audio file of the same name (case-insensitive) in the same folder.
fn pair_sidecars(
    tracks: &[MediaTrackRecord],
    lyric_files: &HashMap<(PathBuf, String), PathBuf>,
) -> Vec<LyricSidecar> {
    if lyric_files.is_empty() {
        return Vec::new();
    }
    tracks
        .iter()
        .filter_map(|track| {
            let MediaLocator::FileSystem(path) = &track.locator else {
                return None;
            };
            let key = (
                path.parent()?.to_path_buf(),
                path.file_stem()?.to_string_lossy().to_lowercase(),
            );
            let lyric_path = lyric_files.get(&key)?;
            Some(LyricSidecar {
                track_item_id: track.identity.source_item_id.clone(),
                name: lyric_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaSourceKind, SourceId};

    /// A test key: the path's text (the real keys are platform-only functions).
    fn text_key(path: &Path) -> String {
        format!("test:{}", path.display())
    }

    fn flac_or_mp3(path: &Path) -> bool {
        path.extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("flac") || extension.eq_ignore_ascii_case("mp3")
            })
    }

    const WINDOWS_LIKE: FolderScanPlatform = FolderScanPlatform {
        path_key: text_key,
        is_hidden: nothing_is_hidden,
        skips_subfolder: no_subfolder_is_skipped,
        is_library_audio: flac_or_mp3,
    };

    const ANDROID_LIKE: FolderScanPlatform = FolderScanPlatform {
        path_key: text_key,
        is_hidden: dot_names_are_hidden,
        skips_subfolder: is_storage_volume_app_data,
        is_library_audio: flac_or_mp3,
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "moe-folder-scan-{label}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(fs::canonicalize(path).expect("canonical temp dir"))
        }

        fn file(&self, relative: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"x").unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn root_for(path: &Path) -> LibraryRoot {
        LibraryRoot {
            id: SourceId::new(),
            kind: MediaSourceKind::WindowsFilesystem,
            display_name: "Music".into(),
            locator: MediaLocator::FileSystem(path.to_path_buf()),
            enabled: true,
        }
    }

    fn scan(dir: &Path, excluded: &[PathBuf], platform: &FolderScanPlatform) -> FolderScan {
        scan_folder(
            &root_for(dir),
            dir,
            excluded,
            platform,
            &mut |_| {},
            &SyncCancellation::default(),
        )
    }

    fn names(result: &FolderScan, base: &Path) -> Vec<String> {
        let mut names: Vec<String> = result
            .scan
            .tracks
            .iter()
            .map(|track| match &track.locator {
                MediaLocator::FileSystem(path) => path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                other => panic!("unexpected locator {other:?}"),
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_folder_with_nomedia_is_skipped_on_every_platform_but_the_root_is_kept() {
        let dir = TempDir::new("nomedia");
        dir.file(".nomedia");
        dir.file("root.flac");
        dir.file("Private/.nomedia");
        dir.file("Private/a.mp3");
        dir.file("Private/Deeper/b.mp3");
        dir.file("Album/c.flac");
        for platform in [&WINDOWS_LIKE, &ANDROID_LIKE] {
            let result = scan(&dir.0, &[], platform);
            assert_eq!(result.scan.state, SourceScanState::Complete);
            assert_eq!(names(&result, &dir.0), ["Album/c.flac", "root.flac"]);
        }
        assert!(!ANDROID_LIKE.lists_folder(&dir.0.join("Private")));
        assert!(!ANDROID_LIKE.lists_folder(&dir.0.join("Private/Deeper")));
        assert!(!WINDOWS_LIKE.lists_folder(&dir.0.join("Private/Deeper")));
    }

    #[test]
    fn dot_names_are_skipped_only_where_the_platform_calls_them_hidden() {
        let dir = TempDir::new("hidden");
        dir.file("a.flac");
        dir.file(".b.flac");
        dir.file(".thumbnails/c.mp3");
        let windows = scan(&dir.0, &[], &WINDOWS_LIKE);
        assert_eq!(
            names(&windows, &dir.0),
            [".b.flac", ".thumbnails/c.mp3", "a.flac"]
        );
        let android = scan(&dir.0, &[], &ANDROID_LIKE);
        assert_eq!(names(&android, &dir.0), ["a.flac"]);

        assert!(WINDOWS_LIKE.lists_audio_file(&dir.0.join(".b.flac")));
        assert!(!ANDROID_LIKE.lists_audio_file(&dir.0.join(".b.flac")));
        assert!(WINDOWS_LIKE.lists_folder(&dir.0.join(".thumbnails")));
        assert!(!ANDROID_LIKE.lists_folder(&dir.0.join(".thumbnails")));
    }

    #[test]
    fn the_app_data_tree_of_a_storage_volume_is_android_only() {
        assert!(is_storage_volume_root(Path::new("/storage/emulated/0")));
        assert!(is_storage_volume_root(Path::new("/storage/1A2B-3C4D")));
        assert!(!is_storage_volume_root(Path::new(
            "/storage/emulated/0/Music"
        )));
        assert!(!is_storage_volume_root(Path::new("/storage/emulated")));
        assert!(!is_storage_volume_root(Path::new("/storage/self")));

        let volume = Path::new("/storage/emulated/0");
        assert!(is_storage_volume_app_data(volume, OsStr::new("Android")));
        assert!(!is_storage_volume_app_data(volume, OsStr::new("Music")));
        assert!(!is_storage_volume_app_data(
            Path::new("/storage/emulated/0/Music"),
            OsStr::new("Android")
        ));
        assert!(!ANDROID_LIKE.walks_subfolder(volume, OsStr::new("Android")));
        assert!(WINDOWS_LIKE.walks_subfolder(volume, OsStr::new("Android")));
        // A folder `Android` anywhere else is an ordinary folder.
        let dir = TempDir::new("android-tree");
        dir.file("Android/a.flac");
        assert_eq!(
            names(&scan(&dir.0, &[], &ANDROID_LIKE), &dir.0),
            ["Android/a.flac"]
        );
    }

    #[test]
    fn excluded_folders_and_their_subfolders_are_skipped() {
        let dir = TempDir::new("excluded");
        dir.file("Keep/a.mp3");
        dir.file("Skip/b.mp3");
        dir.file("Skip/Deeper/c.mp3");
        dir.file("SkipNot/d.mp3");
        let result = scan(&dir.0, &[dir.0.join("Skip")], &ANDROID_LIKE);
        assert_eq!(result.scan.state, SourceScanState::Complete);
        assert_eq!(names(&result, &dir.0), ["Keep/a.mp3", "SkipNot/d.mp3"]);
        let all = scan(&dir.0, std::slice::from_ref(&dir.0), &WINDOWS_LIKE);
        assert_eq!(all.scan.state, SourceScanState::Complete);
        assert!(all.scan.tracks.is_empty());
    }

    #[test]
    fn each_song_keeps_the_best_sidecar_of_its_own_folder() {
        let dir = TempDir::new("sidecars");
        dir.file("Album/Song.flac");
        dir.file("Album/song.srt");
        dir.file("Album/SONG.lrc");
        dir.file("Album/other.lrc");
        dir.file("Elsewhere/Song.lrc");
        dir.file("Plain.mp3");
        let result = scan(&dir.0, &[], &WINDOWS_LIKE);
        assert_eq!(names(&result, &dir.0), ["Album/Song.flac", "Plain.mp3"]);
        assert_eq!(
            result.sidecars,
            vec![LyricSidecar {
                track_item_id: text_key(&dir.0.join("Album").join("Song.flac")),
                name: "SONG.lrc".to_owned(),
            }]
        );
        let track = &result.scan.tracks.iter().find(|track| {
            track.locator == MediaLocator::FileSystem(dir.0.join("Album").join("Song.flac"))
        });
        let track = track.expect("song");
        assert_eq!(
            track.identity.locator_key,
            Some(track.identity.source_item_id.clone())
        );
        assert_eq!(track.fingerprint.size_bytes, 1);
        assert!(track.fingerprint.modified_at_utc_ms.is_some());
    }

    #[test]
    fn an_unreadable_root_is_unavailable_and_an_unreadable_subfolder_is_a_reported_error() {
        let missing = scan(Path::new("/definitely/not/here"), &[], &WINDOWS_LIKE);
        assert!(matches!(
            missing.scan.state,
            SourceScanState::Unavailable { .. }
        ));

        let file = TempDir::new("file-root");
        let file_root = scan(&file.file("a.flac"), &[], &WINDOWS_LIKE);
        assert!(matches!(
            file_root.scan.state,
            SourceScanState::Unavailable { .. }
        ));

        // A subfolder that vanishes between listing and reading (removed while its entry, the root's only one, is
        // reported): the walk reports it by path and stays incomplete.
        let dir = TempDir::new("errors");
        dir.file("Gone/b.flac");
        let gone = dir.0.join("Gone");
        let mut removed = false;
        let result = scan_folder(
            &root_for(&dir.0),
            &dir.0,
            &[],
            &WINDOWS_LIKE,
            &mut |_| {
                if !removed {
                    removed = true;
                    let _ = fs::remove_dir_all(&gone);
                }
            },
            &SyncCancellation::default(),
        );
        assert!(
            matches!(result.scan.state, SourceScanState::Incomplete { .. }),
            "{:?}",
            result.scan.state
        );
        assert_eq!(result.scan.errors.len(), 1);
        assert_eq!(result.scan.errors[0].source_item_id, Some(text_key(&gone)));
        assert!(result.scan.tracks.is_empty());
    }

    #[test]
    fn cancelling_makes_the_scan_incomplete() {
        let dir = TempDir::new("cancel");
        dir.file("a.flac");
        dir.file("b.flac");
        let cancellation = SyncCancellation::default();
        let result = scan_folder(
            &root_for(&dir.0),
            &dir.0,
            &[],
            &WINDOWS_LIKE,
            &mut |_| cancellation.cancel(),
            &cancellation,
        );
        assert!(matches!(
            result.scan.state,
            SourceScanState::Incomplete { .. }
        ));
    }

    #[test]
    fn negative_times_before_1970_are_kept() {
        let before = UNIX_EPOCH - std::time::Duration::from_millis(1500);
        assert_eq!(system_time_utc_ms(before), Some(-1500));
        assert_eq!(system_time_utc_ms(UNIX_EPOCH), Some(0));
    }
}
