# DSD playback: one DSD stream layer, a PCM converter now, DoP later

Status: Accepted

Decision date: 2026-10-17, Asia/Taipei (UTC+08:00)

## Context

The library holds DSF files (99 files in the owner's collection: DSD64 ×91, DSD128 ×3, DSD256 ×5, all stereo). The Windows player decodes with rodio/Symphonia, which has no DSD support, so these files cannot be played. The output is WASAPI shared mode through cpal; the mixer, the high-quality resampler (rubato), volume and the playback accounting all assume PCM.

The project is source-available under PolyForm Noncommercial (README, `NOTICE`), which cannot be combined with GPL code. The mature Rust converter (`rdsd2pcm`) and its CLI are GPL-3.0, and FFmpeg builds with GPL parts are excluded too, so the converter is written here.

DSD can reach a DAC two ways: converted to PCM in software (works on any output, goes through the existing path), or packed as DoP (DSD over PCM) so a DSD-capable DAC receives the original bitstream. DoP needs WASAPI exclusive mode at the exact rate, no mixer, no volume and no resampling, so it is a different output path. It is out of scope now but must not require redoing the decoder.

## Decision

Split DSD handling into a container-neutral **DSD stream** and interchangeable **renderers**:

```
file ──► DsdStream (container, seek, normalised bit order) ──┬──► DsdPcmSource  (this ADR)  ──► rodio / rubato / mixer / WASAPI shared
                                                             └──► DopPacker     (future)    ──► exclusive WASAPI output
```

### Module layout

The code that does not touch audio output lives in its own crate so the library scanner, the details panel and
the player share one DSF reader:

- `crates/player-dsd` (no audio-output dependency):
  - `stream.rs`: trait `DsdStream` and `DsdInfo` (channels, DSD sample rate, samples per channel, duration, rate name
    such as "DSD64"). Contract: `read(max_bytes, &mut [Vec<u8>]) -> usize` returns planar bytes per channel with the
    **earliest bit in the most significant bit of each byte**, whatever the container stores, plus `seek_to_byte`,
    `position_bytes`, and the idle pattern `0x69` for padding. Normalising once here means both renderers share one
    convention.
  - `dsf.rs`: `DsfReader` implements `DsdStream` (written here; no dependency on `dsd-reader`). Parses the `DSD `,
    `fmt `, `data` chunks, de-interleaves 4096-byte per-channel blocks, reverses bit order when the file is
    LSB-first, clamps to the declared sample count and to the real file length (whole blocks only), and exposes the
    trailing ID3v2 offset. Corrupt headers are errors; up to six channels are read.
  - `filters.rs`, `convert.rs`: the filter design and the conversion core (below), on plain buffers.
  - `id3.rs` (feature `id3`): reads the trailing ID3v2 tag of a DSF as a lofty `Tag` (lofty has no DSF reader, so the
    tag bytes are wrapped in a minimal MP3 and read with its MPEG reader).
  - `testing.rs` (feature `testing`): synthetic-signal helpers (sigma-delta modulator, DSF writer, sine fit).
- `crates/player-audio-windows/src/dsd/`: `pcm.rs` has `DsdPcmSource<S: DsdStream>`, a rodio `Source` (`f32`, channels
  from the file, fixed output rate, `total_duration`, `try_seek`); `mod.rs` opens a DSF as a playable source. More
  than two channels or a rate outside the 44.1 kHz family is refused with a reason (multichannel is not supported in
  this phase).
- `dff.rs` (later, same trait): uncompressed DSDIFF only; DST-compressed files stay unsupported.
- `dop.rs` (future): `DopPacker`, not created now.

### DSD→PCM conversion

Output rate default **176.4 kHz** (DSD64 ÷16, DSD128 ÷32, DSD256 ÷64, DSD512 ÷128; all integer ratios because DSD is the 44.1 kHz family). 352.8 kHz may be offered later; 192 kHz is not an integer ratio and is not offered by default. The existing rubato resampler then adapts to the device rate, so this stage only has to remove DSD's ultrasonic noise.

1. **Stage A, ÷8 by table lookup.** A linear-phase Kaiser FIR (β 11.2) of 128 taps (16 groups of 8 taps) is folded into 16 tables of 256 `f32` entries, one per group, where each entry is the sum of the group's taps weighted ±1 by the byte's bits. One output sample is the sum of 16 lookups over the last 16 bytes. Bit `1` is `+1`, bit `0` is `−1`. Passband to 40 kHz within ±0.01 dB, stopband at least 110 dB from `R/8 − 40 kHz` upward. One byte in, one sample out, per channel.
2. **Stage B, halfband ÷2**, repeated until the target rate (DSD64: once, DSD128: twice, DSD256: three times). Kaiser halfbands whose tap count (4k + 3, 23 to 55 in practice) follows from the stage's input rate with 100% margin on the transition width: passband 40 kHz within ±0.01 dB, stopband at least 100 dB from `Fin/2 − 40 kHz`. Early stages, which run at the highest rates, are the shortest.
3. **Gain.** Samples are `f32` and are not clipped inside the source. A `gain_db` parameter exists; DSD's nominal 0 dB reference is 50% modulation, so an unscaled ±1 mapping puts it near −6 dBFS. The default is **+3 dB**, chosen from whole-track peaks of 25 of the owner's 99 files (median −4.45 dBFS, maximum −3.52 dBFS): the loudest then peaks at −0.5 dBFS and nothing clips.
4. **Group delay.** Both stages are linear phase, so the total delay is constant. Output starts after that delay has been discarded; at end of stream the tail is flushed with idle pattern bytes (`0x69`, never zeros, so no DC step) and the output is cut to exactly `samples_per_channel / ratio` frames. Duration and position therefore match the file and the lyrics.
5. **Seek.** Target DSD sample = `round(t × R)`, aligned down to a whole byte and a multiple of the total ratio. The stream is positioned `PREROLL_BYTES` earlier (2048 bytes, about 5.8 ms at DSD64, far above the filters' settling time) and the pre-roll output is discarded; at file start the history is primed with idle pattern bytes. `try_seek` is bounded work (one block read plus pre-roll), so it fits the backend's seek deadline.
6. **Threading and I/O.** Decoding runs inline on the pull side like the other decoders. One 4096-byte block per channel (about 2048 output frames at DSD64) is converted per refill into preallocated buffers; `next()` does no allocation. The reader sits behind `DsdStream`, so a read-ahead wrapper can be added for slow media without touching the converter.

### Integration points

- `player-formats` gains a decode engine per format (`Rodio` or `Dsd`). `open_decoder` returns an `AudioDecoder` enum (rodio decoder or DSD source) chosen from the table, and DSEE HX bypasses it because the rate is above 48 kHz.
- Windows library scanning, file association and the open-file dialog now include `dsf` (`dff` stays out until supported). Track properties come from `DsdInfo` (rate, channels, duration, 1 bit); tags and cover come from the trailing ID3v2 tag, in the scanner and in the read-only details panel. Display labels are `DSD64/128/256/512` with the rate in MHz; every DSD file counts as Hi-Res and shows no bitrate.
- A DSD description in `ResamplingInfo` (for example "DSD64 → PCM 176.4 kHz") is deferred; the status display currently shows the converted 176.4 kHz track rate.
- No new user setting in the first version: target rate and gain are constants. A `dsdOutputMode` setting is introduced only when DoP exists, with a schema bump.

### Reserved for DoP (not built)

- **Same stream, second renderer.** `DopPacker` consumes `DsdStream` MSB-first bytes: 16 consecutive DSD bits per channel per frame, top byte alternating markers `0x05` / `0xFA`, at `R/16` (DSD64 176.4 kHz, DSD128 352.8 kHz, DSD256 705.6 kHz; DSD512 not offered).
- **Route planning.** A single function `plan_dsd_route(info, settings, device_caps) -> DsdRoute { Pcm { rate }, Dop { rate } }` decides per track. DoP is chosen only when the setting is on and the exclusive-mode endpoint accepts the exact format; otherwise it falls back to `Pcm` and reports why.
- **Output path.** `AudioBackend` is already the seam (the worker owns one implementation). DoP is a second backend (`WasapiExclusiveBackend`); a small routing backend would pick between it and `RodioBackend` per `load`. DoP ignores app volume (or the UI disables it), bypasses rubato and the mixer, and must keep the marker pattern continuous: while paused, seeking or between tracks it sends DSD idle pattern frames, never PCM silence.
- **Not designed now:** exclusive-mode device negotiation, hot-plug recovery for exclusive streams, and gapless DoP track changes.

### Verification

Synthetic DSD from a high-order sigma-delta modulator, written as DSF by the tests: 1 kHz tone amplitude and flatness (±0.02 dB to 20 kHz); alias rejection at `k·R/8 ± 1…20 kHz` of at least 100 dB; an impulse test for delay compensation; sequential versus seeked output equality over random positions; exact output frame count; DSD256 stereo conversion several times faster than real time. An `#[ignore]` smoke test reads a real file from `D:\Music\DSD`.

## Settings (added later)

Settings → output → "DSD 播放" offers a manual gain slider of 0 to +6 dB in 0.5 dB steps (default +3) and the PCM output rate, 176.4 kHz (default) or 352.8 kHz. The gain is a shared atomic that playing sources follow with a 0.3 s time constant, so changing it never jumps; a new output rate reloads the playing DSD track from its position. An automatic gain (whole-track peak analysis, target −0.1 dBFS) was built and then removed: the analysis is disk-bound (3 to 8 s for a cold 200 to 650 MB file, about 22 GB for the owner's library), so it could not be instant and the owner chose manual only. A by-product of that measurement: the peak at 352.8 kHz is about 0 to 2 dB higher than at 176.4 kHz, because more ultrasonic noise is kept.

## Android

Android plays DSF too. Media3/ExoPlayer has no DSD decoder, and the playback queue and service are already Rust-driven, so the converter is reused instead of porting it: a `.dsf` track is loaded as `moedsd:///path`; a Kotlin `DsdDataSource` (routed by URI scheme) reads it through JNI as a WAV file of 32-bit float PCM at 176.4 kHz that `player_dsd::wav::DsdWavStream` produces on demand. The virtual file has a known length, so ExoPlayer gets the duration and seeks by byte position, which the reader maps to exact frame seeks. The same `DsdPcmReader` sits under the Windows rodio source and the Android data source. `DefaultRenderersFactory.setEnableAudioFloatOutput(true)` keeps the float samples (it only affects high-resolution PCM). Only 176.4 kHz is offered on Android because `AudioTrack` stops at 192 kHz. Android's mixer still resamples to the device rate, so this is conversion to PCM, not bit-perfect output, as on Windows.

### 2026-11-04: Android gain never applied; moved to the sink

- The converter runs at a fixed 0 dB (Media3 prebuffers many seconds of it, so a gain multiplied in there would be heard that late) and the gain was meant to be applied at the output by `DsdGainAudioProcessor` at the end of the app's `FloatAwareAudioProcessorChain`.
- Measured on the phone NX809J (debug build, logcat): for a DSD track converted to PCM (176.4 kHz float, shared `AudioTrack`) the processor's `onConfigure` and `queueInput` were never called, so `dsd.gainDb` was never applied on Android since float output was enabled. Cause (Media3 1.11.1 bytecode, `DefaultAudioSink.configure`): with `enableFloatOutput` and a high-resolution input encoding (24/32-bit integer, float, double) the pipeline is only `[toFloatPcmAudioProcessor]`; the app's chain is used for 8/16-bit input only. The same cause had hidden the visual effect's tap (ADR 0056).
- Owner decision, a hard rule: on Android every audio effect is applied at the Media3 output side, in the sink wrapper around `DefaultAudioSink`, never in the app's processor chain or on the decoder side.
- Now: `OutputEffectsAudioSink` (one `ForwardingAudioSink`, built in `PlaybackService.buildAudioSink`) runs `DsdOutputGain` first and the visual effect's tap after it. The chain keeps only format conversion (`ToFloatPcmAudioProcessor`, left out for native DSD as before, ADR 0049).
- `DsdOutputGain` semantics are unchanged: active only when the track is DSD converted to PCM (`UsbExclusiveEngine.source.dsd && !nativeDsd` at configure) and the sink input is float PCM; dB to linear and the shared per-frame easing (`DsdGainRules`, mirror of `player_dsd::gain`, vectors `tests/fixtures/dsd-gain-vectors.json`); jump to the target at configure and flush; the target is read from Rust (`DsdBridge.nativeDsdGainDb`) once per new buffer. Because it scales the sink input, a change is heard within the output buffer, as intended.
- Partial consumption: the scaled samples go to one preallocated direct buffer (grown only when a larger input arrives). `DefaultAudioSink` takes part of a buffer when its output is full and insists on the same buffer object until it is consumed; Media3 then calls again with the same input, its position advanced by what was consumed. The wrapper hands on the scaled buffer's remaining bytes as they are (never scaling an input byte twice) and moves the input's position by exactly what the wrapped sink consumed of the scaled buffer (`inputStart + scaled.position()`; the whole buffer when it reports it handled).
- Untouched: any other track, native DSD and non-float input get the caller's buffer itself (bit-exact, no copy); so does a converted DSD buffer at unity gain (0 dB and settled), and a buffer that started at unity is finished at unity even if the setting changes before it is consumed.
- Tests: `OutputEffectsAudioSinkTest` (shared ramps and flush vectors through the sink, partial consumption of 1, 7 and 333 bytes per call, passthrough by identity, gain before the tap, flush/configure reset). Not verified on a device yet: the audible gain change on DSD-to-PCM tracks.

## Filter style (considered, not offered)

Dedicated players expose "sharp / slow roll-off" and linear versus minimum phase because their conversion goes straight to 44.1 or 48 kHz, where the filter's transition band sits at 20 kHz. Here the DSD stages convert to 176.4 or 352.8 kHz with a flat passband up to 40 kHz (stage-A passband edge about 98 kHz, stopband from about 313 kHz), and the audible 20 kHz anti-aliasing is done by the shared rubato resampler that every PCM track also uses. So the styles would differ only far above the audio band:

- A shorter, gentler linear-phase design (about 64 taps, roughly 80 dB stopband instead of 110 dB) saves about 10 µs of delay and some CPU, at the cost of more ultrasonic leakage.
- A longer, steeper one (256 taps, about 125 dB) adds about 20 µs of delay for no audible gain.
- Minimum phase removes the (tens of microseconds of) pre-ringing and halves the delay, but makes the phase non-linear near the ultrasonic cutoff; in the audio band it is indistinguishable.

Total delay of the current design is about 100 µs at DSD64. If a lower output rate (88.2 or 44.1 kHz) is ever offered, the filter style becomes audible and should be revisited then.

## Considered options

- **Use `rdsd2pcm` / `dsd2dxd`:** the most complete, but GPL-3.0, which forbids the noncommercial restriction. Used only as an offline reference for comparing frequency response, never linked or shipped.
- **Use FFmpeg's DSD decoder:** brings the whole FFmpeg distribution, licensing and build problem (see the earlier FFmpeg discussion) for a generic filter; not better than a purpose-built one.
- **Wrap `dsd-reader`:** reads containers only, converts nothing, very new. The DSF container is simple enough to own, and owning it gives the seek and normalisation contract above.
- **DoP first:** bit-perfect, but needs exclusive output, a DoP-capable DAC and a new backend; most listeners and the existing mixer path need PCM. Doing PCM first keeps every DAC working and leaves DoP as an addition.
- **Single large FIR instead of table plus halfbands:** simpler but much more work per sample at DSD256/512 and harder to retarget the output rate.

## Consequences

- DSD plays through the existing volume, resampling, DSEE-skip, statistics and system media paths with no changes outside the decoder layer.
- The first version fixes the target rate and gain; the filter quality targets above are testable requirements, not tuning preferences.
- Adding DoP later is additive: a renderer, a backend and a setting. The `DsdStream` contract (MSB-first planar bytes, idle pattern, exact sample positions) is what makes that possible and must not be bent for the PCM path.
- Multichannel DSD, DFF/DST and Android DSD are explicitly not covered. Android plays through Media3 and would need a separate software-decode path.

## 目前設計細節（自 AGENTS.md 移入）

以下是目前仍有效的實作細節；AGENTS.md 只保留摘要與指向本節的連結。

DSD（ADR 0016，Windows 與 Android）：`crates/player-dsd`（`DsfReader`、`DsdStream`，MSB 優先；`convert`：位元組查表 FIR ÷8＋半頻帶 ÷2，全程 f32；`reader::DsdPcmReader` 為共用轉換），Windows 由 `player-audio-windows/src/dsd/pcm.rs` 的 `DsdPcmSource` 接入（可 seek）；DSEE 因取樣率 > 48 kHz 自動略過。設定 `settings.json` 的 `dsd`：`gainDb` 0–6（步進 0.5，預設 3；共享 atomic `DsdOptions`，播放中約 0.3 秒平滑漸變）、`outputRateHz` 176400／352800（預設 176400，改了從目前位置重載）、`dop`；命令 `settings_get_dsd`／`settings_set_dsd`，啟動 `PlayerHandle::configure_dsd`。不做自動增益（使用者決定）；濾波器不提供選項。顯示「DSD64．2.8 MHz．1 bit」，一律 Hi-Res；列表的無損格式不顯示位元率（`omitLosslessBitrate`）、DSD 不顯示位元深度（`omitDsdBitDepth`），播放頁頂欄一律顯示；頂欄無錄製時間時不顯示日期欄。音質排序 DSD 最高，同級依取樣率。DSF 標籤：檔尾 ID3v2（`player_dsd::id3`，`read_dsf_from`），編輯走 `write_dsf_edit`（`apply_edit_to_tag`＋`rewrite_dsf_with_tag`，更新檔頭總大小與標籤指標，測試 `crates/player-tags/tests/dsf_edit.rs`）。未實作：`dff`、多聲道、48 kHz 系列。驗證工具：`report_conversion_quality`、`real_dsf_files_decode_and_seek`／`real_dsf_peak_levels`（`--ignored`）。Android：Media3 無 DSD 解碼器，`.dsf` 以 `moedsd:///路徑`（`src-tauri/src/android_dsd.rs` 的 `playable_uri`）、`.wv` 以 `moewv:///` 載入，Kotlin `DsdAwareDataSourceFactory` 交給 `DsdDataSource`，經 JNI（`DsdBridge` 的 `nativeOpen／nativeLength／nativeRead／nativeClose`）當成 32-bit float WAV 讀（`DsdWavStream`／`WavPackWavStream`，位元組位置隨機讀取、精確 seek）；`PlaybackService` 的載入檢查與 `setMimeType("audio/wav")` 必須包含 `moedsd`／`moewv`；`setEnableAudioFloatOutput(true)`；Android 只輸出 176.4 kHz，`settings_set_dsd` 只更新增益；設定頁「輸出」在 Android 只有「DSD 播放」。實際聽感待使用者確認。
