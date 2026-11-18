# OpenRGB 燈效：具名燈效、虛擬畫布、節拍與鼓點事件、人聲估計與次要顏色

狀態：已採納（2026-11-18 使用者決定；表演燈效與介面調整 2026-11-19 使用者決定）；五種燈效、人聲估計、鼓點事件、設定與即時調整入口已實作（名稱與實作偏差見 §3），實機燈光全部未驗證

日期：2026-11-18（Asia/Taipei）

相關：[ADR 0061](0061-openrgb-music-lighting.md)（OpenRGB 用戶端、連線、還原與執行緒；本文件只取代其中「燈效怎麼畫」與顏色模式的部分）、[ADR 0056](0056-real-time-visualizer.md)（48 頻帶分析）、[ADR 0057](0057-automatic-accent-colour.md)（自動主色）

## 1. 問題與目標

ADR 0061 的燈效只有一種：每顆 LED 的亮度＝對應頻帶的音量。它沒有移動、沒有節拍偵測，燈光只會原地忽明忽暗。

目標：讓 OpenRGB 燈光豐富、流動，並表現音樂的律動。

## 2. 決定

### D1 可選的具名燈效

設定新增「燈效」選項：

| 燈效 | 行為 |
|---|---|
| 表演 | 柔光跟著人聲的音高沿燈條移動、亮度跟著歌聲大小；大鼓與小鼓在隨機位置打亮一塊；高頻帶來細碎閃爍；底下是一道很暗、很慢的流光（D8） |
| 流光 | 顏色沿燈條流動，音樂越大聲流得越快；節拍時整條變亮 |
| 脈衝 | 每個節拍事件從中央向兩端發出一道光波，光波逐漸淡出 |
| 流星 | 低頻發射一顆帶尾巴的流星；高頻觸發小閃光 |
| 頻譜 | ADR 0061 現有的畫法，原樣保留 |

- **介面只顯示「表演」與「頻譜」**（2026-11-19 使用者決定）：流光、脈衝、流星從設定頁隱藏，程式保留；設定檔裡存的是隱藏燈效時照常繪製，設定頁不顯示任何選中項並附說明。預設燈效為表演。

### D2 虛擬畫布規則

每個區域在一張與自己同尺寸的畫布上繪製：線性＝N×1、矩陣＝W×H、單點＝1×1。每種燈效都以二維定義，燈條與單點只是其中的特例：

| 燈效 | 矩陣上的畫法 |
|---|---|
| 流光 | 斜向的色彩波 |
| 脈衝 | 從中央擴散的圓形波紋 |
| 流星 | 多顆流星在不同列、以不同速度移動 |
| 頻譜 | 柱狀圖，與現在相同 |
| 表演 | 人聲柔光與鼓點都是以長軸位置為中心的圓形光斑；單點只顯示鼓點 |

- **沒有裝置專屬規則**：畫法只取決於畫布尺寸。Akko 鍵盤不另外設計（它的 Direct 模式無法逐鍵設定顏色，見 ADR 0061 §3）。
- **所有裝置共用同一個時鐘與同一組節拍事件**，各自在自己的畫布上畫。
- **已否決：把所有裝置排成一個「舞台」，讓光在裝置之間移動。** 理由：需要使用者設定裝置的擺放位置，而且各裝置延遲不同（例如 Wi‑Fi 燈泡與主機板 ARGB），跨裝置的移動對不齊。

### D3 節拍事件放在共用分析

在共用分析 crate `crates/player-visualizer` 新增起音（onset）偵測：48 頻帶分成低、中、高三組，某一組的能量突然上升時，該組發出一個節拍事件。

這是共用功能，不是燈效專屬：播放頁的即時視覺效果之後可以直接使用同一組事件。

### D4 顏色：次要顏色與顏色模式

主色模組 `crates/player-accent` 額外輸出**一個**次要顏色：

