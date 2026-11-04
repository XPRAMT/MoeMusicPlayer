# Horizontal waveform effect style

Status: Accepted; implemented (settings, canvas component, controls, unit and source tests). Not yet checked on a device: the shader has only been seen through a temporary preview on the Windows player.

## Context

The owner wants a fifth Now Playing effect style (`waveform`, "水平波形") that is plainer than MilkDrop: one or two horizontal waveforms along the window that move with the music. The look was approved from a temporary preview script run on the real player (a single WebGL 2 fragment shader over a 1024 x 3 `R8` sample texture). The data already exists: `visualizer_waveform` (ADR 0058) returns 3072 bytes per call, mixed, left, right, 128 = zero.

## Decision

### Two independent lanes, the channel follows from how many are on

`visualizer.waveform.lanes` always holds two lanes, each with its own `enabled`, `positionPercent`, `fill`, `fillStyle` and `fillDirection`. Which channel a lane draws is **not a setting**. Both lanes on: the first draws the left channel and the second the right channel. One lane on (either one): it draws the mixed channel. Both off: nothing is drawn, the canvas is hidden and neither the rAF loop nor `set_visualizer_active` runs (`waveformLanePlan`).

Why: the owner's use is "one wave" (mix) or "two waves" (stereo pair, usually one above and one below the window). A channel picker per lane would add a choice that has one obviously right answer in both cases, and a mono mix lane at the top plus a left-channel lane at the bottom is not something that was asked for. If it is ever wanted, the lane object can grow a `channel` key without breaking the files written now (the value would default to "by count").

### Settings

`heightPercent` 1-30 (default 6) is the amplitude of the curve, half of its peak-to-peak height, as a share of the **window height**. The curve is `rest line +/- sample * gain * heightPercent`. `speedPercent` (10-200), `sensitivityPercent` (1-100), `opacityPercent` (1-100) and `smoothingPercent` (0-100) are the shared settings with the shared ranges (`VisualizerSettings::*_RANGE`). A lane's `positionPercent` (0-100) is its rest line as a share of the window height, 0 at the top edge and 100 at the bottom edge. Defaults: lane 1 `{enabled, 75, fill, center, down}`, lane 2 `{off, 25, fill, center, up}`, so turning the second lane on gives a top and a bottom wave.

Loading is lenient like the other styles but with no legacy fallback (the style is newer than the per-style split): every number is clamped, and a `lanes` value that is not an array, has the wrong length or has a broken entry takes the default **per lane and per field**; extra entries are ignored. The Rust (`lenient_visualizer`) and the page (`normalizeVisualizerSettings`) copies follow the same rules and are locked by `tests/fixtures/visualizer-settings-defaults.json` and tests on both sides.

### Fill styles

A lane is a thin line with a glow (`fill` false) or an area. A filled lane covers the side of the curve given by `fillDirection` (`up` = from the curve to the top edge of the window, `down` = to the bottom edge). The curve edge is feathered over about 26 device pixels, and the line core is not drawn (the glow is weaker). Two shadings, both multiplied by that feather:

- `center`: `0.22 + 0.5 * exp(-depth / (H * 0.22))`, `depth` being the distance from the curve. Densest at the waveform line, fading toward the window edge. This is the default.
- `edge`: `0.04 + 0.62 * exp(-distanceToWindowEdge / (H * 0.2))`. Densest at the window edge the area points to, fading toward the waveform line.

The numbers of both shadings come from the approved preview.

### A separate WebGL 2 canvas component

`WaveformVisualizer.svelte` owns its canvas, like `MilkdropVisualizer.svelte`. A canvas cannot be both a WebGL 1 and a WebGL 2 context, and `NowPlayingVisualizer.svelte` is WebGL 1 (new effects are WebGL 2 by owner rule, ADR 0056), so the style cannot live in the existing component. `App.svelte` mounts exactly one effect component per style; switching destroys the other one, so there is no idle rAF. Only the plumbing is shared with MilkDrop (a fixed canvas under the overlay's children, one `visualizer_waveform` call in flight at a time, `set_visualizer_active` on state changes); nothing of MilkDrop's settings, look or Butterchurn is used.

Rendering is one full-screen triangle. Per frame the CPU does the analysis (below), uploads 3072 bytes with `texSubImage2D` and draws; uniforms derived from the settings, the colours and the canvas size are uploaded only when they change, `flow` every frame, the gain and the beat value when they change. Nothing is allocated per frame. The canvas size is the window times `min(2, devicePixelRatio)` and is applied on resize only (the cap keeps the per-pixel cost, 16 segment distances per lane, bounded on very dense screens).

### Analysis, colour and the shared smoothing

- Auto gain: `gain = sensitivity * min(4, 0.9 / peakEnv)`, `peakEnv = max(peak, peakEnv * 0.995, 0.15)`, `peak` over all 3072 bytes. A quiet song is lifted up to four times, a loud one is not clipped.
- Colour: along x the colour moves between the text colour (`--text-rgb`) and the accent (`--accent-rgb`) with `t = 0.5 + 0.5 * sin(x / W * 9.4248 + flow)`, the same pair every other style uses, read only when the theme changes. `flow` is integrated on the CPU: `flow += dt * speed * (0.15 + rms * 3 + beatEnv * 1.5)`; `rms` is the RMS of the mixed row, `beatEnv = max(clamp((rms - meanRms) * 8, 0, 1), beatEnv * 0.9)` with `meanRms` a 0.97/0.03 follower. The beat detector is this rms-over-mean rule from the preview; the bass value of the particles needs the band event, which this style does not listen to, so it is not shared. The beat envelope also lifts the colour brightness by up to 60 %.
- Smoothing (`smoothingPercent`): the shared band follower `stepVisualizerBands` (the same attack and release time constants as the other styles, ADR 0056) follows 0..1 values, but a sample is signed. The smoother therefore keeps the positive part and the negative part of every sample as two separate 0..1 values, each followed by the shared function (one call over 6144 values), and the texture byte is `128 + 127.5 * (positive - negative)`. A lobe thus falls back softly on both sides of zero and the curve stays continuous across zero crossings, which a magnitude follower with a sign taken from the raw sample would not (it jumps from the held positive peak to the negative one). With `smoothingPercent` 0 the follower moves at once, so the output equals the raw samples.
- Playback is no condition (the rule of `isVisualizerActive`): while paused Rust returns 128-fill, so the waves go flat and the colour keeps its slow base flow.

### Not done on purpose

- No up-down symmetric drawing; the preview had one and the owner dropped it.
- No colour-contrast handling (a bright theme with the light text colour gives a faint wave); it was not asked for.
- No per-lane channel choice, no per-lane colour, no per-lane height (see above).
- No old-file migration: the style is new, missing values are the defaults.

## Consequences

- One more row in the settings, styles and fixture tables; `VISUALIZER_STYLE_KEYS.waveform` is the list of settings the 特效 tab shows (height first, then the four shared sliders, then the lane groups).
- The shared slider table has one new slider (`heightPercent`); the speed slider's hint now mentions the waveform colour flow.
- Unverified: the shader on real devices (Windows WebView2 only through the preview; Android WebView not at all), the GPU cost at 4K, and how the waves look on bright themes.
