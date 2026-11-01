// Pure geometry of the shared looping marquee (`loop-marquee.ts`, `.loop-marquee*` in app.css).
// An overflowing content scrolls left at a constant speed, with a gap before its own copy, and loops seamlessly.

/** Constant scroll speed: blocks of different length take different cycle lengths at the same speed. */
export const LOOP_MARQUEE_SPEED_PX_PER_S = 20;
/** Space between the content and its copy (the copy's `margin-left`). */
export const LOOP_MARQUEE_GAP_PX = 20;
/** Content wider than the clip by no more than this still counts as fitting. */
export const LOOP_MARQUEE_OVERFLOW_TOLERANCE_PX = 1;

/** @param {unknown} value */
function finite(value) {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0;
}

/**
 * @param {number} clipWidth
 * @param {number} contentWidth
 */
export function isLoopOverflowing(clipWidth, contentWidth) {
  if (!finite(clipWidth) || !finite(contentWidth)) return false;
  return contentWidth - clipWidth > LOOP_MARQUEE_OVERFLOW_TOLERANCE_PX;
}

/** One loop moves the track by the content plus the gap, so the copy lands exactly where the content started. */
/** @param {number} contentWidth */
export function loopDistancePx(contentWidth) {
  return contentWidth + LOOP_MARQUEE_GAP_PX;
}

/** @param {number} contentWidth */
export function loopDurationSeconds(contentWidth) {
  return loopDistancePx(contentWidth) / LOOP_MARQUEE_SPEED_PX_PER_S;
}

/**
 * What the marquee does for a clip and content width: nothing (it fits, or reduced motion is on) or a loop.
 * @param {number} clipWidth
 * @param {number} contentWidth
 * @param {boolean} [reducedMotion]
 * @returns {{ overflowing: boolean, distancePx: number, durationS: number }}
 */
export function loopMarqueeLayout(clipWidth, contentWidth, reducedMotion = false) {
  if (reducedMotion || !isLoopOverflowing(clipWidth, contentWidth)) {
    return { overflowing: false, distancePx: 0, durationS: 0 };
  }
  return { overflowing: true, distancePx: loopDistancePx(contentWidth), durationS: loopDurationSeconds(contentWidth) };
}
