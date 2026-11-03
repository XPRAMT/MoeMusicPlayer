/** @typedef {import('./ipc').VisualizerSettings} VisualizerSettings */

// The now-playing "flowing light ribbons" effect: settings, side-zone width, band smoothing and activation.
// Pure functions only; NowPlayingVisualizer.svelte owns the canvas, the WebGL program and the rAF loop.

/** Bands per `visualizer-bands` event (Rust sends 48 values 0..255). */
export const VISUALIZER_BAND_COUNT = 48;
/** Bands older than this are treated as silence (Rust sends nothing while the output is silent). */
export const VISUALIZER_STALE_MS = 150;
/** The side zone must be at least this spacing step wide (`--space-16`), otherwise the effect is hidden. */
export const VISUALIZER_MIN_ZONE_SPACE_STEP = 16;
/** Auto width keeps this spacing step (`--space-8`) between the effect and the cover / lyrics. */
export const VISUALIZER_CONTENT_GAP_SPACE_STEP = 8;

export const VISUALIZER_WIDTH_PERCENT_MIN = 1;
export const VISUALIZER_WIDTH_PERCENT_MAX = 50;
export const VISUALIZER_PERCENT_MIN = 1;
export const VISUALIZER_PERCENT_MAX = 100;
export const VISUALIZER_SMOOTHING_PERCENT_MIN = 0;

