# 兩平台共用的資料夾掃描

狀態：已採納並實作（2026-11-16 使用者決定）；單元測試通過，未在實機驗收

日期：2026-11-16（Asia/Taipei）

相關：[ADR 0014](0014-android-all-files-access.md)（Android 實體路徑資料夾來源）、[ADR 0027](0027-library-build-profiling.md)（冷建庫與平行讀標籤）、[ADR 0040](0040-library-sync-and-local-lyrics-data.md)（旁檔只記位置）、[ADR 0062](0062-shared-temporary-library.md)（臨時曲庫的資料夾佇列）

## 背景

資料夾來源有兩份走訪程式：Windows `crates/player-platform-windows/src/windows.rs` 的 `scan_with_progress` 與 Android `plugins/tauri-plugin-media-index/src/fs_scan.rs` 的 `scan_directory`，旁檔配對幾乎是複製貼上，規則卻不同：

- Android 跳過點開頭的檔案與資料夾、含 `.nomedia` 的資料夾、儲存空間根目錄的 `Android/`；Windows 都不跳過。
- 讀不到檔案類型時，Windows 記一筆錯誤，Android 只把掃描標為不完整、不說是哪個檔案。
- Android 修改時間讀不到時靜默留空，Windows 記錯誤；1970 年以前的時間 Windows 記負值，Android 留空。
- Windows 有平行讀標籤、走訪進度與項目間取消；Android 的 `Adapter` 都沒有（只有走訪前後的取消檢查，進度只在結束時報一次）。
- Windows 根目錄本身在排除清單時回傳空的完整掃描；Android 只檢查子資料夾。
- 臨時曲庫的資料夾佇列（`temporary_library.rs`）又自己判斷一次「哪些檔案算音檔、哪些是隱藏檔」，兩平台都跳過點開頭的檔案，與 Windows 曲庫不同。

違反「共同功能不得區分平台」。

## 決定

1. 一份走訪：`player_core::folder_scan::scan_folder(root, root_path, excluded, platform, progress, cancellation) -> FolderScan { scan, sidecars }`。兩平台的資料夾來源都只呼叫它；平台呼叫端只做自己的來源種類檢查與根路徑解析（Windows 轉長路徑、SystemIndex 診斷；Android 檢查「所有檔案存取權」）。
2. 平台差異只經 `FolderScanPlatform` 注入，每一項是該平台規則的唯一一處：
   - `path_key`：路徑轉識別鍵（`windows_locator_key`／`unix_path_key`）。
   - `is_hidden`：什麼算隱藏。Android 是點開頭（`dot_names_are_hidden`，Unix 慣例）；Windows 不以名稱判斷（`nothing_is_hidden`），Windows 的隱藏是檔案屬性，掃描不讀它，所以 Windows 維持現行：點開頭照收、隱藏屬性的檔案也照收（使用者決定）。
   - `skips_subfolder`：平台永不列出的子資料夾。Android 是儲存空間根目錄（`/storage/emulated/<使用者>`、`/storage/<磁碟區>`）的 `Android/`（App 私有資料，`is_storage_volume_app_data`）；Windows 無。
   - `is_library_audio`：該平台曲庫可解碼的格式（`player-formats`，與 ADR 0062「平台本質限制」相同；收錄哪些副檔名不在本 ADR 範圍）。
   - 常數：`player_platform_windows::WINDOWS_FOLDER_SCAN`、`tauri_plugin_media_index::fs_scan::ANDROID_FOLDER_SCAN`。
3. 共同規則（兩平台相同）：
   - 含 `.nomedia` 的資料夾與其下全部跳過（使用者決定，兩平台都遵守）；使用者加入的根目錄本身不檢查（使用者明確選了它）。
   - 不跟隨符號連結（可能跑出根目錄或成環）。
   - 排除資料夾與其下全部跳過；根目錄本身被排除時是空的完整掃描（曲目在完整掃描後離開曲庫）。
   - 旁檔（`.lrc`／`.qrc`／`.ass`／`.srt`）與同資料夾、同檔名（不分大小寫）的音檔配對，每首只留排序最前者（ADR 0041）。
   - 進度以走訪的項目數回報（總數未知）；每個資料夾與每個項目之間檢查取消，取消時「不完整」並記一筆「filesystem scan cancelled」。
