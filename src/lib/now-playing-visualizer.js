/** @typedef {import('./ipc').VisualizerSettings} VisualizerSettings */
/** @typedef {import('./ipc').VisualizerWaveformSettings} VisualizerWaveformSettings */

// The now-playing visual effect (styles "flowing light ribbons" and "particles"): settings, band smoothing, activation
// and the shaders. Pure functions only; NowPlayingVisualizer.svelte owns the canvas, the WebGL programs and the rAF loop.
//
// The effect is drawn over the whole window, behind every now-playing control. Every style is one entry of
// `VISUALIZER_EFFECTS` (its shaders, vertex data, primitive and blending), and all styles take the same inputs: the
// bands texture, the speed-scaled time, colors, opacity, energy and the canvas size. The band data, smoothing, speed,
// colors and activation are shared.

/** Bands per channel. The `visualizer-bands` event carries 96 values 0..255: the left channel's 48, then the right channel's 48. */
export const VISUALIZER_BAND_COUNT = 48;
/** The whole event: left 48 then right 48. */
export const VISUALIZER_STEREO_BAND_COUNT = VISUALIZER_BAND_COUNT * 2;
/** Bands older than this are treated as silence (Rust sends nothing while the output is silent). */
export const VISUALIZER_STALE_MS = 150;

export const VISUALIZER_PERCENT_MIN = 1;
export const VISUALIZER_PERCENT_MAX = 100;
export const VISUALIZER_SMOOTHING_PERCENT_MIN = 0;
export const VISUALIZER_SPEED_PERCENT_MIN = 10;
export const VISUALIZER_SPEED_PERCENT_MAX = 200;
export const VISUALIZER_ANGLE_MIN = 0;
export const VISUALIZER_ANGLE_MAX = 360;
export const MILKDROP_CYCLE_SECONDS_MIN = 5;
export const MILKDROP_CYCLE_SECONDS_MAX = 600;
export const MILKDROP_BLEND_SECONDS_MIN = 0;
export const MILKDROP_BLEND_SECONDS_MAX = 10;
/** A longer preset name is dropped (the Rust side does the same). */
export const MILKDROP_FIXED_PRESET_MAX_CHARS = 200;
export const MILKDROP_PRESET_MODES = Object.freeze(/** @type {const} */ (['cycle', 'fixed']));
export const VISUALIZER_HEIGHT_PERCENT_MIN = 1;
export const VISUALIZER_HEIGHT_PERCENT_MAX = 100;
export const VISUALIZER_POSITION_PERCENT_MIN = 0;
export const VISUALIZER_POSITION_PERCENT_MAX = 100;
/** The distance between the two waveform lanes' rest lines, as a share of the window height. */
export const VISUALIZER_GAP_PERCENT_MIN = 0;
export const VISUALIZER_GAP_PERCENT_MAX = 100;
/**
 * The gap and the centre two inward waveform lines are drawn with, whatever `gapPercent` and `pairPositionPercent` store
 * (owner's decision, ADR 0059): their rest lines lie at 50 ∓ 50 %, on the window's two edges.
 */
export const VISUALIZER_WAVE_INWARD_GAP_PERCENT = 100;
export const VISUALIZER_WAVE_INWARD_POSITION_PERCENT = 50;
/** Strength of the glow around the waveform's thin line (100 = the original glow, 0 = none). */
export const VISUALIZER_GLOW_PERCENT_MIN = 0;
export const VISUALIZER_GLOW_PERCENT_MAX = 100;
export const VISUALIZER_STYLES = Object.freeze(/** @type {const} */ (['ribbons', 'particles', 'ring', 'milkdrop', 'waveform']));
export const VISUALIZER_FILL_STYLES = Object.freeze(/** @type {const} */ (['center', 'edge']));
export const VISUALIZER_FILL_DIRECTIONS = Object.freeze(/** @type {const} */ (['up', 'down']));
/** The waveform's frequency axis: left to right with the peaks up, or top to bottom with the peaks right (ADR 0059). */
export const VISUALIZER_WAVE_ORIENTATIONS = Object.freeze(/** @type {const} */ (['horizontal', 'vertical']));
/** What the waveform draws through the 48 bands: a smooth curve or 48 steps (ADR 0059). */
export const VISUALIZER_WAVE_SHAPES = Object.freeze(/** @type {const} */ (['curve', 'steps']));
/** The most waveform lanes drawn (`laneCount`); two lanes rest at the centre ∓ `gapPercent` / 2 (ADR 0059). */
export const VISUALIZER_WAVE_LANE_COUNT = 2;
export const VISUALIZER_WAVE_LANE_COUNT_MIN = 1;
export const VISUALIZER_SPREAD_MODES = Object.freeze(/** @type {const} */ (['outward', 'inward', 'linear']));

/**
 * The settings each style stores and the 特效 tab shows (ADR 0056). No style has a sound sensitivity (removed, the
 * owner's decision): every effect reacts at `VISUALIZER_SENSITIVITY_PERCENT`. The particle angle is shown only for the
 * `linear` spread mode.
 */
export const VISUALIZER_STYLE_KEYS = Object.freeze({
  ribbons: Object.freeze(['speedPercent', 'opacityPercent', 'smoothingPercent']),
  particles: Object.freeze(['speedPercent', 'opacityPercent', 'smoothingPercent', 'spreadMode', 'angleDeg']),
  ring: Object.freeze(['speedPercent', 'opacityPercent', 'smoothingPercent']),
  milkdrop: Object.freeze(['opacityPercent', 'presetMode', 'fixedPreset', 'cycleSeconds', 'blendSeconds']),
  waveform: Object.freeze(['heightPercent', 'speedPercent', 'opacityPercent', 'smoothingPercent', 'laneCount', 'fill', 'singleDirection', 'pairDirection', 'positionPercent', 'pairPositionPercent', 'gapPercent', 'frequencyScale', 'orientation', 'flip', 'shape', 'glowPercent']),
});

/**
 * The gain every page effect applies to the bands (100 % = none). The sound sensitivity setting was removed (the owner's
 * decision), and so was the OpenRGB lighting's own (Rust `OPENRGB_SENSITIVITY_PERCENT`, also 100).
 */
