/**
 * Whole-lines fit of the album detail artist list. `line-clamp` does not work in the Android WebView, so the text is cut in
 * script: exactly the available whole lines are shown and the text ends with an ellipsis. Pure logic, the DOM is injected.
 */
export const ELLIPSIS = '…';
/** A new line count must be this far past the boundary (in lines) before it replaces the current one. */
export const HYSTERESIS_MARGIN_LINES = 0.02;

/**
 * Lines (fractional) that fit beside the stats block: (summary max height - stats height - gap + 0.5 px) / line height.
 * @param {number} maxHeight @param {number} statsHeight @param {number} gap @param {number} lineHeight
 * @returns {number}
 */
/** @param {number} maxHeight @param {number} statsHeight @param {number} gap @param {number} lineHeight */
export function rawLinesAvailable(maxHeight, statsHeight, gap, lineHeight) {
  if (!(lineHeight > 0)) return 1;
  const free = maxHeight - statsHeight - gap + 0.5;
  return Number.isFinite(free) ? free / lineHeight : 1;
}

/** Whole lines available, at least 1. @param {number} maxHeight @param {number} statsHeight @param {number} gap @param {number} lineHeight */
export function linesAvailable(maxHeight, statsHeight, gap, lineHeight) {
  return Math.max(1, Math.floor(rawLinesAvailable(maxHeight, statsHeight, gap, lineHeight)));
}

/**
 * Hysteresis (increases only): the first value and every decrease are taken at once; a larger count must be computed on two consecutive runs (and be past the
 * boundary by a small margin) before it replaces the current one, so a 1 px scroll wiggle near a threshold cannot flip it.
 */
export function createLinesHysteresis() {
  /** @type {number | null} */ let lines = null;
  /** @type {number | null} */ let pending = null;
  return {
    /** @param {number} raw fractional lines available @returns {number} */
    next(raw) {
      const want = Math.max(1, Math.floor(raw));
      if (lines === null) { lines = want; return lines; }
      // Never show more lines than fit: a decrease applies at once (a fast scroll can drop past a line in one frame, and a
      // stale larger count would let the summary's overflow clip the last line instead of ending it with the ellipsis).
      if (want < lines) { lines = want; pending = null; return lines; }
      if (want === lines || raw < want + HYSTERESIS_MARGIN_LINES) { pending = null; return lines; }
      if (pending === want) { lines = want; pending = null; } else pending = want;
      return lines;
    },
    reset() { lines = null; pending = null; },
    get current() { return lines; },
  };
}

/** Cut text: no trailing list separator or space before the ellipsis. @param {string} text */
export function ellipsize(text) {
  return text.replace(/[．\s]+$/, '') + ELLIPSIS;
}

/**
 * The full text when it fits `lines`; otherwise the longest prefix (binary search) that, followed by an ellipsis, still fits.
 * @param {string} full @param {number} lines @param {(text: string) => number} countLines rendered line count of a text
 * @returns {string}
 */
export function cutToLines(full, lines, countLines) {
  if (countLines(full) <= lines) return full;
  let lo = 0;
  let hi = full.length;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (countLines(ellipsize(full.slice(0, mid))) <= lines) lo = mid; else hi = mid - 1;
  }
  return ellipsize(full.slice(0, lo));
}

/**
 * The summary content is vertically centred in its fixed-height box only while the artist list is shown whole (nothing cut);
 * a cut list fills the box and is aligned to the top. Derived from the fit result itself. At the cut / not-cut boundary the
 * content moves by at most half a line (the free space left under the last whole line, halved).
 * @param {string} full @param {string} shown
 */
export function summaryCentered(full, shown) {
  return shown === full;
}

/**
 * Small LRU cache of fit results. The cut text depends only on (content width, whole lines, font, full text), so while the
 * album detail collapses (width, font and text unchanged, only the line count moves) a hit skips the write-then-measure
 * binary search entirely. Clear it when the font set loads, the line height is re-measured or the full text changes.
 * @param {number} [capacity]
 */
export function createFitCache(capacity = 8) {
  /** @type {Map<string, string>} */ const entries = new Map();
  /** @param {number} width @param {number} lines @param {string} font @param {string} full */
  const keyOf = (width, lines, font, full) => `${width}|${lines}|${font}|${full}`;
  return {
    /** @param {number} width @param {number} lines @param {string} font @param {string} full @returns {string | undefined} */
    get(width, lines, font, full) {
      const key = keyOf(width, lines, font, full);
      const value = entries.get(key);
      if (value !== undefined) { entries.delete(key); entries.set(key, value); }
      return value;
    },
    /** @param {number} width @param {number} lines @param {string} font @param {string} full @param {string} shown */
    set(width, lines, font, full, shown) {
      const key = keyOf(width, lines, font, full);
      entries.delete(key);
      entries.set(key, shown);
      while (entries.size > capacity) entries.delete(/** @type {string} */ (entries.keys().next().value));
    },
    clear() { entries.clear(); },
    get size() { return entries.size; },
  };
}
