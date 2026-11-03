# 頻譜圖視窗

Status: 已採納

## Context

頻譜圖視窗（含 A/B 比較、配色、計算方式）原本只記在 AGENTS.md 與 ADR 0013 的片段。此 ADR 記錄其目前設計。

## 目前設計

頻譜圖：獨立 Tauri 視窗（label `spectrogram`，`?view=spectrogram&track=` 掛 `SpectrogramView`，重複開啟以 `spectrogram-track` 換曲；Android 為全螢幕頁）。可開啟 A／B 任意音訊檔（`spectrogram_pick_file`／`spectrogram_render_file`）或拖放；A/B 比較有並排、疊加（切換、空白鍵、B 透明度、差異圖）與分割線，共用座標軸與設定、縮放平移同步（觸控 `pinchView`），比較偏好存 `settings.json` 的 `uiPreferences.spectrogramCompare`（正規化在 `src/lib/spectrogram-compare.js`）。色階條在右側（直版視窗改在下方，`portrait`）；配色 Spek（依 Spek 原始碼核對色階後重新實作 `spek_color`，不複製其 GPL 程式碼）／Fire／Magma／Inferno／Viridis／灰階；計算對齊 Spek（像素欄為多個不重疊 FFT 的 dB 平均、`20·log10(|X|/N)`、預設 FFT 4096，截止提示門檻 −112 dB）；色階上限固定 0 dB（舊 `dbCeiling` 忽略），下限可調；頻率軸線性到取樣率一半；聲道預設左聲道。設定存 `settings.json` 的 `uiPreferences.spectrogram`（正規化在 `src/lib/spectrogram-settings.js`；視窗開啟時先讀再算圖，命令 `settings_get_ui_preferences`／`settings_set_ui_preferences`）。工具列依實際寬度換行，預設只顯示第一行，▼／▲ 展開後續行（按鈕 grid 置中、左右內距 0），收合項目設為 inert，縮放與比較模式增減控件時重新量測；雙擊圖面或按 0 重置縮放。DSF 與 WVDSD 以 `player-tags` 的 `dsd_input`（`DsdPcmReader`）固定轉 352.8 kHz、0 dB 增益後分析（只支援 ≤ 2 聲道、44.1 kHz 系列；DFF 不支援）；Opus 以 `OpusReader`（Android 不支援 Opus 頻譜）。Release GUI 驗收待做。

資訊列與格式（D 補充）：`SpectrogramDto` 除分析用的 `sampleRate` 外另帶來源格式 `codec`、`sourceSampleRateHz`、`bitDepth`（僅來源位元深度，有損與混合有損 WavPack 沒有）、`bitrateBps`，與頻譜算圖在同一個可讀路徑（`with_readable`／遠端暫存檔）用 `player_tags::read_source_format`（`read_track_metadata`）取得；讀不到時全為空且不影響算圖；Windows 與 Android 同一份程式。資訊列顯示播放頁頂列的同一格式字串，不再顯示分析取樣率；有 B 時 A、B 各佔一半，沒有 B 時 A 佔滿整列，整塊包在循環跑馬燈（固定 20 px/s；接回開頭的間隔是一個全形字元寬＝該段文字的字級 1em，2026-11-04 起；無停頓）內，截止頻率提示改為「約 {0} kHz 以上幾乎無能量」。
