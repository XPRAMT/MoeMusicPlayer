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
    /** Per line slot: the far boundary of its fill from the top (0..1): the window edge opposite its peaks, or with two
     * lines whose peaks point away from the centre the centre line. A fill is densest there. */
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
 * fill, where the fill is densest (the only shading, owner's decision): the window edge, or the centre line between
 * two outward lines (their fill has no window edge). The same formulas for every case (the shader).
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
// polyline through the curve at vertices on a fixed grid of 2·dpr device pixels, at most 24 vertices either side of x
// (±48·dpr, wide enough for the glow), so every pixel column measures against the same vertices and a sharp peak is
// not cut differently per column. The distance is exact for that polyline but only measures the segments that can be
// the nearest one (ADR 0059): the core uses the 5 segments around x (every point within the core's 2.2·dpr lies there),
// the glow then only the segments within that distance along the axis; band values are fetched once per band span.
// Steps: the same grid polyline through the step level, built from one flat run and one riser per cell (the riser
// joins the last vertex of a cell to the first of the next, so it is slanted over one grid step, as it always was).
// Pixels the lines cannot reach return transparent at once: thin lines past the reach of the core and of a glow that
// still rounds to a visible 8-bit value, fills on the peak side beyond a line's largest swing.
// Fills: each line fills the side opposite its peaks (`uSign`); with two lines a pixel belongs to the line on
// its side of the midpoint between the two curves, so two outward lines fill the band between them and two inward
// lines fill from each window edge to their line. A fill is dense at its far boundary `uBound` (a window edge, or the
// centre line between two outward lines) and fades toward the curve (the only shading, owner's decision).
// Every filled edge of a curve is feathered over 26 device pixels. One colour flows along x between the text and the accent colour.
// `uShape` 1 replaces the cubic by 48 steps; `uGlow` scales the thin line's glow.
// With `uShape` 0 and `uGlow` 1 the picture is the one from before these uniforms.
export const WAVEFORM_FRAGMENT_SHADER = [
  '#version 300 es',
  'precision highp float;',
  'uniform sampler2D uBands;',
  'uniform vec2 uRes;',
  'uniform float uRow[2], uPos[2], uSign[2], uAmp[2], uBound[2];',
  'uniform float uTwo, uFill, uVertical, uFlip, uFlow, uOpacity, uBeat, uDpr;',
  'uniform vec3 uA, uB;',
  'uniform float uShape, uGlow;',
  'out vec4 outColor;',
  '// The drawing frame in device pixels: x along the frequency axis (low bands at 0), y across it (0 = the side an up peak points to); res is its size, set first in main.',
  'vec2 res;',
  'float band(int i, int row){ return texelFetch(uBands, ivec2(clamp(i, 0, 47), row), 0).r; }',
  '// The step cell of a position along the axis: 48 equal cells, the ends clamped into the first and the last one.',
  'int stepCell(float x){ return int(floor(clamp(x / res.x, 0.0, 0.99999) * 48.0)); }',
  'float level(float x, int row){',
  '  // Steps: 48 equal cells along the axis, each at its own band value.',
  '  if (uShape > 0.5) return band(stepCell(x), row);',
  '  float p = clamp(x / res.x, 0.0, 1.0) * 47.0;',
  '  int i = int(floor(p)); float t = p - float(i);',
  '  float p0 = band(i - 1, row), p1 = band(i, row), p2 = band(i + 1, row), p3 = band(i + 2, row);',
  '  float h = 0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);',
  '  return max(h, 0.0);',
  '}',
  'float curveY(int k, float x){ return uPos[k] * res.y + uSign[k] * level(x, int(uRow[k] + 0.5)) * uAmp[k] * res.y; }',
  'float segDist(vec2 p, vec2 a, vec2 b){ vec2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0); return length(pa - ba * h); }',
  '// The distance from q to the grid polyline of the curve of line k between grid vertices n0 and n1 (vertex n at x = n·s).',
  '// The 4 band values of the span under a vertex slide along the axis, so each band is fetched once.',
  'float curveDist(int k, vec2 q, float s, int n0, int n1){',
  '  int row = int(uRow[k] + 0.5);',
  '  int i = int(floor(clamp(float(n0) * s / res.x, 0.0, 1.0) * 47.0));',
  '  float p0 = band(i - 1, row), p1 = band(i, row), p2 = band(i + 1, row), p3 = band(i + 2, row);',
  '  vec2 prev = vec2(0.0);',
  '  float best = 1e9;',
  '  for (int n = n0; n <= n1; n++) {',
  '    float vx = float(n) * s;',
  '    float p = clamp(vx / res.x, 0.0, 1.0) * 47.0;',
  '    int ni = int(floor(p));',
  '    for (int m = 0; m < 48 && i < ni; m++) { i++; p0 = p1; p1 = p2; p2 = p3; p3 = band(i + 2, row); }',
  '    float t = p - float(i);',
  '    float h = 0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);',
  '    vec2 v = vec2(vx, uPos[k] * res.y + uSign[k] * max(h, 0.0) * uAmp[k] * res.y);',
  '    if (n > n0) best = min(best, segDist(q, prev, v));',
  '    prev = v;',
  '  }',
  '  return best;',
  '}',
  '// The first grid vertex after n whose step cell is past cell i (i < 47; a cell without a vertex, on a very narrow',
  '// window, is skipped). The guess from the cell edge is corrected with stepCell itself, so it agrees with level.',
  'int nextCellVertex(int i, int n, float s){',
  '  int g = max(n + 1, int(ceil(float(i + 1) * res.x / 48.0 / s)));',
  '  if (g > n + 1 && stepCell(float(g - 1) * s) > i) g--;',
  '  if (stepCell(float(g) * s) <= i) g++;',
  '  return g;',
  '}',
  '// Steps: the distance from q to the grid polyline through the step level of line k (vertices n0..n1), cell by cell:',
  '// the flat run over the vertices of a cell and the riser from the last vertex of the previous cell, the same',
  '// segments as the vertex-by-vertex polyline.',
  'float stepsDist(int k, vec2 q, float s, int n0, int n1){',
  '  int row = int(uRow[k] + 0.5);',
  '  float base = uPos[k] * res.y;',
  '  int a = n0;',
  '  int i = stepCell(float(a) * s);',
  '  vec2 prev = vec2(0.0);',
  '  float best = 1e9;',
  '  for (int m = 0; m < 50 && a <= n1; m++) {',
  '    int b = i >= 47 ? n1 + 1 : min(nextCellVertex(i, a, s), n1 + 1);',
  '    float yi = base + uSign[k] * band(i, row) * uAmp[k] * res.y;',
  '    float ax = float(a) * s, bx = float(b - 1) * s;',
  '    best = min(best, length(vec2(max(max(ax - q.x, q.x - bx), 0.0), q.y - yi)));',
  '    if (a > n0) best = min(best, segDist(q, prev, vec2(ax, yi)));',
  '    prev = vec2(bx, yi);',
  '    a = b;',
  '    i = stepCell(float(a) * s);',
  '  }',
  '  return best;',
  '}',
  'float edgeWeight(float d){ return 0.04 + 0.62 * exp(-d / (res.y * 0.2)); }',
  'float lineStrength(int k, float x, float y){',
  '  vec2 q = vec2(x, y);',
  '  float s = 2.0 * uDpr;',
  '  // The grid vertex at or left of x; the polyline spans 24 vertices either side of it.',
  '  int c = int(floor(x / s));',
  '  float best, glowDist;',
  '  if (uShape > 0.5) { best = stepsDist(k, q, s, c - 24, c + 24); glowDist = best; }',
  '  else {',
  '    best = curveDist(k, q, s, c - 2, c + 3);',
  '    // The glow also needs the rest of the polyline, but nothing farther than best along the axis can be closer.',
  '    glowDist = uGlow > 0.0 ? min(best, curveDist(k, q, s, max(c - 24, int(floor((x - best) / s))), min(c + 24, int(ceil((x + best) / s))))) : best;',
  '  }',
  '  // The core fades out between 0.4 and 2.2 dpr from the curve; uGlow 1 gives the original glow factor 0.35.',
  '  return 1.0 - smoothstep(0.4 * uDpr, 2.2 * uDpr, best) + exp(-glowDist / (14.0 * uDpr)) * 0.35 * uGlow;',
  '}',
  '// The range of y line k can reach: its rest line to its largest swing (a Catmull-Rom of values in 0..1 stays below 1.125).',
  'vec2 swing(int k){ float a = uPos[k] * res.y, b = a + uSign[k] * uAmp[k] * res.y * 1.125; return vec2(min(a, b), max(a, b)); }',
  'float swingGap(int k, float y){ vec2 s = swing(k); return max(max(s.x - y, y - s.y), 0.0); }',
  'void main(){',
  '  vec2 top = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);',
  '  res = uVertical > 0.5 ? uRes.yx : uRes;',
  '  float x = uVertical > 0.5 ? top.y : top.x;',
  '  float y = uVertical > 0.5 ? uRes.x - top.x : top.y;',
  '  if (uFlip > 0.5) x = res.x - x;',
  '  float feather = 26.0 * uDpr;',
  '  float strength = 0.0;',
  '  if (uFill < 0.5) {',
  '    // Early exit: the reach r of a line. Past it the core is 0 and the glow of both lines together is below half a',
  '    // step of the brightest colour channel (colour times alpha), so the pixel is transparent after rounding to 8 bits.',
  '    vec3 c = max(uA, uB) * (1.0 + uBeat * 0.6);',
  '    float e = 0.25 / 255.0 / max(1.0, max(c.r, max(c.g, c.b)));',
  '    float glow = 0.35 * uGlow * uOpacity;',
  '    float r = max(2.2 * uDpr, glow > e ? 14.0 * uDpr * log(glow / e) : 0.0);',
  '    bool near0 = swingGap(0, y) < r;',
  '    bool near1 = uTwo > 0.5 && swingGap(1, y) < r;',
  '    if (!near0 && !near1) { outColor = vec4(0.0); return; }',
  '    if (near0) strength = lineStrength(0, x, y);',
  '    if (near1) strength += lineStrength(1, x, y);',
  '  } else {',
  '    // Early exit without evaluating a curve: the pixel lies on the peak side of the line whose fill it can be in, past',
  '    // that line\'s largest swing (the fill and its feather lie on the other side, so the result is exactly 0).',
  '    vec2 s0 = swing(0), s1 = uTwo > 0.5 ? swing(1) : s0;',
  '    bool out0 = uSign[0] < 0.0 ? y < s0.x : y > s0.y;',
  '    bool out1 = uSign[1] < 0.0 ? y < s1.x : y > s1.y;',
  '    bool empty = uTwo > 0.5 ? (out0 && out1) || (out0 && y <= 0.5 * (s0.x + s1.x)) || (out1 && y > 0.5 * (s0.y + s1.y)) : out0;',
  '    if (empty) { outColor = vec4(0.0); return; }',
  '    float y0 = curveY(0, x);',
  '    float y1 = uTwo > 0.5 ? curveY(1, x) : y0;',
  '    // The line whose fill this pixel can be in: with two lines, the one on its side of the midpoint of the curves.',
  '    int k = uTwo > 0.5 && y > 0.5 * (y0 + y1) ? 1 : 0;',
  '    float yc = k == 1 ? y1 : y0;',
  '    // depth: the distance from the curve into its fill, which lies opposite the peaks.',
  '    float depth = uSign[k] < 0.0 ? y - yc : yc - y;',
  '    float f = smoothstep(0.0, feather, depth);',
  '    strength = f * edgeWeight(abs(uBound[k] * res.y - y));',
  '  }',
  '  float t = 0.5 + 0.5 * sin(x / res.x * 9.4248 + uFlow);',
  '  vec3 col = mix(uA, uB, t) * (1.0 + uBeat * 0.6);',
  '  float a = clamp(strength, 0.0, 1.0) * uOpacity;',
  '  outColor = vec4(col * a, a);',
  '}',
].join('\n');

/** The uniform names the component looks up. */
export const WAVEFORM_UNIFORMS = Object.freeze([
  'uBands', 'uRes', 'uRow', 'uPos', 'uSign', 'uBound', 'uTwo', 'uFill', 'uVertical', 'uFlip',
  'uAmp', 'uFlow', 'uOpacity', 'uBeat', 'uDpr', 'uA', 'uB', 'uShape', 'uGlow',
]);

// ---- Thin lines in three passes: the glow at a lower resolution (ADR 0059, "Thin lines: a low-resolution glow") ----
// `WAVEFORM_FRAGMENT_SHADER` above stays the program for the fills (and the reference picture). Thin lines are drawn by
// three programs built from its declarations and functions, so the polyline, the distances and every constant are
// the shipped ones:
//   1. field (only with a glow): a target of 1/4 (`exp`: 1/2) of the canvas per axis; per texel and line the glow.
//   2. composite (only with a glow): every pixel; the shipped early exit, then the glow rebuilt from the field.
//   3. strip: one box per line and grid column (2·dpr wide) around the polyline, covering every pixel the core reaches;
//      it overwrites the composite with the exact core plus the same rebuilt glow. Without a glow only this pass draws.
// Two field formats: `signed` (RGBA16F, when the context can render half floats) stores per line the signed glow
// distance and the x of its gradient, and the composite interpolates the distance; `exp` (RG8, the fallback) stores the
// glow itself at 1/2 per axis (at 1/4 the 8-bit field was noticeably coarser, ADR 0059) and the strip computes
// the whole line exactly a little farther out (`WAVEFORM_EXP_STRIP_MARGIN`).
// Every function taken from the shipped text is checked here: a missing function or a replacement that does not hit
// exactly once throws when the module loads, so a change to the shipped shader cannot silently drift from these.

/** The glow field's divisor per axis, per field format. */
export const WAVEFORM_GLOW_FACTORS = Object.freeze({ signed: 4, exp: 2 });
/** `signed` field: where the gradients' x of the 2 x 2 texels differ by more than this, the distance has a kink
 * between them (two parts of the polyline equally near, or a sharp vertex) and the pixel measures its glow exactly. */
export const WAVEFORM_GLOW_KINK = 0.15;
/** `exp` field: the strip computes core and glow exactly up to this many field texels past the core's 2.2·dpr. */
export const WAVEFORM_EXP_STRIP_MARGIN = 4;
/** The field formats: `signed` needs a half-float colour buffer, `exp` is the 8-bit fallback. */
export const WAVEFORM_GLOW_FIELD_SIGNED = /** @type {const} */ ('signed');
export const WAVEFORM_GLOW_FIELD_EXP = /** @type {const} */ ('exp');
/** The uniforms of the thin-line programs: the shipped ones, the glow field's sampler and the strip's column count. */
export const WAVEFORM_GLOW_UNIFORMS = Object.freeze([...WAVEFORM_UNIFORMS, 'uGlowTex', 'uCols']);

/** How often `part` occurs in `source`. @param {string} source @param {string} part */
function occurrences(source, part) {
  return part === '' ? 0 : source.split(part).length - 1;
}

/**
 * `source` with its one occurrence of `from` replaced; throws when `from` occurs not exactly once.
 * @param {string} source @param {string} from @param {string} to
 */
export function replaceOnce(source, from, to) {
  const count = occurrences(source, from);
  if (count !== 1) throw new Error(`waveform shader: expected one '${from}', found ${count}`);
  const at = source.indexOf(from);
  return source.slice(0, at) + to + source.slice(at + from.length);
}

/**
 * A function of `WAVEFORM_FRAGMENT_SHADER`, from its signature (which must occur exactly once) to the brace that
 * closes it at the start of a line.
 * @param {string} signature
 */
export function shippedShaderFunction(signature) {
  if (occurrences(WAVEFORM_FRAGMENT_SHADER, signature) !== 1) throw new Error(`waveform shader: no single '${signature}'`);
  const start = WAVEFORM_FRAGMENT_SHADER.indexOf(signature);
  const end = WAVEFORM_FRAGMENT_SHADER.indexOf('\n}', start);
  if (end < 0) throw new Error(`waveform shader: '${signature}' has no end`);
  return WAVEFORM_FRAGMENT_SHADER.slice(start, end + 2);
}

/**
 * The lines of the shipped `main` from the one starting with `first` to the one starting with `last` (both trimmed of
 * the indentation; each must occur exactly once).
 * @param {string} first @param {string} last
 */
function shippedMainLines(first, last) {
  const main = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));
  for (const part of [first, last]) if (occurrences(main, part) !== 1) throw new Error(`waveform shader: no single '${part}' in main`);
  const start = main.lastIndexOf('\n', main.indexOf(first)) + 1;
  const end = main.indexOf('\n', main.indexOf(last));
  return main.slice(start, end);
}

