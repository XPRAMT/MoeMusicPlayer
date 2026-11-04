/** @typedef {import('./ipc').VisualizerWaveformSettings} VisualizerWaveformSettings */
/** @typedef {import('./ipc').VisualizerWaveLaneSettings} VisualizerWaveLaneSettings */

// The "horizontal waveform" effect style (ADR 0059): pure functions and the WebGL 2 shaders. WaveformVisualizer.svelte
// owns the canvas, the program and the rAF loop. The data is the `visualizer_waveform` response: 3 rows of 1024
// bytes (mixed, left, right; 128 is zero), uploaded every frame as a 1024 x 3 `R8` texture.
import { stepVisualizerBands } from './now-playing-visualizer.js';

export const WAVEFORM_SAMPLE_COUNT = 1024;
export const WAVEFORM_ROW_COUNT = 3;
/** The whole response: mixed, left, right. */
export const WAVEFORM_BYTE_COUNT = WAVEFORM_SAMPLE_COUNT * WAVEFORM_ROW_COUNT;
export const WAVEFORM_ROW_MIXED = 0;
export const WAVEFORM_ROW_LEFT = 1;
export const WAVEFORM_ROW_RIGHT = 2;
/** The full-window fragment shader is costly on a very dense screen; the pixel ratio is capped. */
export const WAVEFORM_MAX_DPR = 2;
/** The byte that means "zero" in the response. */
export const WAVEFORM_ZERO = 128;
/** The auto gain never lets the quiet floor of the peak follower go below this. */
export const WAVEFORM_PEAK_FLOOR = 0.15;
export const WAVEFORM_MAX_GAIN = 4;

/**
 * Which row each lane draws and which lanes draw at all. The channel is not a setting: two enabled lanes draw the
 * left channel (the first) and the right channel (the second); one enabled lane (either) draws the mixed channel;
 * none draws nothing.
 * @param {ReadonlyArray<{ enabled: boolean }>} lanes
 * @returns {{ count: number, on: [number, number], row: [number, number] }}
 */
export function waveformLanePlan(lanes) {
  const first = lanes?.[0]?.enabled === true;
  const second = lanes?.[1]?.enabled === true;
  if (first && second) return { count: 2, on: [1, 1], row: [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT] };
  return { count: first || second ? 1 : 0, on: [first ? 1 : 0, second ? 1 : 0], row: [WAVEFORM_ROW_MIXED, WAVEFORM_ROW_MIXED] };
}

/** The two-element uniform arrays of the lanes (allocated once, refilled when the settings change). */
export function createWaveformLaneUniforms() {
  return {
    on: new Float32Array(2),
    row: new Float32Array(2),
    centre: new Float32Array(2),
    dirUp: new Float32Array(2),
    fill: new Float32Array(2),
    grad: new Float32Array(2),
  };
}

/**
 * Fills the lane uniforms from the settings: `centre` is the rest line from the top (0..1), `dirUp` 1 = fill toward the
 * top, `fill` 1 = filled area (0 = thin line), `grad` 1 = the edge-to-middle shading (0 = the centre shading).
 * @param {ReadonlyArray<VisualizerWaveLaneSettings>} lanes
 * @param {ReturnType<typeof createWaveformLaneUniforms>} out
 */
export function waveformLaneUniforms(lanes, out) {
  const plan = waveformLanePlan(lanes);
  for (let k = 0; k < 2; k += 1) {
    const lane = lanes?.[k];
    out.on[k] = plan.on[k];
    out.row[k] = plan.row[k];
    out.centre[k] = (Number(lane?.positionPercent) || 0) / 100;
    out.dirUp[k] = lane?.fillDirection === 'up' ? 1 : 0;
    out.fill[k] = lane?.fill === false ? 0 : 1;
    out.grad[k] = lane?.fillStyle === 'edge' ? 1 : 0;
  }
  return out;
}

/** @param {number} byte the response byte, 128 = zero. @returns {number} -1..1 */
export function waveformSampleValue(byte) {
  return Math.max(-1, Math.min(1, (byte - WAVEFORM_ZERO) / 127.5));
}

/** The loudness analysis that drives the colour flow and the auto gain; one object, updated in place. */
export function createWaveformAnalysis() {
  return { peakEnv: 0.2, meanRms: 0, beatEnv: 0, rms: 0, flow: 0 };
}

