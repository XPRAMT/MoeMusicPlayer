// Lyric cue lead (ADR 0029): on the Now Playing page a line change animates for LYRIC_CUE_LEAD_MS and starts that much
// early, so the animation ends exactly when the line starts. The same constant drives the scroll tween in JS and the
// colour/opacity transitions in CSS (`--lyric-cue-ms`).

export const LYRIC_CUE_LEAD_MS = 200;

/** The Now Playing list's glide to a new line after the per-track delay changed: the same one lyric animation length. */
export const LYRIC_OFFSET_GLIDE_MS = LYRIC_CUE_LEAD_MS;

/**
 * Playback positions at which each line is shown (`startMs - offsetMs - lead`). The lead is LYRIC_CUE_LEAD_MS, shortened
 * to the gap from the previous line when that is smaller, and for the first line never before position 0. Without
 * `leading` (paused, stopped) every line is shown at its own start. Non-decreasing because the start times are.
 */
export function displayCuePositions(startTimesMs: readonly number[], offsetMs: number, leading: boolean): number[] {
  return startTimesMs.map((start, index) => {
    const position = start - offsetMs;
    if (!leading) return position;
    const room = index === 0 ? Math.max(0, position) : Math.max(0, start - startTimesMs[index - 1]);
    return position - cueLeadMs(room);
  });
}

/** The lead / animation length of a line change with `roomMs` before the line: LYRIC_CUE_LEAD_MS, shortened to the room. */
export function cueLeadMs(roomMs: number): number {
  return Math.min(LYRIC_CUE_LEAD_MS, Math.max(0, roomMs));
}

/** A compressed sweep never gets shorter than this (ms), so a line squeezed against the next one still has a visible edge. */
export const MIN_SWEEP_MS = 50;

export interface SweepWord { s: number; e: number; t?: string }

/**
 * The previous line's word sweep when the line change to the next line is about to animate: if the previous line's end
 * (its last word's end) is later than `nextStartMs` minus that change's animation length (`cueLeadMs` of the
 * start-to-start gap, the same cap `displayCuePositions` uses), every word's start and end is compressed
 * proportionally into `[firstStart, nextStartMs - animation]`, keeping the first start fixed and all relative
 * positions and durations. Never lengthens: when the line already ends early enough, or has no usable end, or there is
 * no next line (`nextStartMs` null), the very same `words` array is returned. The compressed span is at least
 * MIN_SWEEP_MS (still never longer than the original). All values are lyric time, so the display offset needs no
 * handling: it shifts both lines alike.
 */
export function sweepWordsBeforeNextLine<T extends SweepWord>(
  words: T[],
  prevStartMs: number,
  nextStartMs: number | null | undefined,
): T[] {
  if (words.length === 0 || typeof nextStartMs !== 'number' || !Number.isFinite(nextStartMs) || !Number.isFinite(prevStartMs)) return words;
  const first = words[0].s;
  let end = -Infinity;
  for (const word of words) end = Math.max(end, word.e);
  if (!Number.isFinite(first) || !Number.isFinite(end)) return words;
  const allowedEnd = nextStartMs - cueLeadMs(nextStartMs - prevStartMs);
  if (end <= allowedEnd) return words;
  const span = end - first;
  if (!(span > 0)) return words;
  const newEnd = Math.min(end, Math.max(allowedEnd, first + MIN_SWEEP_MS));
  if (newEnd >= end) return words;
  const factor = (newEnd - first) / span;
  return words.map((word) => ({ ...word, s: first + (word.s - first) * factor, e: first + (word.e - first) * factor }));
}

/** Index of the line shown at `positionMs` (-1 before the first). */
export function findDisplayCueIndex(displayPositionsMs: readonly number[], positionMs: number): number {
  if (!Number.isFinite(positionMs)) return -1;
  let low = 0;
  let high = displayPositionsMs.length;
  while (low < high) {
    const middle = low + Math.floor((high - low) / 2);
    if (displayPositionsMs[middle] <= positionMs) low = middle + 1; else high = middle;
  }
  return low - 1;
}

/** The next position after `positionMs` at which another line is shown, or null. */
export function nextDisplayCuePosition(displayPositionsMs: readonly number[], positionMs: number): number | null {
  const index = findDisplayCueIndex(displayPositionsMs, positionMs) + 1;
  return index < displayPositionsMs.length ? displayPositionsMs[index] : null;
}

/**
 * How long the change to line `index` animates when it is shown at `positionMs`: the time left until the line really
 * starts (so a shortened lead, or resuming inside the lead, animates for what remains), capped at LYRIC_CUE_LEAD_MS.
 */
export function cueAnimationMs(startTimesMs: readonly number[], offsetMs: number, index: number, positionMs: number): number {
  if (index < 0 || index >= startTimesMs.length) return 0;
  return Math.max(0, Math.min(LYRIC_CUE_LEAD_MS, startTimesMs[index] - offsetMs - positionMs));
}

/** ease-out cubic, 0..1 → 0..1. */
export function easeOutCubic(t: number): number {
  const clamped = Math.min(1, Math.max(0, t));
  return 1 - (1 - clamped) ** 3;
}