/** A GLSL float literal. @param {number} value */
function glslFloat(value) {
  const text = String(value);
  return /[.e]/.test(text) ? text : `${text}.0`;
}

if (occurrences(WAVEFORM_FRAGMENT_SHADER, 'void main(){') !== 1) throw new Error('waveform shader: no single main');
/** The shipped declarations and functions: version, precision, uniforms, `outColor`, `band` … `swingGap`. */
const SHIPPED_LIB = WAVEFORM_FRAGMENT_SHADER.slice(0, WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));

/** The same loops as the shipped `curveDist` / `stepsDist` that also return the x of the nearest point: `vec2(distance, x)`. */
const NEAREST_FUNCTIONS = [
  '// vec2(distance, x of the nearest point) of segment ab when it is nearer than best.',
  'vec2 nearer(vec2 best, vec2 p, vec2 a, vec2 b){ vec2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0); float d = length(pa - ba * h); return d < best.x ? vec2(d, a.x + ba.x * h) : best; }',
  replaceOnce(replaceOnce(replaceOnce(replaceOnce(shippedShaderFunction('float curveDist(int k, vec2 q, float s, int n0, int n1){'),
    'float curveDist(', 'vec2 curveNear('),
    'float best = 1e9;', 'vec2 best = vec2(1e9, 0.0);'),
    'if (n > n0) best = min(best, segDist(q, prev, v));', 'if (n > n0) best = nearer(best, q, prev, v);'),
    'return best;', 'return best;'),
  replaceOnce(replaceOnce(replaceOnce(replaceOnce(shippedShaderFunction('float stepsDist(int k, vec2 q, float s, int n0, int n1){'),
    'float stepsDist(', 'vec2 stepsNear('),
    'float best = 1e9;', 'vec2 best = vec2(1e9, 0.0);'),
    'best = min(best, length(vec2(max(max(ax - q.x, q.x - bx), 0.0), q.y - yi)));',
    '{ float d = length(vec2(max(max(ax - q.x, q.x - bx), 0.0), q.y - yi)); if (d < best.x) best = vec2(d, clamp(q.x, ax, bx)); }'),
    'if (a > n0) best = min(best, segDist(q, prev, vec2(ax, yi)));', 'if (a > n0) best = nearer(best, q, prev, vec2(ax, yi));'),
].join('\n');

