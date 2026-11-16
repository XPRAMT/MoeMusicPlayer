import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  CONVERGE_MS,
  correctPlaybackClock,
  estimatePlaybackPosition,
  playbackProgressRun,
} from '../src/lib/playback-clock.ts';
import {
  PROGRESS_BAND_SPAN,
  progressRun,
  progressRunKeyframes,
  progressRunSegments,
  progressRunSteps,
} from '../src/lib/progress-run.js';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const sample = (positionMs, playing = true, trackId = 'a', durationMs = 200_000) => ({ trackId, positionMs, playing, durationMs });

/** translateX(x%) -> x */
const percentOf = (transform) => Number(/translateX\((-?[\d.]+)%\)/.exec(transform)[1]);
/** The keyframe transforms carry 5 decimals of percent: up to 5e-8 of the element's width, 1.5e-7 of a ratio on the band. */
const ROUNDING = 2e-7;

/**
 * Where a Web Animation with these keyframes puts the element at `t` ms of a `duration` ms run (effect easing
 * linear, per-keyframe steps(n) = jump-end), as a playhead ratio.
 */
function ratioAt(keyframes, duration, t, span) {
  const offsets = keyframes.map((k, i) => (i === 0 ? 0 : i === keyframes.length - 1 ? 1 : k.offset));
  const progress = Math.min(1, Math.max(0, t / duration));
  let i = 0;
  while (i < keyframes.length - 2 && progress >= offsets[i + 1]) i += 1;
  const local = (progress - offsets[i]) / (offsets[i + 1] - offsets[i]);
  const n = Number(/steps\((\d+)\)/.exec(keyframes[i].easing)[1]);
  const eased = progress >= 1 ? 1 : Math.floor(local * n) / n;
  const from = percentOf(keyframes[i].transform);
  const to = percentOf(keyframes[i + 1].transform);
  return ((from + (to - from) * eased) * span) / 100;
}

/** A playing clock that was corrected smoothly: sampled at 0, then at `at` the shell reports `estimate + deviation`. */
function corrected(startMs, at, deviation, durationMs = 200_000) {
  const clock = correctPlaybackClock(null, sample(startMs, true, 'a', durationMs), 0);
  return correctPlaybackClock(clock, sample(startMs + at + deviation, true, 'a', durationMs), at);
}

test('a smooth correction bumps convergeId; an ignored sample, a jump and a stall do not', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  assert.equal(clock.convergeId, 0);
  // Ignored (< 30 ms): the same clock, nothing reruns.
  assert.equal(correctPlaybackClock(clock, sample(1520), 500), clock);
  assert.equal(correctPlaybackClock(clock, sample(1480), 500), clock);
  // Android's correction about half a second after playback starts (ahead), and after a seek (behind).
  const ahead = correctPlaybackClock(clock, sample(1650), 500);
  assert.equal(ahead.convergeId, clock.convergeId + 1);
  assert.equal(ahead.jumpId, clock.jumpId);
  const behind = correctPlaybackClock(clock, sample(1440), 500);
  assert.equal(behind.convergeId, clock.convergeId + 1);
  // Each further correction bumps it again.
  assert.equal(correctPlaybackClock(ahead, sample(2250), 1000).convergeId, ahead.convergeId + 1); // estimate 2100
  // A jump keeps the count (it bumps jumpId), and so does a freeze (it bumps runKey).
  const jumped = correctPlaybackClock(ahead, sample(9000), 1000);
  assert.equal(jumped.convergeId, ahead.convergeId);
  assert.equal(jumped.jumpId, ahead.jumpId + 1);
  // (A fresh clock: the ignored samples above recorded themselves as its last sample.)
  const still = correctPlaybackClock(null, sample(1000), 0);
  const frozen = correctPlaybackClock(still, sample(1000), 500);
  assert.equal(frozen.frozen, true);
  assert.equal(frozen.convergeId, still.convergeId);
  // Resuming from a stall with a deviation to absorb converges too; resuming caught up does not.
  assert.equal(correctPlaybackClock(frozen, sample(1000), 1000), frozen, 'still stuck');
  const resumed = correctPlaybackClock(frozen, sample(1300), 1500);
  assert.equal(resumed.frozen, false);
  assert.equal(resumed.convergeId, frozen.convergeId + 1);
  const caughtUp = correctPlaybackClock(frozen, sample(1510), 1100);
  assert.equal(caughtUp.convergeId, frozen.convergeId);
});

