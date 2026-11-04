// The "MilkDrop presets" effect style (ADR 0058): pure helpers for MilkdropVisualizer.svelte and MilkdropLibrary.svelte.
// The engine itself (Butterchurn, MIT) is loaded lazily by the component; everything here runs without WebGL.

import { isVisualizerActive } from './now-playing-visualizer.js';

/** Samples per waveform window handed to the engine (Rust sends them already at the 44.1 kHz-equivalent rate). */
export const MILKDROP_WAVEFORM_LENGTH = 1024;
/** `visualizer_waveform` answers 3 windows in one buffer: mixed (timeByteArray), left, right. */
export const MILKDROP_WAVEFORM_FRAME_BYTES = MILKDROP_WAVEFORM_LENGTH * 3;
/** Rows of the online list per page. */
export const MILKDROP_PAGE_SIZE = 50;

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

/**
 * One page of a list. The page is clamped into range.
 * @template T
 * @param {T[]} rows @param {number} page 0-based @param {number} [pageSize]
 * @returns {{ rows: T[], page: number, pageCount: number }}
 */
export function pageOfMilkdropRows(rows, page, pageSize = MILKDROP_PAGE_SIZE) {
  const pageCount = Math.max(1, Math.ceil(rows.length / pageSize));
  const clamped = Math.min(pageCount - 1, Math.max(0, Math.trunc(Number(page)) || 0));
  return { rows: rows.slice(clamped * pageSize, (clamped + 1) * pageSize), page: clamped, pageCount };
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
 * The state is replaced, never mutated. `switched` is true when `name` differs from the previous call.
 * @param {ReturnType<typeof createMilkdropCycleState>} state
 * @param {{ nowMs: number, installed: string[], presetMode: 'cycle' | 'fixed', fixedPreset: string | null, cycleSeconds: number, random?: () => number }} input
 * @returns {{ state: ReturnType<typeof createMilkdropCycleState>, name: string | null, switched: boolean }}
 */
export function stepMilkdropCycle(state, { nowMs, installed, presetMode, fixedPreset, cycleSeconds, random = Math.random }) {
  const keep = (/** @type {string | null} */ name) => ({ state, name, switched: false });
  if (presetMode === 'fixed') {
    const target = fixedPreset && installed.includes(fixedPreset) ? fixedPreset : null;
    if (target === state.name) return keep(target);
    return { state: { ...state, name: target, shownAtMs: nowMs }, name: target, switched: true };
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