export const VISUALIZER_SENSITIVITY_PERCENT = 100;

/** The front-end copy of the Rust defaults (`get_visualizer_settings` when settings.json has no value); they must agree. */
export const DEFAULT_VISUALIZER_SETTINGS = Object.freeze({
  enabled: true,
  style: /** @type {'ribbons' | 'particles' | 'ring' | 'milkdrop' | 'waveform'} */ ('ring'),
  ribbons: Object.freeze({ speedPercent: 100, opacityPercent: 85, smoothingPercent: 60 }),
  particles: Object.freeze({
    speedPercent: 100,
    opacityPercent: 85,
    smoothingPercent: 60,
    spreadMode: /** @type {'outward' | 'inward' | 'linear'} */ ('outward'),
    angleDeg: 90,
  }),
  ring: Object.freeze({ speedPercent: 100, opacityPercent: 85, smoothingPercent: 60 }),
  milkdrop: Object.freeze({
    opacityPercent: 100,
    presetMode: /** @type {'cycle' | 'fixed'} */ ('cycle'),
    fixedPreset: /** @type {string | null} */ (null),
    cycleSeconds: 30,
    blendSeconds: 3,
  }),
  waveform: Object.freeze({
    heightPercent: 18,
    speedPercent: 100,
    opacityPercent: 85,
    smoothingPercent: 60,
    laneCount: 1,
    /** Filled (dense at the fill's far boundary, fading toward the line; the only fill look) or thin lines. */
    fill: true,
    /** One line: where its peaks point (vertical: up = right); the fill lies on the other side. */
    singleDirection: /** @type {'up' | 'down'} */ ('up'),
    /** Two lines: peaks away from the centre or toward it; the fill lies on the other side of each line. */
    pairDirection: /** @type {'outward' | 'inward'} */ ('outward'),
    /** One line: its centre, 0 % = the waveform's base (`visualizerWavePositionPercent`). */
    positionPercent: 0,
    /** Two outward lines: their centre, kept apart from the one-line centre (owner's decision). */
    pairPositionPercent: 50,
    gapPercent: 50,
    /** The frequency labels (Hz) along the bottom of the window (vertical: the left edge). */
    frequencyScale: false,
    orientation: /** @type {'horizontal' | 'vertical'} */ ('horizontal'),
    /** The low bands at the right (vertical: the bottom) instead of the left (the top). */
    flip: false,
    shape: /** @type {'curve' | 'steps'} */ ('curve'),
    /** 0..100: the thin line's glow, 100 = the original look (default 50, owner's decision). */
    glowPercent: 50,
  }),
});

/** The style id for any input (every stored style, the hidden ribbons too): an unknown or missing style is the ring. @param {unknown} style */
function styleIdOf(style) {
  return style === 'ribbons' || style === 'particles' || style === 'milkdrop' || style === 'waveform' ? style : 'ring';
}

/**
 * The style a settings value is read as. The ribbons are not offered while they are redesigned, so a stored `ribbons`
 * reads as the ring (the Rust `VisualizerStyle::shown` does the same); the ribbons' own values stay stored.
 * @param {unknown} style
 */
function styleOf(style) {
  const id = styleIdOf(style);
  return id === 'ribbons' ? 'ring' : id;
}

/** The rest lines of the two lanes in a file written before the centre and the gap (the old defaults 75 and 25). */
const LEGACY_WAVE_LANE_POSITIONS = Object.freeze([75, 25]);

/**
 * The waveform's two centres (0 = the waveform's base: `visualizerWavePositionPercent`), one per line count (owner's
 * decision): `positionPercent` for one line (it rests on it), `pairPositionPercent` for two lines (they rest at
 * centre ∓ gap / 2); and the gap between two lanes (`gapPercent`). A file saved before the split keeps its
 * `positionPercent` as the one-line centre as it is; two lines take the default. A file written before the centre and
 * the gap stored a rest line per lane (`lanes[i].positionPercent`); such a file is read once (the Rust
 * `lenient_visualizer` does the same): the gap is the distance between the two lines; the centre is lane 1's number
 * with one lane and the midpoint of the two lines (rounded) with two lanes, and it goes to the centre of the stored
 * line count (the other centre is its default). A missing or malformed old lane takes that lane's old default. A
 * present `positionPercent`, `pairPositionPercent` or `gapPercent` wins over the old lanes (malformed: the default).
 * The next save writes only the new keys.
 * @param {Record<string, any> | undefined} waveform
 * @param {1 | 2} laneCount
 */
function normalizeWaveCenterAndGap(waveform, laneCount) {
  const d = DEFAULT_VISUALIZER_SETTINGS.waveform;
  const position = (/** @type {unknown} */ value, /** @type {number} */ fallback) =>
    clampPercent(value, VISUALIZER_POSITION_PERCENT_MIN, VISUALIZER_POSITION_PERCENT_MAX, fallback);
  const gap = (/** @type {unknown} */ value, /** @type {number} */ fallback) =>
    clampPercent(value, VISUALIZER_GAP_PERCENT_MIN, VISUALIZER_GAP_PERCENT_MAX, fallback);
  const list = Array.isArray(waveform?.lanes) ? /** @type {unknown[]} */ (waveform.lanes) : null;
  const lane = (/** @type {0 | 1} */ index) => {
    const input = list?.[index] && typeof list[index] === 'object' ? /** @type {Record<string, unknown>} */ (list[index]) : {};
    return position(input.positionPercent, LEGACY_WAVE_LANE_POSITIONS[index]);
  };
  const oldCenter = list ? (laneCount === 2 ? Math.round((lane(0) + lane(1)) / 2) : lane(0)) : null;
  const oldGap = list ? Math.abs(lane(0) - lane(1)) : d.gapPercent;
  /** @param {'positionPercent' | 'pairPositionPercent'} key @param {boolean} pair */
  const center = (key, pair) => {
    if (waveform && key in waveform) return position(waveform[key], d[key]);
    return oldCenter !== null && (laneCount === 2) === pair ? oldCenter : d[key];
  };
  return {
    positionPercent: center('positionPercent', false),
    pairPositionPercent: center('pairPositionPercent', true),
    gapPercent: waveform && 'gapPercent' in waveform ? gap(waveform.gapPercent, d.gapPercent) : oldGap,
  };
}