test('during a correction the run has two parts: the converging rate until convergeUntil, then rate 1', () => {
  const clock = corrected(0, 500, 150);
  const run = playbackProgressRun(clock, 500);
  const rate = 1 + 150 / CONVERGE_MS;
  assert.equal(run.ratio, 500 / 200_000);
  assert.equal(run.via.ms, CONVERGE_MS);
  assert.ok(Math.abs(run.via.ratio - (500 + CONVERGE_MS * rate) / 200_000) < 1e-12);
  assert.ok(Math.abs(run.via.ratio - estimatePlaybackPosition(clock, 500 + CONVERGE_MS) / 200_000) < 1e-12);
  assert.ok(Math.abs(run.remainingMs - (CONVERGE_MS + 200_000 - (500 + CONVERGE_MS * rate))) < 1e-9);
  // Restarted later in the same correction (the component re-ran): only what is left of it.
  const later = playbackProgressRun(clock, 800);
  assert.ok(Math.abs(later.via.ms - (CONVERGE_MS - 300)) < 1e-9);
  assert.ok(Math.abs(later.ratio - estimatePlaybackPosition(clock, 800) / 200_000) < 1e-12);
  assert.ok(Math.abs(later.via.ratio - run.via.ratio) < 1e-12);
  // After the correction: one part at rate 1.
  assert.deepEqual(playbackProgressRun(clock, 500 + CONVERGE_MS + 1).via, null);
  // No correction: one part at rate 1, as before.
  assert.deepEqual(playbackProgressRun(correctPlaybackClock(null, sample(2500, true, 'a', 10_000), 0), 0), { ratio: 0.25, remainingMs: 7500, via: null });
});

test('the thumb and the band follow the converging clock at every moment, stepping forward only', () => {
  for (const deviation of [150, 180, 120, -30, -60, -90, 249, -249]) {
    for (const [startMs, durationMs] of [[0, 200_000], [60_000, 240_000], [4_000, 5_400]]) {
      const clock = corrected(startMs, 500, deviation, durationMs);
      assert.ok(clock.rate !== 1);
      const run = playbackProgressRun(clock, 500);
      const segments = progressRunSegments(run.ratio, run.remainingMs, run.via);
      for (const dpr of [1, 2, 3.25]) {
        for (const [part, widthPx, span] of [['thumb', 402, 1], ['band', 1236, PROGRESS_BAND_SPAN]]) {
          const keyframes = progressRunKeyframes(segments, part, widthPx, dpr);
          // A ratio step of each part, in ratio units (travel / n).
          const stepRatio = segments.map((s) => (s.to - s.from) / progressRunSteps(((s.to - s.from) * 100) / span, widthPx, dpr));
          let last = -1;
          for (let t = 0; t <= run.remainingMs; t += run.remainingMs > 20_000 ? 7 : 1) {
            const shown = ratioAt(keyframes, run.remainingMs, t, span);
            const clockRatio = estimatePlaybackPosition(clock, 500 + t) / durationMs;
            const segment = 500 + t < 500 + (run.via?.ms ?? Infinity) ? 0 : segments.length - 1;
            const lag = clockRatio - shown;
            assert.ok(lag >= -ROUNDING, `${part} ahead of the clock at ${t} (deviation ${deviation}): ${lag}`);
            assert.ok(lag <= stepRatio[segment] + ROUNDING, `${part} more than a step behind at ${t} (deviation ${deviation}): ${lag}`);
            assert.ok(shown >= last, `${part} moved back at ${t}`);
            last = shown;
          }
          assert.ok(Math.abs(ratioAt(keyframes, run.remainingMs, run.remainingMs, span) - 1) < 1e-6, 'ends at the end');
        }
      }
    }
  }
});