/** The front-end copy of the Rust defaults (`get_visualizer_settings` when settings.json has no value); they must agree. */
export const DEFAULT_VISUALIZER_SETTINGS = Object.freeze({
  enabled: true,
  widthMode: /** @type {'auto' | 'manual'} */ ('auto'),
  widthPercent: 12,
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
 * @param {Partial<VisualizerSettings> | null | undefined} [value]
 * @returns {VisualizerSettings}
 */
export function normalizeVisualizerSettings(value = {}) {
  const d = DEFAULT_VISUALIZER_SETTINGS;
  return {
    enabled: typeof value?.enabled === 'boolean' ? value.enabled : d.enabled,
    widthMode: value?.widthMode === 'manual' ? 'manual' : 'auto',
    widthPercent: clampPercent(value?.widthPercent, VISUALIZER_WIDTH_PERCENT_MIN, VISUALIZER_WIDTH_PERCENT_MAX, d.widthPercent),
    intensityPercent: clampPercent(value?.intensityPercent, VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.intensityPercent),
    opacityPercent: clampPercent(value?.opacityPercent, VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.opacityPercent),
    smoothingPercent: clampPercent(value?.smoothingPercent, VISUALIZER_SMOOTHING_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.smoothingPercent),
  };
}

/**
 * Width in CSS px of each of the two mirrored side zones, or 0 when the effect is hidden.
 * `auto`: the largest symmetric width that does not reach the cover or the lyrics, i.e.
 * min(left gap, right gap) between the body edges and the union of the content rects, minus `gapPx`.
 * `manual`: `widthPercent` % of the window width on both sides.
 * Below `minPx` the result is 0 (hidden). With `auto` and no content rect there is nothing to avoid
 * and nothing to frame, so the effect is hidden too.
 * @param {{
 *   mode: 'auto' | 'manual',
 *   widthPercent: number,
 *   windowWidth: number,
 *   bodyLeft: number,
 *   bodyRight: number,
 *   contentRects: readonly { left: number, right: number, width: number }[],
 *   gapPx: number,
 *   minPx: number,
 * }} input
 */
export function computeVisualizerZoneWidth({ mode, widthPercent, windowWidth, bodyLeft, bodyRight, contentRects, gapPx, minPx }) {
  const bodyWidth = bodyRight - bodyLeft;
  if (!(bodyWidth > 0)) return 0;
  let width;
  if (mode === 'manual') {
    width = windowWidth * widthPercent / 100;
  } else {
    const parts = contentRects.filter((rect) => rect.width > 0);
    if (parts.length === 0) return 0;
    const left = Math.min(...parts.map((rect) => rect.left));
    const right = Math.max(...parts.map((rect) => rect.right));
    width = Math.min(left - bodyLeft, bodyRight - right) - gapPx;
  }
  width = Math.floor(Math.min(width, bodyWidth / 2));
  return Number.isFinite(width) && width >= minPx ? width : 0;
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
 * @param {{ enabled: boolean, overlayOpen: boolean, playing: boolean, documentVisible: boolean, zoneWidthPx: number, drawable: boolean }} state
 */
export function isVisualizerActive({ enabled, overlayOpen, playing, documentVisible, zoneWidthPx, drawable }) {
  return enabled && overlayOpen && playing && documentVisible && drawable && zoneWidthPx > 0;
}

/**
 * Two quads in clip space (x, y, u, v per vertex); u is 0 at the outer window edge and 1 at the inner edge on both
 * sides, so the right zone mirrors the left one.
 * @param {number} zoneWidthPx
 * @param {number} bodyWidthPx
 */
export function visualizerQuadVertices(zoneWidthPx, bodyWidthPx) {
  const zx = bodyWidthPx > 0 ? (zoneWidthPx / bodyWidthPx) * 2 : 0;
  /** @param {number} x0 @param {number} x1 */
  const quad = (x0, x1) => [x0, -1, 0, 0, x1, -1, 1, 0, x0, 1, 0, 1, x0, 1, 0, 1, x1, -1, 1, 0, x1, 1, 1, 1];
  return new Float32Array([...quad(-1, -1 + zx), ...quad(1, 1 - zx)]);
}

/** `"245, 251, 255"` (an `--*-rgb` token) as 0..1 channels; unreadable input is white. @param {string} value */
export function parseRgbToken(value) {
  const parts = String(value ?? '').split(',').map((part) => Number(part.trim()));
  if (parts.length < 3 || parts.slice(0, 3).some((part) => !Number.isFinite(part))) return [1, 1, 1];
  return parts.slice(0, 3).map((part) => Math.max(0, Math.min(255, part)) / 255);
}

/** The ribbons shader (approved preview, effect B): five glowing lines whose sway and width follow the band at that height. */
export const VISUALIZER_VERTEX_SHADER = 'attribute vec2 p; attribute vec2 uv; varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(p, 0., 1.); }';
export const VISUALIZER_FRAGMENT_SHADER = [
  'precision mediump float;',
  'varying vec2 vUv;',
  'uniform sampler2D spec; uniform float t; uniform vec3 cText; uniform vec3 cAccent; uniform float opacity; uniform float energy; uniform vec2 px;',
  'float band(float v){ return texture2D(spec, vec2(clamp(v, 0., 1.) * 0.98 + 0.01, .5)).r; }',
  'void main(){',
  '  float u = vUv.x; float v = vUv.y;',
  '  float a = band(v);',
  '  float col = 0.;',
  '  for (int i = 0; i < 5; i++) {',
  '    float fi = float(i);',
  '    float base = 0.18 + fi * 0.16;',
  '    float wave = sin(v * (5. + fi * 1.7) + t * (0.6 + fi * 0.23) + fi * 1.9) * (0.04 + 0.22 * a)',
  '               + sin(v * (11. + fi * 2.3) - t * (1.1 + fi * 0.17)) * 0.12 * a;',
  '    float d = abs(u - (base + wave)) / px.x;',
  '    float w = 1.2 + 5. * a;',
  '    col += exp(-d * d / (w * w)) * (0.35 + 1.4 * a) + (w / (d + w)) * 0.10 * (0.3 + a);',
  '  }',
  '  float fade = smoothstep(0., .12, v) * smoothstep(1., .88, v) * smoothstep(0., .08, u) * smoothstep(1., .85, u);',
  '  vec3 tint = mix(cText, cAccent, clamp(v * 0.9 + a * 0.4, 0., 1.));',
  '  float alpha = clamp(col * fade * (0.55 + 0.6 * energy), 0., 1.) * opacity;',
  '  gl_FragColor = vec4(tint * alpha, alpha);',
  '}',
].join('\n');
