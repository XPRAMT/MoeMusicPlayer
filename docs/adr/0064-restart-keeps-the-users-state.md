# 重啟不得改變使用者的狀態（接續播放記錄）

狀態：已採納並實作（2026-11-16 使用者決定）；單元與 Windows 整合測試通過，Android 交叉編譯通過，未在實機驗收

日期：2026-11-16（Asia/Taipei）

相關：[ADR 0062](0062-shared-temporary-library.md)（臨時曲庫、含臨時曲目的佇列不存 session）、[ADR 0036](0036-now-playing-interactions.md)（`counts_as_playing`、跳到結尾）、[ADR 0020](0020-wasapi-exclusive-and-dop.md)／[ADR 0047](0047-usb-exclusive-output.md)（佇列播完釋放裝置）

## 背景

- `settings.json` 的 `resumePlayback` 記錄「上次結束時是否在播放」，下次啟動還原 session 後依它決定是否播放。
- Windows 只在正常關閉與更新重啟時寫入「播放中」，被強制結束、當機都不續播；建置腳本刻意強制結束，靠這點避免建置後自動播放。Android 播放 actor 則是狀態一變就寫，被系統殺掉也續播。兩平台不同，違反「共同功能不得區分平台」。

## 決定

**唯一原則：重啟不得改變使用者的狀態。** 重啟前在播放，重啟後從同一首、同一位置繼續播放；重啟前暫停，重啟後維持暫停。適用於正常關閉、更新、當機、被系統或腳本強制結束。

1. 兩平台都在播放／暫停真的改變時立刻記錄（以 Android 為準），共用 `src-tauri/src/resume_record.rs`：
   - 純函式 `recorded_value(playing, queue_holds_temporary) = playing && !queue_holds_temporary`；`RecordState` 保存最後的輸入與最後寫出的值，只有值改變時才寫。
   - 輸入：引擎狀態（對應到共用詞彙 `Activity`：`Playing`／`NotPlaying`／`Unchanged`）、佇列播完（`queue_ended`）、目前佇列是否含臨時曲目（`queue`，由唯一的 session 寫入口 `persist_playback_checkpoint` 每次呼叫時提供）。
   - 位置更新不寫 `settings.json`；位置在資料庫（`persist_playback_checkpoint`，播放中約每 5 秒，暫停、停止、跳轉、換曲時立即）。
2. 引擎狀態對應（兩個引擎狀態名稱不同，語意相同）：
   - 在播放：Windows `Playing`；Android `playing`、`buffering`（有播放意圖、正在填緩衝，ADR 0036）。
   - 不在播放：Windows `Paused`、`Stopped`、`Error`；Android `paused`、`stopped`、`error`、`ready`（Android 的 `ready` 是「有項目但播放意圖關閉」，即暫停中）。
   - 不改變：啟動中、尚無曲目、載入中、Windows 的 `Ready`（已載入、尚未要求播放，每次開始播放都會經過）、兩邊的 `ended`（也出現在兩首之間）。整個佇列播完由 `queue_ended` 記為不在播放（Windows `release_output_at_queue_end`／`begin_ended_walk` 沒有佇列時，Android `signal_queue_ended`），與釋放裝置同一時機。
3. 啟動：記錄只在啟動時讀一次（`take_startup_resume`）。還原 session 後要接續就播放；要接續卻沒能播放（沒有 session、目前曲目載入失敗）時記為不在播放（`restore_outcome`），因為使用者看到的就是暫停。Windows 只開頻譜的啟動不還原、不改記錄，之後變成一般工作階段時才還原（同一個一次性的值）。
4. 寫入在獨立執行緒 `moe-resume-record`（Windows 引擎的狀態監聽在音訊 worker 上，不能阻塞），連續的變化合併成最新值。正常關閉與更新重啟先 `seal` 記錄並等寫入完成，之後自己做的暫停不算使用者的改變；更新中止時 `unseal`。舊的「關閉時才寫入播放中」「更新時先寫入再暫停、中止時改回」已刪除，由即時記錄涵蓋。
5. 建置腳本（`scripts/build-all.ps1` 的 `Restart-Windows`）不先暫停、不改狀態；仍強制結束舊程序（不依賴舊程序配合，正常關閉可能因曲庫工作進行中被取消），重啟後依記錄還原：原本在播就接著播。

### 臨時佇列的例外（使用者決定維持現狀）

- 臨時曲庫（ADR 0062）不保存、關閉就清除；含臨時曲目的佇列不寫 session，所以重啟後回到最後一次保存的曲庫佇列，而不是使用者剛才在聽的資料夾。
- **決定：目前佇列含臨時曲目時，記錄一律為「不在播放」；回到曲庫佇列時立即依實際狀態更新。**
- 理由：重啟後還原的是另一個、較早的曲庫佇列。若記錄沿用播放中，重啟會突然從那個佇列的舊位置播出與剛才無關的曲目；記為不在播放時，重啟後該佇列停在原位置等使用者操作，不會突然出聲。考慮過的另一做法「記錄維持最後一次可還原 session 當時的狀態」：使用者通常是在播放曲庫時打開資料夾，那時的狀態幾乎都是播放中，結果同樣會突然播放不相干的曲目，所以不採用。

## 後果

- 被強制結束、當機、被 Android 系統殺掉都和正常關閉一樣續播或維持暫停；建置後原本在播就接著播。
- 強制結束時的位置精度：播放中最多落後一個 checkpoint 間隔（約 5 秒；Windows 由前端輪詢 `playback_get_snapshot` 觸發，視窗輪詢變慢時可能更久）；暫停、停止、跳轉後是精確位置。記錄本身在變化後由寫入執行緒立即寫出，強制結束只可能遺失變化後極短時間內尚未寫出的那一次。
- 每次播放／暫停各寫一次 `settings.json`；一首接一首自然播放、跳轉與位置更新不寫。
- 前端暫時暫停（例如遠端曲目存標籤時 `holdPlaybackForRemoteSave` 先暫停、存完再播）是真的暫停，會寫兩次；這期間被強制結束，重啟後維持暫停。
- 測試：`resume_record::tests`（規則、播放／暫停各寫一次、中間狀態與位置不寫、臨時佇列、佇列播完、seal、啟動結果、兩引擎共用詞彙、寫入執行緒落盤）、`a_killed_player_resumes_when_it_was_playing_and_stays_paused_when_it_was_paused`（Windows 以假後端模擬強制結束後重啟）、`android_playback::integration_tests` 的 `a_seek_buffering_snapshot_keeps_playing_without_flipping_resume_or_counting_time`。
- 未驗證：Windows Release 與 Android 實機上強制結束、更新重啟、建置腳本重啟後的實際續播。
