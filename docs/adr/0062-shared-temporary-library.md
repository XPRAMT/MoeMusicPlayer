# 兩平台共用的臨時曲庫（開啟資料夾內不在曲庫的檔案）

狀態：已採納並實作（2026-11-16 使用者決定）；單元與整合測試通過，未在實機驗收

日期：2026-11-16（Asia/Taipei）

取代：[ADR 0009](0009-windows-shell-open-queue.md) 中「暫存曲庫只屬於當次外部佇列、開新資料夾時丟棄」「檔案總管佇列進行中時曲庫搜尋與點歌合併暫存曲庫」「整個外部佇列（即使全在曲庫）都不存 session」三段；[ADR 0054](0054-android-open-with.md) 的「The queue」中 `external_open::registry()` 一段與「What these tracks do not have」整節。

相關：[ADR 0037](0037-library-lists-and-album-pages.md)（列表佇列）、[ADR 0036](0036-now-playing-interactions.md)（換曲先備妥再切換、播放鍵保留佇列）

## 背景

- Windows（ADR 0009）從檔案總管開啟音檔時，不在曲庫的檔案進一個記憶體 SQLite（暫存曲庫），可查歌詞、候選、手動選歌詞、歌曲資訊、收藏、聆聽統計；但它只屬於當次佇列，開新資料夾就丟棄；佇列進行中曲庫搜尋與點歌會合併暫存曲庫（`merged_library_page`、`queue_for_merged_library_search`）。
- Android（ADR 0054）「開啟方式」的同類檔案只放在行程內的登錄表（`external_open::registry()`），沒有資料庫列：沒有歌詞、歌曲資訊、收藏、聆聽統計；曲庫搜尋不顯示它們。
- 兩平台行為不同，違反「共同功能不得區分平台」。

## 決定（共同規則）

1. 開啟資料夾內**不在主曲庫**的音檔，兩平台都進同一份臨時曲庫（`src-tauri/src/temporary_library.rs` 的 `TemporaryLibrary`）。這些曲目有與曲庫曲目相同的資料列，所以歌詞查詢／候選／手動選擇、歌曲資訊面板（可編輯，存檔後重讀進臨時曲庫）、收藏（把檔案路徑寫進「我的最愛」播放清單檔）、聆聽統計都可用，兩平台相同。全部只在記憶體，關閉播放器後消失，不寫進主曲庫。已在主曲庫的檔案照舊用主曲庫曲目。
2. 從主曲庫或播放清單建立的佇列只含主曲庫（ADR 0037：與列表顯示的列完全相同）。曲庫頁的搜尋、列表、定位、快速索引都不顯示臨時曲目；臨時曲目只出現在播放佇列頁與正在播放處。刪除 Windows 的合併路徑：`merged_library_page`、`queue_for_merged_library_search`、`LibraryQueueSearch`、`sort_track_summaries_sql`、`normalized_filesystem_path_key`，以及 `library_get_page`／`library_get_track_position`／`library_get_quick_index_for_tracks` 中的合併分支。
3. 臨時曲庫保存在 RAM 直到關閉播放器；開過的**每一個資料夾**都保留，切回舊資料夾不重建。聆聽統計、歌詞等跟著保留。
4. 重開同一資料夾：以純函式 `diff_folder` 比對資料夾內音檔的檔名、大小、修改時間。沒變的沿用（TrackId、標籤、歌詞、統計都保留）；大小或時間變了的沿用 TrackId、重讀標籤；新增的建立新曲目；刪除的從該資料夾的臨時曲庫與新佇列移除（資料列刪除對應，來源類型 `Other`，不保留「遺失」對應）。佇列照原規則：資料夾內格式表認得的音訊檔（隱藏檔除外，兩平台相同），自然檔名排序，從開啟的檔案開始。
5. 標籤讀取（兩平台相同）：開始播放的那首若是新的或改過的，播放前同步讀；其餘新的或改過的由背景執行緒 `moe-temporary-tags` 讀進臨時曲庫（讀到之前以檔名當曲名）。讀取器是該平台的曲庫同步讀取器（`track_details::read_track_record_metadata`）。Windows 原本播放前讀完整個資料夾，現在與 Android 相同。
6. 「目前佇列含臨時曲目」取代 Windows 的 `external_queue_active` 旗標（已刪除）：不另存旗標，而在寫入時由 `TemporaryLibrary::holds_any(佇列項目)` 判斷。它控制的行為只有一項：**含臨時曲目的佇列不寫 `playback_session`**，判斷放在唯一的寫入口 `persist_playback_checkpoint` 裡，兩平台一致、呼叫端無法繞過。後果：一個資料夾的檔案全在主曲庫時，它的佇列是普通佇列，會照常存成 session（以前 Windows 不存）。原本旗標控制的其他行為：曲庫合併（已刪除）、隨機排序讀統計的來源（現在一律依曲目所屬資料庫讀，不需旗標）。
7. 依 TrackId 找所屬曲庫的路由只有一處：`TemporaryLibrary::contains`／`database_for`／`path_of`／`summary(ies)`；`lib.rs` 的 `temporary_library(state)`（唯一知道服務位在哪個平台結構的地方）、`temporary_database_for_track`、`temporary_track_path`、`track_summaries_with_temporary`。歌詞（`lyrics_database_for_track`）、收藏（`favorite_track_locators`）、歌曲資訊（`track_details::track_source`／`track_path_raw`、存檔後重讀）、封面（`library_get_track_artwork`、Windows 系統媒體）、佇列頁與佇列快速索引、佇列排序、目前曲目重讀（`refresh_current_track`／`RefreshCurrentTrack`）、播放載入、統計都走它。

