# Real-time visual effect on the Now Playing page

Status: Accepted; analyzer, pipeline and settings implemented (unit tests only). The Windows and Android taps and the page are wired separately; nothing has run on a device yet.

## Context

The owner wants a live visual effect on the Now Playing page: flowing light ribbons coloured with a gradient between the text colour and the accent colour (first planned in the empty side areas; since 2026-11-04 over the whole window, see below). It must cost as little CPU as possible and behave the same on Windows and Android (one shared implementation; see the root `AGENTS.md`).

The page has no access to the audio: Windows plays through the Rust output (WASAPI shared or exclusive), Android through Media3 / ExoPlayer (or the app's own USB driver). A Web Audio analyser would need the samples in the WebView, which neither platform has.

## Decision

### Analysis in native code, one shared crate

`crates/player-visualizer` (`BandAnalyzer`, `BANDS = 48`, `WINDOW = 2048`, `LONG_WINDOW = 8192`) turns PCM into band levels:

- The output taps push the interleaved `f32` PCM they are about to play (`push_interleaved(samples, sample_rate, channels)`). It is mixed down to mono (the mean of the channels) and kept in a ring (`RING` = 2^18 mono samples); a chunk may end in the middle of a frame. A new sample rate or channel count resets the analyzer. Pushed audio must be continuous (each sample once); see "Paced playhead" below.
- A playhead (`advance(elapsed)`) chooses the window: `bands()` uses the samples ending at the playhead (see below).
- 48 log-spaced bands from 60 Hz (`LOW_HZ`) to min(20 kHz, Nyquist) (`HIGH_HZ`); at 44.1 kHz and above each band is 1.129 times as wide in frequency as the one below it. All styles read these same levels. Why 60 Hz and not 20 Hz: music has little energy below about 40-60 Hz, so with a 20 Hz start the leftmost bands (20-40 Hz) stayed near silent and the lowest of them even shared FFT bins, and the left end of the "水平波形" style looked flat. The audible range below 60 Hz is not drawn.
- Two Hann-windowed real FFTs (`realfft`, already used by `player-tags`) of the samples ending at the same playhead sample: a short one of 2048 points and a long one of 8192 points, each with its own window, reference (window sum / 2) and buffers. The band table (rebuilt when the rate changes) records per band which FFT it reads and its half-open bin range: a band narrower than two short-FFT bins (`2 × rate / 2048`, 43 Hz at 44.1 kHz) reads the long FFT, every other band the short one. At 44.1 and 48 kHz that is bands 0-14 (60 Hz to about 369 Hz). The long FFT runs only when some band reads it; at every supported rate (8-384 kHz) the lowest bands do, so `stereo_bands()` runs 4 FFTs per call (short and long, left and right) and `bands()` 2.
- Inside each FFT a band's bins are those whose centre lies in the band; a band narrower than one bin takes the bin nearest its geometric centre. Its level is the **maximum** bin magnitude (not the RMS or sum: a pure tone then reads the same height in a narrow low band and a wide high band) divided by that FFT's reference, in dBFS (a full-scale sine reads 0 dB in either FFT), and -70..0 dB maps to 0..255.
- Why two FFTs: with 2048 points alone a bin at 44.1 kHz is 21.5 Hz wide (23.4 Hz at 48 kHz), wider than the lowest bands (band 0 is 60-67.7 Hz), so neighbouring low bands share bins and the low end draws as steps or a flat line (the "水平波形" style shows it most): the 48 bands would read only 45 distinct bin ranges at 44.1 kHz and 44 at 48 kHz. The 8192-point bins are 5.4 Hz wide (5.9 Hz at 48 kHz); with them all 48 bands read distinct (FFT, bin range) pairs at both rates (the unit test locks 48 / 48). The long window is 186 ms at 44.1 kHz, so the low bands react more slowly; the high bands keep the short window's 46 ms response.
- `None` until the playhead is 2048 samples past the last reset. The long window is not full then: the samples before the reset count as 0.0 (never stale ring data from before the reset).
- Everything is preallocated; pushing and computing allocate nothing, so the push can run on the audio thread. A frame costs tens of microseconds per FFT.
- Shared vectors: `tests/fixtures/visualizer-vectors.json` (tone -> peak band).

### Pipeline: `src-tauri/src/visualizer.rs`

- `pcm_tap()` returns the closure the taps call from the audio thread. While the effect is inactive (an `AtomicBool`) it returns at once. While active it `try_lock`s the shared analyzer and pushes; if the emitter holds the lock the chunk is skipped (it never waits). A skipped chunk only leaves a short gap in the window.
- One emitter thread (`moe-visualizer`, started at the first activation). While active it computes the bands about 60 times per second and emits the Tauri event `visualizer-bands` with `{ "bands": [48 numbers 0..255] }`. While inactive it is parked; activation unparks it. No busy loop.
- Each frame it first advances the analyzer's playhead by the wall time since the previous frame (`next_frame`).
- To save IPC it sends nothing when the playhead did not move since the last frame (`BandAnalyzer::cursor`; no new audio to show), before a full window arrived, and for the second and later all-zero frames in a row (the first zero frame is sent so the page can settle).
- The page calls `set_visualizer_active(active)`: true while the effect is visible and audio is playing, false otherwise. Deactivating clears the analyzer so the next activation never shows old audio. `set_platform_active_hook(fn(bool))` lets the Android side forward the state to its Kotlin tap, so the tap costs nothing while the effect is off.
- About 60 events per second matches common displays; the page interpolates (`smoothingPercent`) and draws at the display refresh rate.

### Drawing in the page

One WebGL fragment shader on a single canvas draws the effect from the 48 levels (uploaded as a small texture each frame). No per-frame DOM layout or rasterization; the canvas stops drawing when inactive. (Front-end detail: see `docs/status/now-playing-and-lyrics.md`.)

### Taps

- Windows: the PCM handed to the output (shared and exclusive PCM paths) in `player-audio-windows`.
- Android: the last effect of the shared output stage `OutputEffectsAudioSink` (a `ForwardingAudioSink` around the app's `DefaultAudioSink`; `VisualizerPcmTap.kt`) forwarding to Rust (`android_visualizer_tap.rs`): after the DSD gain, it reads the PCM bytes the sink consumed in `handleBuffer`, whatever the encoding, and every `sampleRate / 60` frames of audio hands off exactly those new stereo frames, interleaved L,R (continuous; the mono wording below is the history, see "the Android tap is stereo", never overlapping; one reused array sized at configure). See "tap moved to the sink" and "shared output stage" below.
- DSD native / DoP carry no PCM in these places, so there is no effect for them. This is accepted, not special-cased.

### Settings

`settings.json` key `visualizer` (`get_visualizer_settings` / `set_visualizer_settings`, same pattern as other settings, included in backups like the rest of `settings.json`): `enabled` (true) and `style` `ribbons` | `particles` | `ring` | `milkdrop` | `waveform` (default and fallback `ring`; the ribbons entry is hidden pending a redesign and a stored `ribbons` reads as `ring`, its drawing code and values stay) are global; every style keeps its own object with only the settings it uses (see the 2026-11-04 per-style section): `ribbons` and `particles` have `speedPercent` 10-200 (100), `opacityPercent` 1-100 (85), `smoothingPercent` 0-100 (60) (聲音靈敏度 `sensitivityPercent` was removed later, the owner's decision: every style is fixed at 100 %, no gain; a stored value is ignored); `particles` also `spreadMode` `outward` | `inward` | `linear` (outward) and `angleDeg` 0-360 (90); `ring` has `speedPercent`, `opacityPercent`, `smoothingPercent` (no sensitivity). (`widthMode` / `widthPercent` were removed on 2026-11-04; old files still load, the fields are ignored.) Loading and saving clamp each field; a malformed field takes its default. Both default copies are locked by `tests/fixtures/visualizer-settings-defaults.json`.

### 2026-11-04: whole window, behind everything; side zones removed

The owner compared side zones above the content with one effect behind it and chose the latter as the only mode:

- The canvas is fixed over the whole window (custom title bar and dock included), a child of `.now-playing-overlay` with `z-index: -1`. The overlay is its own stacking context (z-index 20), so the canvas paints after the overlay's transparent background and before every child of the overlay (top bar, cover, lyrics, buttons); the dock (21) and the title bar (50) are above the overlay, the cover backdrop (15) below. A fixed box is not clipped by the overlay's `overflow: hidden`; the overlay must not get a transform / filter / contain, which would make it the fixed box's containing block (a test locks this).
- One effect over the whole area: five horizontal ribbons, the band axis is x (low frequencies left), a 5-tap weighted blur of the bands (`band(x)`), ribbon width in device pixels of the height (the approved preview). No mirroring, no side zones, no width calculation, no minimum-width condition.
- `widthMode` / `widthPercent` and their controls are removed.
- Styles: each style is a fragment shader on a shared prelude (uniforms + `band()`), drawn on the full-window quad with its own WebGL program; band data, smoothing, colours and activation are shared, so another style is one more shader with the same inputs.

### 2026-11-04: particles style and a shared speed

- Second style `particles` (approved preview): 700 points drawn with `gl.POINTS` and additive blending (`ONE, ONE`). Each particle has a static vec3 seed (one buffer, created once); everything else is computed in the vertex shader from the seed, the time, the bands texture and a single CPU-integrated `flow` (`dt * speed * (0.15 + energy * 1.25 + bass * 1.5)`, bass = the part of the 6 lowest bands' mean above 0.45, doubled (bands 0-5 are 60-124 Hz at 44.1 kHz and above), rising with 0.5 and falling with 0.08 per 1/60 s, made frame-rate independent). Each particle's colour is a fixed random mix between the text and accent colours.
- Direction: `outward` / `inward` move radially from the cover centre over the full circle (1.4 spread factor, aspect corrected); `linear` covers the whole window along `angleDeg` (0 = right, 90 = up, counter-clockwise; D = half the diagonal). The cover centre is measured only when the cover or the window is resized (window centre without a cover), never per frame.
- `speedPercent` is one setting for both styles (no style-specific rule): the shader time is accumulated on the CPU as `dt * speed` (so a change never jumps) and the particles' flow is multiplied by the same factor.
- Styles are entries of `VISUALIZER_EFFECTS` (shaders, static vertex data, primitive, blending); each has its own program, switching swaps the program on the same canvas, and the band data, smoothing, colours, activation and context-loss handling stay shared.
- Not verified: the particles read the bands texture in the vertex shader; a GPU without vertex texture units fails to build the program and the effect stops (no device test yet).

### 2026-11-04: ring spectrum style

- Third style `ring` (approved preview), on the same full-window canvas and pipeline; no ring-specific rules; its settings are the per-style set below (speed, opacity and smoothing).
- Centre: the centre of the lyrics area (`.now-playing-lyrics`), measured on layout changes only (ResizeObserver on the cover, the lyrics and the card, a MutationObserver on the card's children for pane swaps, window resize); the window centre without it. m = 2 × the shortest distance from the centre to a window edge; inner radius 0.31 m, pulsing with the bass (× (1 + 0.12 × bass)), the longest bar 0.15 m, so the outer edge stays in the window.
- 96 bars = the 48 bands mirrored left and right (`u = |angle| / pi`), the bands texture sampled NEAREST per segment; bar length `reach × (0.04 + 0.96 a)`, `a = level²`; half width 0.26 of the segment arc with a 1.5 px edge; faded in over the first and out over the last 45 % of the bar; no glow and no inner ring line.
- Levels: after the shared smoothing, each band is divided by its own running mean (time constant 3 s): `clamp(shown / (mean × 1.8 + 0.04), 0, 1)`, so an always-loud band is not always the tallest bar. This is the ring's own `prepareBands` step (with its `bandState`); the shared pipeline is unchanged for the other styles.
- Rotation `rot += dt × speed × (0.02 + energy × 0.04 + bass × 0.6)`; the bars turn by `-rot` in angle while the colour gradient (`0.5 + 0.5 sin(angle + rot)` between the text and accent colours) turns the other way at the same rate.

### 2026-11-04: paced playhead and non-overlapping Android hand-offs (both platforms)

- Measured on the phone NX809J (debug build, CDP, Now Playing open, playing): the page drew, the levels were fine (max ~206), but `visualizer-bands` arrived only ~8 times per second (Windows: 60). The page treats more than 150 ms without data as silence (`VISUALIZER_STALE_MS`) and let the bands fall, so the particles stayed minimal.
- Cause: Media3 hands the processors ~100 ms decoder buffers; the Kotlin tap's ~6 hand-offs of one buffer arrived almost at once, and the emitter only ever saw the newest state each 1/60 s, so about 8 distinct frames per second. Second bug: each hand-off was the full newest 2048-sample window (overlapping its predecessors) and `push_interleaved` appended them as continuous audio, so the ring held duplicated audio.
- Fix, Android tap: each hand-off carries only the mono samples since the previous one (`sampleRate / 60` per hand-off, continuous; the concatenated hand-offs are the mono signal). The JNI signature `(FloatArray, Int)` is unchanged; the array is sized once per stream format at the flush and reused. A flush or the tap switching on drops a partial hand-off.
- Fix, shared analyzer (`player-visualizer`, used by `visualizer.rs` for both platforms): a playhead in mono samples since the last reset. Each emitter frame advances it by `elapsed wall time × sample rate` and clamps it to `[received − max lead, received]` with max lead = `MAX_LEAD_SECONDS` (0.25 s) at the current rate, at most `RING − LONG_WINDOW` samples: it never passes the newest received sample, and when it falls further behind (a large burst, e.g. the sink filling up at a track start) it jumps forward. Both FFT windows end at the playhead. `RING` = 2^18 samples (over 0.5 s at up to 384 kHz; allocated once, a reset only rewinds the counters, so the audio thread never clears or allocates). A rate/channel change or reset rewinds the ring and the playhead. The gate's "no new audio" test uses `cursor()` (whole samples the playhead moved since creation, never reset), not the arrival counter, so a frame is sent each tick while the playhead moves and nothing once it stops at the last sample.
- Effect: bursts of 100 ms every 100 ms give about 60 distinct frames per second (unit test with a fake clock), the playhead is monotonic and no sample is duplicated. With smooth input (Windows' 10 ms pieces) the playhead stays within the newest piece, i.e. the frames show the newest audio as before. No platform-specific rule: the same analyzer and emitter run on both platforms.
- The pacing adds up to about one decoder buffer (~100 ms) of delay to Android's frames on top of the existing, uncompensated output latency. A hand-off that meets the emitter holding the analyzer lock is still dropped (`try_lock`); it now leaves a gap of 1/60 s in the ring instead of being covered by the next overlapping window.
- Not verified on a device yet: the frame rate and CPU on the phone after the fix.

### 2026-11-04: hi-res tracks bypassed the chain tap; tap moved to the sink

- Measured on the phone NX809J (debug build, logcat probes): a 44.1 kHz MP3 was tapped (~55 hand-offs/s), but from the next track, a 24-bit FLAC (shared float AudioTrack, the same route and output encoding float), the processor's `queueInput` was never called again and the effect showed nothing.
- Cause (Media3 1.11.1 bytecode, `DefaultAudioSink.configure`): the pipeline is `availableAudioProcessors` (trimming, channel mapping) plus either `[toFloatPcmAudioProcessor]` when `shouldUseFloatOutput(inputEncoding)` (`enableFloatOutput && Util.isEncodingHighResolutionPcm`: 24/32-bit integer, float, double, either byte order) or `[toInt16PcmAudioProcessor] + audioProcessorChain.getAudioProcessors()` otherwise. With float output on, every high-resolution input skips the app's whole `FloatAwareAudioProcessorChain`. The Rust converters (FLAC, WavPack, DSD to PCM) serve 32-bit float WAV, so none of their tracks reached the tap; only 8/16-bit decoder output (MP3, AAC, ...) did.
- Fix: the tap wraps the sink (`VisualizerTapAudioSink`, built in `PlaybackService`'s `buildAudioSink`). Every buffer a renderer plays passes `handleBuffer`, before the processors and before the output provider, so every PCM encoding (8/16/24/32-bit integer, float, double, little or big endian) and every route (AudioTrack, Bluetooth, the USB exclusive output, bit-perfect or not) passes it. It calls the wrapped sink first and then reads only the bytes it consumed (position before/after, absolute reads; a frame split by a partial consumption is carried in a preallocated frame), so the data is never changed or delayed. Not tapped: non-PCM (encoded passthrough, offload) and native DSD (`UsbExclusiveEngine.source.nativeDsd` at configure). Configure, flush, reset and the tap switching on drop a partial hand-off. The hand-off contract (new mono samples only, `sampleRate / 60` per hand-off, JNI `nativeOnVisualizerPcm(FloatArray, Int)`) and the Rust side are unchanged; the chain processor (`VisualizerTapAudioProcessor`) is removed.
- The tap now sees the sink's input: before Media3's speed processor and before the DSD gain processor (which, for the same Media3 reason, is not applied to the DSD converter's float output either; reported separately, ADR 0016; superseded by "shared output stage" below: the gain now runs in the same wrapper, before the tap).
- Verified on the phone (debug build + CDP): a 48 kHz / 24-bit FLAC now delivers ~51 frames/s. Not verified yet: WavPack, DSD to PCM and USB exclusive tracks.

### 2026-11-04: shared output stage; the tap comes after the DSD gain

- Owner decision (hard rule): on Android every audio effect is applied at the Media3 output side, in the sink wrapper around `DefaultAudioSink`, never in the app's processor chain or on the decoder side (ADR 0016 has the DSD gain part).
- `VisualizerTapAudioSink` became `OutputEffectsAudioSink`, one `ForwardingAudioSink` hosting the output-stage effects in a fixed order: `DsdOutputGain` first (it changes the samples), then `VisualizerPcmTap` (it reads what the wrapped sink consumed of the buffer actually handed to it, so the effect shows what is heard, gain included). The tap's behaviour and hand-off contract are unchanged; for every track the gain does not touch, the tap reads the caller's buffer exactly as before.
- Tested: `OutputEffectsAudioSinkTest.theTapSeesTheScaledSamples`; the tap's own tests are `VisualizerPcmTapTest`.

### 2026-11-04: the Android tap is stereo

- Owner decision: the MilkDrop effect needs true left and right waveforms from the start, so the Android tap no longer downmixes to mono. `VisualizerPcmTap` produces a stereo pair per frame: 1 channel gives (s, s); 2 channels give (L, R); more than 2 give L = the mean of the even-indexed channels and R = the mean of the odd-indexed ones (the same rule as `BandAnalyzer::push_interleaved`, documented in ADR 0058).
- Hand-off contract otherwise unchanged: only new samples, `sampleRate / 60` frames per hand-off, continuous, no overlap, one preallocated array (now 2 x frames floats, interleaved L, R, L, R, ...). The JNI signature `nativeOnVisualizerPcm(FloatArray, Int)` is unchanged (the array length is 2 x the frames); `android_visualizer_tap.rs` passes `tap(samples, rate, 2)`, so the shared analyzer treats it as ordinary 2-channel interleaved audio. Flush, reset, active and partial-consumption rules are unchanged.
- Cost: twice the floats across the JNI copy per hand-off (1600 instead of 800 floats at 48 kHz, 60 times a second). No platform-specific rule: Windows pushes its interleaved PCM through the same `push_interleaved`.
- Tested: `VisualizerPcmTapTest` (stereo pairs for 1/2/6 and 3 channels, every PCM encoding, continuity across splits, 48 kHz and 44.1 kHz cadence, flush), `OutputEffectsAudioSinkTest`, and the Rust `android_visualizer_tap` tests. Not yet verified on a device.

### 2026-11-04: ring shader precision on mobile GPUs

- The ring drew nothing on the phone although the bands arrived and the program linked. Its fragment shader works in device pixels (`vPx`, the canvas is 1216 × 2688 there); `length(vPx - ringCenter)` squares values up to ~2700, which overflows a real 16-bit `mediump` float (max 65504) on mobile GPUs; desktop `mediump` is 32-bit, so Windows was fine. Measured on the phone with the shader on a full-size canvas: `mediump` 0 pixels, `highp` 57592 pixels.
- Fix: the ring fragment shader declares `precision highp float` under `GL_FRAGMENT_PRECISION_HIGH` (mediump only where the GPU has no high precision). The ribbons and particles shaders keep their values small (normalised coordinates; an overflowing Gaussian term only goes to 0).

### 2026-11-04: new effects use WebGL 2

- The three styles (ribbons, particles, ring) use WebGL 1 (`getContext('webgl')`, GLSL ES 1.00) and need nothing from WebGL 2. The owner decided that every NEW effect is developed on WebGL 2 (`getContext('webgl2')`, GLSL ES 3.00; integer/variable loops and indexing, `R8`/float textures, instancing, transform feedback, multiple render targets), WebGL 1 looking too old; both WebView2 and the Android WebView support it, so a new effect has no WebGL 1 fallback branch. The existing three stay on WebGL 1 until the owner decides to migrate them (one program per style already, so a migration is per style). Root AGENTS.md hard rule.

### 2026-11-04: every style keeps its own settings

- Before, the six settings were one flat set shared by all styles, so changing a slider while looking at one style silently changed the others, and the tab showed controls a style ignores. Now `visualizer` holds `enabled` and `style` (global) plus one object per style, and the 「特效」 tab shows only what the selected style uses. Switching the style shows that style's own saved values at once; a slider writes only into the shown style's object.
- What each style uses (verified in the code): speed, opacity and smoothing: all three. Sensitivity (the band gain, `visualizerTargetsFromBands`): none any more; 聲音靈敏度 was removed (owner's decision) and every style is fixed at 100 % (`VISUALIZER_SENSITIVITY_PERCENT`). (The ring never had one: it normalises every band against its own running mean, `visualizerRingLevels`, which cancels a gain.) Spread mode: particles only; angle: particles in the `linear` spread mode only (the tab hides the angle slider otherwise). Only the used keys are stored per style (`tests/fixtures/visualizer-settings-defaults.json` `styleKeys`).
- Schema: `{ enabled, style, ribbons: { speedPercent, opacityPercent, smoothingPercent }, particles: { …same three, spreadMode, angleDeg }, ring: { speedPercent, opacityPercent, smoothingPercent } }` (聲音靈敏度 `sensitivityPercent` removed, fixed at 100 %, owner's decision; a stored `sensitivityPercent` or older `intensityPercent` is ignored and not written back). Renames: `intensityPercent` to `sensitivityPercent`, `particleDirection` to `spreadMode`, `particleAngleDeg` to `angleDeg`. Ranges and defaults are unchanged.
- Migration (one time, on load, Rust `lenient_visualizer` and the page's `normalizeVisualizerSettings`, same rule): a value missing from a style's own object is read from the old top-level key of the same setting, so a flat file copies its speed, opacity and smoothing into every style that uses them (its old `intensityPercent` is ignored) and its direction and angle into the particles. The next save writes the new shape only; the old top-level keys are gone. No new storage location (still `settings.json` `visualizer`, still in the backup). Tested with a real flat JSON round trip (`a_flat_visualizer_file_seeds_every_style_once`).
- Names on the tab (plain words for what a control adjusts): 動畫速度 (how fast the ribbons flow, the particles drift and the ring turns), 不透明度 (100 % is fully opaque; the old 「透明度」 pointed the wrong way), 回落柔和度 (0 % follows the sound at once, higher falls back more slowly), 擴散方式, 飄動角度 (the former 聲音靈敏度 slider is removed, fixed at 100 %). Each slider shows its hint under it (`.source-muted-note`); only shared classes. No special-case rule: all styles go through the same table, the same normalisation and the same writer.

## Not done / future

- **Output latency compensation.** The taps see audio before the device plays it (the output buffer, Bluetooth codec delay), so the effect runs slightly ahead. Compensating needs the output latency per path; deliberately out of scope for now.
- No effect for DSD native / DoP (no PCM).

## Alternatives considered

- Web Audio `AnalyserNode` in the page: no audio reaches the WebView.
- Sending raw PCM or full FFT frames to the page: tens of times more IPC than 48 bytes per frame.
- A higher event rate (120 Hz): doubles IPC and FFT work for little visible gain, since the page smooths between events.