/** The lane count: a whole number clamped to 1..2; anything else is the default. @param {unknown} value */
function normalizeWaveLaneCount(value) {
  const number = typeof value === 'number' ? value : NaN;
  if (!Number.isInteger(number)) return DEFAULT_VISUALIZER_SETTINGS.waveform.laneCount;
  return /** @type {1 | 2} */ (Math.max(VISUALIZER_WAVE_LANE_COUNT_MIN, Math.min(VISUALIZER_WAVE_LANE_COUNT, number)));
}

/** @param {unknown} value @param {number} min @param {number} max @param {number} fallback */
function clampPercent(value, min, max, fallback) {
  const number = Number(value);
  if (value === null || value === undefined || value === '' || !Number.isFinite(number)) return fallback;
  return Math.round(Math.max(min, Math.min(max, number)));
}

/**
 * Each style keeps its own values. A style's value comes from its own object; when that has none, from the old
 * top-level key of the same setting (a file saved before the per-style split), so an old shape seeds every style once
 * (`particleDirection` became `spreadMode`, `particleAngleDeg` became `angleDeg`). Unknown fields (e.g. `widthMode` /
 * `widthPercent` of the removed side zones, and the removed `sensitivityPercent` / older `intensityPercent`) are dropped.
 * @param {Record<string, any> | null | undefined} [value]
 * @returns {VisualizerSettings}
 */
export function normalizeVisualizerSettings(value = {}) {
  const d = DEFAULT_VISUALIZER_SETTINGS;
  /** @param {unknown} own @param {string} key @param {string} [legacy] */
  const read = (own, key, legacy = key) => {
    const object = own && typeof own === 'object' ? /** @type {Record<string, unknown>} */ (own) : null;
    return object && key in object ? object[key] : value?.[legacy];
  };
  /** @param {unknown} own @param {'speedPercent' | 'opacityPercent' | 'smoothingPercent'} key @param {number} fallback */
  const percent = (own, key, fallback) => {
    const [min, max] = key === 'speedPercent'
      ? [VISUALIZER_SPEED_PERCENT_MIN, VISUALIZER_SPEED_PERCENT_MAX]
      : key === 'smoothingPercent' ? [VISUALIZER_SMOOTHING_PERCENT_MIN, VISUALIZER_PERCENT_MAX] : [VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX];
    return clampPercent(read(own, key), min, max, fallback);
  };
  const ribbons = value?.ribbons;
  const particles = value?.particles;
  const ring = value?.ring;
  const milkdrop = value?.milkdrop && typeof value.milkdrop === 'object' ? value.milkdrop : null;
  // The waveform style is newer than the per-style split: its values only come from its own object.
  const waveform = value?.waveform && typeof value.waveform === 'object' ? value.waveform : null;
  /** @param {'speedPercent' | 'opacityPercent' | 'smoothingPercent'} key */
  const wavePercent = (key) => {
    const [min, max] = key === 'speedPercent'
      ? [VISUALIZER_SPEED_PERCENT_MIN, VISUALIZER_SPEED_PERCENT_MAX]
      : key === 'smoothingPercent' ? [VISUALIZER_SMOOTHING_PERCENT_MIN, VISUALIZER_PERCENT_MAX] : [VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX];
    return clampPercent(waveform?.[key], min, max, d.waveform[key]);
  };
  const spreadMode = read(particles, 'spreadMode', 'particleDirection');
  const laneCount = normalizeWaveLaneCount(waveform?.laneCount);
  return {
    enabled: typeof value?.enabled === 'boolean' ? value.enabled : d.enabled,
    style: styleOf(value?.style),
    ribbons: {
      speedPercent: percent(ribbons, 'speedPercent', d.ribbons.speedPercent),
      opacityPercent: percent(ribbons, 'opacityPercent', d.ribbons.opacityPercent),
      smoothingPercent: percent(ribbons, 'smoothingPercent', d.ribbons.smoothingPercent),
    },
    particles: {
      speedPercent: percent(particles, 'speedPercent', d.particles.speedPercent),
      opacityPercent: percent(particles, 'opacityPercent', d.particles.opacityPercent),
      smoothingPercent: percent(particles, 'smoothingPercent', d.particles.smoothingPercent),
      spreadMode: spreadMode === 'inward' || spreadMode === 'linear' ? spreadMode : 'outward',
      angleDeg: clampPercent(read(particles, 'angleDeg', 'particleAngleDeg'), VISUALIZER_ANGLE_MIN, VISUALIZER_ANGLE_MAX, d.particles.angleDeg),
    },
    ring: {
      speedPercent: percent(ring, 'speedPercent', d.ring.speedPercent),
      opacityPercent: percent(ring, 'opacityPercent', d.ring.opacityPercent),
      smoothingPercent: percent(ring, 'smoothingPercent', d.ring.smoothingPercent),
    },
    milkdrop: {
      opacityPercent: clampPercent(milkdrop?.opacityPercent, VISUALIZER_PERCENT_MIN, VISUALIZER_PERCENT_MAX, d.milkdrop.opacityPercent),
      presetMode: milkdrop?.presetMode === 'fixed' ? 'fixed' : 'cycle',
      fixedPreset: typeof milkdrop?.fixedPreset === 'string' && milkdrop.fixedPreset !== '' && [...milkdrop.fixedPreset].length <= MILKDROP_FIXED_PRESET_MAX_CHARS ? milkdrop.fixedPreset : null,
      cycleSeconds: clampPercent(milkdrop?.cycleSeconds, MILKDROP_CYCLE_SECONDS_MIN, MILKDROP_CYCLE_SECONDS_MAX, d.milkdrop.cycleSeconds),
      blendSeconds: clampPercent(milkdrop?.blendSeconds, MILKDROP_BLEND_SECONDS_MIN, MILKDROP_BLEND_SECONDS_MAX, d.milkdrop.blendSeconds),
    },
    waveform: {
      heightPercent: clampPercent(waveform?.heightPercent, VISUALIZER_HEIGHT_PERCENT_MIN, VISUALIZER_HEIGHT_PERCENT_MAX, d.waveform.heightPercent),
      speedPercent: wavePercent('speedPercent'),
      opacityPercent: wavePercent('opacityPercent'),
      smoothingPercent: wavePercent('smoothingPercent'),
      laneCount,
      fill: typeof waveform?.fill === 'boolean' ? waveform.fill : d.waveform.fill,
      singleDirection: waveform?.singleDirection === 'up' || waveform?.singleDirection === 'down' ? waveform.singleDirection : d.waveform.singleDirection,
      pairDirection: waveform?.pairDirection === 'outward' || waveform?.pairDirection === 'inward' ? waveform.pairDirection : d.waveform.pairDirection,
      ...normalizeWaveCenterAndGap(waveform ?? undefined, laneCount),
      frequencyScale: typeof waveform?.frequencyScale === 'boolean' ? waveform.frequencyScale : d.waveform.frequencyScale,
      orientation: waveform?.orientation === 'horizontal' || waveform?.orientation === 'vertical' ? waveform.orientation : d.waveform.orientation,
      flip: typeof waveform?.flip === 'boolean' ? waveform.flip : d.waveform.flip,
      shape: waveform?.shape === 'curve' || waveform?.shape === 'steps' ? waveform.shape : d.waveform.shape,
      glowPercent: clampPercent(waveform?.glowPercent, VISUALIZER_GLOW_PERCENT_MIN, VISUALIZER_GLOW_PERCENT_MAX, d.waveform.glowPercent),
    },
  };
}

