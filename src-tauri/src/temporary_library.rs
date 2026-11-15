//! The temporary library: the audio files of the folders opened from outside the library (Windows Explorer's "open
//! with", Android's 「開啟方式」), one shared implementation for both platforms (ADR 0062).
//!
//! A file the library already has plays as its library track. Every other file of an opened folder becomes a track of
//! this library: one in-memory SQLite database (never written to disk) with one source per opened folder, so the files
//! have the same rows as library tracks and the lyrics, candidate cache, manual lyric choice, song-information panel,
//! favorites and listening statistics work for them through the same database calls. Everything stays in RAM until the
//! program closes; every folder opened so far is kept, and opening a folder again reuses what did not change (same
//! name, size and modified time: same `TrackId`, tags, lyrics and statistics). The library page never lists these
//! tracks: they are seen in the playback queue and on the Now Playing page only.
//!
//! Concurrency: the database serialises its own connection (a mutex inside `Database`), so the playback actor or
//! service, the commands and the background tag reader may read and write it at the same time. The folder index below
//! is behind its own mutex, held only for short reads and updates and never while the database is used, so the two
//! locks are never nested. Opening folders is serialised by `open_gate` (two opens of one folder cannot interleave);
//! the registration of a statistics runtime by `runtimes`. Neither of those is taken by the database or the index.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use player_core::{
    FileFingerprint, LibraryRoot, MediaLocator, MediaSourceKind, MediaTrackRecord,
    PlaybackCheckpoint, PlaybackQueueEntry, SourceScanState, TrackId, TrackIdentity, TrackMetadata,
    TrackSummary,
};
use player_db::Database;

/// What decides whether a file changed since the folder was last opened: its size and modified time (with its name,
/// which is the key).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileStamp {
    pub(crate) size_bytes: u64,
    pub(crate) modified_utc_ms: Option<i64>,
}

/// An audio file of an opened folder, as the folder lists it now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FolderFile {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) stamp: FileStamp,
    pub(crate) created_utc_ms: Option<i64>,
}

impl FolderFile {
    /// The file at `path` with its size and times from the file system (zero and unknown when they cannot be read).
    pub(crate) fn read(path: PathBuf) -> Self {
        let metadata = std::fs::metadata(&path).ok();
        let utc_ms = |time: std::io::Result<std::time::SystemTime>| {
            time.ok()
                .and_then(player_core::folder_scan::system_time_utc_ms)
        };
        Self {
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            stamp: FileStamp {
                size_bytes: metadata.as_ref().map_or(0, std::fs::Metadata::len),
                modified_utc_ms: metadata.as_ref().and_then(|value| utc_ms(value.modified())),
            },
            created_utc_ms: metadata.as_ref().and_then(|value| utc_ms(value.created())),
            path,
        }
    }

    /// The record the database and the tag readers take for this file.
    pub(crate) fn record(&self, source_id: player_core::SourceId) -> MediaTrackRecord {
        MediaTrackRecord {
            identity: TrackIdentity {
                source_id,
                source_item_id: self.name.clone(),
                locator_key: None,
            },
            locator: MediaLocator::FileSystem(self.path.clone()),
            fingerprint: FileFingerprint {
                size_bytes: self.stamp.size_bytes,
                modified_at_utc_ms: self.stamp.modified_utc_ms,
                created_at_utc_ms: self.created_utc_ms,
            },
            metadata: None,
        }
    }
}

/// A file of a folder's temporary library, as it was when the folder was last opened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KnownFile {
    pub(crate) stamp: FileStamp,
    pub(crate) track_id: TrackId,
    /// Whether its tags were read into the database (the files other than the one that starts are read afterwards).
    pub(crate) tags_read: bool,
}

/// What became of one file of the folder since it was last opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileChange {
    /// Same name, size and modified time: everything is reused.
    Unchanged(TrackId),
    /// Same name, another size or modified time: the same track, its tags are read again.
    Modified(TrackId),
    /// Not there last time.
    Added,
}

/// The comparison of a folder now with what its temporary library holds.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct FolderDiff {
    /// One per file of `current`, in its order.
    pub(crate) changes: Vec<FileChange>,
    /// The tracks of the files that are gone (sorted, for a stable result).
    pub(crate) removed: Vec<TrackId>,
}

