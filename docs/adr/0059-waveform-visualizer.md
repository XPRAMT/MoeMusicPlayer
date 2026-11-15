# Waveform effect style

Status: Accepted; implemented (settings, canvas component, controls, unit and source tests). Not yet checked on a device after the 2026-11-04 revision: the shader has only been seen through temporary previews on the Windows player. The orientation and the flip were approved from a temporary preview (CSS-rotated canvas) and are implemented in the shader; the shipped version has only been compiled and rendered in headless Chromium, not seen on the player. The shape, the line thickness, the glow and the grouped settings layout were approved from temporary previews on the player (a patched shader and an injected layout); the shipped version of those has likewise only been compiled and rendered in headless Chromium.

## Context

The owner wants a fifth Now Playing effect style (`waveform`, "波形") that is plainer than MilkDrop: one or two curves along the window that move with the music, lying horizontally (frequency left to right) or vertically (frequency top to bottom). The look was approved from temporary preview scripts run on the real player (a single WebGL 2 fragment shader over a small `R8` texture). The first version drew a 1024-sample waveform (`visualizer_waveform`, ADR 0058); the owner then asked for the look of the band-based previews, which is the decision below.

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
| `frequencyScale` | bool | false | a row of frequency labels along the bottom of the window (vertical: a column along the left edge; below) |
| `orientation` | `horizontal` / `vertical` | `horizontal` | the frequency axis: left to right with the peaks up, or top to bottom with the peaks right (below) |
| `flip` | bool | false | the low bands at the far end of the frequency axis: right (horizontal) or bottom (vertical) |
| `shape` | `curve` / `bars` / `steps` | `curve` | what is drawn through the 48 band values (below) |
| `lineWidthPercent` | 25-400 | 100 | thickness of the thin line; 100 = the original line; only meaningful without `fill` |
| `glowPercent` | 0-200 | 100 | strength of the glow around the thin line; 100 = the original glow, 0 = none; only meaningful without `fill` |

Rust (`lenient_visualizer`, `VisualizerWaveform`) and the page (`normalizeVisualizerSettings`) follow the same rules and are locked by `tests/fixtures/visualizer-settings-defaults.json` and tests on both sides. Loading is lenient: every number is clamped; `laneCount` accepts only a whole number, clamped to 1..2, and anything else (a fraction, a string, a boolean, null) is the default 1; an unknown `orientation` or `shape` and a non-boolean `flip` are the defaults; `lineWidthPercent` and `glowPercent` are rounded and clamped like every other number (a value that is no number is the default 100). `lineWidthPercent` goes past 255, so Rust stores it as `u16`.

Why a centre and a gap (not a rest line per lane): the owner wants two lines symmetric about one centre with a chosen spacing, and the two sliders 垂直位置 and 間距 then store exactly what they show; one lane uses the same 垂直位置 value, so there is one position setting for both lane counts and no derived or rounded values. The defaults (centre 50, gap 50) give the earlier default two-line picture (rest lines 25 and 75); one line now rests at 50 by default (it was 75).

**Reading a file with a rest line per lane** (`lanes[i].positionPercent`, the shape before the centre and the gap): the gap is the distance between the two lines; the centre is lane 1's line with one lane (the shown line does not move) and the midpoint of the two lines with two lanes (rounded, so an odd distance can move the lines by half a percent); a missing or malformed old lane takes its old default (75, 25). A present `positionPercent` / `gapPercent` wins over `lanes`; the next save writes only the new keys. With two lanes the left channel is now always the upper line; an old two-lane file whose lane 1 was the lower line therefore shows the channels on the other sides.

**No migration of the first version's file.** That version stored `lanes[i].enabled/fill/fillStyle/fillDirection`. The style had just been added and existed only on the owner's two machines, whose stored values happen to equal the new defaults, so the old keys are simply ignored on load (missing values take the defaults) and the next save writes the new shape.

### Orientation and flip: one drawing frame in the shader