/**
 * The values the shown style uses, in one shape for the drawing code. A setting the style does not store is neutral:
 * the spread mode / angle of the other styles are never used. There is no sensitivity: the drawing code passes
 * `VISUALIZER_SENSITIVITY_PERCENT`.
 * @param {VisualizerSettings} settings
 */
export function visualizerStyleSettings(settings) {
  const d = DEFAULT_VISUALIZER_SETTINGS;
  const style = styleIdOf(settings?.style);
  const own = /** @type {Record<string, any>} */ (settings?.[style] ?? d[style]);
  return {
    speedPercent: own.speedPercent ?? 100,
    opacityPercent: own.opacityPercent,
    smoothingPercent: own.smoothingPercent ?? 0,
    spreadMode: style === 'particles' ? own.spreadMode : d.particles.spreadMode,
    angleDeg: style === 'particles' ? own.angleDeg : d.particles.angleDeg,
  };
}

/**
 * The slider keys the 特效 tab shows for the shown style, in the table's order: the style's own keys, and for MilkDrop
 * the 切換間隔 only while the play mode cycles.
 * @param {VisualizerSettings} settings
 * @param {readonly string[]} sliderKeys the keys of the slider table, in display order
 */
export function visualizerShownSliderKeys(settings, sliderKeys) {
  const style = styleIdOf(settings?.style);
  const own = /** @type {readonly string[]} */ (VISUALIZER_STYLE_KEYS[style]);
  return sliderKeys.filter((key) => own.includes(key) && !(style === 'milkdrop' && key === 'cycleSeconds' && settings.milkdrop?.presetMode === 'fixed'));
}

/**
 * Whether the waveform's layout is fixed rather than the stored `gapPercent` and `pairPositionPercent`: two lines pointing
 * inward always use `VISUALIZER_WAVE_INWARD_GAP_PERCENT` and `VISUALIZER_WAVE_INWARD_POSITION_PERCENT` (owner's
 * decision, ADR 0059), so neither the 間距 nor the position slider is shown. The stored values are kept and used again
 * when the lines point outward.
 * @param {Partial<VisualizerWaveformSettings> | undefined} wave
 */
export function visualizerWaveLayoutIsFixed(wave) {
  return wave?.laneCount === 2 && wave?.pairDirection === 'inward';
}

/**
 * The gap (percent of the window height) the waveform is drawn with: the one place that decides it, used by the
 * shader uniforms. Two inward lines: `VISUALIZER_WAVE_INWARD_GAP_PERCENT`; otherwise the stored `gapPercent`.
 * @param {Partial<VisualizerWaveformSettings> | undefined} wave
 */
export function visualizerWaveGapPercent(wave) {
  return visualizerWaveLayoutIsFixed(wave) ? VISUALIZER_WAVE_INWARD_GAP_PERCENT : Number(wave?.gapPercent) || 0;
}

/**
 * The stored key of the centre the waveform uses (owner's decision: each line count keeps its own): one line
 * `positionPercent`, two lines `pairPositionPercent`. The position slider reads and writes this key; two inward lines
 * use neither (`visualizerWaveLayoutIsFixed`).
 * @param {Partial<VisualizerWaveformSettings> | undefined} wave
 * @returns {'positionPercent' | 'pairPositionPercent'}
 */
export function visualizerWavePositionKey(wave) {
  return wave?.laneCount === 2 ? 'pairPositionPercent' : 'positionPercent';
}

/**
 * Whether the stored centre (`visualizerWavePositionKey`) is measured from the drawing frame's bottom rather than its top: 0 % is always
 * the waveform's base, the side opposite its peaks (owner's decision, ADR 0059). One line pointing up and two lines
 * pointing outward measure from the bottom (horizontal: the bottom edge; vertical: the left edge); one line pointing
 * down from the top (horizontal: the top edge; vertical: the right edge). The same rule for both orientations, since
 * vertical is the horizontal frame turned. Two inward lines have a fixed centre and do not use it.
 * @param {Partial<VisualizerWaveformSettings> | undefined} wave
 */
export function visualizerWavePositionFromBottom(wave) {
  return wave?.laneCount === 2 ? wave?.pairDirection !== 'inward' : wave?.singleDirection !== 'down';
}

/**
 * The centre in the drawing frame (percent of the frame height from its top edge; one line rests on it, two lines at
 * centre ∓ gap / 2) the waveform is drawn with: the one place that turns the stored centre of the current line count
 * (`visualizerWavePositionKey`: one line `positionPercent`, two lines `pairPositionPercent`) into a drawing position,
 * used by the shader uniforms. Two inward lines: `VISUALIZER_WAVE_INWARD_POSITION_PERCENT`; measured from the bottom
 * (`visualizerWavePositionFromBottom`): 100 − the stored value; otherwise the stored value.
 * @param {Partial<VisualizerWaveformSettings> | undefined} wave
 */