/** Both stages: the shipped reach of a line and the shipped mapping into the drawing frame (the factor is per format). */
const GLOW_COMMON = [
  '// The reach r of the shipped early exit: past it the core is 0 and the glow of both lines rounds to 0 in 8 bits.',
  'float reach(){',
  shippedMainLines('vec3 c = max(uA, uB)', 'float r = max(2.2 * uDpr,'),
  '  return r;',
  '}',
  '// A full-resolution GL position -> the drawing frame (sets res), the mapping of the shipped main.',
  'vec2 frameOf(vec2 P){',
  replaceOnce(shippedMainLines('vec2 top = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);', 'if (uFlip > 0.5) x = res.x - x;'),
    'vec2 top = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);', 'vec2 top = vec2(P.x, uRes.y - P.y);'),
  '  return vec2(x, y);',
  '}',
].join('\n');

/** Fragment stages: the shipped distances, core, glow and colour. */
const GLOW_FRAGMENT_COMMON = [
  '// The core distance: the 5 segments around x (every point within the core\'s 2.2 dpr lies on them).',
  'float coreDist(int k, vec2 q){',
  '  float s = 2.0 * uDpr;',
  '  int c = int(floor(q.x / s));',
  '  return uShape > 0.5 ? stepsDist(k, q, s, c - 2, c + 3) : curveDist(k, q, s, c - 2, c + 3);',
  '}',
  '// vec2(core distance, glow distance): the values the shipped lineStrength measures. The glow searches only the',
  '// segments within the core distance along the axis inside the shipped ±24 vertices; steps narrow the same way.',
  'vec2 lineDists(int k, float x, float y){',
  '  vec2 q = vec2(x, y);',
  '  float s = 2.0 * uDpr;',
  '  int c = int(floor(x / s));',
  '  float best = coreDist(k, q);',
  '  float glowDist = best;',
  '  if (uGlow > 0.0) {',
  '    int a = max(c - 24, int(floor((x - best) / s))), b = min(c + 24, int(ceil((x + best) / s)));',
  '    glowDist = min(best, uShape > 0.5 ? stepsDist(k, q, s, a, b) : curveDist(k, q, s, a, b));',
  '  }',
  '  return vec2(best, glowDist);',
  '}',
  '// The shipped core and glow terms (the glow before its 0.35 * uGlow).',
  'float coreOf(float d){ return 1.0 - smoothstep(0.4 * uDpr, 2.2 * uDpr, d); }',
  'float glowOf(float d){ return exp(-d / (14.0 * uDpr)); }',
  '// The shipped colour: flow along x, clamp, opacity, premultiplied.',
  'vec4 shade(float strength, float x){',
  replaceOnce(shippedMainLines('float t = 0.5 + 0.5 * sin(', 'outColor = vec4(col * a, a);'), 'outColor = vec4(col * a, a);', 'return vec4(col * a, a);'),
  '}',
].join('\n');

