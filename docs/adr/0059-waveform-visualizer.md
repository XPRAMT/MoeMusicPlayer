# Horizontal waveform effect style

Status: Accepted; implemented (settings, canvas component, controls, unit and source tests). Not yet checked on a device after the 2026-11-04 revision: the shader has only been seen through temporary previews on the Windows player.

## Context

The owner wants a fifth Now Playing effect style (`waveform`, "水平波形") that is plainer than MilkDrop: one or two horizontal curves along the window that move with the music. The look was approved from temporary preview scripts run on the real player (a single WebGL 2 fragment shader over a small `R8` texture). The first version drew a 1024-sample waveform (`visualizer_waveform`, ADR 0058); the owner then asked for the look of the band-based previews, which is the decision below.

## Decision

### Data: the same 96 bands as every other band style

The style listens to the `visualizer-bands` event (96 values 0..255: the left channel's 48 bands, then the right channel's 48) and tells Rust it is active with `set_visualizer_active`, exactly like `NowPlayingVisualizer`. It does **not** call `visualizer_waveform` (that command stays MilkDrop-only). Shared functions are reused, nothing is invented for this style: `isVisualizerActive` (playback is no condition; paused playback sends silence and the effect keeps moving), `visualizerTargetsFromBands` (the sensitivity), `visualizerMixTargets`, `stepVisualizerBands` (the smoothing, "回落柔和度" = `smoothingPercent`), `stepVisualizerEnergy`, `stepVisualizerBass` and `visualizerFlowStep` (the colour flow and the beat brightness).

The 96 smoothed levels become a 48 x 3 `R8` texture (`waveformTextureBytes`, a fixed `Uint8Array(144)`): row 0 the mean of left and right, row 1 the left channel, row 2 the right channel. The mix row is the mean of the two smoothed channels, as in the approved preview, not a smoothed mix: the follower is asymmetric (fast attack, slow release), so the two are not identical, and the approved look is the former. The shader fetches four neighbouring texels with `texelFetch` (nearest filtering) and evaluates a Catmull-Rom cubic, so the curve passes through every band value and spans the whole window width (lowest band at the left edge, highest at the right), clamped at `max(., 0)`.

### Settings (`visualizer.waveform`)

| key | range / values | default | meaning |
| --- | --- | --- | --- |
| `heightPercent` | 1-100 | 18 | height of the curve at a full-scale (1.0) band, as a share of the line's **available space**: the distance from its rest line to the window edge its peaks point to (below) |
| `speedPercent` | 10-200 | 100 | shared colour-flow speed |
| `sensitivityPercent` | 1-100 | 100 | shared |
| `opacityPercent` | 1-100 | 85 | shared |
| `smoothingPercent` | 0-100 | 60 | shared |
| `laneCount` | 1 or 2 | 1 | 1 = one line on the left/right mix; 2 = the upper line on the left channel, the lower line on the right channel |
| `fill` | bool | true | filled areas, or thin lines (all lines together) |
| `fillStyle` | `edge` / `center` | `center` | the shading of a filled shape (below); only meaningful with `fill` |
| `fillDirection` | `up` / `down` | `down` | which side of one filled line is filled (UI 填色位置: 上方 / 下方); it never changes the peak direction (always up for one line); **only** meaningful with one line and `fill` |
| `positionPercent` | 0-100 | 50 | the centre, as a share of the window height (0 = top edge, 100 = bottom edge): one line rests on it, two lines rest at centre - gap / 2 and centre + gap / 2 |
| `gapPercent` | 0-100 | 50 | the distance between the two lines' rest lines, as a share of the window height; only meaningful with two lines |
| `frequencyScale` | bool | false | a row of frequency labels along the bottom of the window (below) |

Rust (`lenient_visualizer`, `VisualizerWaveform`) and the page (`normalizeVisualizerSettings`) follow the same rules and are locked by `tests/fixtures/visualizer-settings-defaults.json` and tests on both sides. Loading is lenient: every number is clamped; `laneCount` accepts only a whole number, clamped to 1..2, and anything else (a fraction, a string, a boolean, null) is the default 1.

Why a centre and a gap (not a rest line per lane): the owner wants two lines symmetric about one centre with a chosen spacing, and the two sliders 垂直位置 and 間距 then store exactly what they show; one lane uses the same 垂直位置 value, so there is one position setting for both lane counts and no derived or rounded values. The defaults (centre 50, gap 50) give the earlier default two-line picture (rest lines 25 and 75); one line now rests at 50 by default (it was 75).

**Reading a file with a rest line per lane** (`lanes[i].positionPercent`, the shape before the centre and the gap): the gap is the distance between the two lines; the centre is lane 1's line with one lane (the shown line does not move) and the midpoint of the two lines with two lanes (rounded, so an odd distance can move the lines by half a percent); a missing or malformed old lane takes its old default (75, 25). A present `positionPercent` / `gapPercent` wins over `lanes`; the next save writes only the new keys. With two lanes the left channel is now always the upper line; an old two-lane file whose lane 1 was the lower line therefore shows the channels on the other sides.

