//! An audio file another app opens with this one (Android 「開啟方式」, `ACTION_VIEW`, ADR 0054).
//!
//! The file plays at once and the queue is the other audio files of its folder in natural file-name order, with the
//! opened file as the current entry: the same queue and the same temporary library as Explorer's "open with" on
//! Windows (`temporary_library`, ADR 0062). This module is only the Android side of the request: the command takes it
//! from the plugin, the shared temporary library plans the queue and the playback actor starts it.

#[cfg(target_os = "android")]
mod android {
    use std::path::Path;

    use crate::{android_playback, enter_database_work, temporary_library, AppState};
    use player_core::{MediaLocator, TrackId};
    use tauri::{AppHandle, Manager as _, State};
    use tauri_plugin_media_index::MediaIndexExt as _;

    /// Takes the file another app opened with this one and starts it (ADR 0054). `false`: nothing was waiting.
    pub(super) async fn open(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
        let _database_work = enter_database_work(&state)?;
        // The service first: a request is taken only when it can be started (else it stays for the next ask).
        let service = crate::android_playback_service(&state)?.clone();
        let taking = app.clone();
        let request = tauri::async_runtime::spawn_blocking(move || {
            taking
                .media_index()
                .external_open_take()
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())??;
        if !request.pending {
            return Ok(false);
        }
        let Some(raw_path) = request.path else {
            return Err(format!(
                "無法開啟這個檔案：{}",
                request.error.unwrap_or_else(|| "讀不到檔案內容".to_owned())
            ));
        };
        let temporary = service.temporary_library();
        let read_tags = crate::temporary_tag_reader(&app);
        let planning = app.clone();
        let planning_library = std::sync::Arc::clone(&temporary);
        let planning_reader = std::sync::Arc::clone(&read_tags);
        // A private copy is alone in its folder (a provider that hides the folder gives no way to list it).
        let list_siblings = !request.copied;
        let opened = tauri::async_runtime::spawn_blocking(
            move || -> Result<temporary_library::FolderQueue, String> {
                let (folder, files, selected_index) =
                    temporary_library::folder_queue_files(Path::new(&raw_path), list_siblings)?;
                let app_state = planning.state::<AppState>();
                let database = app_state.database.as_ref();
                let library_track = |path: &Path| -> Result<Option<TrackId>, String> {
                    let Some(database) = database else {
                        return Ok(None);
                    };
                    database
                        .resolve_track_id_for_locator(&MediaLocator::FileSystem(path.to_path_buf()))
                        .map_err(|error| format!("檢查曲庫路徑失敗：{error}"))
                };
                planning_library.open_folder(
                    &folder,
                    &files,
                    selected_index,
                    &library_track,
                    planning_reader.as_ref(),
                    crate::now_utc_epoch_ms().unwrap_or_default(),
                )
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let started = service
            .execute(android_playback::PlaybackAction::OpenExternal {
                entries: opened.entries,
                selected_index: opened.selected_index,
            })
            .await;
        // The other files' tags are read whatever became of the start: they stay in the temporary library.
        temporary.read_pending_tags_later(opened.pending_tags, read_tags);
        started?;
        Ok(true)
    }

    /// Whether an opened file waits to be taken (read when the start page is decided).
    pub(super) fn is_pending(app: &AppHandle) -> bool {
        app.media_index().external_open_pending().unwrap_or(false)
    }
}

/// Whether an opened file waits to be taken (read when the start page is decided, so the remembered page does not
/// cover it).
#[cfg(target_os = "android")]
pub(crate) fn pending(app: &tauri::AppHandle) -> bool {
    android::is_pending(app)
}

/// Takes the file another app opened with this one and starts it; `false` when none waits (ADR 0054).
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn android_external_open(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<bool, String> {
    android::open(app, state).await
}

/// The command exists on every platform so the page can call it unconditionally; only Android has a request.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn android_external_open() -> Result<bool, String> {
    Ok(false)
}