4. 錯誤處理統一一種：根目錄不存在、不是資料夾或讀不到 → `Unavailable`；其他讀不到的資料夾、項目、檔案類型、檔案資訊、修改時間（或超出範圍）→ **記一筆附該路徑識別鍵的錯誤**，並把掃描標為 `Incomplete`。理由：同步摘要（設定「管理音樂來源」的 `SourceSyncError`）只顯示錯誤清單；只標不完整時來源每次都停在「不完整」，遺失檔案永遠不會隱藏、刪掉的歌也不會移除，使用者卻看不到是哪個檔案造成的。記錯誤能讓使用者知道問題在哪，而 `Incomplete` 保證那次掃描不刪任何對應，兩者並用。時間換算共用 `system_time_utc_ms`（1970 年以前為負值）。
5. Android 的 `Adapter` 實作 `scan_with_progress`（傳入進度與取消）與 `parallel_metadata_reader`（`MediaIndex<R>` 實作 `MetadataReader`，讀標籤不保留狀態），與 Windows 一樣以 `METADATA_READ_THREADS` 條執行緒平行讀標籤。旁檔改存在 `Adapter` 裡，不再用行程層級的靜態變數。
6. 臨時曲庫的資料夾佇列用同一份判斷，原則是「同一個資料夾在曲庫與臨時佇列看到的檔案一致」：
   - 檔案：`FolderScanPlatform::lists_audio_file`（該平台格式表＋隱藏檔慣例）。Windows 的佇列因此開始包含點開頭的音檔（與 Windows 曲庫一致）。
   - 資料夾：`FolderScanPlatform::lists_folder` 檢查資料夾本身與每一層上層：含 `.nomedia`、名稱隱藏或是平台不列出的子資料夾時，曲庫走訪不會列出這個資料夾的檔案，佇列也不列出其他檔案，只有使用者開啟的那首（使用者明確選的檔案一律播放，與「選的檔案不論副檔名都在佇列」相同）。
   - 排除資料夾不套用到佇列：排除是「不要放進曲庫」的曲庫設定，而臨時曲庫本來就是收曲庫以外的檔案；`.nomedia` 與隱藏檔則是「這裡不是媒體」的標記，所以套用。
   - 平台選擇在 `temporary_library::folder_scan_platform()`（唯一依平台選常數之處）。

## 平台本質限制

- 隱藏檔的定義：Unix／Android 以點開頭，Windows 以檔案屬性（掃描不讀）。
- `Android/` 是 Android 儲存空間的 App 私有資料樹，Windows 沒有對應物。
- 識別鍵格式（Windows UTF-16 碼元、Unix 位元組）與可解碼格式本來就依平台。

## 後果

- Windows 曲庫開始跳過含 `.nomedia` 的資料夾（以前會收）；下一次完整掃描後，這些曲目依遺失規則隱藏（ADR 0033）。
- Android 掃描在同步橫幅顯示走訪進度、可在項目之間取消、平行讀標籤；讀不到檔案類型或修改時間時會在同步摘要看到錯誤。
- Android 根目錄本身在排除清單時，該來源成為空的完整掃描（與 Windows 相同）。
- 一個資料夾或上層含 `.nomedia` 時，從那裡開啟檔案只播那一首。
- 未合併：播放清單來源的逐檔檢查（Windows `scan_playlist_paths`、Android `fs_scan::scan_paths`）仍是兩份，規則有差異（例如 Windows 檢查排除資料夾與長路徑後備）。
- 未驗證：實機（Windows Release、Android）上的同步結果、Android 平行讀標籤的效能與 JNI 後備讀取在多執行緒下的表現。
- 測試：`player_core::folder_scan::tests`（`.nomedia`、兩種隱藏慣例、`Android/` 根目錄、排除、旁檔配對、根目錄不可用與子資料夾錯誤回報、取消、1970 年前時間）、`temporary_library::tests` 的 `the_queue_is_the_folders_audio_files_in_natural_name_order`（兩種平台規則）、`the_queue_lists_what_the_library_walk_of_the_folder_lists`、`a_folder_the_library_walk_skips_for_nomedia_queues_only_the_chosen_file`；`fs_scan::tests`（只在 Unix 主機執行）。
