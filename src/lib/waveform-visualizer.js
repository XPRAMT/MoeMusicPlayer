/** @typedef {import('./ipc').VisualizerWaveformSettings} VisualizerWaveformSettings */

// The "waveform" effect style (ADR 0059): pure functions and the WebGL 2 shaders. WaveformVisualizer.svelte
// owns the canvas, the program, the event subscription and the rAF loop. The data are the same 96 band values every
// other style draws (the `visualizer-bands` event, smoothed by the shared `stepVisualizerBands`); they are uploaded as
// a 48 x 3 `R8` texture: row 0 the left/right mix, row 1 the left channel, row 2 the right channel. The shader reads a
// Catmull-Rom curve through the 48 values of a row, spanning the whole window along the frequency axis: the width
// (horizontal, low bands left) or the height (vertical, low bands at the top); `flip` puts the low bands at the other end.
import { VISUALIZER_BAND_COUNT, visualizerWaveGapPercent, visualizerWavePositionPercent } from './now-playing-visualizer.js';

export const WAVEFORM_ROW_MIXED = 0;
export const WAVEFORM_ROW_LEFT = 1;
export const WAVEFORM_ROW_RIGHT = 2;
export const WAVEFORM_ROW_COUNT = 3;
/** The texture: 48 bands wide, 3 rows (mix, left, right), one byte each. */
export const WAVEFORM_TEXTURE_BYTES = VISUALIZER_BAND_COUNT * WAVEFORM_ROW_COUNT;
/** The full-window fragment shader is costly on a very dense screen; the pixel ratio is capped. */
export const WAVEFORM_MAX_DPR = 2;
/** A peak that points up (towards the top of the window) moves the curve to a smaller y from the top; a peak that points down to a larger one. */
export const WAVEFORM_PEAK_UP = -1;
export const WAVEFORM_PEAK_DOWN = 1;
/** `uShape`: the Catmull-Rom curve or 48 steps without gaps. */
export const WAVEFORM_SHAPE_CURVE = 0;
export const WAVEFORM_SHAPE_STEPS = 1;
/** A percentage setting as a factor; a missing or unusable value is 1 (the original look), 0 stays 0. @param {unknown} percent */
function percentFactor(percent) {
  const value = Number(percent);
  return percent == null || !Number.isFinite(value) ? 1 : Math.max(0, value) / 100;
}
/** The uniform arrays and numbers derived from the settings (allocated once, refilled when the settings change). */
export function createWaveformUniforms() {
  return {
    /** Per line slot (slot 0 = the upper line): the texture row, the rest line from the top (0..1) and the peak direction. */
    row: new Float32Array(2),
    pos: new Float32Array(2),
    sign: new Float32Array(2),
    /** 1 = two lines. */
    two: 0,
    /** 1 = filled, 0 = thin lines. */
    fill: 0,
    /** 1 = the edge-to-centre shading, 0 = the centre shading. */
    grad: 0,
    /** Per line slot: the far boundary of its fill from the top (0..1): the window edge opposite its peaks, or with two
     * lines whose peaks point away from the centre the centre line. Used by the `edge` shading only. */
    bound: new Float32Array(2),
    /** 1 = the frequency axis runs from top to bottom and an up peak points right (the horizontal picture turned 90° clockwise). */
    vertical: 0,
    /** 1 = the low bands at the far end of the frequency axis (right; vertical: bottom). */
    flip: 0,
    /** Per line slot: the height of a full-scale band as a share of the window height (one line: its available space times the height setting; two lines: the same for both, `WAVEFORM_PAIR_HEIGHT_SHARE` times the setting, capped by the smaller space). */
    amp: new Float32Array(2),
    opacity: 0,
    /** 0 = the curve, 1 = steps. */
    shape: 0,
    /** The thin line's glow as a factor (1 = the original look). */
    glow: 1,
  };
}

/** Two lines: the share of the window height a full-scale band reaches at a height setting of 100 % (ADR 0059). */
export const WAVEFORM_PAIR_HEIGHT_SHARE = 0.5;

