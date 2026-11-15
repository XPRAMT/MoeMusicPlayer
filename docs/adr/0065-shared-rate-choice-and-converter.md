# 共用的取樣率選擇與 rubato FFT 轉換器（Windows 與 Android）

狀態：已採納（使用者決定）；Rust 共用元件與 Windows 已完成並通過逐樣本一致測試；Android 輸出端轉換已實作、JVM／主機測試通過，實機未驗收

日期：2026-11-16（Asia/Taipei）

相關：[ADR 0020](0020-wasapi-exclusive-and-dop.md)（WASAPI 獨佔與取樣率協商）、[ADR 0016](0016-dsd-playback-pcm-conversion.md)／[ADR 0056](0056-real-time-visualizer.md)（Android 效果一律在輸出端）、[ADR 0047](0047-usb-exclusive-output.md)（USB 獨佔）、[ADR 0048](0048-android-real-mixer-rate.md)（混音器取樣率）、[ADR 0051](0051-android-bluetooth-sample-rate-follow.md)（藍牙取樣率跟隨與播放前預測）

## 1. 問題

- Windows 獨佔：裝置不接受曲目取樣率時，依固定順序挑一個裝置接受的取樣率，再用 rubato FFT 轉換，維持獨佔。
- Android USB 獨佔：描述元不接受曲目取樣率時，整首退回共享 AudioTrack（失去獨佔）。
- Android 共享：曲目取樣率不在系統輸出取樣率清單時（例：176.4 kHz 曲目、藍牙只到 96 kHz），交給 AudioFlinger 重取樣（預設 DYN_MED Kaiser sinc，約 84 dB，`tbwCheat>1` 容許混疊，CPU 不足時可降級；兩台手機都沒有設定 `af.resampler.quality`；來源 AOSP `AudioResamplerDyn.cpp`）。

使用者決定：①「裝置支援哪些取樣率 → 輸出哪個取樣率」只有一份共用規則；②Android 用與 Windows 完全相同的 rubato FFT 轉換（同一份程式、同一組參數），USB 獨佔遇到不支援的取樣率改為轉換後維持獨佔。

## 2. 決定

### D1 共用取樣率規則：`player_output_rules::rates`

`candidate_rates(native)`：曲目自己的取樣率 → 同系列（44.1k／48k）的整數倍 → 所有高於它的標準取樣率（近的先，兩系列都算） → 較低的（近的先）。`choose_rate(native, accepts)` 取第一個被接受的。這就是 Windows 原本 `exclusive/format.rs` 的順序（原樣搬出，Windows 改用它）。參考實作產生 `tests/fixtures/output-rate-vectors.json`（`cargo run -p player-output-rules --example generate_rate_vectors`），Kotlin 鏡像 `OutputRateRules.kt` 以 `OutputRateVectorsTest` 對同一份向量。注意：705.6 kHz 曲目在沒有 705.6k 的裝置上選 384 kHz（比 352.8 kHz 近），這是既有 Windows 規則，原樣保留。

### D2 共用轉換器：`crates/player-resample`

`Converter`（交錯 `f32`，推入／取出）：rubato `Fft` 同步、固定輸入 2048 幀、1 個子區塊、Blackman-Harris²；建立與 `reset` 後裁掉演算法延遲；`finish` 後最後不足一塊的輸入補零（`partial_len`），並排空到正好 `round(輸入幀數 × 目標 / 來源)` 幀；同取樣率時直通（每塊 1024 幀，不改值）。`pcm::PcmConverter` 是 Android 的位元組介面（輸入 16／24 packed／32 位元小端整數或原生序浮點，輸出原生序 `f32`，除數與解碼器相同 2^(N-1)）。

Windows 的 `resample.rs`（`Resampled<S>`，Rodio 來源包裝）與同步裝置 `mirror.rs` 改用它。驗證：改寫前先以舊實作錄下 10 種情境（各種取樣率、6 聲道、單聲道、同取樣率、跳轉、中途改取樣率與聲道）的輸出長度與 FNV 指紋，改寫後 `output_is_identical_to_the_recorded_reference` 逐樣本相同。`player-resample` 在 dev profile 也 `opt-level = 3`（Android APK 是 dev profile 建置）。

### D3 Android：轉換放在 Media3 輸出端 `OutputRateConversionSink`

資料流：

```
Media3 解碼（MediaCodec 或 Rust 轉成的 WAV）
  → OutputEffectsAudioSink（DSD 增益 → 視覺效果取樣點；看到的是曲目原取樣率）
    → OutputRateConversionSink（需要時：JNI → player-resample，輸出 float、目標取樣率）
      → DefaultAudioSink → AudioOutputProvider
           ├─ AudioTrack（共享，含藍牙）
           └─ UsbAudioOutput → Rust ring → usbfs（USB 獨佔）
```

