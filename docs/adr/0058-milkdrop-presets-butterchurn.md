# MilkDrop presets drawn by Butterchurn

Status: Accepted; back end implemented (unit tests only: waveform feed, preset library, settings). The page (engine, preset browser) is the front end's part and is described in `docs/status/ui.md`. Nothing has run on a device yet.

## Context

The owner wants the community MilkDrop presets as a fourth Now Playing effect style (`milkdrop`), next to ribbons, particles and ring (ADR 0056). The engine is Butterchurn (MIT, WebGL 2 port of MilkDrop 2). The page draws; the back end provides audio, a preset library and the settings.

Butterchurn does not take bands. Per frame it wants three 1024-byte time-domain arrays (mixed, left, right; 128 = zero, like `AnalyserNode.getByteTimeDomainData`), runs its own FFT on them and derives its bass/mid/treble from fixed bin ranges that assume a 44.1 kHz stream (bin width 44100 / 1024 Hz). The 48 log bands of ADR 0056 are useless to it.

## Decision

### Audio contract: one binary waveform per frame

- `BandAnalyzer::waveform_into` / `waveform` (`crates/player-visualizer`) return `WAVEFORM_BYTES = 3072` bytes: mixed `[0..1024)`, left `[1024..2048)`, right `[2048..3072)`. A byte is `clamp(round(128 + 128 * sample), 0, 255)`.
- The window is the **44.1 kHz-equivalent** one: the last `1024 * sample_rate / 44100` frames ending at the **playhead** (the same ring and playhead as the bands, so bursty Android input is paced the same way), resampled to exactly 1024 samples. Why: with that window a sine of f Hz has the same shape and period count in the 1024 bytes at every source rate, so Butterchurn's fixed bin ranges mean the same frequencies; feeding raw 1024 samples of a 96 kHz stream would shift every frequency up by 2.18. Resampling: the mean of each output sample's source span when the rate is higher (48k, 96k, 176.4k, 352.8k...), linear interpolation when it is lower (22.05k...). Equal to 44.1 kHz it is the identity. The mean is a crude low-pass, which is enough here: the engine's own analysis is coarse, and aliasing from decimation would show up as false treble.
- Availability is the rule of `bands()` (the playhead is at least one analysis window past the last reset) and at least one waveform span (8192 frames at 352.8 kHz).
- Channels: left is channel 0, right is channel 1 (a mono source repeats channel 0 in both), mixed is the mean of all channels. Surround channels beyond the second only count in the mix. The analyzer keeps one extra ring per side (2^18 floats each); the mix ring is the same one the bands use.
- Transport: the Tauri command `visualizer_waveform` returns the 3072 bytes as one binary `tauri::ipc::Response` (an `ArrayBuffer` on the page, no JSON). The page calls it once per animation frame while the style is shown. It locks the analyzer for a few microseconds (like the emitter); the audio tap still only `try_lock`s and never waits. Nothing available (inactive, or not enough audio yet) returns 3072 bytes of 128.
- Silence while paused: with no new audio the playhead stops and the analyzer would keep returning the last window. A playhead that has not moved for 150 ms (`WAVEFORM_STALE_AFTER`, the same stale rule as the bands falling to zero) therefore reads as 128-fill, so a paused effect behaves exactly like silence.
- The existing `set_visualizer_active` keeps controlling activity: the emitter thread keeps advancing the playhead whenever the effect is active, whatever style is shown.

Rejected: feeding the 48 bands (Butterchurn cannot use them; faking a waveform from bands is wrong); a Web Audio node in the page (neither platform has the samples in the WebView, ADR 0056); a JSON event per frame with 3072 numbers (about 10 KB of text at 60 Hz).

### Stereo bands for the other styles (same change)

The `visualizer-bands` event now carries 96 levels: `BandAnalyzer::stereo_bands` returns the 48 bands of the left channel (indices 0..48), then the 48 of the right channel (48..96), from the same window at the playhead (two FFTs per frame instead of one; a mono source repeats its channel, so both halves are equal). The page averages the halves for ribbons and particles and shows the left/right halves on the two halves of the ring. The mixed `bands()` is kept for tests and other callers. The all-zero frame gate works on the 96 values.