/// Compare the files of a folder now (`current`) with what its temporary library holds (`known`, by file name).
pub(crate) fn diff_folder(
    known: &HashMap<String, KnownFile>,
    current: &[FolderFile],
) -> FolderDiff {
    let names: HashSet<&str> = current.iter().map(|file| file.name.as_str()).collect();
    let changes = current
        .iter()
        .map(|file| match known.get(&file.name) {
            Some(previous) if previous.stamp == file.stamp => {
                FileChange::Unchanged(previous.track_id)
            }
            Some(previous) => FileChange::Modified(previous.track_id),
            None => FileChange::Added,
        })
        .collect();
    let mut removed: Vec<TrackId> = known
        .iter()
        .filter(|(name, _)| !names.contains(name.as_str()))
        .map(|(_, file)| file.track_id)
        .collect();
    removed.sort();
    FolderDiff { changes, removed }
}

/// The listing rules of this platform's library folder walk (`player_core::folder_scan`): the folder queue lists what
/// a library walk of the same folder would list, so the rules are not written twice.
pub(crate) fn folder_scan_platform() -> &'static player_core::folder_scan::FolderScanPlatform {
    #[cfg(target_os = "android")]
    {
        &tauri_plugin_media_index::fs_scan::ANDROID_FOLDER_SCAN
    }
    #[cfg(windows)]
    {
        &player_platform_windows::WINDOWS_FOLDER_SCAN
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
        const OTHER: player_core::folder_scan::FolderScanPlatform =
            player_core::folder_scan::FolderScanPlatform {
                path_key: |path| path.to_string_lossy().into_owned(),
                is_hidden: player_core::folder_scan::dot_names_are_hidden,
                skips_subfolder: player_core::folder_scan::no_subfolder_is_skipped,
                is_library_audio: player_formats::is_windows_library_audio,
            };
        &OTHER
    }
}

/// The queue's files in order: among `siblings`, the audio files `platform` lists (the library walk's rule: a library
/// format, not hidden by the platform's convention), plus `selected` itself (whatever its name: the user chose it),
/// natural file-name order, ties by the raw name. Returns the files and the index of `selected`.
pub(crate) fn queue_paths(
    selected: &Path,
    siblings: Vec<PathBuf>,
    platform: &player_core::folder_scan::FolderScanPlatform,
) -> (Vec<PathBuf>, usize) {
    let mut paths: Vec<PathBuf> = siblings
        .into_iter()
        .filter(|path| platform.lists_audio_file(path))
        .collect();
    if !paths.iter().any(|path| path == selected) {
        paths.push(selected.to_path_buf());
    }
    paths.sort_by(|left, right| {
        let left_name = left.file_name().unwrap_or_default().to_string_lossy();
        let right_name = right.file_name().unwrap_or_default().to_string_lossy();
        player_db::natural_title_cmp(&left_name, &right_name)
            .then_with(|| left_name.cmp(&right_name))
    });
    paths.dedup();
    let index = paths
        .iter()
        .position(|path| path == selected)
        .unwrap_or_default();
    (paths, index)
}