All the rules below are written for the horizontal picture ("top" = where an up peak points). The two other settings only change which window direction those words mean, and that is done in the fragment shader, not with CSS: `main` first maps the pixel (device pixels from the window's top-left) into a drawing frame `(x, y)` with size `res`, and every later line (the cubic, the thin-line polyline, the fills, the feathers, the colour flow) only sees that frame.

- Horizontal: `x` from the left edge, `y` from the top edge, `res` = the canvas size. This is the original picture.
- Vertical: the horizontal picture turned 90 degrees clockwise: `x` from the top edge, `y` from the **right** edge, `res` = the canvas size swapped. So the low bands are at the top, an up peak points right, `positionPercent` 0 is the right edge and 100 the left edge (the horizontal 100 % = bottom becomes the left edge, as in the approved preview), the gap, the heights, the two-line mirror and the fill sides follow unchanged; `fillDirection` up / down is the right / left side.
- `flip`: `x = res.x - x`, the frequency axis only (horizontal: low bands right; vertical: low bands bottom); `y` is not touched.

Why in the shader and not by rotating the canvas with CSS (what the preview did): a rotated canvas needs swapped pixel sizes and a CSS transform that must follow every resize, and its layout box no longer equals the window; the frame mapping is five lines, the canvas keeps the window's pixel size, and since the frame is a rotation / mirror of device pixels the thin-line grid (`floor(x / s)`), the `uDpr` widths and the feathers run along the new frequency axis with the same thickness. Two uniforms (`uVertical`, `uFlip`) carry it, uploaded with the other settings uniforms.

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

### Shape, line thickness and glow

Three settings change the look without touching the geometry above (rest lines, amplitudes, peak directions, fills); each is one uniform, uploaded with the other settings uniforms.

- `shape` (`uShape` 0 / 1 / 2) only changes what `level(x, row)` returns, so every style (thin lines, both fills, one or two lines, both orientations) follows it. `curve`: the Catmull-Rom cubic above. `bars` and `steps` divide the frequency axis into 48 equal cells, cell `floor(clamp(x / W, 0, 0.99999) * 48)` at its own band value: `steps` returns that value over the whole cell; `bars` returns it only over the middle of the cell (`fract` between 0.14 and 0.86) and 0 elsewhere, so the bars are separate. The cells are the 48 equal parts of the axis, while the curve puts band i at `i / 47`; the frequency labels keep the curve's scale, so under bars and steps a label can sit up to half a cell from its band (accepted with the preview).
- `lineWidthPercent` (`uThick` = percent / 100) moves the core of the thin line: `1 - smoothstep(core0, core1, d)` with `core0 = max(0.4 + 1.3 * (uThick - 1), 0) * dpr` and `core1 = (2.2 + 1.3 * (uThick - 1)) * dpr`, i.e. the edges `1.3 * uThick -/+ 0.9` of the approved preview (a 1.8 dpr soft edge around a half width of 1.3 dpr times the factor), written from the original edges so that 100 % is exactly `smoothstep(0.4 dpr, 2.2 dpr, d)`. `core0 < core1` over the whole range (25 %: 0 and 1.225 dpr), which the shader test checks.
- `glowPercent` (`uGlow` = percent / 100) scales the glow term: `exp(-d / (14 dpr)) * 0.35 * uGlow`; 0 leaves only the core.

The colour is always the gradient of the rule above. A choice between the gradient, only the accent and only the text colour (`colorMode`) was implemented and removed the same day after the owner saw it on the player: the waveform keeps one colour rule, and a `colorMode` in a stored file is ignored (no migration).

With the defaults (curve, 100, 100) the fragment shader computes the same values as before these settings: rendered in headless Chromium against the previous shader (thin and filled, one and two lines, both orientations, pixel ratio 1 and 2), every pixel was equal.

Why one program: the two-line `edge` shape is the one-line `edge` shape applied once to each line from its own window edge, the thin lines are the same function for one or two slots, and the `center` shadings differ only in whether the second curve exists. Only uniforms differ (`uTwo`, `uFill`, `uGrad`, `uDirUp`, the per-slot `uRow/uPos/uSign/uAmp`, and `uShape`, `uThick`, `uGlow` of the next section), uploaded when the settings change.

### Frequency scale (`frequencyScale`)

Vertical and flip: the same labels and the same place along the frequency axis; `frequencyScaleLabels(highHz, orientation, flip)` returns `leftPercent` (horizontal) or `topPercent` (vertical), mirrored to `100 - value` with `flip` exactly like the shader. Vertical labels form a column at `left: calc(var(--android-safe-left) + var(--space-4))` spanning the whole window height (so a percentage is the band's y), each centred with `translateY(-50%)`. They must not sit under the title bar: the column's CSS padding is the visible band (top: the shared `--window-titlebar-height`, 32 px with the Windows custom title bar and 0 otherwise, plus `--android-safe-top` plus `--space-4`; bottom: the bottom gap of the horizontal scale). The component reads the resolved padding, the height and the line height (ResizeObserver) and `frequencyScaleLabelsInside` keeps only the labels that lie wholly inside; a label that would reach into the title bar or a system bar is left out. Moving such a label to the edge (a CSS `clamp`) was tried first and rejected: on a short window it misplaces the label and piles two labels on each other (300 px high, flipped: 8k and 16k at the same spot).


Approved from a temporary preview on the player: only numbers, no tick lines: 100, 250, 500, 1k, 2k, 4k, 8k, 16k (no 20k), `--font-caption`, the shared muted text colour `--muted`, tabular numerals, no wrapping, `pointer-events: none`. `WaveformVisualizer.svelte` renders it right after its canvas, in the same layer (`position: fixed; z-index: -1`, left 0 / right 0 over the whole window like the canvas, so later in the DOM paints it above the canvas), at `bottom: calc(var(--android-safe-bottom) + var(--space-4))`, and only while the canvas draws (the same `active`) and the option is on.

Each label is centred (`translateX(-50%)`) on the x of its frequency as a percentage of the width, so it follows resizes. The x must match the drawing: the shader spans the 48 bands over the width with band i at `i / 47`, and band k covers `[LOW * r^(k / 48), LOW * r^((k + 1) / 48))` with `LOW` = 60 Hz, `r = high / LOW`, `high = min(20 kHz, sample rate / 2)` (`player-visualizer` `LOW_HZ`, `HIGH_HZ`, `band_high_hz`). A label sits at the geometric centre of its band: `k = 48 * ln(f / LOW) / ln(high / LOW) - 0.5`, `x = k / 47` (`frequencyScaleLabels(highHz)`, pure, in `waveform-visualizer.js`); a label with x outside 0..1 is not shown. At 44.1 / 48 kHz: 100 7.92 %, 250 24.03 %, 500 36.21 %, 1k 48.40 %, 2k 60.58 %, 4k 72.77 %, 8k 84.96 %, 16k 97.14 %; at 32 kHz the 16k label is not shown.

`high` depends on the rate the analyzer runs at (a 32 kHz file gives 16 kHz), which only the back end knows: the emitter adds `highHz` (`BandAnalyzer::high_hz`) to every `visualizer-bands` payload. Windows and Android share the emitter (the Android tap feeds the same `pcm_tap`), so there is one code path. The playing track's rate from the playback snapshot was not used because the analyzer sees the output PCM, whose rate can differ from the file's (resampling, the Android mixer rate). The constants and label positions are pinned by the `frequencyScale` vectors in `tests/fixtures/visualizer-vectors.json`, checked by the Rust `shared_vectors` test (each label lies in the band whose centre it claims) and by the front-end tests.

### A separate WebGL 2 canvas component

`WaveformVisualizer.svelte` owns its canvas, like `MilkdropVisualizer.svelte`. A canvas cannot be both a WebGL 1 and a WebGL 2 context, and `NowPlayingVisualizer.svelte` is WebGL 1 (new effects are WebGL 2 by owner rule, ADR 0056), so the style cannot live in the existing component. `App.svelte` mounts exactly one effect component per style; switching destroys the other one, so there is no idle rAF. The canvas is fixed behind every overlay child (the first child of `.now-playing-overlay`, `position: fixed; inset: 0; z-index: -1; pointer-events: none`). Per frame the CPU does one smoothing step and uploads 144 bytes with `texSubImage2D`; settings uniforms, colours and the canvas size are uploaded only when they change; nothing is allocated. The canvas size is the window times `min(2, devicePixelRatio)`, applied on resize only: the thin-line mode evaluates up to 26 cubic curves per pixel, and the cap keeps the cost bounded on very dense screens (kept from the first version).

### Settings layout (the 特效 tab)

Only for the waveform style, the tab shows four titled groups right under the style cards (the shared `.settings-subsection` with a `.settings-panel-header` `h3`); the other styles keep the shared slider loop below their own cards. The owner approved the layout from an injected preview on the player.

1. 版面: 方向 (水平 / 垂直), 條數 (1 條 / 2 條（左右聲道）), the position slider (垂直位置, vertical: 水平位置, with its hint), 間距 (only with two lines, with its hint), the 翻轉 checkbox (水平: 翻轉（低頻改在右側）, vertical: 翻轉（低頻改在下方）) and the 頻率刻度 checkbox, both without a hint line.
2. 外形: 形狀 (曲線 / 柱狀 / 階梯), 填色 (不填 / 靠線濃 / 靠邊濃), 填色位置 (上方 / 下方, vertical 右側 / 左側; only with one line and a fill), 波形高度 (with its hint), 線條粗細 and 光暈 (both only with 不填).
3. 顏色: 不透明度 and 流動速度, both always shown. 流動速度 is the shared speed setting (`speedPercent`, the 動畫速度 of the other styles): for the waveform it only drives the colour flow, so the group passes that name to the shared slider snippet (`visualizerSlider(slider, label)`); the slider table and the stored key are unchanged.
4. 聲音反應: 聲音靈敏度, 回落柔和度.

- 填色 is one row over the two existing fields, no new field: 不填 = `fill: false`; 靠線濃 = `fill: true, fillStyle: 'center'`; 靠邊濃 = `fill: true, fillStyle: 'edge'`. Choosing 不填 keeps the stored `fillStyle`.
- A choice is one card with the name on the left and small buttons on the right (the `visualizerChoiceRow` snippet in `App.svelte`): the shared slider card `.lyrics-preference-range`, whose title row holds the name and, as its right group, the shared `.choice-button-row` of `.soft-button`s. No rule was added for it; the big two-line choice cards (`.layout-choice-row`) that the waveform used before, and its 填滿 switch, are gone, because fourteen settings as big cards made the tab several screens long. Particles and MilkDrop keep their big cards.
- The four shared sliders (動畫速度, 聲音靈敏度, 不透明度, 回落柔和度) have no hint line any more, for every style (owner decision); the waveform's groups render the same table entries (`VISUALIZER_SLIDER_BY_KEY`) with the same `visualizerSlider` snippet. 波形高度, the position, 間距, the MilkDrop sliders and the particle angle keep their hints.

### Not done on purpose

- No colour-contrast handling; no per-line colour, height or channel choice.
- No old-file migration (above).
- The sampled-waveform analysis of the first version (auto gain, RMS beat, positive/negative smoothing) is gone; the shared band functions replaced it.

## 2026-11-04 revision

The first version (commit 2d8bb13c) drew a 1024-point sampled waveform from `visualizer_waveform` with per-lane enable/fill/style/direction settings and its own analysis. The owner reviewed temporary previews of the band-based curves and confirmed the rules above, so the data source, the settings shape (`laneCount`, one shared `fill`/`fillStyle`/`fillDirection`, lanes reduced to a position) and the drawing rules were replaced. The default height is 18 because the unit changed: it is now the height of a full-scale band, not half the peak-to-peak of a sample curve.

## Consequences

- `VISUALIZER_STYLE_KEYS.waveform` is the list of settings the style stores; the 特效 tab shows every one of them in the four groups above (`docs/status/ui.md`), which a source test checks.
- Unverified: the vertical scale's title-bar clearance on the real player; the shader on real devices (Windows WebView2 only through previews; Android WebView not at all), the GPU cost at 4K in the thin-line mode, and how the curves look on bright themes. The shipped shape / thickness / glow and the grouped layout have not been seen on the player or on Android (only the temporary previews were); the grouped layout was checked on the Windows player (quick-settings drawer). The shared pull-up rule for a title row with a button applies only when a control follows the row (`:not(:only-child)`), so a one-row choice card keeps its buttons centred.