/** `signed` field: what the field pass stores and how a pixel rebuilds its glow from it. */
const SIGNED_FIELD = {
  factor: WAVEFORM_GLOW_FACTORS.signed,
  write: [
    NEAREST_FUNCTIONS,
    '// The glow distance and the x of its nearest point, found like lineDists.',
    'vec2 lineNear(int k, float x, float y){',
    '  vec2 q = vec2(x, y);',
    '  float s = 2.0 * uDpr;',
    '  int c = int(floor(x / s));',
    '  vec2 best = uShape > 0.5 ? stepsNear(k, q, s, c - 2, c + 3) : curveNear(k, q, s, c - 2, c + 3);',
    '  int a = max(c - 24, int(floor((x - best.x) / s))), b = min(c + 24, int(ceil((x + best.x) / s)));',
    '  vec2 g = uShape > 0.5 ? stepsNear(k, q, s, a, b) : curveNear(k, q, s, a, b);',
    '  return g.x < best.x ? g : best;',
    '}',
    '// The polyline of line k at x (between grid vertices n and n + 1), the vertices the distances use.',
    'float polyY(int k, float x){',
    '  float s = 2.0 * uDpr;',
    '  float n = floor(x / s);',
    '  float a = curveY(k, n * s), b = curveY(k, (n + 1.0) * s);',
    '  return mix(a, b, (x - n * s) / s);',
    '}',
    '// Line k at frame position f: the glow distance, negative above the polyline (so it is smooth across the line), and',
    '// the x of its gradient (the gradient of the signed distance to a graph y(x) always points to +y, so its x alone',
    '// gives its direction).',
    'vec2 fieldOf(int k, vec2 f){',
    '  vec2 d = lineNear(k, f.x, f.y);',
    '  float g = f.y < polyY(k, f.x) ? -1.0 : 1.0;',
    '  return vec2(g * d.x, g * (f.x - d.y) / max(d.x, 1e-3));',
    '}',
    'void main(){',
    '  vec2 f = frameOf(gl_FragCoord.xy * GLOW_FACTOR);',
    '  // A texel a little past the reach still feeds the 2 x 2 block of a pixel inside it; farther ones are never read.',
    '  float r = reach() + 1.5 * GLOW_FACTOR;',
    '  vec4 w = vec4(1e4, 0.0, 1e4, 0.0);',
    '  if (swingGap(0, f.y) < r) w.xy = fieldOf(0, f);',
    '  if (uTwo > 0.5 && swingGap(1, f.y) < r) w.zw = fieldOf(1, f);',
    '  outColor = w;',
    '}',
  ].join('\n'),
  read: [
    'uniform sampler2D uGlowTex;',
    `const float GLOW_KINK = ${glslFloat(WAVEFORM_GLOW_KINK)};`,
    '// The glow exp(-d / 14 dpr) of both lines at frame position f: a bilinear of the signed distance from the 2 x 2',
    '// texels around the pixel; where their gradients differ by more than GLOW_KINK the distance has a kink between them',
    '// and that line is measured exactly, and so is a pixel outside the texel centres (the outermost pixels at the window',
    '// edge, where the block would have to extrapolate). A line that is not near is 0.',
    'vec2 glowE(vec2 f, bool n0, bool n1){',
    '  vec2 u = gl_FragCoord.xy / GLOW_FACTOR - 0.5;',
    '  ivec2 a = clamp(ivec2(floor(u)), ivec2(0), textureSize(uGlowTex, 0) - 2), b = a + 1;',
    '  vec2 t = u - vec2(a);',
    '  bool edge = t.x < 0.0 || t.y < 0.0 || t.x > 1.0 || t.y > 1.0;',
    '  vec4 v00 = texelFetch(uGlowTex, a, 0), v10 = texelFetch(uGlowTex, ivec2(b.x, a.y), 0);',
    '  vec4 v01 = texelFetch(uGlowTex, ivec2(a.x, b.y), 0), v11 = texelFetch(uGlowTex, b, 0);',
    '  vec4 v = mix(mix(v00, v10, t.x), mix(v01, v11, t.x), t.y);',
    '  vec4 lo = min(min(v00, v10), min(v01, v11)), hi = max(max(v00, v10), max(v01, v11));',
    '  vec2 E = vec2(0.0);',
    '  if (n0) E.x = edge || hi.y - lo.y > GLOW_KINK ? glowOf(lineDists(0, f.x, f.y).y) : glowOf(abs(v.x));',
    '  if (n1) E.y = edge || hi.w - lo.w > GLOW_KINK ? glowOf(lineDists(1, f.x, f.y).y) : glowOf(abs(v.z));',
    '  return E;',
    '}',
  ].join('\n'),
  // The strip only needs to cover the core; the glow comes from the field everywhere.
  stripReach: '2.2 * uDpr',
  stripMain: [
    '  vec2 E = uGlow > 0.0 ? glowE(f, n0, n1) : vec2(0.0);',
    '  if (n0) strength = coreOf(coreDist(0, f)) + E.x * 0.35 * uGlow;',
    '  if (n1) strength += coreOf(coreDist(1, f)) + E.y * 0.35 * uGlow;',
  ].join('\n'),
};

