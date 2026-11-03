// Pure geometry of the shared looping marquee (`loop-marquee.ts`, `.loop-marquee*` in app.css).
// An overflowing content scrolls left at a constant speed, with a gap before its own copy, and loops seamlessly.

/** Constant scroll speed: blocks of different length take different cycle lengths at the same speed. */
export const LOOP_MARQUEE_SPEED_PX_PER_S = 20;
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

/**
 * One loop moves the track by the content plus the gap, so the copy lands exactly where the content started. The gap is one
 * full-width character, i.e. 1em of the text's own font size (`margin-left: 1em` on `.loop-marquee-copy` in app.css).
 * @param {number} contentWidth @param {number} gapPx the font size of the content in CSS px
 */
export function loopDistancePx(contentWidth, gapPx) {
  return contentWidth + (finite(gapPx) ? gapPx : 0);
}

/** @param {number} contentWidth @param {number} gapPx */
export function loopDurationSeconds(contentWidth, gapPx) {
  return loopDistancePx(contentWidth, gapPx) / LOOP_MARQUEE_SPEED_PX_PER_S;
}

/**
 * What the marquee does for a clip and content width: nothing (it fits, or reduced motion is on) or a loop.
 * @param {number} clipWidth
 * @param {number} contentWidth
 * @param {boolean} [reducedMotion]
 * @param {number} [gapPx] the gap before the copy: one full-width character, the font size of the content
 * @returns {{ overflowing: boolean, distancePx: number, durationS: number }}
 */
export function loopMarqueeLayout(clipWidth, contentWidth, reducedMotion = false, gapPx = 0) {
  if (reducedMotion || !isLoopOverflowing(clipWidth, contentWidth)) {
    return { overflowing: false, distancePx: 0, durationS: 0 };
  }
  return { overflowing: true, distancePx: loopDistancePx(contentWidth, gapPx), durationS: loopDurationSeconds(contentWidth, gapPx) };
}
