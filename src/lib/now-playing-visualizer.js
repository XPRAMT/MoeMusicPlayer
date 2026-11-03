/** @typedef {import('./ipc').VisualizerSettings} VisualizerSettings */

// The now-playing "flowing light ribbons" effect: settings, band smoothing, activation and the shaders.
// Pure functions only; NowPlayingVisualizer.svelte owns the canvas, the WebGL programs and the rAF loop.
//
// The effect is drawn over the whole window, behind every now-playing control. Every style is one entry of
// `VISUALIZER_EFFECTS`: a fragment shader built on `VISUALIZER_SHADER_PRELUDE`, so all styles take the same inputs
// (the bands texture, time, colors, opacity, energy, pixel size) and share the band data, smoothing and activation.

/** Bands per `visualizer-bands` event (Rust sends 48 values 0..255). */
export const VISUALIZER_BAND_COUNT = 48;
/** Bands older than this are treated as silence (Rust sends nothing while the output is silent). */
export const VISUALIZER_STALE_MS = 150;

export const VISUALIZER_PERCENT_MIN = 1;
export const VISUALIZER_PERCENT_MAX = 100;
export const VISUALIZER_SMOOTHING_PERCENT_MIN = 0;

/** The front-end copy of the Rust defaults (`get_visualizer_settings` when settings.json has no value); they must agree. */
export const DEFAULT_VISUALIZER_SETTINGS = Object.freeze({
  enabled: true,
  intensityPercent: 100,
  opacityPercent: 85,
  smoothingPercent: 60,
});

/** @param {unknown} value @param {number} min @param {number} max @param {number} fallback */
function clampPercent(value, min, max, fallback) {
  const number = Number(value);
  if (value === null || value === undefined || value === '' || !Number.isFinite(number)) return fallback;
  return Math.round(Math.max(min, Math.min(max, number)));
}

/**
 * Unknown fields (e.g. `widthMode` / `widthPercent` of the removed side zones) are dropped.
 * @param {Partial<VisualizerSettings> | null | undefined} [value]
 * @returns {VisualizerSettings}
 */
export function normalizeVisualizerSettings(value = {}) {
  const d = DEFAULT_VISUALIZER_SETTINGS;
  return {
    enabled: typeof value?.enabled === 'boolean' ? value.enabled : d.enabled,
    intensityPercent: clampPercent(value?.intensityPercent, VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.intensityPercent),
    opacityPercent: clampPercent(value?.opacityPercent, VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.opacityPercent),
    smoothingPercent: clampPercent(value?.smoothingPercent, VISUALIZER_SMOOTHING_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.smoothingPercent),
  };
}

/**
 * Time constants (seconds) of the band follower. `smoothingPercent` 0 follows the data instantly; higher values
 * fall back more slowly. Attack is 4x faster than release so beats still hit.
 * @param {number} smoothingPercent
 */
export function visualizerTimeConstants(smoothingPercent) {
  const s = Math.max(0, Math.min(100, Number(smoothingPercent) || 0)) / 100;
  // Per-1/60 s retention 0.9·s (the approved preview), turned into a continuous time constant.
  const retention = 0.9 * s;
  const base = retention > 0 ? -1 / (60 * Math.log(retention)) : 0;
  return { attackSec: base / 2.5, releaseSec: base / 0.6 };
}

/** @param {number} dt @param {number} tau */
function followFactor(dt, tau) {
  if (!(tau > 0)) return 1;
  if (!(dt > 0)) return 0;
  return 1 - Math.exp(-dt / tau);
}

/**
 * Moves `shown` toward `target` for `dt` seconds (frame-rate independent: two steps of dt/2 equal one step of dt)
 * and writes 0..255 bytes for the texture. Returns the mean shown level 0..1.
 * @param {Float32Array | number[]} shown
 * @param {Float32Array | number[]} target
 * @param {number} dt
 * @param {number} smoothingPercent
 * @param {Uint8Array} [bytes]
 */
export function stepVisualizerBands(shown, target, dt, smoothingPercent, bytes) {
  const { attackSec, releaseSec } = visualizerTimeConstants(smoothingPercent);
  const attack = followFactor(dt, attackSec);
  const release = followFactor(dt, releaseSec);
  let sum = 0;
  for (let i = 0; i < shown.length; i += 1) {
    const goal = target[i] ?? 0;
    const value = shown[i] + (goal - shown[i]) * (goal > shown[i] ? attack : release);
    shown[i] = value;
    sum += value;
    if (bytes) bytes[i] = Math.round(Math.max(0, Math.min(1, value)) * 255);
  }
  return shown.length > 0 ? sum / shown.length : 0;
}

/** Overall loudness used for the ribbon glow; a slow follower (about 160 ms), frame-rate independent. */
export const VISUALIZER_ENERGY_TIME_CONSTANT_SEC = 0.16;

/** @param {number} energy @param {number} mean @param {number} dt */
export function stepVisualizerEnergy(energy, mean, dt) {
  return energy + (mean - energy) * followFactor(dt, VISUALIZER_ENERGY_TIME_CONSTANT_SEC);
}

/**
 * Event payload bands (0..255) scaled by the intensity, written as 0..1 targets into `out`.
 * Missing or malformed values count as 0.
 * @param {unknown} bands
 * @param {number} intensityPercent
 * @param {Float32Array} out
 */