/** `exp` field (no half-float colour buffer): the field stores the glow; the strip computes the line exactly. */
const EXP_FIELD = {
  factor: WAVEFORM_GLOW_FACTORS.exp,
  write: [
    'void main(){',
    '  vec2 f = frameOf(gl_FragCoord.xy * GLOW_FACTOR);',
    '  float r = reach() + 1.5 * GLOW_FACTOR;',
    '  vec2 v = vec2(0.0);',
    '  if (swingGap(0, f.y) < r) v.x = glowOf(lineDists(0, f.x, f.y).y);',
    '  if (uTwo > 0.5 && swingGap(1, f.y) < r) v.y = glowOf(lineDists(1, f.x, f.y).y);',
    '  outColor = vec4(v, 0.0, 1.0);',
    '}',
  ].join('\n'),
  read: [
    'uniform sampler2D uGlowTex;',
    '// The glow of both lines: the hardware bilinear of the field (texel i is the full-resolution position (i + 0.5) * factor).',
    'vec2 glowE(vec2 f, bool n0, bool n1){',
    '  vec2 E = texture(uGlowTex, gl_FragCoord.xy / (vec2(textureSize(uGlowTex, 0)) * GLOW_FACTOR)).rg;',
    '  return vec2(n0 ? E.x : 0.0, n1 ? E.y : 0.0);',
    '}',
  ].join('\n'),
  // The 8-bit glow is too coarse near the line: the strip reaches past the core and computes everything exactly there.
  stripReach: `2.2 * uDpr + (uGlow > 0.0 ? ${glslFloat(WAVEFORM_EXP_STRIP_MARGIN)} * GLOW_FACTOR : 0.0)`,
  stripMain: [
    '  if (n0) { vec2 d = lineDists(0, f.x, f.y); strength = coreOf(d.x) + glowOf(d.y) * 0.35 * uGlow; }',
    '  if (n1) { vec2 d = lineDists(1, f.x, f.y); strength += coreOf(d.x) + glowOf(d.y) * 0.35 * uGlow; }',
  ].join('\n'),
};