export function visualizerWavePositionPercent(wave) {
  if (visualizerWaveLayoutIsFixed(wave)) return VISUALIZER_WAVE_INWARD_POSITION_PERCENT;
  const stored = Number(wave?.[visualizerWavePositionKey(wave)]) || 0;
  return visualizerWavePositionFromBottom(wave) ? 100 - stored : stored;
}

/**
 * `settings` with `patch` applied to the object of one style only (the other styles keep their values).
 * @param {VisualizerSettings} settings
 * @param {'ribbons' | 'particles' | 'ring' | 'milkdrop' | 'waveform'} style
 * @param {Record<string, unknown>} patch
 * @returns {VisualizerSettings}
 */
export function withVisualizerStyleValues(settings, style, patch) {
  return normalizeVisualizerSettings({ ...settings, [style]: { ...settings[style], ...patch } });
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

/** Bass = the mean of the lowest 6 bands (the approved particles preview). */
export const VISUALIZER_BASS_BANDS = 6;

/** @param {Float32Array | number[]} shown */
export function visualizerLowMean(shown, stereo = false) {
  let sum = 0;
  for (let i = 0; i < VISUALIZER_BASS_BANDS; i += 1) {
    sum += stereo ? ((shown[i] ?? 0) + (shown[i + VISUALIZER_BAND_COUNT] ?? 0)) / 2 : shown[i] ?? 0;
  }
  return sum / VISUALIZER_BASS_BANDS;
}

/** Per-1/60 s factor `k` as a frame-rate independent step for `dt` seconds. @param {number} k @param {number} dt */
function perFrameFactor(k, dt) {
  return dt > 0 ? 1 - Math.pow(1 - k, dt * 60) : 0;
}

/**
 * The bass kick of the particles (approved preview): the part of the low-band mean above 0.45, doubled; rises with
 * 0.5 and falls with 0.08 per 1/60 s (frame-rate independent).
 * @param {number} bass @param {number} lowMean @param {number} dt
 */
export function stepVisualizerBass(bass, lowMean, dt) {
  const goal = Math.max(0, lowMean - 0.45) * 2;
  return bass + (goal - bass) * perFrameFactor(lowMean > bass ? 0.5 : 0.08, dt);
}

/** The style's speed setting as a factor (100 % = 1, the approved previews). @param {{ speedPercent: number }} settings */
export function visualizerSpeedFactor(settings) {
  return Math.max(0, Number(settings?.speedPercent) || 0) / 100;
}

/**
 * How far the particles' flow advances in `dt` seconds: faster with the loudness and the bass, scaled by the speed.
 * @param {number} dt @param {number} speed @param {number} energy @param {number} bass
 */
export function visualizerFlowStep(dt, speed, energy, bass) {
  return dt * speed * (0.15 + energy * 1.25 + bass * 1.5);
}

/**
 * Particle spread settings as shader uniforms: outward / inward move radially from the cover centre over the full
 * circle; linear moves the whole window along `angleDeg` (0 = right, 90 = up, counter-clockwise).
 * @param {{ spreadMode: string, angleDeg: number }} settings
 */
export function visualizerParticleUniforms(settings) {
  const linear = settings?.spreadMode === 'linear';
  return {
    inward: settings?.spreadMode === 'inward' ? 1 : 0,
    linear: linear ? 1 : 0,
    heading: linear ? (Number(settings.angleDeg) || 0) * Math.PI / 180 : 0,
    spread: 2 * Math.PI,
  };
}

/**
 * Centre of the cover in the canvas's clip space (the canvas covers the window); the window centre without a cover.
 * @param {{ left: number, top: number, width: number, height: number } | null | undefined} rect
 * @param {number} windowWidth @param {number} windowHeight
 * @returns {[number, number]}
 */
export function visualizerCoverCenter(rect, windowWidth, windowHeight) {
  if (!rect || !(rect.width > 0) || !(windowWidth > 0) || !(windowHeight > 0)) return [0, 0];
  return [((rect.left + rect.width / 2) / windowWidth) * 2 - 1, 1 - ((rect.top + rect.height / 2) / windowHeight) * 2];
}

/**
 * Event payload bands (0..255) scaled by the sensitivity, written as 0..1 targets into `out`. The page effects pass
 * `VISUALIZER_SENSITIVITY_PERCENT`; the sensitivity stays a parameter because the shared test vectors cover other
 * gains too (Rust `mixed_targets`, which the OpenRGB lighting calls with its fixed `OPENRGB_SENSITIVITY_PERCENT`).
 * Missing or malformed values count as 0.
 * @param {unknown} bands
 * @param {number} sensitivityPercent
 * @param {Float32Array} out
 */
export function visualizerTargetsFromBands(bands, sensitivityPercent, out) {
  const list = Array.isArray(bands) ? bands : [];
  const gain = Math.max(0, Number(sensitivityPercent) || 0) / 100;
  // 96 values are left 48 then right 48; a shorter (mono) list feeds both channels.
  const stereo = list.length > VISUALIZER_BAND_COUNT;
  for (let i = 0; i < out.length; i += 1) {
    const raw = Number(list[i < VISUALIZER_BAND_COUNT || stereo ? i : i - VISUALIZER_BAND_COUNT]);
    out[i] = Number.isFinite(raw) ? Math.max(0, Math.min(1, (raw / 255) * gain)) : 0;
  }
  return out;
}

/**
 * The targets a style smooths: the 48 left/right averages for a style that draws one spectrum, or all 96 (left then
 * right) for a stereo style. Writes the first `count` entries of `out`.
 * @param {Float32Array} raw 96 targets, left then right
 * @param {Float32Array} out
 * @param {boolean} stereo
 */
export function visualizerMixTargets(raw, out, stereo) {
  if (stereo) {
    for (let i = 0; i < VISUALIZER_STEREO_BAND_COUNT; i += 1) out[i] = raw[i];
  } else {
    for (let i = 0; i < VISUALIZER_BAND_COUNT; i += 1) out[i] = (raw[i] + raw[i + VISUALIZER_BAND_COUNT]) / 2;
  }
  return out;
}

/**
 * The effect runs (and Rust is asked for bands) only while every condition holds. Playback is no condition: while paused
 * Rust sends silence and the effect keeps moving (the owner's rule).
 * @param {{ enabled: boolean, overlayOpen: boolean, documentVisible: boolean, drawable: boolean }} state
 */
export function isVisualizerActive({ enabled, overlayOpen, documentVisible, drawable }) {
  return enabled && overlayOpen && documentVisible && drawable;
}

/** One quad over the whole canvas in clip space (x, y, u, v per vertex); u runs 0..1 left to right, v 0..1 bottom to top. */
export function visualizerQuadVertices() {
  return new Float32Array([-1, -1, 0, 0, 1, -1, 1, 0, -1, 1, 0, 1, -1, 1, 0, 1, 1, -1, 1, 0, 1, 1, 1, 1]);
}

/** Particles per draw (approved preview). */
export const VISUALIZER_PARTICLE_COUNT = 700;

/**
 * The fixed seed of every particle (vec3 of 0..1: band, speed / angle, phase), created once per program.
 * @param {number} [count] @param {() => number} [random]
 */
export function visualizerParticleSeeds(count = VISUALIZER_PARTICLE_COUNT, random = Math.random) {
  const seeds = new Float32Array(count * 3);
  for (let i = 0; i < seeds.length; i += 1) seeds[i] = random();
  return seeds;
}

/** `"245, 251, 255"` (an `--*-rgb` token) as 0..1 channels; unreadable input is white. @param {string} value */
export function parseRgbToken(value) {
  const parts = String(value ?? '').split(',').map((part) => Number(part.trim()));
  if (parts.length < 3 || parts.slice(0, 3).some((part) => !Number.isFinite(part))) return [1, 1, 1];
  return parts.slice(0, 3).map((part) => Math.max(0, Math.min(255, part)) / 255);
}

/** Vertex shader of the full-window quad (ribbons). */
export const VISUALIZER_QUAD_VERTEX_SHADER = 'attribute vec2 p; attribute vec2 uv; varying vec2 vUv; void main(){ vUv = uv; gl_Position = vec4(p, 0., 1.); }';

/**
 * The precision line of every fragment shader. The shaders work with device-pixel sizes (a phone canvas is 2688 px
 * tall); a real 16-bit mediump float (mobile GPUs; desktop mediump is 32-bit) overflows when such values are squared and
 * steps coordinates by several pixels, so the ring vanished and the ribbons looked jagged on Android. highp is used
 * wherever the GPU has it in fragment shaders.
 */
export const VISUALIZER_FRAGMENT_PRECISION = [
  '#ifdef GL_FRAGMENT_PRECISION_HIGH',
  'precision highp float;',
  '#else',
  'precision mediump float;',
  '#endif',
].join('\n');

/**
 * Shared by the ribbons fragment shader: the uniforms (48-band LUMINANCE texture `spec`, time `t`, colors, opacity,
 * energy, `px` = 1 / canvas size in device pixels) and `band(x)`, a 5-tap weighted blur of the bands at x (0..1).
 */
export const VISUALIZER_SHADER_PRELUDE = [
  VISUALIZER_FRAGMENT_PRECISION,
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
 * Particles (approved preview): every particle is computed in the vertex shader from its fixed seed, the time, the
 * flow (time sped up by the loudness, integrated on the CPU as one number) and its band's level; no per-particle CPU
 * work per frame. `inward` / `linear` / `heading` / `spread` choose the motion (`visualizerParticleUniforms`).
 */
export const VISUALIZER_PARTICLES_VERTEX_SHADER = [
  'attribute vec3 seed;',
  'uniform sampler2D spec; uniform float t; uniform float flow; uniform float bass; uniform float spin; uniform vec2 size; uniform float dpr; uniform vec2 center; uniform float inward; uniform float spread; uniform float heading; uniform float linear;',
  'varying float vLevel; varying float vBand; varying float vLife; varying float vHue;',
  'float band(float x){ return texture2D(spec, vec2(clamp(x,0.,1.)*0.98+0.01, .5)).r; }',
  'void main(){',
  '  float b = seed.x;',
  '  float a = band(b);',
  // seed.y is the particle's direction (angle) in the radial modes, so size and speed come from their own hashes of
  // the seed: tying them to seed.y made the particles of one direction bigger or faster than the opposite one.
  '  float sizeRand = fract(sin(dot(seed, vec3(26.651, 14.109, 53.373))) * 24634.6345);',
  '  float speedRand = fract(sin(dot(seed, vec3(63.727, 41.291, 18.527))) * 35871.1317);',
  '  float speed = 0.04 + 0.10 * speedRand;',
  '  float life = fract(seed.z + flow * speed);',
  '  float ang = heading + (seed.y - 0.5) * spread + spin + sin(t * 0.2 + seed.z * 7.) * 0.15 * min(1., spread / 6.2831);',
  '  float travel = mix(life, 1. - life, inward);',
  '  float r = travel * (0.75 + 0.35 * seed.z) * (1. + 0.25 * a);',
  '  vec2 dir = vec2(cos(ang), sin(ang));',
  // Radial modes travel in pixels up to the farthest window corner from the centre, so they fill the window in any
  // aspect (a portrait phone as well as a landscape window).
  '  vec2 centerPx = (center * .5 + .5) * size;',
  '  float farthest = length(max(centerPx, size - centerPx));',
  '  vec2 p = center + dir * r * farthest / (size * .5);',
  '  p += vec2(sin(t * (0.5 + seed.z) + seed.y * 40.), cos(t * (0.4 + seed.y) + seed.z * 40.)) * 0.015;',
  '  vec2 hd = vec2(cos(heading), sin(heading)); vec2 pp = vec2(-hd.y, hd.x);',
  '  float D = length(size) * 0.5;',
  '  vec2 lp = (hd * (life * 2. - 1.) * D + pp * (b * 2. - 1.) * D) + vec2(sin(t * (0.3 + seed.y) + seed.z * 31.), cos(t * (0.4 + seed.z) + seed.y * 23.)) * 0.02 * D;',
  '  vec2 lin = lp / (size * 0.5);',
  '  p = mix(p, lin, linear);',
  '  gl_Position = vec4(p, 0., 1.);',
  // The size follows the particle's own band; the random factor is independent of the direction (seed.y).
  '  float s = (3. + 9. * a + 6. * bass * (1. - b)) * (0.6 + 0.8 * sizeRand);',
  '  gl_PointSize = s * dpr;',
  '  vLevel = a; vBand = b; vLife = life; vHue = fract(sin(dot(seed, vec3(12.9898, 78.233, 37.719))) * 43758.5453);',
  '}',
].join('\n');
export const VISUALIZER_PARTICLES_FRAGMENT_SHADER = [
  VISUALIZER_FRAGMENT_PRECISION,
  'varying float vLevel; varying float vBand; varying float vLife; varying float vHue;',
  'uniform vec3 cText; uniform vec3 cAccent; uniform float opacity;',
  'void main(){',
  '  vec2 q = gl_PointCoord * 2. - 1.;',
  '  float r2 = dot(q, q);',
  '  if (r2 > 1.) discard;',
  '  float core = exp(-r2 * 4.) + 0.35 * (1. - r2);',
  '  float fade = smoothstep(0., .08, vLife) * smoothstep(1., .9, vLife);',
  '  float alpha = clamp(core * fade * (0.35 + 1.2 * vLevel), 0., 1.) * opacity;',
  '  vec3 tint = mix(cText, cAccent, vHue);',
  '  gl_FragColor = vec4(tint * alpha, alpha);',
  '}',
].join('\n');

/** Ring: bands per half circle (the 48 bands, mirrored left and right = 96 bars). */
export const VISUALIZER_RING_SEGMENTS = VISUALIZER_BAND_COUNT;
/** Ring: time constant (s) of each band's running mean, and the mean every band starts from. */
export const VISUALIZER_RING_MEAN_TIME_CONSTANT_SEC = 3;
export const VISUALIZER_RING_MEAN_START = 0.3;

/**
 * The ring's own band step (its `prepareBands` hook, after the shared smoothing): each band is measured against its
 * own running mean (about 3 s), so an always-loud band (the bass) is not always the tallest bar.
 * `level = clamp(shown / (mean * 1.8 + 0.04), 0, 1)`, written as 0..255 into `bytes`.
 * @param {Float32Array | number[]} shown @param {Float32Array} mean @param {number} dt @param {Uint8Array} bytes
 */
export function visualizerRingLevels(shown, mean, dt, bytes) {
  const follow = dt > 0 ? 1 - Math.exp(-dt / VISUALIZER_RING_MEAN_TIME_CONSTANT_SEC) : 0;
  for (let i = 0; i < mean.length; i += 1) {
    const value = shown[i] ?? 0;
    mean[i] += (value - mean[i]) * follow;
    const level = Math.min(1, Math.max(0, value / (mean[i] * 1.8 + 0.04)));
    bytes[i] = Math.round(level * 255);
  }
  return bytes;
}

/**
 * Ring placement in device pixels (origin bottom left, as the shader's `vPx`): centred on the lyrics area (the
 * window centre without it); m = 2 × the smallest distance from that centre to a window edge, inner radius 0.31 m,
 * longest bar 0.15 m (with the bass pulse of at most +12 % on the radius the outer edge stays inside the window).
 * @param {{ left: number, top: number, width: number, height: number } | null | undefined} rect
 * @param {number} windowWidth @param {number} windowHeight @param {number} dpr
 */
export function visualizerRingGeometry(rect, windowWidth, windowHeight, dpr) {
  const has = !!rect && rect.width > 0;
  const x = has ? rect.left + rect.width / 2 : windowWidth / 2;
  const y = has ? rect.top + rect.height / 2 : windowHeight / 2;
  const m = 2 * Math.max(0, Math.min(x, windowWidth - x, y, windowHeight - y));
  return { center: /** @type {[number, number]} */ ([x * dpr, (windowHeight - y) * dpr]), radius: m * 0.31 * dpr, reach: m * 0.15 * dpr };
}

/** Slow turn of the radial particle modes (radians per second at speed 100 %): about 100 s per revolution; constant, not driven by the loudness. */
export const VISUALIZER_PARTICLE_SPIN_RATE = 0.06;

/** How far the radial particles have turned after `dt` seconds. @param {number} dt @param {number} speed */
export function visualizerParticleSpinStep(dt, speed) {
  return dt * speed * VISUALIZER_PARTICLE_SPIN_RATE;
}

/** How far the ring turns in `dt` seconds (radians): faster with the loudness and the bass, scaled by the speed. @param {number} dt @param {number} speed @param {number} energy @param {number} bass */
export function visualizerRingRotationStep(dt, speed, energy, bass) {
  return dt * speed * (0.02 + energy * 0.04 + bass * 0.6);
}

/**
 * The ring's colour mix (0 = text colour, 1 = accent) at offset (dx, dy) from the centre; the gradient turns the
 * opposite way to the bars (`angle - rot`) at the same rate. Mirrors the shader. @param {number} dx @param {number} dy @param {number} rot
 */
export function visualizerRingHue(dx, dy, rot) {
  return 0.5 + 0.5 * Math.sin(Math.atan2(dx, -dy) + rot);
}

/** Positions only (x, y per vertex) of the full-window quad, for shaders that work in pixels (ring). */
export function visualizerQuadPositions() {
  return new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]);
}