/**
 * Fills the uniforms from the settings.
 *
 * Channels: one lane draws the mix (row 0); two lanes draw the left channel (row 1) in slot 0 and the right channel
 * (row 2) in slot 1. One lane rests on the centre; two lanes rest at `centre - gap / 2` (slot 0, the upper line, left
 * channel) and `centre + gap / 2` (slot 1, the lower line, right channel), so the picture is symmetric about the
 * centre. The centre is `visualizerWavePositionPercent` (already in the drawing frame, measured from its top: the
 * stored `positionPercent` counts from the waveform's base, so one line up and two outward lines get 100 − the stored
 * value and one line down the stored value) and the gap `visualizerWaveGapPercent`, but always 50 and 100 for two
 * lines pointing inward (they rest on the window's two edges; the stored values are kept for outward and one line).
 * Everything below works on that frame position. With a gap of 0 both
 * rest on the centre and the slot rule still holds (slot 0 peaks up, slot 1 peaks down). A line past a window edge is
 * drawn there (partly or wholly off screen).
 *
 * Peak directions: `singleDirection` (one line: up or down) and `pairDirection` (two lines: `outward` = the upper line
 * peaks up and the lower one down, away from the centre; `inward` = the upper line peaks down and the lower one up,
 * toward the centre) set `sign`. Thin lines only move that way.
 *
 * Fill: always on the side of each line opposite its peaks, so the peaks grow out of the filled area. One line up:
 * from the curve to the bottom edge; down: to the top edge. Two lines outward: between the two lines; inward: from the
 * top edge to the upper line and from the lower line to the bottom edge. `bound` is the far boundary of each line's
 * fill for the `edge` shading: the window edge, or the centre line between two outward lines (their fill has no
 * window edge). `fillStyle` only chooses the shading, the same formulas for every case (the shader).
 *
 * Height: a line's available space is the distance from its rest line to the boundary its peaks point to: the window
 * edge (peak up: its position from the top; peak down: 1 - position), or for two lines pointing inward the centre line
 * (gap / 2), so they never cross. One line: its amplitude is the height setting times that space. Two lines (outward
 * and inward, owner's decision): both get the same amplitude, the height setting times half the window
 * (`WAVEFORM_PAIR_HEIGHT_SHARE`), but no more than the smaller of the two spaces, so the pair stays symmetric. A line
 * at or past its boundary has none and stays flat (with two lines, both do). The stored setting is not changed.
 *
 * Orientation: every rule above is written for the horizontal picture ("top" = where an up peak points). Vertical is
 * that picture turned 90° clockwise, done in the shader's drawing frame (`vertical`): the top edge becomes the right
 * edge, the bottom edge the left one, so the frame position is measured from the right edge and an up peak points right.
 * `flip` reverses the frequency axis only.
 *
 * Look: `shape` picks what `level` returns (the curve or steps); `glow` is `glowPercent` as a factor and only changes
 * the thin line (no fill). The defaults (curve, 1) give exactly the picture from before these settings.
 * @param {VisualizerWaveformSettings} values
 * @param {ReturnType<typeof createWaveformUniforms>} out
 */
export function waveformUniforms(values, out) {
  const two = values?.laneCount === 2;
  const fill = values?.fill !== false;
  const edge = values?.fillStyle === 'edge';
  const center = visualizerWavePositionPercent(values) / 100;
  const half = two ? visualizerWaveGapPercent(values) / 200 : 0;
  out.pos[0] = center - half;
  out.pos[1] = center + half;
  const inward = two && values?.pairDirection === 'inward';
  if (two) {
    out.row[0] = WAVEFORM_ROW_LEFT;
    out.row[1] = WAVEFORM_ROW_RIGHT;
    out.sign[0] = inward ? WAVEFORM_PEAK_DOWN : WAVEFORM_PEAK_UP;
    out.sign[1] = inward ? WAVEFORM_PEAK_UP : WAVEFORM_PEAK_DOWN;
  } else {
    const peak = values?.singleDirection === 'down' ? WAVEFORM_PEAK_DOWN : WAVEFORM_PEAK_UP;
    out.row[0] = WAVEFORM_ROW_MIXED;
    out.row[1] = WAVEFORM_ROW_MIXED;
    out.sign[0] = peak;
    out.sign[1] = peak;
  }
  const height = (Number(values?.heightPercent) || 0) / 100;
  const available = [0, 0];
  for (let slot = 0; slot < 2; slot += 1) {
    const up = out.sign[slot] === WAVEFORM_PEAK_UP;
    available[slot] = Math.max(0, Math.min(1, inward ? half : up ? out.pos[slot] : 1 - out.pos[slot]));
    out.bound[slot] = two && !inward ? center : up ? 1 : 0;
  }
  if (two) {
    // Two lines: one height for both, the setting times half the window, capped by the smaller available space.
    const amp = Math.min(height * WAVEFORM_PAIR_HEIGHT_SHARE, available[0], available[1]);
    out.amp[0] = amp;
    out.amp[1] = amp;
  } else {
    out.amp[0] = height * available[0];
    out.amp[1] = height * available[1];
  }
  out.two = two ? 1 : 0;
  out.fill = fill ? 1 : 0;
  out.grad = edge ? 1 : 0;
  out.vertical = values?.orientation === 'vertical' ? 1 : 0;
  out.flip = values?.flip === true ? 1 : 0;
  out.opacity = (Number(values?.opacityPercent) || 0) / 100;
  out.shape = values?.shape === 'steps' ? WAVEFORM_SHAPE_STEPS : WAVEFORM_SHAPE_CURVE;
  out.glow = percentFactor(values?.glowPercent);
  return out;
}