/**
 * One frame of analysis of the raw response: the peak follower (auto gain), the RMS of the mixed row, a beat envelope
 * (the RMS rising above its slow mean) and the colour flow phase, which advances faster with loudness and beats.
 * @param {ReturnType<typeof createWaveformAnalysis>} state
 * @param {Uint8Array} bytes the 3072-byte response
 * @param {number} dt seconds since the last frame
 * @param {number} speedPercent
 */
export function stepWaveformAnalysis(state, bytes, dt, speedPercent) {
  let peak = 0;
  let sum = 0;
  const count = Math.min(bytes.length, WAVEFORM_BYTE_COUNT);
  for (let i = 0; i < count; i += 1) {
    const v = Math.abs(bytes[i] - WAVEFORM_ZERO) / WAVEFORM_ZERO;
    if (v > peak) peak = v;
    if (i < WAVEFORM_SAMPLE_COUNT) sum += v * v;
  }
  const rms = Math.sqrt(sum / WAVEFORM_SAMPLE_COUNT);
  state.rms = rms;
  state.peakEnv = Math.max(peak, state.peakEnv * 0.995, WAVEFORM_PEAK_FLOOR);
  state.meanRms = state.meanRms * 0.97 + rms * 0.03;
  state.beatEnv = Math.max(Math.min(1, Math.max(0, (rms - state.meanRms) * 8)), state.beatEnv * 0.9);
  state.flow += dt * ((Number(speedPercent) || 0) / 100) * (0.15 + rms * 3 + state.beatEnv * 1.5);
  return state;
}

/** The sample multiplier: the auto gain (a quiet song is lifted up to 4x) times the sensitivity. @param {number} peakEnv @param {number} sensitivityPercent */
export function waveformGain(peakEnv, sensitivityPercent) {
  return (Math.max(0, Number(sensitivityPercent) || 0) / 100) * Math.min(WAVEFORM_MAX_GAIN, 0.9 / Math.max(peakEnv, 1e-6));
}

/**
 * The smoothing state: the shared band follower (`stepVisualizerBands`) runs on the positive and the negative part of
 * every sample as two separate 0..1 values (fast attack, slow release each), so a lobe falls back softly on both sides
 * of zero and the curve stays continuous across zero crossings.
 */
export function createWaveformSmoother() {
  return {
    target: new Float32Array(WAVEFORM_BYTE_COUNT * 2),
    shown: new Float32Array(WAVEFORM_BYTE_COUNT * 2),
  };
}

/**
 * Moves the shown samples toward the response (the shared follower and its smoothing rule, 0 = no
 * smoothing) and writes the texture bytes (128 = zero).
 * @param {ReturnType<typeof createWaveformSmoother>} smoother
 * @param {Uint8Array} raw the 3072-byte response
 * @param {number} dt
 * @param {number} smoothingPercent
 * @param {Uint8Array} out the 3072 texture bytes
 */
export function stepWaveformSmoothing(smoother, raw, dt, smoothingPercent, out) {
  const { target, shown } = smoother;
  for (let i = 0; i < WAVEFORM_BYTE_COUNT; i += 1) {
    const v = waveformSampleValue(raw[i] ?? WAVEFORM_ZERO);
    target[i] = v > 0 ? v : 0;
    target[WAVEFORM_BYTE_COUNT + i] = v < 0 ? -v : 0;
  }
  stepVisualizerBands(shown, target, dt, smoothingPercent);
  for (let i = 0; i < WAVEFORM_BYTE_COUNT; i += 1) {
    const value = shown[i] - shown[WAVEFORM_BYTE_COUNT + i];
    out[i] = Math.round(WAVEFORM_ZERO + 127.5 * Math.max(-1, Math.min(1, value)));
  }
  return out;
}

export const WAVEFORM_VERTEX_SHADER = [
  '#version 300 es',
  'void main(){ vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2)); gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0); }',
].join('\n');