/** Ring vertex shader: passes the device-pixel position (origin bottom left). */
export const VISUALIZER_RING_VERTEX_SHADER = 'attribute vec2 p; varying vec2 vPx; uniform vec2 size; void main(){ vPx = (p * .5 + .5) * size; gl_Position = vec4(p,0.,1.); }';

/**
 * Ring spectrum (approved preview): polar coordinates around `ringCenter`; 48 bands per half, mirrored left and right
 * (`u = |angle| / pi`), each segment one band (NEAREST texture), bars fading in over the first and out over the last
 * 45 % of their length, rotating by `rot` while the colour gradient turns the other way.
 */
export const VISUALIZER_RING_FRAGMENT_SHADER = [
  VISUALIZER_FRAGMENT_PRECISION,
  'varying vec2 vPx;',
  'uniform sampler2D spec; uniform vec3 cText; uniform vec3 cAccent; uniform float opacity; uniform float bass;',
  'uniform vec2 ringCenter; uniform float radius; uniform float reach; uniform float rot;',
  'float tap(float x){ return texture2D(spec, vec2(x, .5)).r; }',
  'void main(){',
  '  vec2 d = vPx - ringCenter;',
  '  float r = length(d);',
  '  float ang = mod(atan(d.x, -d.y) - rot + 3.14159265, 6.2831853) - 3.14159265;',
  '  float u = abs(ang) / 3.14159265;',
  '  float segs = 48.;',
  '  float idx = floor(u * segs);',
  '  float f = fract(u * segs);',
  '  float ch = ang > 0. ? segs : 0.;',
  '  float a0 = tap((ch + idx + .5) / (2. * segs)); float a = a0 * a0;',
  '  float r0 = radius * (1. + 0.12 * bass);',
  '  float len = reach * (0.04 + 0.96 * a);',
  '  float arc = r * 3.14159265 / segs;',
  '  float halfW = 0.26;',
  '  float side = abs(f - .5) * arc;',
  '  float wPx = halfW * arc;',
  '  float along = r - r0;',
  '  float edge = smoothstep(wPx, wPx - 1.5, side);',
  '  float tipFade = smoothstep(len, len * 0.55, along) * smoothstep(0., len * 0.45, along);',
  '  float bar = edge * tipFade;',
  '  float col = bar * (0.7 + 0.6 * a);',
  '  float hue = 0.5 + 0.5 * sin(atan(d.x, -d.y) + rot);',
  '  vec3 tint = mix(cText, cAccent, hue);',
  '  float alpha = clamp(col, 0., 1.) * opacity;',
  '  gl_FragColor = vec4(tint * alpha, alpha);',
  '}',
].join('\n');

