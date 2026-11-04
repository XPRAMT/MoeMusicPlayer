/** @typedef {import('./ipc').VisualizerWaveformSettings} VisualizerWaveformSettings */

// The "horizontal waveform" effect style (ADR 0059): pure functions and the WebGL 2 shaders. WaveformVisualizer.svelte
// owns the canvas, the program, the event subscription and the rAF loop. The data are the same 96 band values every
// other style draws (the `visualizer-bands` event, smoothed by the shared `stepVisualizerBands`); they are uploaded as
// a 48 x 3 `R8` texture: row 0 the left/right mix, row 1 the left channel, row 2 the right channel. The shader reads a
// Catmull-Rom curve through the 48 values of a row, spanning the whole window width (low bands left).
import { VISUALIZER_BAND_COUNT } from './now-playing-visualizer.js';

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
    /** One filled line only: 1 = fill up to the top edge, 0 = down to the bottom edge. */
    dirUp: 0,
    /** The height of a full-scale band as a share of the window height. */
    amp: 0,
    opacity: 0,
  };
}

/**
 * Fills the uniforms from the settings.
 *
 * Channels: one lane draws the mix (row 0) at `lanes[0]`; two lanes draw the left channel (row 1) at `lanes[0]` and the
 * right channel (row 2) at `lanes[1]`. With two lines, slot 0 is always the upper one (the smaller position; on a tie
 * lane 1), so the shader can treat "above the upper line" and "below the lower line" without knowing which channel is which.
 *
 * Peak directions (a filled band is shaped by where its peaks point): thin lines peak up; one filled line peaks up when it
 * fills down and hangs down when it fills up; two filled lines peak towards each other in the `edge` shading (the
 * filled regions are the window edges, the gap between is empty) and away from each other in the `center` shading
 * (the loudness widens the filled band between them).
 * @param {VisualizerWaveformSettings} values
 * @param {ReturnType<typeof createWaveformUniforms>} out
 */