/**
 * The texture bytes from the 96 smoothed band levels (left 48, then right 48; 0..1): row 0 the mean of the two
 * channels, row 1 the left, row 2 the right.
 * @param {Float32Array | number[]} shown 96 levels
 * @param {Uint8Array} out 144 bytes
 */
export function waveformTextureBytes(shown, out) {
  /** @param {number} value */
  const byte = (value) => Math.round(Math.max(0, Math.min(1, value)) * 255);
  for (let i = 0; i < VISUALIZER_BAND_COUNT; i += 1) {
    const left = shown[i] ?? 0;
    const right = shown[i + VISUALIZER_BAND_COUNT] ?? 0;
    out[WAVEFORM_ROW_MIXED * VISUALIZER_BAND_COUNT + i] = byte((left + right) / 2);
    out[WAVEFORM_ROW_LEFT * VISUALIZER_BAND_COUNT + i] = byte(left);
    out[WAVEFORM_ROW_RIGHT * VISUALIZER_BAND_COUNT + i] = byte(right);
  }
  return out;
}

export const WAVEFORM_VERTEX_SHADER = [
  '#version 300 es',
  'void main(){ vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2)); gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0); }',
].join('\n');

// One program for one and two lines and both orientations. main first maps the pixel into the drawing frame: x along
// the frequency axis (horizontal: from the left; vertical: from the top; `uFlip` reverses it), y across it (horizontal:
// from the top; vertical: from the right, so the horizontal picture is turned 90° clockwise); `res` is the frame's size.
// The canvas keeps the window's size in both orientations. Everything below is written in that frame.
// A line k is a curve y_k(x) (pixels from the frame's top): its rest line plus `sign` times
// the Catmull-Rom level of its texture row times its own amplitude `uAmp[k]`. Thin lines: a core and a glow from the distance to the curve: a
// polyline of 48 segments of 2·dpr device pixels (±48·dpr around x, wide enough for the glow) whose vertices sit on a
// fixed grid, so every pixel column measures against the same vertices and a sharp peak is not cut differently per
// column. Fills: each line fills the side opposite its peaks (`uSign`); with two lines a pixel belongs to the line on
// its side of the midpoint between the two curves, so two outward lines fill the band between them and two inward
// lines fill from each window edge to their line. `center` is dense at the curve (`depth`, the distance into the fill);
// `edge` is dense at the fill's far boundary `uBound` (a window edge, or the centre line between two outward lines).
// Every filled edge of a curve is feathered over 26 device pixels. One colour flows along x between the text and the accent colour.
// `uShape` 1 replaces the cubic by 48 steps; `uGlow` scales the thin line's glow.
// With `uShape` 0 and `uGlow` 1 the picture is the one from before these uniforms.
export const WAVEFORM_FRAGMENT_SHADER = [
  '#version 300 es',
  'precision highp float;',
  'uniform sampler2D uBands;',
  'uniform vec2 uRes;',
  'uniform float uRow[2], uPos[2], uSign[2], uAmp[2], uBound[2];',
  'uniform float uTwo, uFill, uGrad, uVertical, uFlip, uFlow, uOpacity, uBeat, uDpr;',
  'uniform vec3 uA, uB;',
  'uniform float uShape, uGlow;',
  'out vec4 outColor;',
  '// The drawing frame in device pixels: x along the frequency axis (low bands at 0), y across it (0 = the side an up peak points to); res is its size, set first in main.',
  'vec2 res;',
  'float band(int i, int row){ return texelFetch(uBands, ivec2(clamp(i, 0, 47), row), 0).r; }',
  'float level(float x, int row){',
  '  // Steps: 48 equal cells along the axis, each at its own band value.',
  '  if (uShape > 0.5) return band(int(floor(clamp(x / res.x, 0.0, 0.99999) * 48.0)), row);',
  '  float p = clamp(x / res.x, 0.0, 1.0) * 47.0;',
  '  int i = int(floor(p)); float t = p - float(i);',
  '  float p0 = band(i - 1, row), p1 = band(i, row), p2 = band(i + 1, row), p3 = band(i + 2, row);',
  '  float h = 0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);',
  '  return max(h, 0.0);',
  '}',
  'float curveY(int k, float x){ return uPos[k] * res.y + uSign[k] * level(x, int(uRow[k] + 0.5)) * uAmp[k] * res.y; }',
  'float segDist(vec2 p, vec2 a, vec2 b){ vec2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0); return length(pa - ba * h); }',
  'float edgeWeight(float d){ return 0.04 + 0.62 * exp(-d / (res.y * 0.2)); }',
  'float lineStrength(int k, float x, float y){',
  '  float s = 2.0 * uDpr;',
  '  float px = floor(x / s) * s - 24.0 * s;',
  '  float py = curveY(k, px);',
  '  float best = 1e9;',
  '  for (int i = 0; i < 48; i++) {',
  '    float nx = px + s;',
  '    float ny = curveY(k, nx);',
  '    best = min(best, segDist(vec2(x, y), vec2(px, py), vec2(nx, ny)));',
  '    px = nx; py = ny;',
  '  }',
  '  // The core fades out between 0.4 and 2.2 dpr from the curve; uGlow 1 gives the original glow factor 0.35.',
  '  return 1.0 - smoothstep(0.4 * uDpr, 2.2 * uDpr, best) + exp(-best / (14.0 * uDpr)) * 0.35 * uGlow;',
  '}',
  'void main(){',
  '  vec2 top = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);',
  '  res = uVertical > 0.5 ? uRes.yx : uRes;',
  '  float x = uVertical > 0.5 ? top.y : top.x;',
  '  float y = uVertical > 0.5 ? uRes.x - top.x : top.y;',
  '  if (uFlip > 0.5) x = res.x - x;',
  '  float feather = 26.0 * uDpr;',
  '  float strength = 0.0;',
  '  if (uFill < 0.5) {',
  '    strength = lineStrength(0, x, y);',
  '    if (uTwo > 0.5) strength += lineStrength(1, x, y);',
  '  } else {',
  '    float y0 = curveY(0, x);',
  '    float y1 = uTwo > 0.5 ? curveY(1, x) : y0;',
  '    // The line whose fill this pixel can be in: with two lines, the one on its side of the midpoint of the curves.',
  '    int k = uTwo > 0.5 && y > 0.5 * (y0 + y1) ? 1 : 0;',
  '    float yc = k == 1 ? y1 : y0;',
  '    // depth: the distance from the curve into its fill, which lies opposite the peaks.',
  '    float depth = uSign[k] < 0.0 ? y - yc : yc - y;',
  '    float f = smoothstep(0.0, feather, depth);',
  '    strength = uGrad > 0.5 ? f * edgeWeight(abs(uBound[k] * res.y - y)) : f * (0.22 + 0.5 * exp(-depth / (res.y * 0.22)));',
  '  }',
  '  float t = 0.5 + 0.5 * sin(x / res.x * 9.4248 + uFlow);',
  '  vec3 col = mix(uA, uB, t) * (1.0 + uBeat * 0.6);',
  '  float a = clamp(strength, 0.0, 1.0) * uOpacity;',
  '  outColor = vec4(col * a, a);',
  '}',
].join('\n');