/**
 * @typedef {{
 *   vertexShader: string,
 *   fragmentShader: string,
 *   attributes: readonly { name: string, size: number }[],
 *   vertices: () => Float32Array,
 *   primitive: 'triangles' | 'points',
 *   blend: 'over' | 'add',
 *   bandFilter: 'linear' | 'nearest',
 *   bandState?: () => Float32Array,
 *   prepareBands?: (shown: Float32Array, state: Float32Array, dt: number, bytes: Uint8Array) => unknown,
 * }} VisualizerEffect
 */

/**
 * The drawing styles. Each has its own program (built on first use) and static vertex data (created once per
 * program); all of them get the same per-frame inputs from the component (bands texture, `t`, colors, opacity,
 * energy, canvas size) plus whatever of the shared extras they declare (`flow`, `bass`, `center`, direction).
 * `over` blends premultiplied colour over what is below; `add` sums the light (particles). `bandFilter` is how the
 * bands texture is sampled; `prepareBands` (with its `bandState`) is a style's own step on the smoothed bands before
 * the upload (the ring's per-band normalization); without it the smoothed bands are uploaded as they are.
 * @type {Readonly<Record<'ribbons' | 'particles' | 'ring', Readonly<VisualizerEffect>>>}
 */
export const VISUALIZER_EFFECTS = Object.freeze({
  ribbons: Object.freeze({
    vertexShader: VISUALIZER_QUAD_VERTEX_SHADER,
    fragmentShader: VISUALIZER_RIBBONS_FRAGMENT_SHADER,
    attributes: Object.freeze([{ name: 'p', size: 2 }, { name: 'uv', size: 2 }]),
    vertices: visualizerQuadVertices,
    primitive: /** @type {const} */ ('triangles'),
    blend: /** @type {const} */ ('over'),
    bandFilter: /** @type {const} */ ('linear'),
  }),
  particles: Object.freeze({
    vertexShader: VISUALIZER_PARTICLES_VERTEX_SHADER,
    fragmentShader: VISUALIZER_PARTICLES_FRAGMENT_SHADER,
    attributes: Object.freeze([{ name: 'seed', size: 3 }]),
    vertices: () => visualizerParticleSeeds(),
    primitive: /** @type {const} */ ('points'),
    blend: /** @type {const} */ ('add'),
    bandFilter: /** @type {const} */ ('linear'),
  }),
  ring: Object.freeze({
    vertexShader: VISUALIZER_RING_VERTEX_SHADER,
    fragmentShader: VISUALIZER_RING_FRAGMENT_SHADER,
    attributes: Object.freeze([{ name: 'p', size: 2 }]),
    vertices: visualizerQuadPositions,
    primitive: /** @type {const} */ ('triangles'),
    blend: /** @type {const} */ ('over'),
    bandFilter: /** @type {const} */ ('nearest'),
    // Left 48 bands for the left half of the ring, right 48 for the right half; the other styles take the average.
    stereo: true,
    bandState: () => new Float32Array(VISUALIZER_STEREO_BAND_COUNT).fill(VISUALIZER_RING_MEAN_START),
    prepareBands: visualizerRingLevels,
  }),
});
/** The drawing used for an unknown id: the default style's. */
export const VISUALIZER_DEFAULT_EFFECT = 'ring';

/** Every uniform a style may declare; the component sets those the linked program has. */
export const VISUALIZER_UNIFORMS = Object.freeze(['t', 'cText', 'cAccent', 'opacity', 'energy', 'px', 'size', 'dpr', 'flow', 'bass', 'center', 'inward', 'spread', 'heading', 'linear', 'ringCenter', 'radius', 'reach', 'rot', 'spin']);

/** The style with that id; unknown ids fall back to the default style. @param {unknown} id */
export function visualizerEffect(id) {
  if (id === 'ribbons' || id === 'particles' || id === 'ring') return VISUALIZER_EFFECTS[id];
  return VISUALIZER_EFFECTS[VISUALIZER_DEFAULT_EFFECT];
}

/** Vertex count of a style's vertex data (floats per vertex = the sum of its attribute sizes). @param {VisualizerEffect} effect @param {Float32Array} vertices */
export function visualizerVertexCount(effect, vertices) {
  const stride = effect.attributes.reduce((sum, attribute) => sum + attribute.size, 0);
  return stride > 0 ? Math.floor(vertices.length / stride) : 0;
}
