// The "MilkDrop presets" effect style (ADR 0058): pure helpers for MilkdropVisualizer.svelte and MilkdropLibrary.svelte.
// The engine itself (Butterchurn, MIT) is loaded lazily by the component; everything here runs without WebGL.

import { isVisualizerActive } from './now-playing-visualizer.js';

/** Samples per waveform window handed to the engine (Rust sends them already at the 44.1 kHz-equivalent rate). */
export const MILKDROP_WAVEFORM_LENGTH = 1024;
/** `visualizer_waveform` answers 3 windows in one buffer: mixed (timeByteArray), left, right. */
export const MILKDROP_WAVEFORM_FRAME_BYTES = MILKDROP_WAVEFORM_LENGTH * 3;
/** Height of one row of the online list (title, author line, buttons). */
export const MILKDROP_ROW_PX = 56;

/**
 * "Author - Title" (the name of a community preset carries its author). The first " - " splits; a name without one has
 * no author. A trailing ".json" is dropped.
 * @param {unknown} name
 * @returns {{ author: string, title: string }}
 */
export function parseMilkdropName(name) {
  const text = String(name ?? '').replace(/\.json$/i, '').trim();
  const at = text.indexOf(' - ');
  if (at <= 0) return { author: '', title: text };
  return { author: text.slice(0, at).trim(), title: text.slice(at + 3).trim() || text };
}

/**
 * The list answers of Rust as plain `{ name }` rows without duplicates, in the given order.
 * @param {unknown} rows
 * @returns {{ name: string }[]}
 */
export function normalizeMilkdropNames(rows) {
  if (!Array.isArray(rows)) return [];
  const seen = new Set();
  /** @type {{ name: string }[]} */
  const out = [];
  for (const row of rows) {
    const name = typeof row === 'string' ? row : row && typeof row.name === 'string' ? row.name : '';
    if (!name || seen.has(name)) continue;
    seen.add(name);
    out.push({ name });
  }
  return out;
}

/**
 * Client-side search: every whitespace-separated word of `query` must occur in the name (author or title),
 * case-insensitively.
 * @template {{ name: string }} Row
 * @param {Row[]} rows @param {string} query
 * @returns {Row[]}
 */