export function visualizerTargetsFromBands(bands, intensityPercent, out) {
  const list = Array.isArray(bands) ? bands : [];
  const gain = Math.max(0, Number(intensityPercent) || 0) / 100;
  for (let i = 0; i < out.length; i += 1) {
    const raw = Number(list[i]);
    out[i] = Number.isFinite(raw) ? Math.max(0, Math.min(1, (raw / 255) * gain)) : 0;
  }
  return out;
}

/**
 * The effect runs (and Rust is asked for bands) only while every condition holds.
 * @param {{ enabled: boolean, overlayOpen: boolean, playing: boolean, documentVisible: boolean, drawable: boolean }} state
 */
export function isVisualizerActive({ enabled, overlayOpen, playing, documentVisible, drawable }) {
  return enabled && overlayOpen && playing && documentVisible && drawable;
}

/** One quad over the whole canvas in clip space (x, y, u, v per vertex); u runs 0..1 left to right, v 0..1 bottom to top. */
export function visualizerQuadVertices() {
  return new Float32Array([-1, -1, 0, 0, 1, -1, 1, 0, -1, 1, 0, 1, -1, 1, 0, 1, 1, -1, 1, 0, 1, 1, 1, 1]);
}

/** `"245, 251, 255"` (an `--*-rgb` token) as 0..1 channels; unreadable input is white. @param {string} value */
export function parseRgbToken(value) {
  const parts = String(value ?? '').split(',').map((part) => Number(part.trim()));
  if (parts.length < 3 || parts.slice(0, 3).some((part) => !Number.isFinite(part))) return [1, 1, 1];
  return parts.slice(0, 3).map((part) => Math.max(0, Math.min(255, part)) / 255);
}

export const VISUALIZER_VERTEX_SHADER = 'attribute vec2 p; attribute vec2 uv; varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(p, 0., 1.); }';

/** Uniform names every style's fragment shader declares (through `VISUALIZER_SHADER_PRELUDE`). */
export const VISUALIZER_UNIFORMS = Object.freeze(['t', 'cText', 'cAccent', 'opacity', 'energy', 'px']);

/**
 * Shared by every style's fragment shader: the uniforms (48-band LUMINANCE texture `spec`, time `t`, colors, opacity,
 * energy, `px` = 1 / canvas size in device pixels) and `band(x)`, a 5-tap weighted blur of the bands at x (0..1).
 */
export const VISUALIZER_SHADER_PRELUDE = [
  'precision mediump float;',
  'varying vec2 vUv;',
  'uniform sampler2D spec; uniform float t; uniform vec3 cText; uniform vec3 cAccent; uniform float opacity; uniform float energy; uniform vec2 px;',
  'float tap(float x){ return texture2D(spec, vec2(clamp(x, 0., 1.) * 0.98 + 0.01, .5)).r; }',
  'float band(float x){ return (tap(x - 0.04) + tap(x - 0.02) * 2. + tap(x) * 3. + tap(x + 0.02) * 2. + tap(x + 0.04)) / 9.; }',
].join('\n');

/** Ribbons (approved preview): five horizontal glowing lines across the window; the band axis is x (low left, high right). */
export const VISUALIZER_RIBBONS_FRAGMENT_SHADER = [
  VISUALIZER_SHADER_PRELUDE,
  'void main(){',
  '  float x = vUv.x; float y = vUv.y;',
  '  float a = band(x);',
  '  float col = 0.;',
  '  for (int i = 0; i < 5; i++) {',
  '    float fi = float(i);',
  '    float base = 0.12 + fi * 0.19;',
  '    float wave = sin(x * (4. + fi * 1.3) + t * (0.5 + fi * 0.19) + fi * 1.9) * (0.03 + 0.20 * a)',
  '               + sin(x * (9. + fi * 2.1) - t * (0.9 + fi * 0.13)) * 0.10 * a;',
  '    float c = base + wave;',
  '    float d = abs(y - c) / px.y;',
  '    float w = 1.5 + 7. * a;',
  '    col += exp(-d * d / (w * w)) * (0.35 + 1.4 * a) + (w / (d + w)) * 0.10 * (0.3 + a);',
  '  }',
  '  float fade = smoothstep(0., .06, x) * smoothstep(1., .94, x) * smoothstep(0., .1, y) * smoothstep(1., .9, y);',
  '  vec3 tint = mix(cText, cAccent, clamp(x * 0.9 + a * 0.4, 0., 1.));',
  '  float alpha = clamp(col * fade * (0.55 + 0.6 * energy), 0., 1.) * opacity;',
  '  gl_FragColor = vec4(tint * alpha, alpha);',
  '}',
].join('\n');

/**
 * The drawing styles, each a fragment shader on the shared prelude drawn on the full-window quad. Another style
 * (e.g. particles) is one more entry here; the component builds one WebGL program per style on first use.
 */
export const VISUALIZER_EFFECTS = Object.freeze({
  ribbons: Object.freeze({ fragmentShader: VISUALIZER_RIBBONS_FRAGMENT_SHADER }),
});
/** The style drawn today (there is no style setting yet). */
export const VISUALIZER_DEFAULT_EFFECT = 'ribbons';

/** The style with that id; unknown ids fall back to the default style. @param {unknown} id */
export function visualizerEffect(id) {
  return Object.hasOwn(VISUALIZER_EFFECTS, String(id))
    ? VISUALIZER_EFFECTS[/** @type {keyof typeof VISUALIZER_EFFECTS} */ (id)]
    : VISUALIZER_EFFECTS[VISUALIZER_DEFAULT_EFFECT];
}
