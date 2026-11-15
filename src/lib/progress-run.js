// The playback progress bar costs no main-thread work per frame (ADR 0028): the glowing track and the painted thumb are
// moved only by `transform` Web Animations, which run on the compositor. Percentages in translateX refer to the moved
// element's own width, so the position never depends on the track's pixel width; only the step count of a run does
// (quarter device pixel steps, see progressRunSteps).
//
//   .progress-thumb-mover  as wide as the thumb's travel (track width - thumb): translateX(ratio * 100%)
//   .progress-band         3 x the track width, centred on the track's left edge: translateX(ratio * 100 / 3 %)
//
// The band carries the fixed glow pattern (the playhead's glow centre sits in the middle of the band), so moving the
// band by ratio x track width puts the glow at the playhead.

/** Width of `.progress-band` as a multiple of the track width. */
export const PROGRESS_BAND_SPAN = 3;

/** @param {number} value */
function percent(value) {
  return `${Number((value * 100).toFixed(5))}%`;
}

/**
 * The two transforms for a playhead at `ratio` (0..1).
 * @param {number} ratio
 */
export function progressTransforms(ratio) {
  const clamped = Number.isFinite(ratio) ? Math.min(1, Math.max(0, ratio)) : 0;
  return {
    thumb: `translateX(${percent(clamped)})`,
    band: `translateX(${percent(clamped / PROGRESS_BAND_SPAN)})`,
  };
}

/**
 * Keyframes that run from `ratio` to the end of the track.
 * @param {number} ratio
 */
export function progressRunKeyframes(ratio) {
  const from = progressTransforms(ratio);
  const to = progressTransforms(1);
  return {
    thumb: [{ transform: from.thumb }, { transform: to.thumb }],
    band: [{ transform: from.band }, { transform: to.band }],
  };
}

/**
 * Steps per device pixel of travel: the bar moves in quarter device pixel steps (ADR 0028). A linear run moved a few
 * hundredths of a device pixel per frame and still made the whole page composite on every frame.
 */
export const PROGRESS_STEPS_PER_DEVICE_PIXEL = 4;

/**
 * Number of steps for a run that moves an element by `travelPercent` of its own width. The thumb and the band share
 * this function, so equal travel in device pixels gives equal steps.
 * @param {number} travelPercent translateX distance in percent of the element's width
 * @param {number} widthPx the element's width in CSS px
 * @param {number} devicePixelRatio
 */
export function progressRunSteps(travelPercent, widthPx, devicePixelRatio) {
  const ratio = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  const devicePixels = (Math.abs(travelPercent) / 100) * widthPx * ratio;
  if (!Number.isFinite(devicePixels)) return 1;
  return Math.max(1, Math.round(devicePixels * PROGRESS_STEPS_PER_DEVICE_PIXEL));
}

/**
 * The run's easing: `steps(n)` with n from progressRunSteps.
 * @param {number} travelPercent @param {number} widthPx @param {number} devicePixelRatio
 */
export function progressRunEasing(travelPercent, widthPx, devicePixelRatio) {
  return `steps(${progressRunSteps(travelPercent, widthPx, devicePixelRatio)})`;
}

/** @typedef {{ ratio: number, remainingMs: number | null, key: string }} ProgressMotion */
/** @typedef {{ animation: Animation, element: HTMLElement, travelPercent: number, easing: string }} ProgressRunPart */

/**
 * use:progressRun={{ ratio, remainingMs, key }} on `.progress-hit`. `remainingMs === null` parks the bar at `ratio`;
 * otherwise it runs from `ratio` to 1 in `remainingMs`, in quarter device pixel steps. The run restarts only when the
 * params change by value (the owner changes `key` for a restart at the same numbers). The step count is measured when a
 * run starts and again only when the bar's size in device pixels changes (window resize, rotation, another screen): a
 * ResizeObserver then updates the running animations' easing in place; nothing is measured per frame.
 * @param {HTMLElement} node @param {ProgressMotion} params
 */
export function progressRun(node, params) {
  const thumb = /** @type {HTMLElement | null} */ (node.querySelector('.progress-thumb-mover'));
  const band = /** @type {HTMLElement | null} */ (node.querySelector('.progress-band'));
  /** @type {ProgressRunPart[]} */
  let parts = [];
  /** @type {ProgressMotion | null} */
  let applied = null;

  function stop() {
    for (const part of parts) part.animation.cancel();
    parts = [];
  }

  /** @param {HTMLElement} element @param {number} travelPercent */
  function easingFor(element, travelPercent) {
    return progressRunEasing(travelPercent, element.offsetWidth, globalThis.devicePixelRatio);
  }

  /** @param {HTMLElement} element @param {Keyframe[]} keyframes @param {number} travelPercent @param {number} duration */
  function start(element, keyframes, travelPercent, duration) {
    const easing = easingFor(element, travelPercent);
    const animation = element.animate(keyframes, { duration, easing, fill: 'forwards' });
    parts.push({ animation, element, travelPercent, easing });
  }

  /** The bar's device pixel size changed: the running animations get the step count of the new size. */
  function retime() {
    for (const part of parts) {
      const easing = easingFor(part.element, part.travelPercent);
      if (easing === part.easing) continue;
      part.easing = easing;
      part.animation.effect?.updateTiming({ easing });
    }
  }

  /** @param {ProgressMotion} next */
  function apply(next) {
    if (applied && applied.ratio === next.ratio && applied.remainingMs === next.remainingMs && applied.key === next.key) return;
    applied = { ...next };
    stop();
    const parked = progressTransforms(next.ratio);
    if (thumb) thumb.style.transform = parked.thumb;
    if (band) band.style.transform = parked.band;
    if (next.remainingMs === null || !(next.remainingMs > 0) || typeof node.animate !== 'function') return;
    const keyframes = progressRunKeyframes(next.ratio);
    const clamped = Number.isFinite(next.ratio) ? Math.min(1, Math.max(0, next.ratio)) : 0;
    const travelPercent = (1 - clamped) * 100;
    if (thumb) start(thumb, keyframes.thumb, travelPercent, next.remainingMs);
    if (band) start(band, keyframes.band, travelPercent / PROGRESS_BAND_SPAN, next.remainingMs);
  }

  apply(params);
  // The mover and the band are sized from `node`, so its device pixel box covers both a width and a
  // devicePixelRatio change.
  const sizeObserver = typeof ResizeObserver === 'function' ? new ResizeObserver(retime) : null;
  sizeObserver?.observe(node, { box: 'device-pixel-content-box' });
  return {
    /** @param {ProgressMotion} next */
    update(next) { apply(next); },
    destroy() {
      sizeObserver?.disconnect();
      stop();
    },
  };
}
