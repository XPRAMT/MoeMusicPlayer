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
| `heightPercent` | 1-30 | 18 | height of the curve above its rest line at a full-scale (1.0) band, as a share of the **window height** |
| `speedPercent` | 10-200 | 100 | shared colour-flow speed |
| `sensitivityPercent` | 1-100 | 100 | shared |
| `opacityPercent` | 1-100 | 85 | shared |
| `smoothingPercent` | 0-100 | 60 | shared |
| `laneCount` | 1 or 2 | 1 | 1 = one line on the left/right mix; 2 = line 1 on the left channel, line 2 on the right channel |
| `fill` | bool | true | filled areas, or thin lines (all lines together) |
| `fillStyle` | `edge` / `center` | `center` | the shading of a filled shape (below); only meaningful with `fill` |
| `fillDirection` | `up` / `down` | `down` | the side one filled line fills toward; **only** meaningful with one line and `fill` |
| `lanes` | exactly 2 entries | 75, 25 | each `{ positionPercent }`: the rest line as a share of the window height, 0 = top edge, 100 = bottom edge |

Rust (`lenient_visualizer`, `VisualizerWaveform`, `VisualizerWaveLane` with only `position_percent`) and the page (`normalizeVisualizerSettings`) follow the same rules and are locked by `tests/fixtures/visualizer-settings-defaults.json` and tests on both sides. Loading is lenient: every number is clamped; `laneCount` accepts only a whole number, clamped to 1..2, and anything else (a fraction, a string, a boolean, null) is the default 1; a `lanes` value that is not an array, has the wrong length or has a broken entry takes the default per lane and per field; extra entries are ignored.

**No migration of the first version's file.** That version stored `lanes[i].enabled/fill/fillStyle/fillDirection`. The style had just been added and existed only on the owner's two machines, whose stored values happen to equal the new defaults, so the old keys are simply ignored on load (missing values take the defaults) and the next save writes the new shape.

### Drawing rules (one shader for one and two lines)

A line k is a curve `y_k(x) = rest_k * H + sign_k * level_k(x) * heightPercent/100 * H` (pixels from the top, `H` the canvas height, `level` the cubic of its texture row). `waveformUniforms` fills two slots: slot 0 is the **upper** line (the smaller `positionPercent`; on a tie lane 1), slot 1 the lower one, so the shader never needs to know which channel is which. With one line only slot 0 is used and it reads the mix row at `lanes[0]`. `sign` is -1 (the peak points up) or +1 (points down).

- Two lines, `fill` off: both thin lines, peaks up. Thin line = core `smoothstep(2.2 dpr, 0.4 dpr, d)` plus glow `exp(-d / (14 dpr)) * 0.35`, `d` the distance to the curve polyline (12 segments of 8 device pixels around x); the two strengths add and are clamped.
- Two lines, `fill` on, `edge`: from the top edge down to the upper line and from the lower line down to the bottom edge, the middle empty; peaks point towards the centre (upper line down, lower line up). Intensity next to a window edge: `0.04 + 0.62 * exp(-distance to that edge / (0.2 H))`, times the curve feather `smoothstep(0, 26 dpr, distance to the curve)`.
- Two lines, `fill` on, `center`: the band between the two lines; peaks point outward (upper up, lower down), so a louder sound makes the band wider. Intensity `0.18 + 0.5 * (1 - |y - midpoint| / halfwidth)`, times `smoothstep(0, 26 dpr, min(y - upper, lower - y))`.
- One line, `fill` off: a thin line, peak up.
- One line, `fill` on: `down` fills from the curve to the bottom edge, peaks up; `up` fills from the curve to the top edge, peaks down (it hangs). `edge`: the same `0.04 + 0.62 * exp(-distance to the filled-toward window edge / (0.2 H))`; `center`: `0.22 + 0.5 * exp(-depth / (0.22 H))`, `depth` the distance below (above) the curve; both times the feather `smoothstep(0, 26 dpr, depth)`.
- Colour: along x between the text colour (`--text-rgb`) and the accent (`--accent-rgb`) with `t = 0.5 + 0.5 * sin(x / W * 9.4248 + flow)`, brightness times `1 + beat * 0.6` where `beat` is the shared bass value; premultiplied alpha, blended with `ONE, ONE_MINUS_SRC_ALPHA`. Colour contrast on bright themes is not handled (not asked for).

Why one program: the two-line `edge` shape is the one-line `edge` shape applied once to each line from its own window edge, the thin lines are the same function for one or two slots, and the `center` shadings differ only in whether the second curve exists. Only uniforms differ (`uTwo`, `uFill`, `uGrad`, `uDirUp`, the per-slot `uRow/uPos/uSign`), uploaded when the settings change.

### A separate WebGL 2 canvas component

`WaveformVisualizer.svelte` owns its canvas, like `MilkdropVisualizer.svelte`. A canvas cannot be both a WebGL 1 and a WebGL 2 context, and `NowPlayingVisualizer.svelte` is WebGL 1 (new effects are WebGL 2 by owner rule, ADR 0056), so the style cannot live in the existing component. `App.svelte` mounts exactly one effect component per style; switching destroys the other one, so there is no idle rAF. The canvas is fixed behind every overlay child (the first child of `.now-playing-overlay`, `position: fixed; inset: 0; z-index: -1; pointer-events: none`). Per frame the CPU does one smoothing step and uploads 144 bytes with `texSubImage2D`; settings uniforms, colours and the canvas size are uploaded only when they change; nothing is allocated. The canvas size is the window times `min(2, devicePixelRatio)`, applied on resize only: the thin-line mode evaluates up to 26 cubic curves per pixel, and the cap keeps the cost bounded on very dense screens (kept from the first version).

### Not done on purpose

- No colour-contrast handling; no per-line colour, height or channel choice.
- No old-file migration (above).
- The sampled-waveform analysis of the first version (auto gain, RMS beat, positive/negative smoothing) is gone; the shared band functions replaced it.

## 2026-11-04 revision

The first version (commit 2d8bb13c) drew a 1024-point sampled waveform from `visualizer_waveform` with per-lane enable/fill/style/direction settings and its own analysis. The owner reviewed temporary previews of the band-based curves and confirmed the rules above, so the data source, the settings shape (`laneCount`, one shared `fill`/`fillStyle`/`fillDirection`, lanes reduced to a position) and the drawing rules were replaced. The default height is 18 because the unit changed: it is now the height of a full-scale band, not half the peak-to-peak of a sample curve.

## Consequences

- `VISUALIZER_STYLE_KEYS.waveform` is the list of settings the 特效 tab reads; the tab shows the shared sliders, 條數, 填滿, 填色方式 (only with 填滿), 填色方向 (only with one line and 填滿) and the vertical position(s) (`docs/status/ui.md`).
- Unverified: the shader on real devices (Windows WebView2 only through previews; Android WebView not at all), the GPU cost at 4K in the thin-line mode, and how the curves look on bright themes.