test('each part steps by its own distance, and the keyframes put the bend at convergeUntil', () => {
  const clock = corrected(60_000, 500, 150, 240_000);
  const run = playbackProgressRun(clock, 500);
  const segments = progressRunSegments(run.ratio, run.remainingMs, run.via);
  assert.equal(segments.length, 2);
  assert.equal(segments[0].ms, CONVERGE_MS);
  assert.ok(Math.abs(segments[0].ms + segments[1].ms - run.remainingMs) < 1e-9);
  assert.equal(segments[0].to, segments[1].from);
  for (const dpr of [1, 2, 3.25]) {
    const keyframes = progressRunKeyframes(segments, 'thumb', 402, dpr);
    assert.equal(keyframes.length, 3);
    assert.equal(keyframes[1].offset, CONVERGE_MS / run.remainingMs);
    assert.equal(keyframes[0].transform, `translateX(${Number((run.ratio * 100).toFixed(5))}%)`);
    assert.equal(keyframes[2].transform, 'translateX(100%)');
    assert.equal(keyframes[2].easing, undefined);
    // Steps from each part's travel in device pixels (4 per device pixel), not from its share of the time.
    const first = progressRunSteps((segments[0].to - segments[0].from) * 100, 402, dpr);
    const second = progressRunSteps((segments[1].to - segments[1].from) * 100, 402, dpr);
    assert.equal(keyframes[0].easing, `steps(${first})`);
    assert.equal(keyframes[1].easing, `steps(${second})`);
    // About a quarter device pixel of travel per step in both parts, though they move at different speeds.
    const whole = progressRunSteps((1 - run.ratio) * 100, 402, dpr);
    assert.ok(Math.abs(first + second - whole) <= 1, `${first} + ${second} vs ${whole}`);
    // The band: the same parts, a third of the percentage on a 3 x wider element.
    const band = progressRunKeyframes(segments, 'band', 402 * PROGRESS_BAND_SPAN, dpr);
    assert.equal(band[1].offset, keyframes[1].offset);
    assert.equal(band[0].easing, keyframes[0].easing);
    assert.equal(band[1].easing, keyframes[1].easing);
  }
});

test('a correction that outlasts the track is cut at the end: one part at the converging rate', () => {
  // 9.5 s of a 10 s track, 200 ms behind: at rate 1.27 the end comes 395 ms later, before convergeUntil (750 ms).
  const clock = corrected(9_000, 500, 200, 10_000);
  const run = playbackProgressRun(clock, 500);
  assert.equal(run.via, null);
  assert.ok(Math.abs(run.remainingMs - 500 / clock.rate) < 1e-9);
  const segments = progressRunSegments(run.ratio, run.remainingMs, run.via);
  assert.deepEqual(segments, [{ from: 0.95, to: 1, ms: run.remainingMs }]);
  const keyframes = progressRunKeyframes(segments, 'thumb', 402, 2);
  for (let t = 0; t <= run.remainingMs; t += 1) {
    const lag = estimatePlaybackPosition(clock, 500 + t) / 10_000 - ratioAt(keyframes, run.remainingMs, t, 1);
    assert.ok(lag >= -ROUNDING && lag <= 0.05 / progressRunSteps(5, 402, 2) + ROUNDING, `lag ${lag} at ${t}`);
  }
  // A slowing correction that ends shortly before the track does: two parts, still ending exactly at the end.
  const slow = corrected(8_000, 500, -100, 10_000);
  const slowRun = playbackProgressRun(slow, 500);
  assert.ok(slowRun.via !== null);
  assert.ok(Math.abs(estimatePlaybackPosition(slow, 500 + slowRun.remainingMs) - 10_000) < 1e-6);
});

test('stalls, jumps and pauses are unchanged: parked while frozen or paused, one part at rate 1 after a jump', () => {
  const clock = correctPlaybackClock(null, sample(1000, true, 'a', 10_000), 0);
  const frozen = correctPlaybackClock(clock, sample(1000, true, 'a', 10_000), 500);
  assert.deepEqual(playbackProgressRun(frozen, 600), { ratio: 0.15, remainingMs: null, via: null });
  const paused = correctPlaybackClock(clock, sample(1500, false, 'a', 10_000), 500);
  assert.deepEqual(playbackProgressRun(paused, 900), { ratio: 0.15, remainingMs: null, via: null });
  // A jump during a correction ends it: the new run is plain.
  const converging = correctPlaybackClock(clock, sample(1650, true, 'a', 10_000), 500);
  const seeked = correctPlaybackClock(converging, sample(5000, true, 'a', 10_000), 600, { force: true });
  assert.deepEqual(playbackProgressRun(seeked, 600), { ratio: 0.5, remainingMs: 5000, via: null });
  // At the end: nothing to run.
  assert.deepEqual(playbackProgressRun(correctPlaybackClock(null, sample(10_000, true, 'a', 10_000), 0), 0), { ratio: 1, remainingMs: null, via: null });
});

test('progressRunSegments only bends inside the run, and never backwards', () => {
  assert.deepEqual(progressRunSegments(0.5, null, { ratio: 0.6, ms: 100 }), []);
  assert.deepEqual(progressRunSegments(0.5, 0, null), []);
  assert.deepEqual(progressRunSegments(0.5, 1000, null), [{ from: 0.5, to: 1, ms: 1000 }]);
  assert.deepEqual(progressRunSegments(0.5, 1000, { ratio: 0.6, ms: 300 }), [{ from: 0.5, to: 0.6, ms: 300 }, { from: 0.6, to: 1, ms: 700 }]);
  // A bend at or past the end of the run (rounded times), at or behind the start, or at the end of the track: one part.
  assert.equal(progressRunSegments(0.5, 1000, { ratio: 0.6, ms: 1000 }).length, 1);
  assert.equal(progressRunSegments(0.5, 1000, { ratio: 0.6, ms: 0 }).length, 1);
  assert.equal(progressRunSegments(0.5, 1000, { ratio: 0.5, ms: 300 }).length, 1);
  assert.equal(progressRunSegments(0.5, 1000, { ratio: 1, ms: 300 }).length, 1);
  assert.equal(progressRunSegments(0.5, 1000, { ratio: Number.NaN, ms: 300 }).length, 1);
});

