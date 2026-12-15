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

/** @typedef {{ ratio: number, ms: number }} ProgressVia */
/** @typedef {{ from: number, to: number, ms: number }} ProgressSegment */

/** @param {number} value */
function clampRatio(value) {
  return Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0;
}

/**
 * The parts of a run from `ratio` to the end in `remainingMs`: one part, or two when `via` (the end of the clock's
 * smooth correction, see playbackProgressRun) lies strictly inside the run, ahead of `ratio`. Each part moves at its
 * own constant rate. Empty when the bar stands still.
 * @param {number} ratio @param {number | null} remainingMs @param {ProgressVia | null | undefined} via
 * @returns {ProgressSegment[]}
 */
export function progressRunSegments(ratio, remainingMs, via) {
  if (remainingMs === null || !(remainingMs > 0)) return [];
  const from = clampRatio(ratio);
  if (via && via.ms > 0 && via.ms < remainingMs && Number.isFinite(via.ratio) && via.ratio > from && via.ratio < 1) {
    return [{ from, to: via.ratio, ms: via.ms }, { from: via.ratio, to: 1, ms: remainingMs - via.ms }];
  }
  return [{ from, to: 1, ms: remainingMs }];
}

/**
 * Keyframes of one element (`part`: the thumb mover or the band) for a run made of `segments`. Every part of the
 * run gets its own `steps(n)` keyframe easing, with n from that part's travel (progressRunSteps), so each part moves
 * in quarter device pixel steps whatever its speed; the keyframe offsets are the parts' share of the run's time, and
 * the effect's own easing stays the default, so the time maps straight onto the keyframes.
 * @param {ProgressSegment[]} segments @param {'thumb' | 'band'} part @param {number} widthPx the element's width in CSS px
 * @param {number} devicePixelRatio
 * @returns {Keyframe[]}
 */
export function progressRunKeyframes(segments, part, widthPx, devicePixelRatio) {
  const total = segments.reduce((sum, segment) => sum + segment.ms, 0);
  const span = part === 'band' ? PROGRESS_BAND_SPAN : 1;
  /** @type {Keyframe[]} */
  const keyframes = [];
  let elapsed = 0;
  segments.forEach((segment, index) => {
    const travelPercent = ((segment.to - segment.from) * 100) / span;
    /** @type {Keyframe} */
    const keyframe = {
      transform: progressTransforms(segment.from)[part],
      easing: progressRunEasing(travelPercent, widthPx, devicePixelRatio),
    };
    if (index > 0) keyframe.offset = elapsed / total;
    keyframes.push(keyframe);
    elapsed += segment.ms;
  });
  if (segments.length > 0) keyframes.push({ transform: progressTransforms(segments[segments.length - 1].to)[part] });
  return keyframes;
}

/** @param {Keyframe[]} keyframes */
function easingsOf(keyframes) {
  return keyframes.map((keyframe) => keyframe.easing ?? '').join(' ');
}

/**
 * `at`: the performance.now() at which `ratio` was computed from the clock. A run is anchored there
 * (`anchorAnimation`), so its first frame already shows where the clock is at that frame.
 * @typedef {{ ratio: number, remainingMs: number | null, key: string, via?: ProgressVia | null, at?: number }} ProgressMotion
 */
/** @typedef {{ animation: Animation, element: HTMLElement, part: 'thumb' | 'band', easings: string }} ProgressRunPart */

/**
 * Pin a just created animation's start to `at` (a performance.now() time; the main document's timeline shares that
 * time base). Left alone, a new animation is "play pending" and only gets its start time when the next frame is
 * committed, which can be tens of milliseconds later on a busy main thread: the element then stands still that long
 * and runs behind the clock by as much for the rest of the run. Setting `startTime` resolves the pending play at once
 * with a fixed origin (setting `currentTime` would not: the pending play would still take its start from the late
 * ready time). No-op without a finite `at`.
 * @param {Animation} animation @param {number | undefined} at
 */
export function anchorAnimation(animation, at) {
  if (typeof at === 'number' && Number.isFinite(at)) animation.startTime = at;
}

/** @param {ProgressVia | null | undefined} a @param {ProgressVia | null | undefined} b */
function sameVia(a, b) {
  if (!a || !b) return !a && !b;
  return a.ratio === b.ratio && a.ms === b.ms;
}

/**
 * use:progressRun={{ ratio, remainingMs, key, via }} on `.progress-hit`. `remainingMs === null` parks the bar at
 * `ratio`; otherwise it runs from `ratio` to 1 in `remainingMs` (through `via` first when the clock is converging, see
 * progressRunSegments), in quarter device pixel steps, anchored at `at` (`anchorAnimation`). The run restarts only when the params change by value (the
 * owner changes `key` for a restart at the same numbers). The step counts are measured when a run starts and again
 * only when the bar's size in device pixels changes (window resize, rotation, another screen): a ResizeObserver then
 * updates the running animations' keyframe easings in place; nothing is measured per frame.
 * @param {HTMLElement} node @param {ProgressMotion} params
 */
export function progressRun(node, params) {
  const thumb = /** @type {HTMLElement | null} */ (node.querySelector('.progress-thumb-mover'));
  const band = /** @type {HTMLElement | null} */ (node.querySelector('.progress-band'));
  /** @type {ProgressRunPart[]} */
  let parts = [];
  /** @type {ProgressSegment[]} */
  let segments = [];
  /** @type {ProgressMotion | null} */
  let applied = null;

  function stop() {
    for (const part of parts) part.animation.cancel();
    parts = [];
  }

  /** @param {HTMLElement} element @param {'thumb' | 'band'} part */
  function keyframesFor(element, part) {
    return progressRunKeyframes(segments, part, element.offsetWidth, globalThis.devicePixelRatio);
  }

  /** @param {HTMLElement} element @param {'thumb' | 'band'} part @param {number} duration */
  function start(element, part, duration) {
    const keyframes = keyframesFor(element, part);
    const animation = element.animate(keyframes, { duration, fill: 'forwards' });
    anchorAnimation(animation, applied?.at);
    parts.push({ animation, element, part, easings: easingsOf(keyframes) });
  }

  /** The bar's device pixel size changed: the running animations get the step counts of the new size. */
  function retime() {
    for (const part of parts) {
      const keyframes = keyframesFor(part.element, part.part);
      const easings = easingsOf(keyframes);
      if (easings === part.easings) continue;
      part.easings = easings;
      const effect = /** @type {KeyframeEffect | null} */ (part.animation.effect);
      effect?.setKeyframes(keyframes);
    }
  }

  /** @param {ProgressMotion} next */
  function apply(next) {
    if (applied && applied.ratio === next.ratio && applied.remainingMs === next.remainingMs && applied.key === next.key
      && sameVia(applied.via, next.via) && applied.at === next.at) return;
    applied = { ...next };
    stop();
    const parked = progressTransforms(next.ratio);
    if (thumb) thumb.style.transform = parked.thumb;
    if (band) band.style.transform = parked.band;
    segments = progressRunSegments(next.ratio, next.remainingMs, next.via);
    if (segments.length === 0 || next.remainingMs === null || typeof node.animate !== 'function') return;
    if (thumb) start(thumb, 'thumb', next.remainingMs);
    if (band) start(band, 'band', next.remainingMs);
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