/// The files of the folder of `selected` in queue order and the index of `selected` (canonical paths). With
/// `list_siblings` false (a private copy of a file another app sent, alone in its folder) the queue is that file. A
/// folder the library walk does not list (`.nomedia` in it or a parent, a hidden folder name, Android's `Android/`
/// tree; `FolderScanPlatform::lists_folder`) lists no other file either: the queue is the chosen file.
pub(crate) fn folder_queue_files(
    selected: &Path,
    list_siblings: bool,
) -> Result<(PathBuf, Vec<FolderFile>, usize), String> {
    let selected =
        std::fs::canonicalize(selected).map_err(|error| format!("無法開啟音樂檔案：{error}"))?;
    if !selected.is_file() {
        return Err("選取的項目不是檔案。".to_owned());
    }
    let folder = selected
        .parent()
        .ok_or_else(|| "無法判斷音樂檔案所在資料夾。".to_owned())?
        .to_path_buf();
    let platform = folder_scan_platform();
    let siblings = if list_siblings && platform.lists_folder(&folder) {
        std::fs::read_dir(&folder)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                    .map(|entry| folder.join(entry.file_name()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (paths, index) = queue_paths(&selected, siblings, platform);
    Ok((
        folder,
        paths.into_iter().map(FolderFile::read).collect(),
        index,
    ))
}

/// A file whose tags are read after the queue started.
#[derive(Clone, Debug)]
pub(crate) struct PendingTags {
    pub(crate) track_id: TrackId,
    pub(crate) file: FolderFile,
    pub(crate) source_id: player_core::SourceId,
}

/// The queue of an opened folder.
#[derive(Debug)]
pub(crate) struct FolderQueue {
    pub(crate) entries: Vec<PlaybackQueueEntry>,
    pub(crate) selected_index: usize,
    /// The files of the queue whose tags are still to be read (`read_pending_tags`).
    pub(crate) pending_tags: Vec<PendingTags>,
}

/// Reads the tags of one file (the platform's library reader); `None` when it cannot.
pub(crate) type TagReader = dyn Fn(&MediaTrackRecord) -> Option<TrackMetadata> + Send + Sync;

struct TemporaryFolder {
    root: LibraryRoot,
    files: HashMap<String, KnownFile>,
}

/// Where a temporary track is.
#[derive(Clone, Debug)]
struct TrackPlace {
    folder: PathBuf,
    name: String,
    path: PathBuf,
}

#[derive(Default)]
struct Index {
    folders: HashMap<PathBuf, TemporaryFolder>,
    tracks: HashMap<TrackId, TrackPlace>,
}

/// The temporary library of the process. Created empty; the database is made when the first folder is opened.
#[derive(Default)]
pub(crate) struct TemporaryLibrary {
    database: Mutex<Option<Arc<Database>>>,
    index: Mutex<Index>,
    /// The listening-statistics runtimes registered in the database (it records only for a registered runtime).
    runtimes: Mutex<HashSet<uuid::Uuid>>,
    open_gate: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TemporaryLibrary {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The in-memory database, once a folder was opened.
    pub(crate) fn database(&self) -> Option<Arc<Database>> {
        lock(&self.database).clone()
    }

    fn database_or_create(&self) -> Result<Arc<Database>, String> {
        let mut database = lock(&self.database);
        if let Some(database) = database.as_ref() {
            return Ok(Arc::clone(database));
        }
        let created = Arc::new(
            Database::open_in_memory().map_err(|error| format!("建立臨時曲庫失敗：{error}"))?,
        );
        *database = Some(Arc::clone(&created));
        Ok(created)
    }

    /// Whether `track_id` is a track of this library.
    pub(crate) fn contains(&self, track_id: TrackId) -> bool {
        lock(&self.index).tracks.contains_key(&track_id)
    }

    /// The file of a track of this library.
    pub(crate) fn path_of(&self, track_id: TrackId) -> Option<PathBuf> {
        lock(&self.index)
            .tracks
            .get(&track_id)
            .map(|place| place.path.clone())
    }

    /// The database holding `track_id` when it is a track of this library (the routing every caller uses: lyrics,
    /// statistics, song information, favorites, artwork, notification, queue page).
    pub(crate) fn database_for(&self, track_id: TrackId) -> Option<Arc<Database>> {
        if !self.contains(track_id) {
            return None;
        }
        self.database()
    }

    /// The summary of a track of this library (`None` for any other track).
    pub(crate) fn summary(&self, track_id: TrackId) -> Result<Option<TrackSummary>, String> {
        match self.database_for(track_id) {
            Some(database) => database
                .get_track_summary(track_id)
                .map_err(|error| error.to_string()),
            None => Ok(None),
        }
    }

    /// The summaries of the tracks of this library among `ids`.
    pub(crate) fn summaries(
        &self,
        ids: &[TrackId],
    ) -> Result<HashMap<TrackId, TrackSummary>, String> {
        let own: Vec<TrackId> = {
            let index = lock(&self.index);
            ids.iter()
                .copied()
                .filter(|id| index.tracks.contains_key(id))
                .collect()
        };
        let Some(database) = self.database().filter(|_| !own.is_empty()) else {
            return Ok(HashMap::new());
        };
        let summaries = database
            .get_track_summaries(&own)
            .map_err(|error| error.to_string())?;
        Ok(own
            .into_iter()
            .zip(summaries)
            .filter_map(|(id, summary)| summary.map(|summary| (id, summary)))
            .collect())
    }

    /// Whether the queue holds a track of this library: such a queue is never saved as the playback session (its
    /// tracks would be gone after a restart), on both platforms (`persist_playback_checkpoint`).
    pub(crate) fn holds_any(&self, entries: &[PlaybackQueueEntry]) -> bool {
        let index = lock(&self.index);
        !index.tracks.is_empty()
            && entries
                .iter()
                .any(|entry| index.tracks.contains_key(&entry.track_id))
    }

    /// The database to record the listening time of this library's tracks in, with `runtime_id` registered in it.
    pub(crate) fn statistics_database(&self, runtime_id: uuid::Uuid) -> Option<Arc<Database>> {
        let database = self.database()?;
        // Its own lock, held over the registration so it happens once (the folder index is not involved).
        let mut runtimes = lock(&self.runtimes);
        if !runtimes.contains(&runtime_id) {
            database
                .register_playback_statistics_runtime(runtime_id, None, None)
                .ok()?;
            runtimes.insert(runtime_id);
        }
        Some(database)
    }

    /// Record listening time of this library's tracks (the caller has kept the library's own tracks out). The Android
    /// actor records through this; the Windows statistics worker writes to `statistics_database` itself.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn record_playback_checkpoints(
        &self,
        runtime_id: uuid::Uuid,
        checkpoints: &[PlaybackCheckpoint],
    ) -> Result<(), String> {
        if checkpoints.is_empty() {
            return Ok(());
        }
        let database = self
            .statistics_database(runtime_id)
            .ok_or_else(|| "臨時曲庫尚未建立。".to_owned())?;
        database
            .record_playback_checkpoints(runtime_id, checkpoints)
            .map_err(|error| format!("保存臨時曲庫播放時長失敗：{error}"))
    }

    /// How many folders and tracks the library holds.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        let index = lock(&self.index);
        (index.folders.len(), index.tracks.len())
    }

    /// Open `folder` (its audio files `files` in queue order, `selected_index` the file that starts): the files the
    /// library has keep their library track (`library_track`); the others go into this folder's temporary library,
    /// reusing the tracks of files that did not change. The tags of the file that starts are read now when it is new or
    /// changed (`read_tags`); the queue's other new or changed files are returned in `pending_tags`.
    pub(crate) fn open_folder(
        &self,
        folder: &Path,
        files: &[FolderFile],
        selected_index: usize,
        library_track: &dyn Fn(&Path) -> Result<Option<TrackId>, String>,
        read_tags: &TagReader,
        now_utc_ms: i64,
    ) -> Result<FolderQueue, String> {
        if selected_index >= files.len() {
            return Err("選取的音樂檔案不在資料夾清單中。".to_owned());
        }
        let _gate = lock(&self.open_gate);
        let library: Vec<Option<TrackId>> = files
            .iter()
            .map(|file| library_track(&file.path))
            .collect::<Result<_, _>>()?;
        let temporary: Vec<&FolderFile> = files
            .iter()
            .zip(&library)
            .filter(|(_, library)| library.is_none())
            .map(|(file, _)| file)
            .collect();
        let previously_known = lock(&self.index).folders.contains_key(folder);
        if temporary.is_empty() && !previously_known {
            // Every file is in the library: nothing to keep.
            return Ok(FolderQueue {
                entries: library
                    .into_iter()
                    .flatten()
                    .map(|track_id| PlaybackQueueEntry {
                        track_id,
                        source_position: None,
                    })
                    .collect(),
                selected_index,
                pending_tags: Vec::new(),
            });
        }

        let database = self.database_or_create()?;
        let (root, known) = {
            let index = lock(&self.index);
            index
                .folders
                .get(folder)
                .map(|existing| (existing.root.clone(), existing.files.clone()))
                .unzip()
        };
        let root = match root {
            Some(root) => root,
            None => database
                .add_library_root(
                    MediaSourceKind::Other,
                    folder
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| folder.to_string_lossy().into_owned()),
                    MediaLocator::FileSystem(folder.to_path_buf()),
                )
                .map_err(|error| format!("建立臨時曲庫來源失敗：{error}"))?,
        };
        let known = known.unwrap_or_default();
        let current: Vec<FolderFile> = temporary.iter().map(|file| (*file).clone()).collect();
        let diff = diff_folder(&known, &current);
        let selected_name = &files[selected_index].name;

        let mut observed = Vec::with_capacity(current.len());
        let mut changed = Vec::new();
        let mut selected_tags_read = false;
        for (file, change) in current.iter().zip(&diff.changes) {
            let record = file.record(root.id);
            let tags_read = matches!(change, FileChange::Unchanged(_))
                && known.get(&file.name).is_some_and(|known| known.tags_read);
            let needs_write = !matches!(change, FileChange::Unchanged(_));
            if file.name == *selected_name && !tags_read {
                let mut with_tags = record.clone();
                with_tags.metadata = read_tags(&record);
                selected_tags_read = with_tags.metadata.is_some();
                changed.push(with_tags.clone());
                observed.push(with_tags);
            } else {
                if needs_write {
                    changed.push(record.clone());
                }
                observed.push(record);
            }
        }
        database
            .apply_source_scan_shared(
                &root,
                &SourceScanState::Complete,
                &observed,
                &changed,
                now_utc_ms,
            )
            .map_err(|error| format!("載入臨時曲庫失敗：{error}"))?;

        // The tracks of the files (the new ones got theirs from the database).
        let mut ids = Vec::with_capacity(current.len());
        for (file, change) in current.iter().zip(&diff.changes) {
            let id = match change {
                FileChange::Unchanged(id) | FileChange::Modified(id) => *id,
                FileChange::Added => database
                    .resolve_track_id_for_locator(&MediaLocator::FileSystem(file.path.clone()))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| "臨時曲庫沒有建立曲目對應。".to_owned())?,
            };
            ids.push(id);
        }

        let mut pending_tags = Vec::new();
        {
            let mut index = lock(&self.index);
            for id in &diff.removed {
                index.tracks.remove(id);
            }
            let mut folder_files = HashMap::with_capacity(current.len());
            for ((file, change), id) in current.iter().zip(&diff.changes).zip(&ids) {
                let tags_read = if file.name == *selected_name {
                    selected_tags_read
                        || matches!(change, FileChange::Unchanged(_))
                            && known.get(&file.name).is_some_and(|known| known.tags_read)
                } else {
                    matches!(change, FileChange::Unchanged(_))
                        && known.get(&file.name).is_some_and(|known| known.tags_read)
                };
                if !tags_read {
                    pending_tags.push(PendingTags {
                        track_id: *id,
                        file: file.clone(),
                        source_id: root.id,
                    });
                }
                folder_files.insert(
                    file.name.clone(),
                    KnownFile {
                        stamp: file.stamp,
                        track_id: *id,
                        tags_read,
                    },
                );
                index.tracks.insert(
                    *id,
                    TrackPlace {
                        folder: folder.to_path_buf(),
                        name: file.name.clone(),
                        path: file.path.clone(),
                    },
                );
            }
            index.folders.insert(
                folder.to_path_buf(),
                TemporaryFolder {
                    root,
                    files: folder_files,
                },
            );
        }

        let mut temporary_ids = ids.into_iter();
        let entries = library
            .into_iter()
            .map(|library| PlaybackQueueEntry {
                track_id: library.unwrap_or_else(|| {
                    temporary_ids
                        .next()
                        .expect("one temporary track per file outside the library")
                }),
                source_position: None,
            })
            .collect();
        Ok(FolderQueue {
            entries,
            selected_index,
            pending_tags,
        })
    }

    /// Read the tags of the files `open_folder` left for later and store them (in turn, on the calling thread).
    pub(crate) fn read_pending_tags(&self, pending: &[PendingTags], read_tags: &TagReader) {
        let Some(database) = self.database() else {
            return;
        };
        for item in pending {
            let record = item.file.record(item.source_id);
            let Some(metadata) = read_tags(&record) else {
                continue;
            };
            // A file that was opened again meanwhile with other contents is read by that open.
            let current = {
                let index = lock(&self.index);
                index
                    .tracks
                    .get(&item.track_id)
                    .and_then(|place| {
                        index
                            .folders
                            .get(&place.folder)
                            .map(|folder| (place, folder))
                    })
                    .and_then(|(place, folder)| folder.files.get(&place.name))
                    .is_some_and(|known| known.stamp == item.file.stamp)
            };
            if !current {
                continue;
            }
            if database
                .refresh_track_metadata(item.track_id, &metadata, &record.locator)
                .is_err()
            {
                continue;
            }
            let mut index = lock(&self.index);
            let place = index.tracks.get(&item.track_id).cloned();
            if let Some(place) = place {
                if let Some(known) = index
                    .folders
                    .get_mut(&place.folder)
                    .and_then(|folder| folder.files.get_mut(&place.name))
                {
                    known.tags_read = true;
                }
            }
        }
    }

    /// `read_pending_tags` on a thread of its own, so the first track does not wait for the whole folder.
    pub(crate) fn read_pending_tags_later(
        self: &Arc<Self>,
        pending: Vec<PendingTags>,
        read_tags: Arc<TagReader>,
    ) {
        if pending.is_empty() {
            return;
        }
        let library = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("moe-temporary-tags".to_owned())
            .spawn(move || library.read_pending_tags(&pending, read_tags.as_ref()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "moe-temporary-library-{name}-{}-{nonce}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(std::fs::canonicalize(&path).unwrap())
        }

        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn file(name: &str, size: u64, modified: i64) -> FolderFile {
        FolderFile {
            path: PathBuf::from(format!("/m/{name}")),
            name: name.to_owned(),
            stamp: FileStamp {
                size_bytes: size,
                modified_utc_ms: Some(modified),
            },
            created_utc_ms: None,
        }
    }

    fn known(id: TrackId, size: u64, modified: i64) -> KnownFile {
        KnownFile {
            stamp: FileStamp {
                size_bytes: size,
                modified_utc_ms: Some(modified),
            },
            track_id: id,
            tags_read: true,
        }
    }

    #[test]
    fn the_folder_diff_tells_unchanged_modified_added_and_removed_files_apart() {
        let (same, size, time, gone) = (
            TrackId::new(),
            TrackId::new(),
            TrackId::new(),
            TrackId::new(),
        );
        let known = HashMap::from([
            ("same.flac".to_owned(), known(same, 10, 1)),
            ("size.flac".to_owned(), known(size, 10, 1)),
            ("time.flac".to_owned(), known(time, 10, 1)),
            ("gone.flac".to_owned(), known(gone, 10, 1)),
        ]);
        let diff = diff_folder(
            &known,
            &[
                file("same.flac", 10, 1),
                file("size.flac", 11, 1),
                file("time.flac", 10, 2),
                file("new.flac", 10, 1),
            ],
        );
        assert_eq!(
            diff.changes,
            vec![
                FileChange::Unchanged(same),
                FileChange::Modified(size),
                FileChange::Modified(time),
                FileChange::Added,
            ]
        );
        assert_eq!(diff.removed, vec![gone]);
        // Nothing known: everything is new; nothing listed: everything is gone.
        assert!(diff_folder(&HashMap::new(), &[file("a.flac", 1, 1)])
            .changes
            .iter()
            .all(|change| *change == FileChange::Added));
        assert_eq!(diff_folder(&known, &[]).removed.len(), 4);
    }

    fn text_key(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// The library walk's listing rules with Windows' hidden-file convention (no name is hidden).
    const WINDOWS_RULES: player_core::folder_scan::FolderScanPlatform =
        player_core::folder_scan::FolderScanPlatform {
            path_key: text_key,
            is_hidden: player_core::folder_scan::nothing_is_hidden,
            skips_subfolder: player_core::folder_scan::no_subfolder_is_skipped,
            is_library_audio: player_formats::is_windows_library_audio,
        };

    /// The library walk's listing rules with Android's hidden-file convention (a name starting with `.`).
    const ANDROID_RULES: player_core::folder_scan::FolderScanPlatform =
        player_core::folder_scan::FolderScanPlatform {
            path_key: text_key,
            is_hidden: player_core::folder_scan::dot_names_are_hidden,
            skips_subfolder: player_core::folder_scan::is_storage_volume_app_data,
            is_library_audio: player_formats::is_android_library_audio,
        };

    #[test]
    fn the_queue_is_the_folders_audio_files_in_natural_name_order() {
        let base = PathBuf::from("/storage/emulated/0/Music");
        let selected = base.join("10 b.flac");
        let siblings: Vec<PathBuf> = [
            "2 a.flac",
            "10 b.flac",
            "1 c.MP3",
            "cover.jpg",
            "notes.txt",
            ".hidden.flac",
            "song.lrc",
            "11 d.wv",
        ]
        .iter()
        .map(|name| base.join(name))
        .collect();
        let names = |queue: &[PathBuf]| -> Vec<String> {
            queue
                .iter()
                .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
                .collect()
        };
        // Android hides a name starting with `.`, like its library walk.
        let (queue, index) = queue_paths(&selected, siblings.clone(), &ANDROID_RULES);
        assert_eq!(
            names(&queue),
            ["1 c.MP3", "2 a.flac", "10 b.flac", "11 d.wv"]
        );
        assert_eq!(queue[index], selected);
        // Windows does not, like its library walk.
        let (queue, index) = queue_paths(&selected, siblings, &WINDOWS_RULES);
        assert_eq!(
            names(&queue),
            [
                ".hidden.flac",
                "1 c.MP3",
                "2 a.flac",
                "10 b.flac",
                "11 d.wv"
            ]
        );
        assert_eq!(queue[index], selected);
    }

    #[test]
    fn the_queue_lists_what_the_library_walk_of_the_folder_lists() {
        let folder = Folder::new("walk-parity");
        let selected = folder.write("b.flac", b"b");
        folder.write("a.flac", b"a");
        folder.write(".c.flac", b"c");
        let library = player_core::folder_scan::scan_folder(
            &LibraryRoot {
                id: player_core::SourceId::new(),
                kind: MediaSourceKind::Other,
                display_name: "test".to_owned(),
                locator: MediaLocator::FileSystem(folder.0.clone()),
                enabled: true,
            },
            &folder.0,
            &[],
            folder_scan_platform(),
            &mut |_| {},
            &player_core::SyncCancellation::default(),
        );
        let mut walked: Vec<PathBuf> = library
            .scan
            .tracks
            .iter()
            .map(|track| match &track.locator {
                MediaLocator::FileSystem(path) => path.clone(),
                other => panic!("unexpected locator {other:?}"),
            })
            .collect();
        walked.sort();
        let (_, files, _) = folder_queue_files(&selected, true).unwrap();
        let mut queued: Vec<PathBuf> = files.into_iter().map(|file| file.path).collect();
        queued.sort();
        assert_eq!(queued, walked);
        #[cfg(windows)]
        assert_eq!(queued.len(), 3, "Windows lists a name starting with `.`");
    }

    #[test]
    fn a_folder_the_library_walk_skips_for_nomedia_queues_only_the_chosen_file() {
        let folder = Folder::new("nomedia");
        std::fs::create_dir_all(folder.0.join("Private/Deeper")).unwrap();
        std::fs::write(folder.0.join("Private/.nomedia"), b"").unwrap();
        let chosen = folder.write("Private/Deeper/b.flac", b"b");
        folder.write("Private/Deeper/a.flac", b"a");
        let (_, files, index) = folder_queue_files(&chosen, true).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[index].path, std::fs::canonicalize(&chosen).unwrap());
        // Without the marker the folder lists both.
        std::fs::remove_file(folder.0.join("Private/.nomedia")).unwrap();
        assert_eq!(folder_queue_files(&chosen, true).unwrap().1.len(), 2);
    }

    #[test]
    fn the_opened_file_is_in_the_queue_even_when_the_folder_listing_lacks_it() {
        let selected = PathBuf::from("/data/user/0/app/cache/external-open/a.flac");
        assert_eq!(
            queue_paths(&selected, Vec::new(), &ANDROID_RULES),
            (vec![selected.clone()], 0)
        );
        let odd = PathBuf::from("/m/Song");
        let (queue, index) = queue_paths(
            &odd,
            vec![odd.clone(), PathBuf::from("/m/a.flac"), odd.clone()],
            &WINDOWS_RULES,
        );
        assert_eq!(queue, vec![PathBuf::from("/m/a.flac"), odd]);
        assert_eq!(index, 1);
    }

    #[test]
    fn equal_names_in_different_case_keep_a_stable_order() {
        let selected = PathBuf::from("/m/B.flac");
        let (first, _) = queue_paths(
            &selected,
            vec![PathBuf::from("/m/b.flac"), PathBuf::from("/m/B.flac")],
            &WINDOWS_RULES,
        );
        let (second, _) = queue_paths(
            &selected,
            vec![PathBuf::from("/m/B.flac"), PathBuf::from("/m/b.flac")],
            &WINDOWS_RULES,
        );
        assert_eq!(first, second);
    }

    /// A reader that counts its reads and names every file after its stem.
    fn counting_reader(count: Arc<std::sync::atomic::AtomicUsize>) -> Arc<TagReader> {
        Arc::new(move |record: &MediaTrackRecord| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let MediaLocator::FileSystem(path) = &record.locator else {
                return None;
            };
            Some(TrackMetadata {
                title: Some(format!(
                    "Tagged {}",
                    path.file_stem().unwrap().to_string_lossy()
                )),
                duration_ms: Some(60_000),
                ..TrackMetadata::default()
            })
        })
    }

    fn open(
        library: &TemporaryLibrary,
        folder: &Folder,
        selected: &str,
        in_library: &HashMap<PathBuf, TrackId>,
        reader: &TagReader,
    ) -> FolderQueue {
        let (folder_path, files, index) =
            folder_queue_files(&folder.0.join(selected), true).unwrap();
        assert_eq!(folder_path, folder.0);
        let queue = library
            .open_folder(
                &folder_path,
                &files,
                index,
                &|path| Ok(in_library.get(path).copied()),
                reader,
                1,
            )
            .unwrap();
        library.read_pending_tags(&queue.pending_tags, reader);
        queue
    }

    fn titles(library: &TemporaryLibrary, queue: &FolderQueue) -> Vec<Option<String>> {
        let ids: Vec<TrackId> = queue.entries.iter().map(|entry| entry.track_id).collect();
        let summaries = library.summaries(&ids).unwrap();
        ids.iter()
            .map(|id| summaries.get(id).and_then(|summary| summary.title.clone()))
            .collect()
    }

    #[test]
    fn opening_a_folder_again_reuses_unchanged_tracks_and_reads_only_new_or_changed_files() {
        let folder = Folder::new("reopen");
        folder.write("1.mp3", b"one");
        folder.write("2.mp3", b"two");
        folder.write("3.mp3", b"three");
        folder.write("cover.jpg", b"jpg");
        let library = TemporaryLibrary::new();
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reader = counting_reader(Arc::clone(&reads));
        let none = HashMap::new();

        let first = open(&library, &folder, "2.mp3", &none, reader.as_ref());
        assert_eq!(first.entries.len(), 3);
        assert_eq!(first.selected_index, 1);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(
            titles(&library, &first),
            vec![
                Some("Tagged 1".to_owned()),
                Some("Tagged 2".to_owned()),
                Some("Tagged 3".to_owned())
            ]
        );
        // Listening time and a manual lyric choice belong to the track.
        let runtime = uuid::Uuid::new_v4();
        let second_id = first.entries[1].track_id;
        library
            .record_playback_checkpoints(
                runtime,
                &[PlaybackCheckpoint {
                    track_id: second_id,
                    played_ms: 5_000,
                    duration_ms: Some(60_000),
                }],
            )
            .unwrap();

        // Unchanged: nothing is read again, the tracks and their statistics stay.
        let again = open(&library, &folder, "1.mp3", &none, reader.as_ref());
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(again.entries, first.entries);
        assert_eq!(again.selected_index, 0);
        let database = library.database().unwrap();
        assert_eq!(
            database.playback_statistics_for(&[second_id]).unwrap()[&second_id].played_ms,
            5_000
        );

        // Modified, added and deleted files.
        std::fs::write(folder.0.join("3.mp3"), b"three, longer now").unwrap();
        folder.write("4.mp3", b"four");
        std::fs::remove_file(folder.0.join("1.mp3")).unwrap();
        let removed = first.entries[0].track_id;
        let changed = open(&library, &folder, "2.mp3", &none, reader.as_ref());
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 5);
        let ids: Vec<TrackId> = changed.entries.iter().map(|entry| entry.track_id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], second_id, "2.mp3 keeps its track");
        assert_eq!(
            ids[1], first.entries[2].track_id,
            "a changed file keeps its track"
        );
        assert!(!first.entries.iter().any(|entry| entry.track_id == ids[2]));
        assert!(
            !library.contains(removed),
            "a deleted file leaves the library"
        );
        assert!(library.path_of(removed).is_none());
        assert_eq!(library.counts(), (1, 3));
        assert_eq!(
            database.playback_statistics_for(&[second_id]).unwrap()[&second_id].played_ms,
            5_000
        );
    }

    #[test]
    fn every_opened_folder_stays_and_files_of_the_library_keep_their_library_track() {
        let first_folder = Folder::new("first");
        let second_folder = Folder::new("second");
        first_folder.write("a.flac", b"a");
        second_folder.write("b.flac", b"b");
        let in_library_path = second_folder.write("c.flac", b"c");
        let library_track = TrackId::new();
        let in_library = HashMap::from([(in_library_path, library_track)]);
        let library = TemporaryLibrary::new();
        let reader = counting_reader(Arc::new(std::sync::atomic::AtomicUsize::new(0)));

        let first = open(
            &library,
            &first_folder,
            "a.flac",
            &in_library,
            reader.as_ref(),
        );
        let second = open(
            &library,
            &second_folder,
            "c.flac",
            &in_library,
            reader.as_ref(),
        );
        assert_eq!(second.entries[1].track_id, library_track);
        assert!(!library.contains(library_track));
        assert!(
            library.contains(first.entries[0].track_id),
            "the first folder stays"
        );
        assert!(library.contains(second.entries[0].track_id));
        assert_eq!(library.counts(), (2, 2));
        assert!(library.holds_any(&first.entries));
        assert!(!library.holds_any(&[PlaybackQueueEntry {
            track_id: library_track,
            source_position: None,
        }]));
        // The library's own track routes to the library database, a temporary one to the temporary database.
        assert!(library.database_for(library_track).is_none());
        assert!(library.database_for(first.entries[0].track_id).is_some());
        // Back to the first folder: nothing is rebuilt.
        let back = open(
            &library,
            &first_folder,
            "a.flac",
            &in_library,
            reader.as_ref(),
        );
        assert_eq!(back.entries, first.entries);
    }

    #[test]
    fn a_folder_whose_files_are_all_in_the_library_makes_no_temporary_tracks() {
        let folder = Folder::new("all-library");
        let path = folder.write("a.flac", b"a");
        let id = TrackId::new();
        let library = TemporaryLibrary::new();
        let reader = counting_reader(Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let queue = open(
            &library,
            &folder,
            "a.flac",
            &HashMap::from([(path, id)]),
            reader.as_ref(),
        );
        assert_eq!(queue.entries[0].track_id, id);
        assert_eq!(library.counts(), (0, 0));
        assert!(library.database().is_none());
    }
}
