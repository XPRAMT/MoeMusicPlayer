// The one clock of every loop marquee (`loop-marquee.ts`): all overflowing marquees move together, in steps, on the same
// instants (owner decision). One step every 1000/30 ms; each step moves LOOP_MARQUEE_SPEED_PX_PER_S / 30 CSS px.
//
// Why a script clock and not a CSS animation: separate compositor animations (linear or steps()) each produce frames on
// their own instants, so the page renders at the display rate or more. Chromium only renders when a value changes, so one
// clock that writes every marquee's transform in the same frame gives exactly one frame per step. The clock sleeps (no
// timer, no requestAnimationFrame) whenever nothing visible moves: no overflowing marquee, the page hidden, or every
// overflowing marquee not rendered. "Rendered" comes from one shared IntersectionObserver, which also reports content
// inside a `content-visibility: hidden` ancestor (the workspace under Now Playing) or `display: none` as not intersecting
// and reports again when it comes back, so waking up is event driven.
import { LOOP_MARQUEE_SPEED_PX_PER_S } from './loop-marquee-geometry.js';

export const LOOP_MARQUEE_STEPS_PER_S = 30;
export const LOOP_MARQUEE_STEP_MS = 1000 / LOOP_MARQUEE_STEPS_PER_S;
export const LOOP_MARQUEE_STEP_PX = LOOP_MARQUEE_SPEED_PX_PER_S / LOOP_MARQUEE_STEPS_PER_S;
/** The timer wakes this long before a step boundary; the frame that follows writes the new step. */
export const LOOP_MARQUEE_WAKE_LEAD_MS = 4;