export function filterMilkdropRows(rows, query) {
  const words = String(query ?? '').toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return rows;
  return rows.filter((row) => {
    const text = row.name.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}

// ---- Cycle scheduler ----

export function createMilkdropCycleState() {
  return { name: /** @type {string | null} */ (null), shownAtMs: 0, bag: /** @type {string[]} */ ([]) };
}

/** @param {string[]} names @param {() => number} random */
function shuffled(names, random) {
  const out = names.slice();
  for (let i = out.length - 1; i > 0; i -= 1) {
    const j = Math.min(i, Math.floor(random() * (i + 1)));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}

/**
 * Which installed preset to show now.
 * - `fixed`: `fixedPreset` when it is installed, otherwise nothing.
 * - `cycle`: every installed preset once in a random order (a "bag"), then a new order that never starts with the
 *   preset just shown; the next one after `cycleSeconds`, at once when the shown one is no longer installed. A single
 *   preset stays.
 * - `jump` (cycle mode only, one call per request): an installed name is shown now and its clock restarts, so it gets the
 *   full `cycleSeconds`; it leaves the rest of the round (it will not come again before the next round) and the round
 *   continues with the remaining bag. An unknown / removed name, or fixed mode, ignores it. No setting changes.
 * The state is replaced, never mutated. `switched` is true when `name` differs from the previous call.
 * @param {ReturnType<typeof createMilkdropCycleState>} state
 * @param {{ nowMs: number, installed: string[], presetMode: 'cycle' | 'fixed', fixedPreset: string | null, cycleSeconds: number, jump?: string | null, random?: () => number }} input
 * @returns {{ state: ReturnType<typeof createMilkdropCycleState>, name: string | null, switched: boolean }}
 */
export function stepMilkdropCycle(state, { nowMs, installed, presetMode, fixedPreset, cycleSeconds, jump = null, random = Math.random }) {
  const keep = (/** @type {string | null} */ name) => ({ state, name, switched: false });
  if (presetMode === 'fixed') {
    const target = fixedPreset && installed.includes(fixedPreset) ? fixedPreset : null;
    if (target === state.name) return keep(target);
    return { state: { ...state, name: target, shownAtMs: nowMs }, name: target, switched: true };
  }
  if (jump && installed.includes(jump)) {
    const bag = state.bag.filter((name) => name !== jump && installed.includes(name));
    return { state: { name: jump, shownAtMs: nowMs, bag }, name: jump, switched: jump !== state.name };
  }
  if (installed.length === 0) {
    if (state.name === null) return keep(null);
    return { state: { ...state, name: null, shownAtMs: nowMs, bag: [] }, name: null, switched: true };
  }
  const shownStillInstalled = state.name !== null && installed.includes(state.name);
  const due = nowMs - state.shownAtMs >= Math.max(1, cycleSeconds) * 1000;
  if (shownStillInstalled && (!due || installed.length === 1)) return keep(state.name);
  let bag = state.bag.filter((name) => installed.includes(name));
  if (bag.length === 0) {
    bag = shuffled(installed, random);
    if (bag.length > 1 && bag[0] === state.name) bag.push(/** @type {string} */ (bag.shift()));
  }
  const name = bag[0];
  const rest = bag.slice(1);
  if (name === state.name) return { state: { ...state, shownAtMs: nowMs, bag: rest }, name, switched: false };
  return { state: { name, shownAtMs: nowMs, bag: rest }, name, switched: true };
}

// ---- Waveform ----

const SILENT_WINDOW = new Uint8Array(MILKDROP_WAVEFORM_LENGTH).fill(128);

/**
 * The engine's `audioLevels` from the 3072 bytes of `visualizer_waveform` (mixed, left, right); views, no copy (the
 * engine copies what it needs). Anything but a full frame is silence (the shared, never written `128` window).
 * @param {ArrayBuffer | Uint8Array | null | undefined} buffer
 */
export function splitMilkdropWaveform(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : null;
  if (!bytes || bytes.length !== MILKDROP_WAVEFORM_FRAME_BYTES) {
    return { timeByteArray: SILENT_WINDOW, timeByteArrayL: SILENT_WINDOW, timeByteArrayR: SILENT_WINDOW };
  }
  const part = (/** @type {number} */ index) => bytes.subarray(index * MILKDROP_WAVEFORM_LENGTH, (index + 1) * MILKDROP_WAVEFORM_LENGTH);
  return { timeByteArray: part(0), timeByteArrayL: part(1), timeByteArrayR: part(2) };
}

// ---- Pace: playing vs paused / silent (ADR 0058, 2026-11-04) ----

/** Silence lasting at least this long (seconds) slows the picture down. */
export const SILENT_AFTER_SECONDS = 0.3;
/** The engine time scale while silent (1 = normal speed). */
export const SILENT_TIME_SCALE = 0.2;
/** While silent, `render` is called on every Nth display frame. */
export const SILENT_RENDER_EVERY = 2;
/** The time scale reaches (about 95 % of) its target in this many seconds, in either direction. */
export const RAMP_SECONDS = 0.5;
/** `renderEvery` is SILENT_RENDER_EVERY while the ramped scale is at or below this, otherwise 1 (switches at once on crossing). */
export const SKIP_FRAMES_BELOW_SCALE = 0.5;

/**
 * True when the mixed window (the first MILKDROP_WAVEFORM_LENGTH bytes) is silence: every byte within +-1 of 128 (the
 * back end returns the 128 fill when paused or stale; genuinely silent audio is the same). A missing or incomplete frame
 * is "unknown", not silent, so the first frames after a start are never slowed.
 * @param {ArrayBuffer | Uint8Array | null | undefined} buffer
 */
export function isMilkdropWaveformSilent(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : null;
  if (!bytes || bytes.length !== MILKDROP_WAVEFORM_FRAME_BYTES) return false;
  for (let index = 0; index < MILKDROP_WAVEFORM_LENGTH; index += 1) {
    const value = bytes[index];
    if (value < 127 || value > 129) return false;
  }
  return true;
}

/** @typedef {{ silentSeconds: number, timeScale: number }} MilkdropPaceState */

/** @returns {MilkdropPaceState} */
export function createMilkdropPaceState() {
  return { silentSeconds: 0, timeScale: 1 };
}

/**
 * One step of the pace rule, called once per RENDERED frame with the real seconds since the previous call (the skipped
 * frames included). Silence for SILENT_AFTER_SECONDS sets the target scale to SILENT_TIME_SCALE, sound sets it back to 1
 * at once; the scale follows the target exponentially (time constant RAMP_SECONDS / 3), so it never jumps, and snaps
 * when within 0.005. `renderEvery` follows the ramped scale. The caller passes `elapsedTime: dt * timeScale` to the
 * engine; cycle and blend timers stay on the real clock.
 * @param {MilkdropPaceState} state @param {boolean} isSilent @param {number} dtSeconds
 * @returns {{ state: MilkdropPaceState, timeScale: number, renderEvery: number }}
 */
export function milkdropPace(state, isSilent, dtSeconds) {
  const dt = Number.isFinite(dtSeconds) && dtSeconds > 0 ? dtSeconds : 0;
  const silentSeconds = isSilent ? state.silentSeconds + dt : 0;
  const target = silentSeconds >= SILENT_AFTER_SECONDS ? SILENT_TIME_SCALE : 1;
  let timeScale = state.timeScale + (target - state.timeScale) * (1 - Math.exp(-dt / (RAMP_SECONDS / 3)));
  if (Math.abs(target - timeScale) < 0.005) timeScale = target;
  const renderEvery = timeScale <= SKIP_FRAMES_BELOW_SCALE ? SILENT_RENDER_EVERY : 1;
  return { state: { silentSeconds, timeScale }, timeScale, renderEvery };
}

// ---- Activation and size ----

/**
 * The engine runs (and Rust is asked for waveforms) only while every condition of the other styles holds, the style is
 * MilkDrop and there is something to show.
 * @param {{ enabled: boolean, style: string, overlayOpen: boolean, documentVisible: boolean, drawable: boolean, hasPreset: boolean }} state
 */
export function isMilkdropActive({ style, hasPreset, ...rest }) {
  return style === 'milkdrop' && hasPreset && isVisualizerActive(rest);
}

/** The canvas size in device pixels.
 * @param {number} cssWidth @param {number} cssHeight @param {number} dpr */
export function milkdropRenderSize(cssWidth, cssHeight, dpr) {
  const ratio = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  return { width: Math.max(1, Math.round(cssWidth * ratio)), height: Math.max(1, Math.round(cssHeight * ratio)) };
}

/** Seconds the engine gets as the frame time: the real frame time, never 0 (the engine reads 0 as "unknown"), at most 0.1 s.
 * @param {number} previousMs @param {number} nowMs */
export function milkdropFrameSeconds(previousMs, nowMs) {
  if (!(previousMs > 0)) return 1 / 60;
  return Math.min(0.1, Math.max(0.001, (nowMs - previousMs) / 1000));
}

// ---- Preview / install state machine ----

/** @typedef {{ name: string | null, phase: 'idle' | 'loading' | 'ready' | 'installing', error: string | null }} MilkdropPreviewState */

/** @returns {MilkdropPreviewState} */
export function createMilkdropPreviewState() {
  return { name: null, phase: 'idle', error: null };
}

/**
 * Click a row -> `select` (downloads it) -> `loaded` (previewing) -> `install` -> `installed` (preview ends, the row
 * reads 已安裝). A late answer for another name is ignored. `fail` keeps the name out of the preview.
 * @param {MilkdropPreviewState} state
 * @param {{ type: 'select' | 'loaded' | 'install' | 'installed' | 'fail' | 'clear', name?: string, error?: string }} action
 * @returns {MilkdropPreviewState}
 */
export function milkdropPreviewReducer(state, action) {
  switch (action.type) {
    case 'select':
      return { name: action.name ?? null, phase: action.name ? 'loading' : 'idle', error: null };
    case 'loaded':
      return state.name === action.name && state.phase === 'loading' ? { ...state, phase: 'ready' } : state;
    case 'install':
      return state.name === action.name && state.phase === 'ready' ? { ...state, phase: 'installing' } : state;
    case 'installed':
      return state.name === action.name && state.phase === 'installing' ? createMilkdropPreviewState() : state;
    case 'fail':
      if (state.name !== action.name) return state;
      // A failed install keeps the preview; a failed download ends it.
      return state.phase === 'installing' ? { ...state, phase: 'ready', error: action.error ?? '' } : { name: null, phase: 'idle', error: action.error ?? '' };
    case 'clear':
      return createMilkdropPreviewState();
    default:
      return state;
  }
}

/**
 * How a row of the online list reads.
 * @param {string} name @param {ReadonlySet<string>} installed @param {MilkdropPreviewState} preview
 * @returns {'installed' | 'installing' | 'previewing' | 'loading' | 'available'}
 */
export function milkdropRowState(name, installed, preview) {
  if (installed.has(name)) return 'installed';
  if (preview.name === name) {
    if (preview.phase === 'installing') return 'installing';
    if (preview.phase === 'ready') return 'previewing';
    if (preview.phase === 'loading') return 'loading';
  }
  return 'available';
}

// ---- What is shown right now (ADR 0058) ----

/** @typedef {{ name: string, preview: boolean }} MilkdropCurrent */

/**
 * "Author - Title" for display (the same split as the list rows; a name without an author is just the title).
 * @param {unknown} name
 */
export function milkdropDisplayName(name) {
  const { author, title } = parseMilkdropName(name);
  return author ? `${author} - ${title}` : title;
}

/**
 * The reporter of the preset the canvas is RENDERING. `report(name, preview)` calls `callback(name, { preview })` only
 * when the name or the preview flag differs from the last report; `name` null means nothing is shown. It starts at
 * "nothing shown", so a first `report(null)` is silent.
 * @param {(name: string | null, options: { preview: boolean }) => void} callback
 */
export function createMilkdropCurrentReporter(callback) {
  /** @type {string | null} */
  let lastName = null;
  let lastPreview = false;
  return (/** @type {string | null} */ name, preview = false) => {
    const next = name === null ? false : preview;
    if (name === lastName && next === lastPreview) return;
    lastName = name;
    lastPreview = next;
    callback(name, { preview: next });
  };
}

/**
 * The line under the play-mode choice.
 * @param {MilkdropCurrent | null} current
 * @returns {{ kind: 'none' | 'shown' | 'preview', name: string }}
 */
export function milkdropCurrentLine(current) {
  if (!current || !current.name) return { kind: 'none', name: '' };
  return { kind: current.preview ? 'preview' : 'shown', name: milkdropDisplayName(current.name) };
}

/**
 * Whether a row of the installed list reads 使用中 (otherwise it has the 使用 button). The row of the preset being shown
 * right now: fixed mode = the fixed preset; cycle mode = the preset the canvas is rendering. A temporary preview is
 * never a row of this list, so it marks nothing.
 * @param {{ name: string, presetMode: 'cycle' | 'fixed', fixedPreset: string | null, current: MilkdropCurrent | null }} input
 */
export function milkdropInstalledRowInUse({ name, presetMode, fixedPreset, current }) {
  if (presetMode === 'fixed') return fixedPreset === name;
  return current !== null && !current.preview && current.name === name;
}

// ---- Engine loading ----

/**
 * The Butterchurn factory (createVisualizer) out of whatever shape the bundler gives the UMD module.
 * @param {any} module
 * @returns {{ createVisualizer: (context: any, canvas: HTMLCanvasElement, options: Record<string, unknown>) => any } | null}
 */
export function resolveButterchurn(module) {
  for (const candidate of [module, module?.default, module?.default?.default]) {
    if (candidate && typeof candidate.createVisualizer === 'function') return candidate;
  }
  return null;
}

/**
 * The extra texture images (getImages()) of butterchurnExtraImages, or null.
 * @param {any} module
 * @returns {Record<string, { data: string, width: number, height: number }> | null}
 */
export function resolveButterchurnExtraImages(module) {
  for (const candidate of [module, module?.default, module?.default?.default]) {
    if (candidate && typeof candidate.getImages === 'function') return candidate.getImages();
  }
  return null;
}

/**
 * A preset file as the object \`loadPreset\` takes; null when the text is not a preset.
 * @param {string} json
 */
export function parseMilkdropPreset(json) {
  try {
    const preset = JSON.parse(json);
    if (!preset || typeof preset !== 'object' || !Array.isArray(preset.shapes) || !Array.isArray(preset.waves)) return null;
    return preset;
  } catch {
    return null;
  }
}
