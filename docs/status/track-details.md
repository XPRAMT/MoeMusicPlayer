# 現況：歌曲資訊面板

本文件是此領域「目前狀態」的快照，不是日誌；維護規則同根目錄 `AGENTS.md`「本文件維護規則」：就地改寫既有條目、不寫日期／量測數字／除錯經過，設計細節放 `docs/adr/`。

### 歌曲資訊面板（ADR 0013）

面板：播放頁頂欄資訊按鈕開啟 `TrackDetailsDialog`（portal 掛到 `.app-shell`）。欄位暫存，「儲存」（或 Ctrl+S）才經 `track_details_save` 寫檔（`crates/player-tags`：同目錄 `.moetmp-<檔名>` 暫存→寫入→重讀驗證→rename；Windows rename 前把暫存檔的建立時間設回原檔的（`replace_original`，盡力而為、失敗只記錄），mtime 照常更新；MP3 一律 ID3v2.4（暫存檔先去掉 ID3v2 標籤之後、第一個音框之前的零填充 `trim_zero_padding_after_id3v2`：lofty 讀檔靠副檔名、寫入靠內容判斷格式，有這段填充會寫入失敗；測試 `tests/mp3_padding.rs`）；歌詞一律寫內嵌、不建 `.lrc`）；歌詞欄有改（`lyricsChanged`）時同一次儲存把手動列設為內嵌參照（`link_embedded_lyrics`）。本次面板以非 0 延遲「導入使用中歌詞」後，下一次寫入歌詞的儲存把該曲延遲歸零（之後編輯過也一樣；「清空」或延遲 0 再匯入則取消，`nextBakedDelayState`，見 ADR 0013）。位元率全 App 只有一套 `formatBitrateKbps`（`track-details-format.js`）。修改／建立時間以本機時區顯示到秒，只有後端 `timesAbsolute` 為 false（FAT／exFAT、SD 卡／USB、content://、未知）時才加 `(UTC+8)` 類時區；判斷在 `player_tags::file_times`（見 ADR 0013「時間顯示」）。 歌詞區塊上方「轉為 LRC」：`lyrics_convert_text`（`lyrics_service::convert_lyrics_text`，以 `detect_lyric_format`／`parse_any_lyrics` 依內容判斷）讀出 SRT／ASS／yrc／明文 QRC，前端 `lyricsConversion`→`lyricsToText` 寫回增強型 LRC：逐字時間為 `<mm:ss.xx>`、只有行時間的字幕行保留結束時間為 `[start]<start>text<end>`、譯文／羅馬拼音為同時間戳的後續行；已是 LRC、純文字、加密 QRC 或讀不出時間軸時不改內容、只顯示提示；只改欄位，儲存才寫檔，可用 ↺ 還原。Windows 與 Android 共用。TTML 不支援（專案沒有 TTML 解析器）。

封面：`player_tags::cover` 的 `plan_cover`／`prepare_cover`（各容器相同）：一律 JPG，真的有透明像素時改 PNG；「儲存時：…」由 `track_details_cover_plan` 顯示同一份計畫。「預覽」是一般動作按鈕（不是開關，使用者定案）：每按一次就依當下的 JPG 品質／縮放／短邊處理一次暫存封面（沒有暫存時處理內嵌封面；`track_details_cover_preview`→`player_tags::preview_cover`，與儲存同一段程式），預覽框改顯示處理後的圖、資訊列顯示原始→處理後；處理中按鈕停用。之後不會自動重新處理：改任何封面選項、選擇／貼上／移除封面、全部還原、儲存成功、重新載入或關閉面板都會清掉這次預覽（回到原圖與原本資訊列），要看新設定就再按一次。只是顯示，不改儲存內容。封面區以容器查詢分寬窄兩種排版（窄版按鈕三列兩欄、選項移到封面下方，門檻見 ADR 0013）。複製→貼上保留原檔（`src/lib/cover-clipboard.js`）。Android 剪貼簿讀寫都走原生 ClipboardManager（`track_details_clipboard_has_image`／`track_details_read_clipboard_image`／`track_details_copy_cover`），WebView 的 clipboard API 不可用。

儲存後：`reloadAfterTrackDetailsSaved(trackId)` 只重讀這個檔案的標籤（`Database::refresh_track_metadata`），只清該專輯的封面選擇（`album-artwork-invalidated`），再 `playback_refresh_current_track` 並廣播 `current-track-refreshed`；不跑整個曲庫同步。Android 通知欄不跟著更新（下次切歌才更新）。

平台：Android 曲目為實體路徑（ADR 0014），讀寫與 Windows 相同；「在資料夾中開啟」為 `track_details_reveal`（不可加 FLAG_GRANT_READ_URI_PERMISSION）。SMB 曲目的時間取自伺服器 `stat`，寫回時保留原建立時間。遠端曲目的讀取與儲存見「遠端來源」。