## 設計

### 資料結構

- 一個 `TemporaryLibrary` 內含：
  - 一個記憶體 SQLite（`Database::open_in_memory`，第一次開啟資料夾時才建立；與主曲庫相同 schema 與 ICU 排序）。**每個開過的資料夾是其中一個來源**（`add_library_root(MediaSourceKind::Other, 資料夾名, 資料夾路徑)`），以 `Database::apply_source_scan_shared`（與同步相同的單一交易，透過共用 handle）寫入該資料夾目前的檔案。
  - 資料夾索引（`Mutex<Index>`）：`folders: 資料夾路徑 → { root, files: 檔名 → KnownFile { stamp(大小, 修改時間), track_id, tags_read } }`、`tracks: TrackId → { 資料夾, 檔名, 路徑 }`、已登記的統計 runtime。
  - `open_gate: Mutex<()>`：串行化開啟資料夾。
- 「每個資料夾一份」是邏輯上的：每個資料夾一個來源與一份檔案索引，彼此獨立、全部保留；實體上共用一個記憶體 SQLite。理由：一個 SQLite 連線就有一份頁面快取與一組 ICU 排序器，每個資料夾一個資料庫會讓固定成本隨資料夾數成長；共用一個時路由只要查一次索引，統計 runtime 也只要登記一次。
- 擁有者：Windows 是 `WindowsPlaybackService.temporary`；Android 是播放 actor 的 `SharedService.temporary`（行程層級，Activity 重建也不消失），命令層經 `AndroidPlaybackService::temporary_library()` 取得同一個 `Arc`。

### 並行

- `Database` 內部以互斥鎖串行化自己的連線，所以 Android actor、命令層（歌詞、歌曲資訊、佇列頁…）與背景標籤執行緒可同時讀寫同一個臨時曲庫；Windows 的服務、命令與統計 worker 亦同。
- 資料夾索引的鎖只在短暫讀取／更新時持有，**持有時不呼叫資料庫**；資料庫呼叫時也不持有索引鎖，因此兩把鎖不會巢狀，無死鎖。佇列鎖（Windows `service.queue`）之內可以查 `holds_any`（只取索引鎖），臨時曲庫從不取佇列鎖。
- 開啟：Android 在命令層的 `spawn_blocking` 裡列資料夾、查主曲庫（`AppState` 的資料庫）、呼叫 `open_folder`，再把佇列交給 actor（`PlaybackAction::OpenExternal`）；actor 只讀臨時曲庫。Windows 在 `dispatch_external_audio_open` 的執行緒中做同樣的事。
- 背景標籤讀取寫入前確認該檔的大小／時間仍是排程時的值，資料夾被重開且檔案已變時跳過（由那次開啟重讀）。

