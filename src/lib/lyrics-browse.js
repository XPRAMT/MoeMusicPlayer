// Browse and seek on the Now Playing synced lyrics (ADR 0029): while the user scrolls the lyrics, the line at the
// centre of the viewport (when it is not the current line) offers a play button that seeks to that line. Pure
// functions; LyricsView owns the state and the DOM.
import { DEFAULT_LYRICS_PREFERENCES, LYRICS_PREFERENCE_LIMITS } from './lyrics-preferences.js';
import { findLyricsRowAtOffset, getLyricsOffset } from './lyrics-window.js';

/**
 * The play button's opacity: the Now Playing 次要透明度 (`secondaryOpacityPercent`, 1–100) as a 0–1 value; a
 * missing or invalid value uses the default.
 * @param {unknown} secondaryOpacityPercent
 */
export function browseButtonOpacity(secondaryOpacityPercent) {
  const { min, max } = LYRICS_PREFERENCE_LIMITS.secondaryOpacityPercent;
  const percent = typeof secondaryOpacityPercent === 'number' && Number.isFinite(secondaryOpacityPercent)
    ? Math.max(min, Math.min(max, Math.round(secondaryOpacityPercent)))
    : DEFAULT_LYRICS_PREFERENCES.secondaryOpacityPercent;
  return percent / 100;
}

/**
 * Timeline index of the row under the viewport's vertical centre (the head spacer above the first row excluded),
 * from the layout already used for the virtual window: a binary search over the Fenwick tree, no DOM reads.
 * @param {import('./lyrics-window.js').LyricsLayout} layout @param {number} scrollTop @param {number} clientHeight
 * @param {number} edgePadding
 */
export function findBrowseCentreRow(layout, scrollTop, clientHeight, edgePadding) {
  if (!layout || layout.visibleIndices.length === 0) return -1;
  const centre = (Number.isFinite(scrollTop) ? scrollTop : 0)
    + (Number.isFinite(clientHeight) ? clientHeight : 0) / 2
    - (Number.isFinite(edgePadding) ? edgePadding : 0);
  return findLyricsRowAtOffset(layout, centre);
}

/**
 * The row that shows the play button: the centre row while browsing, unless it is the current line or its seek
 * target (`seekPositionMs`) is at or past the end of the track (a seek there fails); an unknown or zero duration
 * does not hide it.
 * @param {{ browsing: boolean, centreIndex: number, currentIndex: number, seekPositionMs?: number, durationMs?: number | null }} input
 */
export function browseButtonIndex({ browsing, centreIndex, currentIndex, seekPositionMs, durationMs }) {
  if (!browsing || !Number.isInteger(centreIndex) || centreIndex < 0) return -1;
  if (typeof durationMs === 'number' && Number.isFinite(durationMs) && durationMs > 0
    && typeof seekPositionMs === 'number' && seekPositionMs >= durationMs) return -1;
  return centreIndex === currentIndex ? -1 : centreIndex;
}

/**
 * Where a seek to a line lands: the moment it becomes the current line (its start shifted by the display offset,
 * as `findActiveLyricIndex` decides it; no cue lead), rounded up so the line is already current there.
 * @param {number} startMs @param {number} offsetMs
 */
export function browseSeekPositionMs(startMs, offsetMs) {
  if (!Number.isFinite(startMs)) return 0;
  return Math.max(0, Math.ceil(startMs - (Number.isFinite(offsetMs) ? offsetMs : 0)));
}

/** After the user's scroll ends, line changes do not pull the view back for this long (each new scroll restarts it). */
export const BROWSE_HOLD_MS = 1500;

/**
 * The hold after a scroll signal (`scrollend`, input release, the wheel guard ending): while the user is still
 * scrolling there is no hold yet (`null`); once idle it ends `BROWSE_HOLD_MS` after the first idle signal (later
 * signals of the same scroll do not extend it). A new scroll sets it back to `null`.
 * @param {number | null} holdUntil @param {{ userActive: boolean, now: number }} input
 * @returns {number | null}
 */