- 取票數最高、且與主色色相相差至少 30 度的色相。
- **不設最低票數**（使用者決定不加票數門檻）。後果：封面上一小塊不同顏色的區域就可能成為次要顏色。
- 找不到時（單一色相或灰階封面、沒有圖片的固定主色）：次要顏色＝目前使用中主色的互補色（色相 + 180°）。
- 明度（tone）與彩度（chroma）的規則與主色相同（ADR 0057）。

燈效的顏色模式：

| 模式 | 內容 |
|---|---|
| 主色 | 只用主色 |
| 色盤 | 主色＋次要顏色。取代原本的「漸層」（文字顏色 → 主色）；舊設定值遷移為色盤 |
| 彩虹 | 色相隨時間緩慢漂移 |

目前只有燈效使用次要顏色；播放頁的即時視覺效果維持「文字顏色 → 主色」（使用者：之後再改）。

### D5 設定

- 新增：「燈效」選項（D1）、「律動強度」滑桿、「流動速度」滑桿。
- **燈效的聲音靈敏度已移除**（2026-11-19 使用者決定，與播放頁的即時視覺效果相同）：固定 100 %＝不加增益；舊設定檔的 `sensitivityPercent` 讀取時忽略、下次儲存後消失。
- **律動強度**：節拍反應是疊加在底光之上的，不會把燈壓到全黑。
- **不限制每秒閃爍次數**（使用者決定）。曾提出「每秒最多 3 次」的上限，已被否決。
- 裝置清單每台裝置多一個「反轉方向」勾選框：流動方向預設由第一顆 LED 往最後一顆；脈衝一律從中央向外，不受此設定影響。
- 其他細節（光波寬度、尾巴長度、起音門檻）是固定值，不做成設定。
- 預設值為暫定，待使用者看過實際燈光後定案；數值以設定檔與程式常數為準，不寫在本文件。

### D6 即時調整入口

提供一個內部指令，用來在真實燈光上即時調整燈效參數：

- 不顯示在介面上。
- 所有建置版本都有。
- 數值只存在記憶體：重新啟動即重設，絕不寫入 `settings.json`。
- 永久保留（使用者決定）。

### D7 驗證方式

- 設定頁不做模擬預覽（使用者：以真實燈光判斷）。
- 燈條與單點：在使用者的真實裝置上調整。助理看不到燈光，只能驗證送出的幀、幀率與裝置回應；外觀由使用者判斷。
- 矩陣燈效：目前沒有可逐顆控制的矩陣裝置，無法在真實硬體上驗證，改以算出的幀序列驗證。
- Android：Windows 調整完成後做基本驗收——連得上、跟著音樂動、暫停時淡出並還原、量一次 CPU。

### D8 表演燈效：即時人聲估計

- 表演要知道「現在有沒有人在唱、唱多高」。執行時一律用**即時估計**（只看正在播放的混音），不用分離出來的人聲。
- **分離人聲（VoiceHub 產生）只當調參的標準答案**（2026-11-19 使用者決定）：離線拿來量估計器準不準、調參數，不隨 App 發行、播放時不讀。
- 估計器放在共用分析 `crates/player-visualizer`（與節拍事件同一處，播放頁之後也能用），在 `moe-visualizer` 執行緒上逐幀執行；音訊執行緒不多做任何事，也不多跑 FFT。
- 做法：
  - **人聲頻譜**：從立體聲幀本來就算的長視窗（8192 點）與短視窗（2048 點）FFT 取「立體聲中央」的成分（左右同相的部分保留，只在一邊或反相的消失），放到 80 Hz 起、每半音三格、六個八度的對數頻率格上（`VoiceSpectrum`：長視窗＝`centre`、短視窗＝`fast`）。
  - **音高**：在長視窗的格子上做白化後的諧波加總，選出最突出的音高，偏好延續上一個音與目前音域；`confidence` 是這個音高比其他候選突出多少。
  - **歌聲大小**：短視窗人聲頻帶的能量，介於一條會慢慢跟隨的底噪與一個響亮參考之間；`position` 是音高在固定範圍內的對數高度，歌聲小時維持原位，燈光不會跳。