/** The opening of every pixel of the composite and the strip: the frame position and which lines are near (the shipped test). */
const NEAR_LINES = [
  '  vec2 f = frameOf(gl_FragCoord.xy);',
  '  float r = reach();',
  '  bool n0 = swingGap(0, f.y) < r;',
  '  bool n1 = uTwo > 0.5 && swingGap(1, f.y) < r;',
].join('\n');

/** @param {{ factor: number, write: string, read: string, stripReach: string, stripMain: string }} field */
function glowShaders(field) {
  const factor = `const float GLOW_FACTOR = ${glslFloat(field.factor)};`;
  const fragmentHead = [SHIPPED_LIB, factor, GLOW_COMMON, GLOW_FRAGMENT_COMMON].join('\n');
  return Object.freeze({
    /** The field pass (full-screen triangle into the field target). */
    field: [fragmentHead, field.write].join('\n'),
    /** The composite pass (full-screen triangle): the glow everywhere, transparent past the reach. */
    composite: [fragmentHead, field.read,
      'void main(){',
      NEAR_LINES,
      '  if (!n0 && !n1) { outColor = vec4(0.0); return; }',
      '  vec2 E = glowE(f, n0, n1);',
      '  outColor = shade((E.x + E.y) * 0.35 * uGlow, f.x);',
      '}',
    ].join('\n'),
    /** The strip boxes: instance = line * uCols + grid column, 6 vertices (two triangles) each, no vertex buffer. */
    stripVertex: [replaceOnce(SHIPPED_LIB, 'out vec4 outColor;', ''), factor, GLOW_COMMON,
      'uniform float uCols;',
      'void main(){',
      '  res = uVertical > 0.5 ? uRes.yx : uRes;',
      '  int cols = int(uCols + 0.5);',
      '  int k = gl_InstanceID >= cols ? 1 : 0;',
      '  int n = gl_InstanceID - k * cols;',
      '  float s = 2.0 * uDpr;',
      `  float R = ${field.stripReach};`,
      '  // Every pixel of column n within R of the polyline has its nearest point between vertices n - K and n + 1 + K;',
      '  // the polyline there lies between the smallest and the largest of their y.',
      '  int K = int(ceil(R / s));',
      '  float lo = 1e9, hi = -1e9;',
      '  for (int m = -K; m <= K + 1; m++) { float y = curveY(k, float(n + m) * s); lo = min(lo, y); hi = max(hi, y); }',
      '  lo -= R + 1.0;',
      '  hi += R + 1.0;',
      '  int v = gl_VertexID;',
      '  float fx = (float(n) + ((v == 1 || v == 4 || v == 5) ? 1.0 : 0.0)) * s;',
      '  float fy = mix(lo, hi, (v == 2 || v == 3 || v == 5) ? 1.0 : 0.0);',
      '  // Back from the drawing frame to clip space (the inverse of frameOf).',
      '  if (uFlip > 0.5) fx = res.x - fx;',
      '  vec2 top = uVertical > 0.5 ? vec2(uRes.x - fy, fx) : vec2(fx, fy);',
      '  gl_Position = vec4(vec2(top.x, uRes.y - top.y) / uRes * 2.0 - 1.0, 0.0, 1.0);',
      '}',
    ].join('\n'),
    /** The strip pixels: the exact core plus the glow, overwriting the composite (no blending). */
    stripFragment: [fragmentHead, field.read,
      'void main(){',
      NEAR_LINES,
      '  float strength = 0.0;',
      field.stripMain,
      '  outColor = shade(strength, f.x);',
      '}',
    ].join('\n'),
  });
}