### 統計

- Windows：`accounting_id_for` 對臨時曲目把 `AccountingTrack.temporary_database` 設為臨時曲庫的資料庫（並登記統計 runtime），既有統計 worker 依此分組寫入；結束時結束該 runtime。
- Android：`flush_statistics` 把檢查點分成主曲庫與臨時曲庫兩組，臨時的經 `TemporaryLibrary::record_playback_checkpoints` 寫入（第一次自動登記 runtime）。以前 Android 直接丟棄這些時間。
- 隨機排序與下一輪規劃（`set_queue_shuffle_with_latest_stats`、`prepare_queue_next_round`）一律傳入臨時曲庫資料庫，依曲目所屬資料庫讀統計；原 Windows 專用的 `set_queue_shuffle_with_mixed_stats` 已刪除。

### 記憶體估算（每首曲目，不設上限）

- 實測（2026-11-16，暫時的 player-db 測試，記憶體 SQLite 以 `PRAGMA page_count × page_size` 量，量完已移除）：完整標籤、路徑約 100 字元的曲目，資料列加索引約 **1.3–1.4 KB／首**（100 首 143 KB、1000 首 1.33 MB）；空 schema 約 230 KB（只建立一次）。
- 資料夾索引（Rust）：每首兩個路徑、一個檔名與雜湊表項目，依路徑長度約 0.3–0.5 KB（未實測，依結構大小推算）。
- 合計約 **1.7–1.9 KB／首**，1000 首約 2 MB。另有一次性的 SQLite 頁面快取與 ICU 排序器（未實測）。歌詞候選快取與手動選擇的歌詞文件只在使用者查過時才有，每首可多數 KB 到數十 KB。

## 平台本質限制

- 格式表：佇列收的副檔名是各平台曲庫可解碼的格式（`player_formats::is_windows_library_audio`／`is_android_library_audio`），這是解碼能力的差異，不是另訂規則。
- Android 從別 App 私有提供者或沒有「所有檔案存取權」時只能拿到複製到 `cache/external-open/` 的單檔（ADR 0054），這時佇列只有該檔（`folder_queue_files(..., list_siblings = false)`）；該複本資料夾也是臨時曲庫的一個資料夾。

## 後果

- 兩平台開啟資料夾的檔案能力相同；Android 新增歌詞、歌曲資訊、收藏與聆聽統計。
- 曲庫頁永遠只有主曲庫，點歌的佇列與列表相同（ADR 0037 不再有例外）。
- 開很多資料夾時記憶體依曲目數線性成長（上方估算），直到關閉播放器。
- 測試：`temporary_library::tests`（比對：不變／修改／新增／刪除、多資料夾共存、重開 TrackId 與統計保留、全在曲庫時不建臨時曲目）、`windows_library_integration_tests` 的 `the_library_list_and_its_queue_never_hold_temporary_tracks`、`opening_another_folder_keeps_the_first_and_reopening_reuses_its_tracks`、`a_queue_with_temporary_tracks_never_replaces_or_checkpoints_the_saved_session`、`explorer_queue_statistics_are_written_only_to_the_temporary_catalog`、`play_after_pause_keeps_the_file_manager_queue`；`android_playback::integration_tests` 的 `a_file_another_app_opened_plays_at_once_as_the_current_entry_of_its_folders_queue`、`a_file_the_service_refuses_leaves_the_playing_queue_and_keeps_the_temporary_library`、`listening_time_goes_to_the_database_that_holds_the_track`、`a_library_row_after_an_open_with_queue_builds_the_library_queue`、`play_after_pause_keeps_the_open_with_queue`。
- 未驗證：實機（Windows Release 與 Android）上的開啟、重開、歌詞與歌曲資訊、收藏寫入、背景標籤補齊後佇列頁更新。