- **層級與為何不違反「Android 音訊效果」規則**：它是包住 `DefaultAudioSink` 的 `ForwardingAudioSink`，和 `OutputEffectsAudioSink` 同屬輸出端，不在 App 的處理鏈（`FloatAwareAudioProcessorChain`）也不在解碼端。Media3 1.11.1 對 24／32 位元與浮點輸入略過處理鏈（ADR 0016／0056），但 sink 的輸入每個緩衝都會經過，所以不受影響；也因此一個位置同時涵蓋共享 AudioTrack 與 USB 獨佔。
- **configure**：`targetRate(format)` 給出目標；與曲目取樣率不同、且是可讀的線性 PCM（非原生 DSD）時，內層以 float、目標取樣率設定，`encoderDelay`／`encoderPadding` 依比例換算（`DefaultAudioSink` 的修剪處理器在浮點路徑也會執行，已由位元碼確認）。同一個轉換重設時保留轉換器。
- **handleBuffer**：每次轉出一塊（每聲道 8192 幀的 direct 緩衝），同一個緩衝物件直到內層吃完（`DefaultAudioSink` 的要求），輸入 position 只前進轉換器吃掉的量。每塊的呈現時間＝configure／flush 後第一個輸入時間＋已輸出幀數換算成目標取樣率，內層看到的是一條連續串流，位置與歌詞不偏移。
- **playToEndOfStream**：先把轉換器的尾巴交給內層（內層滿時下次呼叫繼續），全部交完才呼叫內層的 `playToEndOfStream`；`isEnded` 要兩者都完成。`flush` 重來（清歷史、重新裁延遲）；`reset`／`release` 釋放轉換器。
- **目標取樣率的來源**（`PlaybackService.outputConversionRate`，在 Media3 播放執行緒執行，只讀記憶體與系統清單）：
  1. USB 獨佔：`UsbAudioOutputProvider.exclusiveRate` 先以與 `choose` 相同的事實確認這首會走 USB（模式、裝置、權限、沒有已記錄的退回、PCM、非原生 DSD），再由 Rust `nativeChooseRate` 以共用規則逐一檢查描述元與本程序讀過的時脈範圍（RANGE）。
  2. 藍牙：取樣率跟隨開啟、路由為 A2DP 且非 USB 獨佔，並且播放前預測的 A2DP 輸出清單（`dumpsys media.audio_policy`，ADR 0051，既有讀取，不新增 dump）已知時，`OutputRateRules.chooseRateFrom(曲目, 清單)`；在清單內就不轉換。轉換後 AudioTrack 取樣率在清單內，播放前預測就預測該值。
  3. 其他：不轉換（與以前相同，交給 AudioFlinger）。
- **USB 獨佔端**：轉換後的串流在 Kotlin `UsbExclusiveRules.Source.convertedFrom`、Rust `format::Source::converted_from` 標記原取樣率：容器一律走 24 位元優先（float 輸出不是 16 位元），`bit_perfect` 回 `resampled`，狀態 `sourceRate` 讓設定頁以 Windows 同一格式顯示「176.4 kHz → 96 kHz（FFT） → 96 kHz（獨佔）…」與「裝置不接受 176.4 kHz，已轉換為 96 kHz」。共享 AudioTrack 列由 `sourceSampleRate` 顯示「… → 96 kHz（FFT） → …」。

### D4 延遲與 CPU

- 延遲：轉換器一次吃 2048 個輸入幀才出一塊，開播／跳轉後第一聲最多晚一塊（44.1 kHz 約 46 ms、176.4 kHz 約 12 ms）；演算法延遲已裁掉、呈現時間是精確換算，所以位置、歌詞、視覺效果不偏移。之後只是 Media3 原本就有的緩衝內多幾十毫秒資料。
- CPU（`cargo run --release -p player-resample --example bench`，桌機單核，立體聲）：44.1→48k 0.23 %、176.4→96k 0.81 %、192→96k 0.37 %、352.8→96k 1.78 %、96→48k 0.33 %。手機 ARM 核心較慢，估計為數倍（最壞約 5–10 % 單核，352.8 kHz），實機待量。只在需要轉換的曲目執行；不轉換時每個緩衝只多一次判斷。

## 3. 平台本質限制

- **沒有 root／Shizuku 時，Android 不提供任何 App 可信的「這個輸出的混音器取樣率／接受哪些取樣率」**（ADR 0048 第 5 點：`getNativeOutputSampleRate`、`PROPERTY_OUTPUT_SAMPLE_RATE` 都是串流層級，不代表這首會進的混音執行緒；ADR 0051 也規定它們不得觸發切換）。用錯的值轉換會變成「App 轉一次、AudioFlinger 再轉一次」，比現在差，所以這種情況（喇叭、有線、共享 USB、沒有清單的藍牙）不轉換。
- **UAC2 裝置的時脈範圍要在本程序第一次取得裝置後才知道**（控制傳輸需要先從核心驅動手上拿走介面）。之前沒用過的 UAC2 裝置，第一首不支援的取樣率仍會在 attach 時被拒、照舊退回共享；範圍記住後，下一首起就會轉換。

## 4. 未完成／待辦

- 實機驗收（見 `docs/status/android-platform.md`）。
- 第一次使用的 UAC2 裝置在 attach 被拒（`RateNotListed`）後，可重新載入目前曲目讓它改走轉換（類似原生 DSD 失敗時的重新載入）；尚未做。
- 藍牙播放開始後 flinger 讀到的混音器取樣率與 AudioTrack 不同（預測錯）時，中途改為轉換到該值；尚未做（需要 Media3 中途重設格式）。
- 沒有 A2DP 清單時的共享輸出：見 §3，沒有可靠來源，不做。