// Per pixel and lane: the distance to the curve (16 segments of 6 device pixels around the pixel), a thin bright line
// with a glow, and for a filled lane the area on the chosen side of the curve out to the window edge, feathered over
// 26 device pixels at the curve. `center` shades dense at the curve and fading toward the window edge, `edge` dense at
// the window edge and fading toward the curve. The lanes add up (clamped) and share one colour that flows along x.
export const WAVEFORM_FRAGMENT_SHADER = [
  '#version 300 es',
  'precision highp float;',
  'uniform sampler2D uWave;',
  'uniform vec2 uRes;',
  'uniform float uOn[2], uRow[2], uCentre[2], uDirUp[2], uFill[2], uGrad[2];',
  'uniform float uAmp, uGain, uFlow, uOpacity, uBeat, uDpr;',
  'uniform vec3 uA, uB;',
  'out vec4 outColor;',
  'float wave(float x, float row){ return (texture(uWave, vec2(clamp(x / uRes.x, 0.0, 1.0), (row + 0.5) / 3.0)).r - 0.50196) * 2.0 * uGain; }',
  'float segDist(vec2 p, vec2 a, vec2 b){ vec2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0); return length(pa - ba * h); }',
  'float lane(int k, float x, float yTop){',
  '  if (uOn[k] < 0.5) return 0.0;',
  '  float row = uRow[k];',
  '  float up = -(yTop - uCentre[k] * uRes.y);',
  '  float ampPx = uAmp * uRes.y;',
  '  float s = 6.0 * uDpr;',
  '  float best = 1e9;',
  '  for (int i = -8; i < 8; i++) {',
  '    float x0 = x + float(i) * s, x1 = x0 + s;',
  '    best = min(best, segDist(vec2(x, up), vec2(x0, wave(x0, row) * ampPx), vec2(x1, wave(x1, row) * ampPx)));',
  '  }',
  '  float filled = uFill[k];',
  '  float core = smoothstep(2.2 * uDpr, 0.4 * uDpr, best) * (1.0 - filled);',
  '  float glow = exp(-best / (14.0 * uDpr)) * 0.35 * (1.0 - 0.7 * filled);',
  '  float fillAmt = 0.0;',
  '  if (filled > 0.5) {',
  '    float yc = wave(x, row) * ampPx;',
  '    float depth = uDirUp[k] > 0.5 ? (up - yc) : (yc - up);',
  '    float feather = smoothstep(0.0, 26.0 * uDpr, depth);',
  '    if (uGrad[k] > 0.5) {',
  '      float dEdge = uDirUp[k] > 0.5 ? yTop : (uRes.y - yTop);',
  '      fillAmt = feather * (0.04 + 0.62 * exp(-dEdge / (uRes.y * 0.2)));',
  '    } else {',
  '      fillAmt = feather * (0.22 + 0.5 * exp(-depth / (uRes.y * 0.22)));',
  '    }',
  '  }',
  '  return clamp(core + glow + fillAmt, 0.0, 1.0);',
  '}',
  'void main(){',
  '  float x = gl_FragCoord.x;',
  '  float yTop = uRes.y - gl_FragCoord.y;',
  '  float strength = clamp(lane(0, x, yTop) + lane(1, x, yTop), 0.0, 1.0);',
  '  float t = 0.5 + 0.5 * sin(x / uRes.x * 9.4248 + uFlow);',
  '  vec3 col = mix(uA, uB, t) * (1.0 + uBeat * 0.6);',
  '  float a = strength * uOpacity;',
  '  outColor = vec4(col * a, a);',
  '}',
].join('\n');

/** The uniform names the component looks up. */
export const WAVEFORM_UNIFORMS = Object.freeze([
  'uWave', 'uRes', 'uOn', 'uRow', 'uCentre', 'uDirUp', 'uFill', 'uGrad',
  'uAmp', 'uGain', 'uFlow', 'uOpacity', 'uBeat', 'uDpr', 'uA', 'uB',
]);

/**
 * The canvas size in device pixels for a window size (CSS px) and a pixel ratio.
 * @param {number} width @param {number} height @param {number} dpr
 */
export function waveformCanvasSize(width, height, dpr) {
  const ratio = Math.min(WAVEFORM_MAX_DPR, Math.max(1, Number(dpr) || 1));
  return { width: Math.max(1, Math.round(width * ratio)), height: Math.max(1, Math.round(height * ratio)), dpr: ratio };
}