/** The uniform names the component looks up. */
export const WAVEFORM_UNIFORMS = Object.freeze([
  'uBands', 'uRes', 'uRow', 'uPos', 'uSign', 'uBound', 'uTwo', 'uFill', 'uGrad', 'uVertical', 'uFlip',
  'uAmp', 'uFlow', 'uOpacity', 'uBeat', 'uDpr', 'uA', 'uB', 'uShape', 'uGlow',
]);

/**
 * The canvas size in device pixels for a window size (CSS px) and a pixel ratio (capped at `WAVEFORM_MAX_DPR`).
 * @param {number} width @param {number} height @param {number} dpr
 */
export function waveformCanvasSize(width, height, dpr) {
  const ratio = Math.min(WAVEFORM_MAX_DPR, Math.max(1, Number(dpr) || 1));
  return { width: Math.max(1, Math.round(width * ratio)), height: Math.max(1, Math.round(height * ratio)), dpr: ratio };
}

// ---- Frequency scale (the `frequencyScale` setting) ----
// Mirrors of the Rust band constants (`crates/player-visualizer/src/lib.rs` `LOW_HZ`, `HIGH_HZ`, `BANDS`,
// `band_high_hz`); `tests/fixtures/visualizer-vectors.json` pins both sides to the same label positions.
/** Lower edge of the lowest band (Rust `LOW_HZ`). */
export const WAVEFORM_SCALE_LOW_HZ = 60;
/** Upper edge of the highest band before the Nyquist limit (Rust `HIGH_HZ`). */
export const WAVEFORM_SCALE_HIGH_HZ = 20000;
/** The labelled frequencies in Hz. */
export const WAVEFORM_SCALE_FREQUENCIES = Object.freeze([100, 250, 500, 1000, 2000, 4000, 8000, 16000]);