/** @param {number} value */
function finiteTime(value) {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

/** The step a time (ms on the page clock) falls in. Integer arithmetic first, so step boundaries are exact. @param {number} timeMs */
export function loopMarqueeStepAt(timeMs) {
  return Math.floor((finiteTime(timeMs) * LOOP_MARQUEE_STEPS_PER_S) / 1000);
}

/** The instant a step starts. @param {number} step */
export function loopMarqueeStepTimeMs(step) {
  return (step * 1000) / LOOP_MARQUEE_STEPS_PER_S;
}

/** The step a frame shows: a frame up to the wake lead before a boundary already belongs to the next step.
 * @param {number} frameTimeMs the page clock when the frame callback runs */
export function loopMarqueeFrameStep(frameTimeMs) {
  return loopMarqueeStepAt(finiteTime(frameTimeMs) + LOOP_MARQUEE_WAKE_LEAD_MS);
}

/**
 * How long to sleep from `nowMs` until the wake-up before the next step to write: the one after `writtenStep` (the step
 * last written), so a step is never skipped when the frame ran late; with nothing written yet, the next step from now.
 * Zero when that step is already due (e.g. after the clock slept: the first frame then writes the current step at once).
 * @param {number} nowMs @param {number} [writtenStep]
 */
export function loopMarqueeWakeDelayMs(nowMs, writtenStep) {
  const now = finiteTime(nowMs);
  const next = typeof writtenStep === 'number' && Number.isFinite(writtenStep) ? writtenStep + 1 : loopMarqueeFrameStep(now) + 1;
  return Math.max(0, loopMarqueeStepTimeMs(next) - now - LOOP_MARQUEE_WAKE_LEAD_MS);
}

/**
 * Where a marquee is after `elapsedSteps` steps of a loop of `distancePx`: exactly the linear position for the step's time,
 * wrapped seamlessly (the copy then sits where the content started). Computed from the step count, so it never drifts.
 * @param {number} elapsedSteps @param {number} distancePx
 */
export function loopMarqueeOffsetPx(elapsedSteps, distancePx) {
  if (!(distancePx > 0) || !(elapsedSteps > 0) || !Number.isFinite(elapsedSteps)) return 0;
  return ((elapsedSteps * LOOP_MARQUEE_SPEED_PX_PER_S) % (distancePx * LOOP_MARQUEE_STEPS_PER_S)) / LOOP_MARQUEE_STEPS_PER_S;
}

/** The track's transform for an offset (moving left). @param {number} offsetPx */
export function loopMarqueeTransform(offsetPx) {
  const rounded = Math.round(finiteTime(offsetPx) * 1000) / 1000;
  return rounded > 0 ? `translateX(-${rounded}px)` : 'translateX(0px)';
}

/**
 * @typedef {{ visible: boolean, distancePx: number }} LoopMarqueeClockState
 */

/** The marquees a step moves: the overflowing ones that are rendered, and none while the page is hidden.
 * @template {LoopMarqueeClockState} T @param {boolean} pageVisible @param {Iterable<T>} entries @returns {T[]} */
export function loopMarqueesToMove(pageVisible, entries) {
  if (!pageVisible) return [];
  const moving = [];
  for (const entry of entries) if (entry.visible && entry.distancePx > 0) moving.push(entry);
  return moving;
}

/** Whether the clock has anything to do (otherwise it holds no timer and no frame request).
 * @param {boolean} pageVisible @param {Iterable<LoopMarqueeClockState>} entries */
export function loopMarqueeClockRuns(pageVisible, entries) {
  return loopMarqueesToMove(pageVisible, entries).length > 0;
}

/**
 * @typedef {{ style: { transform: string } }} LoopMarqueeTrack
 * @typedef {{
 *   now: () => number,
 *   setTimeout: (callback: () => void, delayMs: number) => unknown,
 *   clearTimeout: (handle: unknown) => void,
 *   requestAnimationFrame: (callback: (timeMs: number) => void) => unknown,
 *   cancelAnimationFrame: (handle: unknown) => void,
 *   document?: { visibilityState?: string, addEventListener: (type: string, listener: () => void) => void, removeEventListener: (type: string, listener: () => void) => void } | null,
 *   IntersectionObserver?: (new (callback: (entries: { target: unknown, isIntersecting: boolean }[]) => void) => { observe: (target: any) => void, unobserve: (target: any) => void, disconnect: () => void }) | null,
 * }} LoopMarqueeClockEnv
 * @typedef {LoopMarqueeClockState & { track: LoopMarqueeTrack, startStep: number }} LoopMarqueeEntry
 */

/** @param {LoopMarqueeClockEnv} env */
export function createLoopMarqueeClock(env) {
  /** @type {Map<unknown, LoopMarqueeEntry>} */
  const entries = new Map();
  /** @type {unknown} */
  let timer = null;
  /** @type {unknown} */
  let frame = null;
  let lastStep = Number.NEGATIVE_INFINITY;
  /** @type {{ observe: (target: any) => void, unobserve: (target: any) => void, disconnect: () => void } | null} */
  let observer = null;
  let listening = false;

  const pageVisible = () => env.document?.visibilityState !== 'hidden';
  const cancel = () => {
    if (timer !== null) env.clearTimeout(timer);
    if (frame !== null) env.cancelAnimationFrame(frame);
    timer = null;
    frame = null;
  };
  // The step comes from the clock when the frame callback runs, not the frame's timestamp: that is the frame's begin
  // time and can be earlier than the wake-up, which would show the previous step and cost one more wake-up.
  const tick = () => {
    frame = null;
    const moving = loopMarqueesToMove(pageVisible(), entries.values());
    if (moving.length === 0) return;
    const step = loopMarqueeFrameStep(env.now());
    if (step !== lastStep) {
      lastStep = step;
      // Every moving marquee in this one frame, each at the exact position for this step.
      for (const entry of moving) entry.track.style.transform = loopMarqueeTransform(loopMarqueeOffsetPx(step - entry.startStep, entry.distancePx));
    }
    arm();
  };
  const arm = () => {
    timer = env.setTimeout(() => {
      timer = null;
      frame = env.requestAnimationFrame(tick);
    }, loopMarqueeWakeDelayMs(env.now(), lastStep));
  };
  const sync = () => {
    if (!loopMarqueeClockRuns(pageVisible(), entries.values())) cancel();
    else if (timer === null && frame === null) arm();
  };
  const onVisibility = () => sync();
  /** @param {{ target: unknown, isIntersecting: boolean }[]} reports */
  const onIntersection = (reports) => {
    for (const report of reports) {
      const entry = entries.get(report.target);
      if (entry) entry.visible = report.isIntersecting;
    }
    sync();
  };

  return {
    /**
     * Start or update a marquee: `clip` is the clipping element (observed for being rendered), `track` the element moved.
     * A new or changed loop distance starts the loop from its beginning.
     * @param {unknown} clip @param {LoopMarqueeTrack} track @param {number} distancePx
     */
    set(clip, track, distancePx) {
      const existing = entries.get(clip);
      if (existing && existing.track === track && existing.distancePx === distancePx) return;
      if (existing) {
        existing.track = track;
        existing.distancePx = distancePx;
        this.restart(clip);
        return;
      }
      const Observer = env.IntersectionObserver;
      /** @type {LoopMarqueeEntry} */
      const entry = { track, distancePx, visible: !Observer, startStep: loopMarqueeFrameStep(env.now()) };
      entries.set(clip, entry);
      track.style.transform = loopMarqueeTransform(0);
      if (Observer) {
        observer ??= new Observer(onIntersection);
        observer.observe(clip);
      }
      if (!listening && env.document) {
        env.document.addEventListener('visibilitychange', onVisibility);
        listening = true;
      }
      sync();
    },
    /** Back to the start of the loop (e.g. the text changed). @param {unknown} clip */
    restart(clip) {
      const entry = entries.get(clip);
      if (!entry) return;
      entry.startStep = loopMarqueeFrameStep(env.now());
      entry.track.style.transform = loopMarqueeTransform(0);
      sync();
    },
    /** Stop a marquee (it fits again, reduced motion, or it is destroyed) and clear its transform. @param {unknown} clip */
    remove(clip) {
      const entry = entries.get(clip);
      if (!entry) return;
      entries.delete(clip);
      entry.track.style.transform = '';
      observer?.unobserve(clip);
      if (entries.size === 0) {
        observer?.disconnect();
        observer = null;
        if (listening) env.document?.removeEventListener('visibilitychange', onVisibility);
        listening = false;
      }
      sync();
    },
    /** For tests: whether a timer or a frame request is pending. */
    pending() {
      return { timer: timer !== null, frame: frame !== null };
    },
  };
}

/** @type {ReturnType<typeof createLoopMarqueeClock> | null} */
let shared = null;

/** The page's one marquee clock. */
export function loopMarqueeClock() {
  shared ??= createLoopMarqueeClock({
    now: () => performance.now(),
    setTimeout: (callback, delayMs) => window.setTimeout(callback, delayMs),
    clearTimeout: (handle) => window.clearTimeout(/** @type {number} */ (handle)),
    requestAnimationFrame: (callback) => window.requestAnimationFrame(callback),
    cancelAnimationFrame: (handle) => window.cancelAnimationFrame(/** @type {number} */ (handle)),
    document,
    IntersectionObserver: typeof IntersectionObserver === 'function' ? IntersectionObserver : null,
  });
  return shared;
}
