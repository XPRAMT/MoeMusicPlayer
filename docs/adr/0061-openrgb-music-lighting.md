# OpenRGB 音樂燈效（以頻帶驅動 RGB 裝置）研究

狀態：已採納方案 B（2026-11-12 使用者決定）；後端、IPC 與設定介面已實作，實機寫入待驗證。「燈效怎麼畫」與顏色模式（含 `gradient`）已由 [ADR 0066](0066-openrgb-lighting-effects.md) 取代，本文件這兩部分只是當時的紀錄

日期：2026-11-12（Asia/Taipei）

相關：[ADR 0056](0056-real-time-visualizer.md)（即時視覺效果、48 頻帶分析）、[ADR 0057](0057-automatic-accent-colour.md)（自動主色）、[ADR 0020](0020-wasapi-exclusive-and-dop.md)（WASAPI 獨佔）

> **實測**：指 2026-11-12 以唯讀探針（只送「協定版本、用戶端名稱、裝置數、裝置資料」四種請求，不改任何燈光）連本機 OpenRGB（`C:\APP\@develop\openrgb`，使用者的分支）得到的結果。**未驗證**：沒有實際送過顏色。

## 1. 目標

播放時把 `crates/player-visualizer` 的 48 頻帶即時送到 OpenRGB 管理的 RGB 裝置（鍵盤、主機板 ARGB、燈條、顯示卡、燈泡），讓燈光跟著音樂動。

## 2. OpenRGB SDK 事實

- **協定**：TCP，預設埠 6742，伺服器綁 `0.0.0.0`（區網其他機器、Android 也連得到）。每個封包 16 位元組標頭：`"ORGB"`、`dev_idx u32`、`packet_id u32`、`size u32`，全部小端序。規格：OpenRGB 原始碼 `Documentation/OpenRGBSDK.md`。實測伺服器協定版本 5，整個握手＋讀 5 台裝置 6.4 ms。
- **用到的封包**：40 協定版本、50 用戶端名稱、0 裝置數、1 裝置資料（名稱、模式、區域、矩陣圖、LED 數）、1100 `SetCustomMode`（切到 Direct）、1050 `UpdateLEDs`（`data_size u32`、`num_colors u16`、`RGBColor[]`；`RGBColor = R | G<<8 | B<<16`）、1101 `UpdateMode`（還原原本模式）、100 裝置清單變更通知。
- **伺服器會合併更新（硬性事實，有利）**：`RGBController::UpdateLEDs()` 只設旗標，由每台裝置自己的執行緒送出最新一幀（`RGBController.cpp` `DeviceCallThreadFunction`）。慢的裝置（例如 Wi‑Fi 燈泡）只會跳幀，不會累積延遲，所以用戶端可以固定頻率送（目前每秒 30 幀，`LIGHT_FRAME_INTERVAL`，見 ADR 0066）。
- **授權（硬性限制）**：OpenRGB 本身 GPL-2.0；現成 Rust 用戶端 `openrgb`（0.1.2）與 `openrgb2`（0.4.1）都是 **GPL-2.0**（crates.io），依本專案授權規則不能用。必須依公開協定文件自己寫用戶端，不得參考或複製 OpenRGB 的 GPL 原始碼；只透過網路協定溝通，不連結 OpenRGB，授權不受影響。

## 3. 使用者目前的裝置（實測）

| # | 裝置 | 型態 | LED | 目前模式 | 備註 |
|---|---|---|---|---|---|
| 0 | Gigabyte RTX 5070 Ti | 單點 | 1 | Direct | |
| 1 | Akko 5108B 2.4G 鍵盤 | 矩陣 21×6 | 126 | DIRECT | 見下 |
| 2 | ASUS B550-F 主機板 | 線性 | 5＋20（ARGB） | Direct | |
| 3 | ESP32（E1.31） | 線性 | 12 | Direct | |
| 4 | Philips Wiz 燈泡 | 單點 | 1 | Direct | Wi‑Fi，更新率低 |