export function browseHoldAfterScroll(holdUntil, { userActive, now }) {
  if (userActive) return null;
  return holdUntil ?? now + BROWSE_HOLD_MS;
}

/**
 * What browsing does when the current line changes: `keep` the user's position, or `return` (end browsing and
 * scroll back to the current line). Only a line change after the hold has ended returns (a change inside the hold is
 * ignored, and the hold ending does not return by itself); a seek or track change (`jumped`) returns at once unless
 * the user is scrolling.
 * @param {{ browsing: boolean, cueChanged: boolean, jumped?: boolean, userActive: boolean, holdUntil: number | null, now: number }} input
 * @returns {'none' | 'keep' | 'return'}
 */
export function browseCueAction({ browsing, cueChanged, jumped = false, userActive, holdUntil, now }) {
  if (!browsing) return 'none';
  if (!cueChanged || userActive) return 'keep';
  if (jumped) return 'return';
  return holdUntil !== null && now >= holdUntil ? 'return' : 'keep';
}

// Wheel steps one line (ADR 0029): every wheel notch moves the centre to the next / previous line (one layout row: the
// original with its romanization and translation), centred like the cue scroll.

/** One wheel notch in `wheelDeltaY` units (fixed per notch, independent of the system's lines-per-notch setting). */
export const WHEEL_NOTCH_UNITS = 120;
/** Without `wheelDeltaY`: pixels per notch, and pixels per line for a line-mode `deltaY`. */
export const WHEEL_NOTCH_PX = 100;
export const WHEEL_LINE_PX = 40;
/** A wheel event later than this after the previous one starts a new count (the fraction carried so far is dropped). */
export const WHEEL_RESET_MS = 300;
/** A row whose centre is within this of the viewport centre counts as the centred row. */
export const WHEEL_ALIGNED_PX = 1;

/**
 * Notches of a wheel event, positive = down (later lines): `-wheelDeltaY / 120`; without `wheelDeltaY`, `deltaY` in
 * pixels (line mode x40, page mode x the viewport height) / 100. Ctrl + wheel is the zoom gesture: 0 (not handled).
 * @param {{ ctrlKey?: boolean, wheelDeltaY?: number, deltaY?: number, deltaMode?: number }} event @param {number} viewportHeight
 */
export function wheelNotches(event, viewportHeight) {
  if (!event || event.ctrlKey) return 0;
  if (typeof event.wheelDeltaY === 'number' && Number.isFinite(event.wheelDeltaY)) return -event.wheelDeltaY / WHEEL_NOTCH_UNITS;
  const delta = typeof event.deltaY === 'number' && Number.isFinite(event.deltaY) ? event.deltaY : 0;
  const unit = event.deltaMode === 1 ? WHEEL_LINE_PX : event.deltaMode === 2 ? (Number.isFinite(viewportHeight) ? viewportHeight : 0) : 1;
  return (delta * unit) / WHEEL_NOTCH_PX;
}

/** @typedef {{ remainder: number, direction: number, lastAt: number | null }} WheelStepState */

/** @returns {WheelStepState} */
export function initialWheelStepState() {
  return { remainder: 0, direction: 0, lastAt: null };
}

/**
 * Adds `notches` to the carried fraction and takes the whole lines out of it (`steps`, signed). The fraction is dropped
 * when the direction changes or more than WHEEL_RESET_MS passed since the previous wheel event. 0 notches change
 * nothing.
 * @param {WheelStepState} state @param {{ notches: number, now: number }} input
 * @returns {{ state: WheelStepState, steps: number }}
 */