**No migration of the first version's file.** That version stored `lanes[i].enabled/fill/fillStyle/fillDirection`. The style had just been added and existed only on the owner's two machines, whose stored values happen to equal the new defaults, so the old keys are simply ignored on load (missing values take the defaults) and the next save writes the new shape.

### Drawing rules (one shader for one and two lines)

A line k is a curve `y_k(x) = rest_k * H + sign_k * level_k(x) * amp_k * H` (pixels from the top, `H` the canvas height, `level` the cubic of its texture row). `waveformUniforms` fills two slots: slot 0 is the **upper** line (left channel, rest `centre - gap / 2`), slot 1 the lower one (right channel, rest `centre + gap / 2`); with gap 0 both rest on the centre and keep their roles. With one line only slot 0 is used, on the mix row at the centre. `sign` is -1 (the peak points up) or +1 (points down). A rest line past a window edge is drawn there, partly or wholly off screen; nothing moves it back.

- Height, every style: `amp_k = heightPercent / 100 * available_k`, `available_k` = the rest line's distance to the window edge its peaks point to (peak up: `rest_k`; peak down: `1 - rest_k`; clamped to 0..1, so a line at or past that edge stays flat). One line always peaks up, so it always uses its distance to the top edge. Example: one line at 30 % (thin, filled down or filled up), available 0.30, height 90 % gives 0.27 of the window. The shader gets one amplitude per slot (`uAmp[2]`); the stored setting is not changed.

- Two lines, every style: the peaks point away from the centre (upper line up, lower line down), so the picture is symmetric about the centre.
- Two lines, `fill` off: two thin lines mirroring each other. Thin line = core `1 - smoothstep(0.4 dpr, 2.2 dpr, d)` plus glow `exp(-d / (14 dpr)) * 0.35`, `d` the distance to the curve polyline: 48 segments of 2 dpr device pixels whose vertices sit on a fixed grid (first vertex `floor(x / s) * s - 24 s`, `s` = 2 dpr, so ±48 dpr around x). The grid makes every pixel column measure against the same vertices: a polyline starting at each fragment's own x cut sharp peaks differently column by column (uneven thickness, vertical glow stripes), and 8 dpr segments were as long as one band's spacing on a narrow phone window. The ±48 dpr reach is for the glow: in a CPU model of the shader (748×1654, dpr 2, sharp peaks) ±24 dpr left a column-to-column glow step of up to 0.064 (about 14/255 at 85 % opacity), ±48 dpr at most 0.011 (about 2/255). The core uses the defined edge order (GLSL ES leaves `edge0 >= edge1` undefined); the two strengths add and are clamped.
- Two lines, `fill` on, `edge`: from the top edge down to the upper line and from the lower line down to the bottom edge, the middle (the gap) empty. At rest the two fills end at the rest lines; with sound the peaks point into the fills (upper up, lower down), so the empty middle widens where it is loud and the fills never overlap. With gap 0 the fills meet at the centre at rest, separated only by their two 26-device-pixel feathers, and pull apart with sound. Intensity next to a window edge: `0.04 + 0.62 * exp(-distance to that edge / (0.2 H))`, times the curve feather `smoothstep(0, 26 dpr, distance to the curve)`.
- Two lines, `fill` on, `center`: the band between the two lines; a louder sound makes the band wider (with gap 0 nothing is drawn at rest). Intensity `0.18 + 0.5 * (1 - |y - midpoint| / halfwidth)`, times `smoothstep(0, 26 dpr, min(y - upper, lower - y))`.
- One line, `fill` off: a thin line, peak up.
- One line, `fill` on: peaks up whatever the fill side; `fillDirection` only chooses the filled side (`uDirUp`): `down` fills from the curve to the bottom edge, `up` from the curve to the top edge (the peaks then point into the fill). `edge`: the same `0.04 + 0.62 * exp(-distance to the filled-toward window edge / (0.2 H))`; `center`: `0.22 + 0.5 * exp(-depth / (0.22 H))`, `depth` the distance below (above) the curve; both times the feather `smoothstep(0, 26 dpr, depth)`.
- Colour: along x between the text colour (`--text-rgb`) and the accent (`--accent-rgb`) with `t = 0.5 + 0.5 * sin(x / W * 9.4248 + flow)`, brightness times `1 + beat * 0.6` where `beat` is the shared bass value; premultiplied alpha, blended with `ONE, ONE_MINUS_SRC_ALPHA`. Colour contrast on bright themes is not handled (not asked for).

