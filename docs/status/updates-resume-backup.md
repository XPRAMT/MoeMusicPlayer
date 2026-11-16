# 現況：更新、接續播放與備份

本文件是此領域「目前狀態」的快照，不是日誌；維護規則同根目錄 `AGENTS.md`「本文件維護規則」：就地改寫既有條目、不寫日期／量測數字／除錯經過，設計細節放 `docs/adr/`。

### 更新、接續播放與備份

自動更新（ADR 0022 版本辨識、ADR 0021 Windows 安裝、ADR 0015 Android）：只用版本號辨識（版本＝建置日期 `src-tauri/build-version.txt`，Release tag `v<版本>`）；Release 只放 `moemusicplayer-windows-x86_64.zip` 與 `moemusicplayer-android-arm64.apk`，沒有 JSON 清單、沒有單獨的更新器 exe，完整性靠 GitHub 資產 SHA-256 digest（沒有 digest 就不自動更新）。`UpdateCenter`：「忽略」（`ignoredUpdateVersion`）、「自動安裝」、「自動安裝並重啟」。Windows `install_in_place` 改名替換，只留一份 `.moemusicplayer.previous.<id>.bak`。發布流程見 `docs/RELEASE.md`。端到端更新要等有更新的 Release 才能驗證。

接續播放（ADR 0064，重啟不得改變使用者的狀態）：`settings.json` 的 `resumePlayback`（預設 false），兩平台共用 `src-tauri/src/resume_record.rs`：播放／暫停真的改變時立刻記錄（寫入執行緒 `moe-resume-record`；Windows 由引擎狀態監聽 `engine_state`、Android 由播放 actor `report_resume_state` 提供，狀態對應 `windows_activity`／`android_activity`），佇列播完記為不在播放，位置更新不寫（位置在 `persist_playback_checkpoint`）。目前佇列含臨時曲目（ADR 0062）時記為不在播放，重啟後還原的較早曲庫佇列不會突然播放。啟動時 `take_startup_resume` 讀一次，還原後要接續就播放，沒能播放就記為不在播放（`restore_outcome`）。正常關閉與更新重啟 `seal` 記錄並等寫入完成（更新中止 `unseal`），所以它們自己的暫停不算；強制結束、當機、被系統殺掉同樣依記錄續播或維持暫停；建置腳本強制結束舊程序但不先暫停。Release 與裝置實測待確認。未解決：Windows 有兩次 `build:all` 重啟後，播放位置沒有還原成重啟前暫停的位置（播放狀態、曲目與模式都正確）；手動強制重啟（含播放後暫停再跳轉）重現不出來，原因未查明。

備份匯出／匯入（ADR 0024，設定 → 關於 → 備份與還原）：勾選面板（`AboutPage.svelte`、`src/lib/backup-export.js`）匯出只含勾選項目的 zip；帳號只以備份密碼封存（`remote-accounts.sealed`），任何項目都不得含明文密碼；不含封面與背景圖。匯入只替換給的部分，先放 `import-pending`，下次啟動、開設定與資料庫之前才換入（舊檔移到 `before-import`）。測試 `src-tauri/src/backup.rs`。Release 實機與手機實測待確認。