- 燈效只讀三個值 `level`、`position`、`confidence`；信心不足時柔光不移動、亮度打折。

### D9 鼓點事件與節拍門檻重新校準

- 起音偵測（D3）的預設參數依真實歌曲重新校準（數值以 `OnsetParams` 的預設值為準）。
- 新增**鼓點**（`DrumFrame`）：大鼓＝低頻組的起音；小鼓＝中、高頻一起突然上升的寬頻爆發（不是中頻組的起音）。表演燈效的大鼓與小鼓讀鼓點；其他燈效仍讀低／中／高三組，行為不變。
- 中頻組起音當小鼓偵測器，對照代理標準答案的召回率／精確率約 0.80／0.88；寬頻爆發約 0.87／0.93，所以表演改用寬頻爆發。

### D10 評估方式

- 測試集：使用者 hanser 播放清單的 20 首，以固定亂數種子抽出，14 首調參、6 首只做測試。
- 人聲標準答案：VoiceHub 分離出的人聲（D8）。
- 鼓點的代理標準答案：混音減去人聲後的起音。這是代理，不是人工標記的鼓點。
- 離線工具是暫存工具，不在版本庫裡；版本庫裡只有讀真實分析輸出原始 PCM 的範例 `crates/player-visualizer/examples/bands_dump.rs`。

## 3. 實作對照

數值（預設值、範圍、各燈效的固定參數）一律以程式與設定檔為準，本節只記名稱與位置。

### 名稱與位置

| 內容 | 位置 |
|---|---|
| 燈效引擎（一個狀態、每個區域一張畫布） | `crates/player-openrgb/src/effects.rs`：`EffectEngine`（`advance` 每幀一次、`render_device` 每台一次、`reset`）、`EffectConfig`、`EffectKind`、固定參數 `EffectTuning`（`FIELDS`／`get`／`set`） |
| 頻譜畫法與顏色型別 | `crates/player-openrgb/src/lighting.rs`：`ColorMode`（`Accent`／`Palette`／`Rainbow`）、`Palette`、`Spectrum` |
| 節拍事件（D3）與鼓點（D9） | `crates/player-visualizer/src/onset.rs`：`OnsetDetector`（`step` 回傳 `BeatFrame`，之後 `drums()` 回傳同一幀的 `DrumFrame { kick, snare }`）、參數 `OnsetParams`（`FIELDS`／`get`／`set`）；在 `src-tauri/src/visualizer.rs` 的 `moe-visualizer` 執行緒逐幀執行 |
| 人聲估計（D8） | `crates/player-visualizer/src/lib.rs`：`BandAnalyzer::stereo_bands_with_voice(&mut VoiceSpectrum)`（燈效在畫時才用，頁面只要頻帶時仍走 `stereo_bands`）；`crates/player-visualizer/src/melody.rs`：`MelodyTracker::step` 回傳 `MelodyFrame { level, position, confidence, pitch_hz }`、參數 `MelodyParams`（`FIELDS`／`get`／`set`）；與起音偵測同一執行緒、在分析器的鎖外執行，兩者在同一處重設 |
| 表演燈效（D1、D8） | `crates/player-openrgb/src/effects.rs`：`EffectKind::Performance`、`VoiceInput { level, position, confidence }`、`EffectEngine::advance_with_voice(dt, 頻譜, BeatFrame, DrumFrame, VoiceInput, …)`（`advance` 是沒有人聲、鼓點取自三組的版本：`drums_of`＝大鼓低頻、小鼓中頻）、`EffectEngine::voice()`（平滑後的歌聲大小與柔光位置） |
| 交給燈效的一幀 | `src-tauri/src/openrgb.rs` 的 `LightFrame { bands, beat, drums, melody, at }`，經 `offer_frame` 單格信箱；覆蓋未讀的幀時，`BeatFrame` 與 `DrumFrame` 都以 `keep_onsets_of` 保留兩幀的起音，人聲取最新的。沒有新幀時（淡出、設定或顏色改變）沿用最後的人聲、不帶節拍與鼓點 |
| 次要顏色（D4） | `crates/player-accent`：`pick_palette_rgba_with`、`AccentService::secondary_for`、`AccentService::set_secondary_min_hue_distance`，預設距離 `SECONDARY_MIN_HUE_DISTANCE_DEG`，互補色 `complement_accent` |
| 燈效執行緒 | `src-tauri/src/openrgb.rs`（`moe-openrgb`）：設定轉引擎參數 `effect_config`、每幀 `draw` |
| 設定（D5），`settings.json` 的 `openrgb` | `effect.kind`（`flow`／`pulse`／`comet`／`spectrum`）、`effect.colorMode`（`accent`／`palette`／`rainbow`；舊值 `gradient` 讀成 `palette`）、`effect.rhythmPercent`、`effect.flowSpeedPercent`，以及原有的 `brightnessPercent`／`smoothingPercent`／`floorPercent`（`sensitivityPercent` 已移除，見 D5）；`effect.kind` 另有 `performance`（預設）；每台裝置 `devices[].reversed`。預設值與範圍：`src-tauri/src/settings.rs` 的 `OpenRgbEffect`、`src/lib/openrgb-settings.js`，由 `tests/fixtures/openrgb-settings-defaults.json` 鎖定 |
| 即時調整入口（D6） | `src-tauri/src/openrgb_tuning.rs`：指令 `openrgb_tuning_get`、`openrgb_tuning_set`、`openrgb_tuning_reset` |
| 不看燈光的檢查（D7） | `src-tauri/src/openrgb.rs`：指令 `openrgb_debug_status` |