**Akko 鍵盤**（使用者分支 `Controllers/AkkoKeyboardController`）：DIRECT 模式只能整片一個顏色（`SetDirectColor(RGBColor)`），不能逐鍵；Music Down／Left／Vertical 模式下，送進來的 21×6 矩陣會被換算成「每欄亮幾格（0–6）」交給鍵盤硬體自己畫柱狀圖（`DeviceUpdateLEDs`），顏色由鍵盤決定；`SetCustomMode()` 是空函式（不會切到 Direct）。也就是說，對它送「頻譜柱狀矩陣」在 Music 模式下會直接變成硬體頻譜。

## 4. 方案比較

### A. 不寫程式：OpenRGB 內建的 Effects 外掛

使用者已安裝 `OpenRGBEffectsPlugin`，它有音訊效果，自己抓 Windows 系統輸出（loopback）。
- 優點：零開發。
- 缺點：抓的是系統混音後的聲音——播放器開 **WASAPI 獨佔**（`outputExclusive`）時聲音繞過混音器，外掛抓不到；**Android 播放完全無效**；頻帶、靈敏度、平滑、主色與播放器的視覺效果不一致。

### B. 播放器直接送（建議）

在 Rust 共用核心新增 OpenRGB 用戶端與「燈效」產生器，由現有視覺效果發送執行緒（`src-tauri/src/visualizer.rs`，60 fps）每幀算出分析結果，交給獨立的燈效執行緒依燈光自己的幀時鐘（`LIGHT_FRAME_INTERVAL`）算出各裝置顏色並送出。
- Windows 與 Android 同一份程式（Android 連區網內 PC 的 OpenRGB）；獨佔模式、DSD 都不受影響，因為分析的是播放器自己的 PCM。
- 共用現有設定：頻帶、靈敏度、平滑時間常數、自動主色（ADR 0057），不另訂一套。
- 需要改的既有規則：目前分析只在播放頁視覺效果開著時運作（`set_visualizer_active`）；燈效開啟時要讓分析在背景也運作（視窗縮小、在曲庫頁時燈仍要動）。
- 網路斷線、OpenRGB 沒開：不得影響播放（比照遠端來源規則），背景重連用共享重試規則。

### C. 播放器只送頻帶給 OpenRGB 外掛

寫一個 OpenRGB 外掛接收播放器的頻帶。外掛要連結 OpenRGB（GPL），等於產生 GPL 程式碼且要用 C++/Qt 另外維護，**不建議**。

## 5. 方案 B 的燈效對應（草案，待決策）

不為個別裝置訂規則，只依 OpenRGB 回報的區域型態決定畫法：

| 區域型態 | 畫法 |
|---|---|
| 單點（1 LED） | 整體響度＋低頻衝擊決定亮度，顏色＝主色（或依頻譜重心變色） |
| 線性（N LED） | 48 頻帶依對數重新取樣到 N 顆，亮度＝該段音量 |
| 矩陣（W×H） | 每欄一段頻帶，柱高＝音量（迷你頻譜）；Akko 在 Music 模式下自動變成硬體頻譜，不需特別處理 |

模式處理：開始時記下每台的原本模式，對目前模式不支援逐顆顏色（模式旗標沒有 `MODE_FLAG_HAS_PER_LED_COLOR`）的裝置送 `SetCustomMode`；停止燈效（或結束 App）時，只對模式真的被切換過的裝置以 `UpdateMode` 還原原本模式（見第 8 節）。

## 6. 使用者決定（2026-11-12）

1. 採用方案 B（播放器直接送，Windows／Android 共用 Rust 實作）。
2. 暫停、停止、關閉燈效或結束 App：約 0.5 秒漸暗，再還原開始前的狀態（2026-11-13 補充：只有模式真的被切換過才送 `UpdateMode`，避免驅動重新初始化）；恢復播放時再切回燈效。
3. 裝置：設定頁逐台勾選，新發現的裝置預設勾選；以裝置名稱＋位置（`location`）辨識，不用 OpenRGB 的索引（重掃後可能改變）。
4. 不偵測與 Effects 外掛的衝突；設定頁一行說明「請先在 Effects 外掛停用該裝置的效果」。

## 7. 未驗證

- 實際送顏色的延遲與各裝置可達幀率（尤其 Akko 2.4G 與 Wiz 燈泡）。
- Akko 在 Music 模式下由 SDK 送矩陣的實際效果。
- Android 經 Wi‑Fi 連 PC 的延遲與耗電。