/** `100`, `250`, `1k`, `16k`. @param {number} hz */
function scaleLabelText(hz) {
  return hz >= 1000 ? `${hz / 1000}k` : String(hz);
}

/**
 * The frequency labels and their place as a percentage of the frequency axis, on the drawing's band scale: band k covers
 * `[LOW * r^(k / 48), LOW * r^((k + 1) / 48))` with `r = highHz / LOW`, and the shader draws band i at `i / 47` of the
 * width (`WAVEFORM_FRAGMENT_SHADER` `level`). A label sits at the geometric centre of its band: band index
 * `k = 48 * ln(f / LOW) / ln(highHz / LOW) - 0.5`, x = `k / 47`. A label whose x falls outside the width is left out.
 * `highHz` is the `visualizer-bands` event's `highHz` (min(20 kHz, Nyquist)); an unusable value is `HIGH_HZ`, and it is
 * never below twice `LOW` (like Rust `band_high_hz`).
 *
 * The place follows the drawing's axis: horizontal labels get `leftPercent` (share of the window width, `topPercent`
 * null), vertical labels `topPercent` (share of the window height, `leftPercent` null); `flip` mirrors it (100 - x),
 * like the shader's `uFlip`. Vertical labels then go through `frequencyScaleLabelsInside` (the title bar).
 * @param {number} highHz
 * @param {'horizontal' | 'vertical'} [orientation]
 * @param {boolean} [flip]
 * @returns {{ label: string, leftPercent: number | null, topPercent: number | null }[]}
 */
export function frequencyScaleLabels(highHz, orientation = 'horizontal', flip = false) {
  const value = Number(highHz);
  const high = Number.isFinite(value) && value > 0 ? Math.max(WAVEFORM_SCALE_LOW_HZ * 2, value) : WAVEFORM_SCALE_HIGH_HZ;
  const span = Math.log(high / WAVEFORM_SCALE_LOW_HZ);
  const last = VISUALIZER_BAND_COUNT - 1;
  const vertical = orientation === 'vertical';
  /** @type {{ label: string, leftPercent: number | null, topPercent: number | null }[]} */
  const labels = [];
  for (const hz of WAVEFORM_SCALE_FREQUENCIES) {
    const band = (VISUALIZER_BAND_COUNT * Math.log(hz / WAVEFORM_SCALE_LOW_HZ)) / span - 0.5;
    if (band < 0 || band > last) continue;
    const along = (band / last) * 100;
    const percent = flip === true ? 100 - along : along;
    labels.push({ label: scaleLabelText(hz), leftPercent: vertical ? null : percent, topPercent: vertical ? percent : null });
  }
  return labels;
}

/**
 * The vertical labels that fit in the visible band of the scale: a label (centred on its band's y) is shown only when
 * it lies wholly between `top` and `height - bottom` (CSS pixels; the scale element's padding, which keeps it below
 * the title bar and the status bar and above the bottom system bar). A label that would reach into them is left out,
 * never moved, so every shown label stays on its band and two labels never pile up at an edge. Horizontal labels
 * (`topPercent` null) and an unmeasured box (`height` not above 0) are passed through.
 * @template {{ topPercent: number | null }} T
 * @param {T[]} labels
 * @param {{ height: number, top: number, bottom: number, label: number }} box
 * @returns {T[]}
 */
export function frequencyScaleLabelsInside(labels, box) {
  const height = Number(box?.height);
  if (!(height > 0)) return labels;
  const half = Math.max(0, Number(box.label) || 0) / 2;
  const low = Math.max(0, Number(box.top) || 0);
  const high = height - Math.max(0, Number(box.bottom) || 0);
  return labels.filter((entry) => {
    if (entry.topPercent === null) return true;
    const y = (entry.topPercent / 100) * height;
    return y - half >= low && y + half <= high;
  });
}