/** The thin-line shaders per field format (`WAVEFORM_GLOW_FIELD_SIGNED`, `WAVEFORM_GLOW_FIELD_EXP`). */
export const WAVEFORM_GLOW_SHADERS = Object.freeze({
  [WAVEFORM_GLOW_FIELD_SIGNED]: glowShaders(SIGNED_FIELD),
  [WAVEFORM_GLOW_FIELD_EXP]: glowShaders(EXP_FIELD),
});

/**
 * The glow field's size in texels for a canvas size (device pixels) and a field format: 1/factor of the canvas per axis
 * (`WAVEFORM_GLOW_FACTORS`), rounded up so the field covers the canvas, at least 2 so a pixel always has a 2 x 2 block.
 * @param {number} width @param {number} height
 * @param {typeof WAVEFORM_GLOW_FIELD_SIGNED | typeof WAVEFORM_GLOW_FIELD_EXP} format
 */
export function waveformGlowFieldSize(width, height, format) {
  const factor = WAVEFORM_GLOW_FACTORS[format];
  return { width: Math.max(2, Math.ceil(width / factor)), height: Math.max(2, Math.ceil(height / factor)) };
}

/**
 * The strip pass's grid columns per line: the frequency axis (the canvas width; vertical: its height) in grid steps
 * of 2·dpr, rounded up. The draw has this many instances per line (`uCols`).
 * @param {number} width @param {number} height @param {number} dpr the canvas's (capped) pixel ratio
 * @param {number | boolean} vertical
 */
export function waveformStripColumns(width, height, dpr, vertical) {
  return Math.max(1, Math.ceil((vertical ? height : width) / (2 * dpr)));
}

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