## 8. 實作重點

- **用戶端**：`crates/player-openrgb`（授權 PolyForm Noncommercial）只依 `OpenRGBSDK.md` 寫成，std TCP、無 async；握手取 min(5, 伺服器) 版本（伺服器不回版本請求就當協定 0）。協定 v0／v1／v3／v4／v5 的欄位差異（vendor、亮度欄、區段、區域旗標、LED 別名與控制器旗標）都依版本解析；任何長度不符、截斷或超大數量都回錯誤不 panic（手工位元組向量測試）。`data_size` 含自己 4 位元組：實測本機 5 台裝置以此解析剛好讀完，`UpdateLEDs`／`UpdateMode` 依同樣慣例送。`MODE_FLAG_HAS_PER_LED_COLOR`＝bit 5（0x20），與實測各 Direct 模式的旗標一致。
- **燈效設定獨立**（使用者 2026-11-12 改定，取代 §1／§4B「共用播放頁的靈敏度、平滑」）：`openrgb.effect` 有自己的 `colorMode`（`accent`／`gradient`／`rainbow`）、`brightnessPercent`、`sensitivityPercent`、`smoothingPercent`、`floorPercent`（安靜時的主色底光；已移除，改為所有燈效共用的固定最暗亮度，見 ADR 0066 D4／D5）；靈敏度預設 100 %（播放頁特效的聲音靈敏度已移除、固定 100 %，使用者決定；燈效保留自己的滑桿），平滑預設等於播放頁特效的預設，平滑演算法仍是前端的同一份（`player-visualizer` `follower.rs`，共用向量）。
- **只依區域型態畫**：單點（或 1 顆的區域）＝平均響度＋低頻衝擊；線性與未知型態＝依頻帶位置平均重新取樣（LED 比頻帶多時在頻帶中心之間線性內插）；有矩陣圖的矩陣＝每欄一段頻帶、柱高＝音量×列數，最上面那格依小數部分部分點亮，只點矩陣圖有 LED 的格子；沒有矩陣圖的矩陣當線性。裝置的 LED 依區域順序連續排列，`UpdateLEDs` 一律送裝置的 LED 總數。
- **還原**：開始時重讀該台資料，記下作用中模式（所有欄位）與目前顏色；目前模式沒有逐顆顏色旗標才送 `SetCustomMode`。送 `SetCustomMode` 後再重讀一次，作用中模式真的變了才算「切過模式」（有的驅動 `SetCustomMode` 是空函式，例如 Akko）。結束時只對切過模式的裝置送 `UpdateMode` 原本模式（有的驅動每次切模式都整個重新初始化，例如 Akko 切到 Music 模式後約 1–2 秒不動）；原本是逐顆顏色模式再送回原本顏色（不論是否切過）；兩者皆否的裝置什麼都不送，停在淡出最後的暗幀（不支援逐顆顏色的模式不送顏色，例如 Akko 的 Music 模式送顏色會被換算成柱狀）。所有裝置同一條規則。
- **執行緒與鎖**：一個 `moe-openrgb` 執行緒持有連線；所有輸入（含音訊執行緒呼叫的 `set_playing`）只在短暫鎖內寫入並喚醒它，網路 I/O 一律在鎖外。新幀只保留最新一格；燈效依時間平滑，所以掉幀不影響速度。有裝置在驅動中（亮著、淡入或淡出）就依燈光自己的幀時鐘（`LIGHT_FRAME_INTERVAL`，使用者指定每秒 30 幀）送出，不論有沒有新幀；沒有裝置在驅動時完全休眠（沒有輪詢）。
- **播放狀態的來源**：Windows 引擎只有一個 state listener，改由 `engine_state.rs` 分送給原生歌詞與燈效；Android 用播放 actor 本來就有的「是否播放」回呼。兩邊都只呼叫同一個 `openrgb::set_playing`，燈效本身沒有平台分支。
- **重連**：第一次連線立即嘗試；失敗或斷線後依共享重試規則，觸發只有「開始播放」（`resume`）與「存設定／`openrgb_reconnect`」（`settingChanged`），每個觸發一次，不另設計時器。