### 色相的算法（D4）

- 「相差至少 30 度」量的是**投票用的 HSV 色相**（圖片像素的 HSV 色相直方圖，與挑主色的同一份投票），取環狀距離；不是 HCT 色相。
- 互補色是**主色的 HCT 色相 + 180°**，再用與主色相同的規則（同一段明度範圍內彩度最高的 sRGB 顏色）做成顏色。
- 兩者用的色相空間不同是現況，不是刻意的設計；HSV 的 30° 與 HCT 的 30° 在不同色相上差距不一樣。

### 即時調整入口（D6）

- 一個扁平的名稱清單，四組：`effect.<欄位>`＝`EffectTuning` 的每個欄位、`onset.<欄位>`＝`OnsetParams` 的每個欄位、`melody.<欄位>`＝`MelodyParams` 的每個欄位（欄位名與 Rust 相同）、`accent.secondaryMinHueDistanceDeg`＝次要顏色的最小色相距離。
- `openrgb_tuning_get()` 回傳 `{ fields: [{ group, name, value, default }] }`；`openrgb_tuning_set({ values: { 名稱: 數字, … } })` 與 `openrgb_tuning_reset()` 回傳同一種清單。
- 名稱不存在、值不是有限數字、或色相距離不在 0–180 之間時整筆拒絕：錯誤訊息列出每個有問題的名稱，一個值都不套用。
- 只在記憶體：一個共用結構，燈效執行緒與視覺分析執行緒（起音與人聲參數）每幀各複製一次（短暫讀鎖），音訊執行緒不碰；不寫任何儲存位置，重新啟動即回到預設值。
- 色相距離改變後不需要重新解碼圖片：主色服務保存每張已挑過的圖的色相投票，`secondary_for` 每次都用目前的距離從投票重算，所以目前主色的次要顏色立刻更新（`openrgb::refresh_secondary`）。
- `openrgb_debug_status()` 回傳目前連線與播放狀態、使用中的燈效與顏色模式、每台裝置（LED 數、是否反轉、已送幀數、最後一次送出花了多久與距今多久）、最近一秒的幀率、最近十秒低／中／高的節拍數（`beatCounts`）與大鼓／小鼓數（`drumCounts { kick, snare }`）、響度、存活的節拍事件數、人聲（`voice`：引擎平滑後的 `level`／`position`，估計器最新一幀的 `confidence`／`pitchHz`，以及未平滑的 `rawLevel`／`rawPosition`）、主色與次要顏色。計數由燈效執行緒順手更新，不逐幀寫日誌。