export function waveformUniforms(values, out) {
  const two = values?.laneCount === 2;
  const fill = values?.fill !== false;
  const edge = values?.fillStyle === 'edge';
  /** @param {number} index */
  const position = (index) => (Number(values?.lanes?.[index]?.positionPercent) || 0) / 100;
  if (two) {
    const upper = position(0) <= position(1) ? 0 : 1;
    const lower = 1 - upper;
    out.row[0] = upper === 0 ? WAVEFORM_ROW_LEFT : WAVEFORM_ROW_RIGHT;
    out.row[1] = lower === 0 ? WAVEFORM_ROW_LEFT : WAVEFORM_ROW_RIGHT;
    out.pos[0] = position(upper);
    out.pos[1] = position(lower);
    out.sign[0] = fill && edge ? WAVEFORM_PEAK_DOWN : WAVEFORM_PEAK_UP;
    out.sign[1] = fill && !edge ? WAVEFORM_PEAK_DOWN : WAVEFORM_PEAK_UP;
  } else {
    out.row[0] = WAVEFORM_ROW_MIXED;
    out.row[1] = WAVEFORM_ROW_MIXED;
    out.pos[0] = position(0);
    out.pos[1] = position(0);
    out.sign[0] = fill && values?.fillDirection === 'up' ? WAVEFORM_PEAK_DOWN : WAVEFORM_PEAK_UP;
    out.sign[1] = out.sign[0];
  }
  out.two = two ? 1 : 0;
  out.fill = fill ? 1 : 0;
  out.grad = edge ? 1 : 0;
  out.dirUp = !two && fill && values?.fillDirection === 'up' ? 1 : 0;
  out.amp = (Number(values?.heightPercent) || 0) / 100;
  out.opacity = (Number(values?.opacityPercent) || 0) / 100;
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

// One program for one and two lines. A line k is a curve y_k(x) (pixels from the top): its rest line plus `sign` times
// the Catmull-Rom level of its texture row. Thin lines: a core and a glow from the distance to the curve (12 segments of
// 8 device pixels). One filled line: the side of the curve chosen by `uDirUp`, out to the window edge. Two filled lines:
// `edge` fills from each window edge to its line, `center` fills the band between the lines. Every filled edge of a curve
// is feathered over 26 device pixels. One colour flows along x between the text and the accent colour.
export const WAVEFORM_FRAGMENT_SHADER = [
  '#version 300 es',
  'precision highp float;',
  'uniform sampler2D uBands;',
  'uniform vec2 uRes;',
  'uniform float uRow[2], uPos[2], uSign[2];',
  'uniform float uTwo, uFill, uGrad, uDirUp, uAmp, uFlow, uOpacity, uBeat, uDpr;',
  'uniform vec3 uA, uB;',
  'out vec4 outColor;',
  'float band(int i, int row){ return texelFetch(uBands, ivec2(clamp(i, 0, 47), row), 0).r; }',
  'float level(float x, int row){',
  '  float p = clamp(x / uRes.x, 0.0, 1.0) * 47.0;',
  '  int i = int(floor(p)); float t = p - float(i);',
  '  float p0 = band(i - 1, row), p1 = band(i, row), p2 = band(i + 1, row), p3 = band(i + 2, row);',
  '  float h = 0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);',
  '  return max(h, 0.0);',
  '}',
  'float curveY(int k, float x){ return uPos[k] * uRes.y + uSign[k] * level(x, int(uRow[k] + 0.5)) * uAmp * uRes.y; }',
  'float segDist(vec2 p, vec2 a, vec2 b){ vec2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0); return length(pa - ba * h); }',
  'float edgeWeight(float d){ return 0.04 + 0.62 * exp(-d / (uRes.y * 0.2)); }',
  'float lineStrength(int k, float x, float y){',
  '  float s = 8.0 * uDpr;',
  '  float px = x - 6.0 * s;',
  '  float py = curveY(k, px);',
  '  float best = 1e9;',
  '  for (int i = 0; i < 12; i++) {',
  '    float nx = px + s;',
  '    float ny = curveY(k, nx);',
  '    best = min(best, segDist(vec2(x, y), vec2(px, py), vec2(nx, ny)));',
  '    px = nx; py = ny;',
  '  }',
  '  return smoothstep(2.2 * uDpr, 0.4 * uDpr, best) + exp(-best / (14.0 * uDpr)) * 0.35;',
  '}',
  'void main(){',
  '  float x = gl_FragCoord.x;',
  '  float y = uRes.y - gl_FragCoord.y;',
  '  float feather = 26.0 * uDpr;',
  '  float strength = 0.0;',
  '  if (uFill < 0.5) {',
  '    strength = lineStrength(0, x, y);',
  '    if (uTwo > 0.5) strength += lineStrength(1, x, y);',
  '  } else if (uTwo > 0.5) {',
  '    float y0 = curveY(0, x), y1 = curveY(1, x);',
  '    if (uGrad > 0.5) {',
  '      strength = smoothstep(0.0, feather, y0 - y) * edgeWeight(y) + smoothstep(0.0, feather, y - y1) * edgeWeight(uRes.y - y);',
  '    } else {',
  '      float inside = smoothstep(0.0, feather, min(y - y0, y1 - y));',
  '      float halfBand = max(0.5 * (y1 - y0), 1.0);',
  '      strength = inside * (0.18 + 0.5 * (1.0 - clamp(abs(y - 0.5 * (y0 + y1)) / halfBand, 0.0, 1.0)));',
  '    }',
  '  } else {',
  '    float yc = curveY(0, x);',
  '    float depth = uDirUp > 0.5 ? yc - y : y - yc;',
  '    float f = smoothstep(0.0, feather, depth);',
  '    strength = uGrad > 0.5 ? f * edgeWeight(uDirUp > 0.5 ? y : uRes.y - y) : f * (0.22 + 0.5 * exp(-depth / (uRes.y * 0.22)));',
  '  }',
  '  float t = 0.5 + 0.5 * sin(x / uRes.x * 9.4248 + uFlow);',
  '  vec3 col = mix(uA, uB, t) * (1.0 + uBeat * 0.6);',
  '  float a = clamp(strength, 0.0, 1.0) * uOpacity;',
  '  outColor = vec4(col * a, a);',
  '}',
].join('\n');

/** The uniform names the component looks up. */
export const WAVEFORM_UNIFORMS = Object.freeze([
  'uBands', 'uRes', 'uRow', 'uPos', 'uSign', 'uTwo', 'uFill', 'uGrad', 'uDirUp',
  'uAmp', 'uFlow', 'uOpacity', 'uBeat', 'uDpr', 'uA', 'uB',
]);

/**
 * The canvas size in device pixels for a window size (CSS px) and a pixel ratio (capped at `WAVEFORM_MAX_DPR`).
 * @param {number} width @param {number} height @param {number} dpr
 */
export function waveformCanvasSize(width, height, dpr) {
  const ratio = Math.min(WAVEFORM_MAX_DPR, Math.max(1, Number(dpr) || 1));
  return { width: Math.max(1, Math.round(width * ratio)), height: Math.max(1, Math.round(height * ratio)), dpr: ratio };
}