test('the action restarts on a new bend and re-steps both parts on resize', () => {
  const made = [];
  const element = (offsetWidth) => ({
    style: {},
    offsetWidth,
    animate(keyframes, timing) {
      const animation = { keyframes, timing, set: [], cancelled: false, cancel() { this.cancelled = true; } };
      animation.effect = { setKeyframes: (next) => animation.set.push(next) };
      made.push(animation);
      return animation;
    },
  });
  const observers = [];
  const saved = { ResizeObserver: globalThis.ResizeObserver, devicePixelRatio: globalThis.devicePixelRatio };
  globalThis.ResizeObserver = class {
    constructor(callback) { this.callback = callback; observers.push(this); }
    observe() {}
    disconnect() {}
  };
  globalThis.devicePixelRatio = 2;
  try {
    const thumb = element(400);
    const band = element(1230);
    const node = { animate() {}, querySelector: (selector) => (selector === '.progress-thumb-mover' ? thumb : band) };
    const action = progressRun(node, { ratio: 0.5, remainingMs: 60_000, key: 'a', via: null });
    assert.equal(made.length, 2);
    assert.equal(made[0].keyframes.length, 2);
    // The same numbers with a bend: a different run, restarted from the same position.
    action.update({ ratio: 0.5, remainingMs: 60_000, key: 'a', via: { ratio: 0.505, ms: 750 } });
    assert.equal(made.length, 4);
    assert.equal(made[0].cancelled && made[1].cancelled, true);
    assert.equal(made[2].keyframes.length, 3);
    assert.equal(made[2].keyframes[0].transform, 'translateX(50%)');
    assert.equal(made[2].keyframes[1].transform, 'translateX(50.5%)');
    assert.equal(made[2].keyframes[1].offset, 750 / 60_000);
    assert.equal(made[2].timing.duration, 60_000);
    // thumb: 0.5% of 400 px x 2 = 4 device px -> 16 steps; then 49.5% -> 396 device px -> 1584 steps.
    assert.equal(made[2].keyframes[0].easing, 'steps(16)');
    assert.equal(made[2].keyframes[1].easing, 'steps(1584)');
    // Re-render with the same bend: untouched.
    action.update({ ratio: 0.5, remainingMs: 60_000, key: 'a', via: { ratio: 0.505, ms: 750 } });
    assert.equal(made.length, 4);
    // Wider bar: both parts re-stepped in place, keyframe positions and offsets unchanged.
    thumb.offsetWidth = 800;
    observers[0].callback();
    assert.equal(made[2].set.length, 1);
    assert.deepEqual(made[2].set[0].map((k) => k.easing), ['steps(32)', 'steps(3168)', undefined]);
    assert.deepEqual(made[2].set[0].map((k) => [k.transform, k.offset]), made[2].keyframes.map((k) => [k.transform, k.offset]));
    assert.equal(made[3].set.length, 0, 'the band did not change size');
    assert.equal(made[2].cancelled, false);
    action.destroy();
  } finally {
    globalThis.ResizeObserver = saved.ResizeObserver;
    if (saved.devicePixelRatio === undefined) delete globalThis.devicePixelRatio;
    else globalThis.devicePixelRatio = saved.devicePixelRatio;
  }
});

test('the component restarts the run on convergeId and passes the bend to the action', () => {
  const progress = read('src/lib/PlaybackProgress.svelte');
  assert.match(progress, /current\?\.jumpId;\s*current\?\.playing;[\s\S]*current\?\.convergeId;[\s\S]*current\?\.runKey;\s*if \(hasDraft\) return;/);
  assert.match(progress, /const next = playbackProgressRun\(current, performance\.now\(\)\);/);
  assert.match(progress, /const via = run\.via \? \{ ratio: run\.via\.ratio, ms: Math\.round\(run\.via\.ms\) \} : null;/);
  assert.match(progress, /key: run\.name, via \}/);
  assert.doesNotMatch(progress, /smooth corrections leave it running/);
});