### 執行緒與時鐘

- 燈效執行緒擁有唯一一個 `EffectEngine`：每幀 `advance_with_voice` 一次，再對每台勾選的裝置 `render_device` 一次（每台自己的顏色緩衝區重複使用）。
- 時間基準是幀的到達時間。沒有新幀時（暫停／停止後的淡出以執行緒自己的 60 fps 計時器推進，或設定、顏色改變）以當下時間推進，不帶節拍。最後一台裝置放開時 `reset`。

### 實作與原決定的偏差

- **表演的鼓點不是三組節拍**：表演的大鼓與小鼓讀 `DrumFrame`（D9），高頻組起音只用於細碎閃爍；與小鼓同一幀開始的高頻起音會加強小鼓。其餘燈效照 D3 讀三組。
- **主色模式會在中、高頻的節拍光裡混入白色**（D4 寫「只用主色」）：三組節拍在主色模式下只有白色比例不同，否則低、中、高的光波分不出來。底光與低頻節拍仍是純主色。
- **頻譜燈效的彩虹不隨時間漂移**（D4 寫「色相隨時間緩慢漂移」）：頻譜原樣保留 ADR 0061 的畫法，彩虹是依頻譜位置由紅到紫的固定色相。其餘三種燈效的彩虹會漂移。
- **流動速度 0 是最慢，不是停止**：滑桿對應到一段固定的速度倍率範圍，最小值仍大於零；安靜時流動也不會停。
- **淡出期間沿用最後的頻譜**：沒有新幀時引擎讀的是平滑器停住的最後一組音量（頻譜燈效的柱子因此和以前一樣停在原處淡出），不是靜音。
- **`gradient` 已從燈效程式移除**：文字顏色不再送給燈效（事件 `theme-text-rgb` 與它的監聽都已移除）；舊設定值在讀取時轉成 `palette`。

## 4. 量測結果與限制（D10 的測試集）

人聲估計（6 首測試曲）：

- 歌聲大小與分離人聲的相關係數約 0.76，估計值比標準答案略慢（有延遲）。
- 「有沒有在唱」的判別 AUC 約 0.90（不含測試集中的純樂器曲）。
- 音高落在正確音高一個半音內的比例約 74 %，八度錯誤約 6–7 %。
- 限制：分不出人聲與放在立體聲中央的主奏樂器；間奏的鼓聲會抬高歌聲大小；低音域與男聲較弱；長音持續時歌聲大小會往下掉。

節拍與鼓點（重新校準後）：

- 事件數約每分鐘 180–260 個（三組合計）。
- 小鼓（寬頻爆發）也會抓到很響的踩鈸與銅鈸。
- 大鼓延遲約 47 ms，來自讀低頻的長視窗。

## 5. 未驗證

- 所有真實硬體上的結果：各燈效的外觀、延遲、各裝置可達幀率（ADR 0061 已註明從未對真實裝置送過顏色）。
- 起音門檻與人聲估計在測試集以外的曲風（測試集只有 hanser 播放清單）。
- 表演燈效在真實燈光上的外觀與人聲柔光的跟隨感。
- Android 經 Wi‑Fi 連 PC 的延遲。
- 矩陣燈效在真實矩陣裝置上的外觀（目前只有幀序列驗證）。
- 各設定的預設值（暫定）。