Why one program: the two-line `edge` shape is the one-line `edge` shape applied once to each line from its own window edge, the thin lines are the same function for one or two slots, and the `center` shadings differ only in whether the second curve exists. Only uniforms differ (`uTwo`, `uFill`, `uGrad`, `uDirUp`, the per-slot `uRow/uPos/uSign/uAmp`), uploaded when the settings change.

### Frequency scale (`frequencyScale`)

Approved from a temporary preview on the player: only numbers, no tick lines: 100, 250, 500, 1k, 2k, 4k, 8k, 16k (no 20k), `--font-caption`, the shared muted text colour `--muted`, tabular numerals, no wrapping, `pointer-events: none`. `WaveformVisualizer.svelte` renders it right after its canvas, in the same layer (`position: fixed; z-index: -1`, left 0 / right 0 over the whole window like the canvas, so later in the DOM paints it above the canvas), at `bottom: calc(var(--android-safe-bottom) + var(--space-4))`, and only while the canvas draws (the same `active`) and the option is on.

Each label is centred (`translateX(-50%)`) on the x of its frequency as a percentage of the width, so it follows resizes. The x must match the drawing: the shader spans the 48 bands over the width with band i at `i / 47`, and band k covers `[LOW * r^(k / 48), LOW * r^((k + 1) / 48))` with `LOW` = 60 Hz, `r = high / LOW`, `high = min(20 kHz, sample rate / 2)` (`player-visualizer` `LOW_HZ`, `HIGH_HZ`, `band_high_hz`). A label sits at the geometric centre of its band: `k = 48 * ln(f / LOW) / ln(high / LOW) - 0.5`, `x = k / 47` (`frequencyScaleLabels(highHz)`, pure, in `waveform-visualizer.js`); a label with x outside 0..1 is not shown. At 44.1 / 48 kHz: 100 7.92 %, 250 24.03 %, 500 36.21 %, 1k 48.40 %, 2k 60.58 %, 4k 72.77 %, 8k 84.96 %, 16k 97.14 %; at 32 kHz the 16k label is not shown.

`high` depends on the rate the analyzer runs at (a 32 kHz file gives 16 kHz), which only the back end knows: the emitter adds `highHz` (`BandAnalyzer::high_hz`) to every `visualizer-bands` payload. Windows and Android share the emitter (the Android tap feeds the same `pcm_tap`), so there is one code path. The playing track's rate from the playback snapshot was not used because the analyzer sees the output PCM, whose rate can differ from the file's (resampling, the Android mixer rate). The constants and label positions are pinned by the `frequencyScale` vectors in `tests/fixtures/visualizer-vectors.json`, checked by the Rust `shared_vectors` test (each label lies in the band whose centre it claims) and by the front-end tests.

### A separate WebGL 2 canvas component

`WaveformVisualizer.svelte` owns its canvas, like `MilkdropVisualizer.svelte`. A canvas cannot be both a WebGL 1 and a WebGL 2 context, and `NowPlayingVisualizer.svelte` is WebGL 1 (new effects are WebGL 2 by owner rule, ADR 0056), so the style cannot live in the existing component. `App.svelte` mounts exactly one effect component per style; switching destroys the other one, so there is no idle rAF. The canvas is fixed behind every overlay child (the first child of `.now-playing-overlay`, `position: fixed; inset: 0; z-index: -1; pointer-events: none`). Per frame the CPU does one smoothing step and uploads 144 bytes with `texSubImage2D`; settings uniforms, colours and the canvas size are uploaded only when they change; nothing is allocated. The canvas size is the window times `min(2, devicePixelRatio)`, applied on resize only: the thin-line mode evaluates up to 26 cubic curves per pixel, and the cap keeps the cost bounded on very dense screens (kept from the first version).

### Not done on purpose

- No colour-contrast handling; no per-line colour, height or channel choice.
- No old-file migration (above).
- The sampled-waveform analysis of the first version (auto gain, RMS beat, positive/negative smoothing) is gone; the shared band functions replaced it.

## 2026-11-04 revision

The first version (commit 2d8bb13c) drew a 1024-point sampled waveform from `visualizer_waveform` with per-lane enable/fill/style/direction settings and its own analysis. The owner reviewed temporary previews of the band-based curves and confirmed the rules above, so the data source, the settings shape (`laneCount`, one shared `fill`/`fillStyle`/`fillDirection`, lanes reduced to a position) and the drawing rules were replaced. The default height is 18 because the unit changed: it is now the height of a full-scale band, not half the peak-to-peak of a sample curve.

## Consequences

- `VISUALIZER_STYLE_KEYS.waveform` is the list of settings the 特效 tab reads; the tab shows the shared sliders, 條數, 填滿, 填色方式 (only with 填滿), 填色位置 (上方 / 下方, only with one line and 填滿) the vertical position(s) and 頻率刻度 (`docs/status/ui.md`).
- Unverified: the shader on real devices (Windows WebView2 only through previews; Android WebView not at all), the GPU cost at 4K in the thin-line mode, and how the curves look on bright themes.