export function accumulateWheelSteps(state, { notches, now }) {
  if (!Number.isFinite(notches) || notches === 0) return { state, steps: 0 };
  const direction = Math.sign(notches);
  const fresh = state.lastAt === null || !(now - state.lastAt <= WHEEL_RESET_MS) || state.direction !== direction;
  const total = (fresh ? 0 : state.remainder) + notches;
  // Rounding noise must not lose a notch (3 x 1/3 is one line).
  const steps = Math.trunc(total + direction * 1e-9) || 0; // never -0
  return { state: { remainder: total - steps, direction, lastAt: now }, steps };
}

/**
 * The row a wheel step lands on, by position among `layout.visibleIndices` (empty rows are never a target), clamped to
 * the first and last row; -1 when there is no row or no step. Counting starts from `anchorIndex` (the previous wheel
 * target while its glide still runs) when it is a visible row; otherwise from the row centred at `centreOffset` (the
 * viewport centre in layout coordinates). When no row is centred there (for example a touch drag ended between two
 * lines), the first step goes to the nearest row in the step's direction (a row whose centre is already that way
 * counts as the next one).
 * @param {import('./lyrics-window.js').LyricsLayout} layout
 * @param {{ centreOffset: number, steps: number, anchorIndex?: number }} input
 */
export function wheelTargetRow(layout, { centreOffset, steps, anchorIndex = -1 }) {
  const visible = layout?.visibleIndices;
  if (!visible || visible.length === 0 || !Number.isInteger(steps) || steps === 0) return -1;
  const clampPosition = (/** @type {number} */ position) => visible[Math.max(0, Math.min(visible.length - 1, position))];
  const anchorPosition = Number.isInteger(anchorIndex) && anchorIndex >= 0 ? visible.indexOf(anchorIndex) : -1;
  if (anchorPosition >= 0) return clampPosition(anchorPosition + steps);
  const centre = Number.isFinite(centreOffset) ? centreOffset : 0;
  const rowCentre = (/** @type {number} */ position) => getLyricsOffset(layout, visible[position]) + layout.heights[visible[position]] / 2;
  // First row whose centre is below (after) the viewport centre minus the tolerance.
  let low = 0;
  let high = visible.length;
  while (low < high) {
    const middle = low + Math.floor((high - low) / 2);
    if (rowCentre(middle) < centre - WHEEL_ALIGNED_PX) low = middle + 1; else high = middle;
  }
  if (low < visible.length && Math.abs(rowCentre(low) - centre) <= WHEEL_ALIGNED_PX) return clampPosition(low + steps);
  // Not aligned: `low` is the next row down, `low - 1` the next row up.
  return steps > 0 ? clampPosition(low + steps - 1) : clampPosition(low - 1 + steps + 1);
}

/**
 * Scroll position that puts the centre of row `index` on the viewport centre, for a list with `edgePadding` above its
 * first row, clamped to 0..`maxScrollTop`.
 * @param {import('./lyrics-window.js').LyricsLayout} layout @param {number} index @param {number} clientHeight
 * @param {number} edgePadding @param {number} maxScrollTop
 */
export function centredRowScrollTop(layout, index, clientHeight, edgePadding, maxScrollTop) {
  if (!layout || !Number.isInteger(index) || index < 0 || index >= layout.heights.length) return 0;
  const top = (Number.isFinite(edgePadding) ? edgePadding : 0) + getLyricsOffset(layout, index) + layout.heights[index] / 2
    - (Number.isFinite(clientHeight) ? clientHeight : 0) / 2;
  return clampScrollTop(top, maxScrollTop);
}

/** @param {number} top @param {number} maxScrollTop */
export function clampScrollTop(top, maxScrollTop) {
  const max = Number.isFinite(maxScrollTop) ? Math.max(0, maxScrollTop) : Infinity;
  return Math.max(0, Math.min(max, Number.isFinite(top) ? top : 0));
}

/**
 * After the play button's seek: start playing when the seek succeeded (`seekResult` is not `false` and it did not
 * throw) and the track is not playing.
 * @param {unknown} seekResult @param {boolean} playing
 */
export function shouldPlayAfterBrowseSeek(seekResult, playing) {
  return seekResult !== false && !playing;
}