### Preset library: `src-tauri/src/milkdrop_presets.rs`

Presets are **not bundled**. The user browses the online list, previews a preset live with the music, and installs the ones they want; installed presets are files and work offline.

Source: the `jberg/butterchurn-presets` repository (constant `REPOSITORY`), branch `master`, directory `presets/full/` (504 files, one JSON per preset, `<author> - <title>.json`, about 12 KB each). Verified on 2026-11-04: `presets/converted/` holds the Butterchurn 3 beta format (`*_eqs_eel` keys, `version: 2`), which Butterchurn 2.6 (the version the page uses) cannot load; `presets/full/` has the 2.x format (`init_eqs_str`, `frame_eqs_str`, `pixel_eqs_str`, `warp`, `comp` plus the extra `_eel` and `_hlsl` fields, which the engine ignores). Both directories list the same 504 presets. `presets/milkdrop/` holds the original `.milk` files and is not used. The repository root tree is walked non-recursively: `master` -> `presets` -> `full` by sha, three requests, so neither the 1000-entry limit of the contents API nor the truncation of recursive trees applies (`truncated: true` anywhere is treated as a failure). Preset files come from `raw.githubusercontent.com`, which has no API rate limit.

Commands (all `async`; every online one is fail-soft):

- `milkdrop_online_list()` -> `[{ name }]`, sorted case-insensitively. Cached in memory and in `milkdrop-online-list.json` (user data directory) with a 24 h TTL; after that it is revalidated with `If-None-Match` on the root tree (one request, and a 304 does not count against GitHub's 60 requests per hour; a changed repository costs three). A failed refresh keeps the last list and is retried after 5 minutes; the error text is returned only when there is no list at all.
- `milkdrop_online_fetch({ name })` -> the preset JSON text. The name must be in the cached list; the URL is built only from the constants and the repository file name that belongs to that list entry, percent-encoded. The response is limited to 512 KB and validated.
- `milkdrop_installed()` -> `[{ name, sizeBytes }]`, `milkdrop_install({ name, json })` -> `{ name, sizeBytes }`, `milkdrop_remove({ name })` (a missing preset is not an error), `milkdrop_read({ name })` -> JSON text.
- Names: the **install name** is the file name without `.json`. It is rejected when empty, over 120 characters or 240 bytes, with leading/trailing whitespace or a trailing dot, with control characters, with `\ / : * ? " < > |`, `.`/`..`, or a reserved Windows device name (`CON`, `NUL`, `COM1`...). Real repository names sometimes have trailing spaces (5 of 504) or exceed 120 characters (7, up to 148), so the online list shows an install name derived from the repository file name (trimmed, illegal characters replaced by `_`, cut to the limits, made unique case-insensitively with ` (2)`...) and remembers which file it belongs to; the page only ever handles install names.
- Validation (online, install and read): at most 512 KB, a JSON object with an object `baseVals` and at least one string among `frame_eqs_str`, `init_eqs_str`, `pixel_eqs_str`, `warp`, `comp`. A preset with only `*_eqs_eel` keys is refused as an unsupported format.

Storage: the `milkdrop-presets` folder of the per-user data directory the app already uses (`UserData/` next to the executable on Windows portable, the app data directory on Android; the same `user_data_directory` helper), one `<install name>.json` per preset, written through a temporary file, `sync_all` and a rename (atomic; a failed install leaves the old file). The installed files are data, not settings; which one the `fixed` mode shows is `fixedPreset`.

Fail-soft rules: an unreachable or misbehaving server never affects playback, the library or lyrics; no network call runs inside a database lock (the module touches no database) or on the UI thread; file work runs in `spawn_blocking`; HTTP goes through the same `HttpTransport` trait as the lyrics providers, so tests use a fake transport.

### Settings

`visualizer.style` gains `milkdrop`; `visualizer.milkdrop` is `{ opacityPercent 1..100 (100), presetMode 'cycle' | 'fixed' ('cycle'), fixedPreset string | null (null, at most 200 characters), cycleSeconds 5..600 (30), blendSeconds 0..10 (3) }`. The style uses only these (no speed, sensitivity or smoothing: Butterchurn has its own dynamics). Loading is lenient and clamped like the other styles; a file from before the style has no `milkdrop` object and gets the defaults (the old top-level keys never seed it). `VisualizerSettings` is no longer `Copy` (it owns a string). Defaults and ranges are in `tests/fixtures/visualizer-settings-defaults.json`, which the page mirrors.

### Licence position

The engine (Butterchurn) is MIT. The presets are community works by many authors and carry no explicit licence; the projectM and Butterchurn collections treat them as freely redistributable. The owner accepted this position. The app does not bundle or redistribute them: the user downloads the ones they choose from the repository, onto their own disk. The page shows attribution (the preset name carries the author) and a takedown note: a preset an author asks to have removed is dropped from the repository list and therefore from the browser; copies already installed by users stay on their disks. No special-case rule was added to the app for this source (it uses the shared transport, validation and storage code paths).

### Pace: playing versus paused (2026-11-04)

Why: Butterchurn presets run on `time` and on per-frame feedback. With silent input the engine treats bass/mid/treb as a constant mid level (its long-term average is below 0.001, so `val = att = 1`), so a paused or silent track kept moving at full speed, unlike the other three styles, whose motion follows the bands.

Rule (pure functions in `milkdrop-engine.js`, used by `MilkdropVisualizer.svelte`; one implementation for Windows and Android): silence is detected from the waveform bytes the page already fetches (`isMilkdropWaveformSilent`: every byte of the mixed window within +-1 of 128; the back end returns the 128 fill when paused or stale; a missing frame is "unknown", not silent). `milkdropPace(state, isSilent, dt)` runs once per rendered frame: silence for `SILENT_AFTER_SECONDS = 0.3` sets the target time scale to `SILENT_TIME_SCALE = 0.2`; sound sets it back to 1 at once. The scale follows the target exponentially (time constant `RAMP_SECONDS / 3`, so about 95 % in `RAMP_SECONDS = 0.5`; no jump). `renderEvery` is `SILENT_RENDER_EVERY = 2` while the ramped scale is at or below `SKIP_FRAMES_BELOW_SCALE = 0.5`, otherwise 1; it switches at the moment the scale crosses that threshold. rAF keeps running at the display rate; only every Nth frame calls `render` (and fetches a waveform). `render` gets `elapsedTime = real seconds since the last rendered frame * timeScale`, so the engine `time` slows, and the frame-based feedback slows through the skipped frames. The preset cycle timer runs on every display frame with the real clock; the blend length passed to `loadPreset` is `blendSeconds * timeScale` because the engine measures it on its own (scaled) clock, so the blend still takes about `blendSeconds` of real time (approximate while the scale is ramping). No preset-specific rule.

## Consequences

- Three rings instead of one in the analyzer (about 2 MB more memory); pushing writes three floats per frame instead of one, still allocation-free.
- The waveform is pulled per page frame (60-120 calls per second, 3 KB each) instead of pushed; the emitter keeps its 60 Hz band events for the other styles.
- `presets/full` is about twice the size of `converted`, but a preset is downloaded only when previewed or installed.
- Unverified: Butterchurn 2.6.7's tolerance of every one of the 504 presets (the page tests that), the rate at which GitHub changes the repository (the repository was last pushed to years ago), behaviour on Android devices.

Current preset display: the effect component reports the preset it is rendering (`oncurrent(name | null, { preview })`, only on change, null when stopped) to App, which shows it live in the 特效 tab (「目前顯示」/「預覽中」/「目前沒有顯示預設」). In the installed list the row of the shown preset reads 「使用中」 (fixed mode: the fixed one; cycle mode: the rendered one) and every other row has 「使用」; in fixed mode it sets the fixed preset; in cycle mode it is a one-shot jump (`jump` request, `stepMilkdropCycle`): that preset shows now with the cycle clock restarted (the full interval), leaves the rest of the round, the round continues from the remaining bag, and no setting changes.
