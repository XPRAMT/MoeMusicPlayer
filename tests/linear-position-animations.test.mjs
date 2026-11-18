import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

test('the progress bar runs in quarter device pixel steps and the marquees move on one shared 30 steps per second clock', () => {
  const progress = read('src/lib/PlaybackProgress.svelte');
  const run = read('src/lib/progress-run.js');
  // One stepped compositor animation per run and element: every part of the run carries its own steps(n) keyframe
  // easing (progressRunEasing, from that part's travel), set when the animation is created; the effect easing is left
  // at its default so time maps straight onto the keyframes. Never linear steps, no per-frame JS and no timers.
  assert.match(run, /return `steps\(\$\{progressRunSteps\(travelPercent, widthPx, devicePixelRatio\)\}\)`/);
  assert.match(run, /easing: progressRunEasing\(travelPercent, widthPx, devicePixelRatio\)/);
  assert.match(run, /element\.animate\(keyframes, \{ duration, fill: 'forwards' \}\)/);
  assert.doesNotMatch(progress + run, /'linear'/);
  assert.doesNotMatch(run, /requestAnimationFrame|setInterval|setTimeout/);
  // The step count is re-measured only when the bar's device pixel size changes, and the same code runs everywhere.
  assert.match(run, /new ResizeObserver\(retime\)/);
  assert.match(run, /box: 'device-pixel-content-box'/);
  assert.doesNotMatch(progress + run, /userAgent|isAndroid|isWindows|platform/i);
  // Only transform is animated: no custom property, width, left or gradient stops.
  assert.match(run, /transform: progressTransforms\(segment\.from\)\[part\]/);
  assert.doesNotMatch(run, /\bleft\b\s*:|\bwidth\b\s*:|--progress/);
  // The looping marquees (owner decision): no CSS animation of their own; one shared clock moves every marquee's
  // transform together, 30 steps per second. The action has no timers of its own, only the clock does.
  const marquee = read('src/lib/loop-marquee.ts');
  assert.doesNotMatch(marquee, /animationTimingFunction|steps\(|requestAnimationFrame|setInterval|setTimeout|\.animate\(/);
  assert.match(marquee, /import \{ loopMarqueeClock \} from '\.\/loop-marquee-clock\.js';/);
  assert.match(marquee, /clock\.set\(clip, track, layout\.distancePx\)/);
  const clock = read('src/lib/loop-marquee-clock.js');
  assert.match(clock, /export const LOOP_MARQUEE_STEPS_PER_S = 30;/);
  assert.doesNotMatch(clock, /setInterval|userAgent|isAndroid|isWindows|platform/i);
  const css = read('src/app.css');
  assert.doesNotMatch(css, /loop-marquee-scroll|--loop-marquee-duration|--loop-marquee-distance/);
  assert.match(css, /\.loop-marquee\.is-overflowing \.loop-marquee-track \{\s*will-change: transform;\s*\}/);
});

test('the progress bar moves by compositor transforms only', async () => {
  const { progressTransforms, progressRunKeyframes, progressRunSegments, PROGRESS_BAND_SPAN } = await import('../src/lib/progress-run.js');
  assert.equal(PROGRESS_BAND_SPAN, 3);
  assert.deepEqual(progressTransforms(0), { thumb: 'translateX(0%)', band: 'translateX(0%)' });
  assert.deepEqual(progressTransforms(0.25), { thumb: 'translateX(25%)', band: 'translateX(8.33333%)' });
  assert.deepEqual(progressTransforms(1), { thumb: 'translateX(100%)', band: 'translateX(33.33333%)' });
  // Out-of-range and malformed ratios are clamped.
  assert.equal(progressTransforms(-1).thumb, 'translateX(0%)');
  assert.equal(progressTransforms(7).thumb, 'translateX(100%)');
  assert.equal(progressTransforms(Number.NaN).thumb, 'translateX(0%)');
  const segments = progressRunSegments(0.5, 5000, null);
  assert.deepEqual(progressRunKeyframes(segments, 'thumb', 0, 1), [{ transform: 'translateX(50%)', easing: 'steps(1)' }, { transform: 'translateX(100%)' }]);
  assert.deepEqual(progressRunKeyframes(segments, 'band', 0, 1), [{ transform: 'translateX(16.66667%)', easing: 'steps(1)' }, { transform: 'translateX(33.33333%)' }]);
  // The band is 3 x the track and centred on its left edge: ratio x track = ratio / 3 x band width.
  const css = read('src/app.css');
  assert.match(css, /\.progress-band \{[^}]*left: -150%;[^}]*width: 300%;/);
});

test('the progress run starts at the current ratio, restarts only on a changed run, and parks when paused', async () => {
  const { progressRun } = await import('../src/lib/progress-run.js');
  const made = [];
  const element = () => {
    const el = { style: {}, animate(keyframes, timing) { const a = { keyframes, timing, cancelled: false, cancel() { this.cancelled = true; } }; made.push(a); return a; } };
    return el;
  };
  const thumb = element();
  const band = element();
  const node = { animate() {}, querySelector: (selector) => (selector === '.progress-thumb-mover' ? thumb : band) };
  const action = progressRun(node, { ratio: 0.25, remainingMs: 7500, key: 'a' });
  assert.equal(made.length, 2);
  assert.equal(thumb.style.transform, 'translateX(25%)');
  assert.equal(made[0].timing.duration, 7500);
  // The fake elements have no width: the run still has one step (never zero, never linear). The step easing is on
  // the keyframes; the effect has no easing of its own.
  assert.equal(made[0].keyframes[0].easing, 'steps(1)');
  assert.equal(made[0].timing.easing, undefined);
  assert.equal(made[0].timing.fill, 'forwards');
  assert.equal(made[0].keyframes[0].transform, 'translateX(25%)');
  assert.equal(made[0].keyframes[1].transform, 'translateX(100%)');
  // The same run again (a re-render) leaves the animations alone.
  action.update({ ratio: 0.25, remainingMs: 7500, key: 'a' });
  assert.equal(made.length, 2);
  assert.equal(made[0].cancelled, false);
  // A restart (new key) cancels the old animations and starts new ones.
  action.update({ ratio: 0.5, remainingMs: 5000, key: 'b' });
  assert.equal(made.length, 4);
  assert.equal(made[0].cancelled && made[1].cancelled, true);
  // Paused or dragging: parked at the ratio, no animation.
  action.update({ ratio: 0.75, remainingMs: null, key: 'parked' });
  assert.equal(made.length, 4);
  assert.equal(made[2].cancelled && made[3].cancelled, true);
  assert.equal(thumb.style.transform, 'translateX(75%)');
  assert.equal(band.style.transform, 'translateX(25%)');
  action.destroy();
});

test('the step count is a quarter device pixel per step, at least one', async () => {
  const { progressRunSteps, progressRunEasing, PROGRESS_STEPS_PER_DEVICE_PIXEL, PROGRESS_BAND_SPAN } = await import('../src/lib/progress-run.js');
  assert.equal(PROGRESS_STEPS_PER_DEVICE_PIXEL, 4);
  // travel in device px = |percent| / 100 x width x dpr; 4 steps per device pixel.
  assert.equal(progressRunSteps(100, 300, 1), 1200);
  assert.equal(progressRunSteps(100, 300, 2), 2400);
  assert.equal(progressRunSteps(100, 300, 3.25), 3900);
  assert.equal(progressRunSteps(50, 300, 3.25), 1950);
  assert.equal(progressRunSteps(25, 333, 1), 333);
  assert.equal(progressRunSteps(37.5, 411, 2), 1233);
  assert.equal(progressRunSteps(12.5, 411, 3.25), 668); // 166.97 device px x 4 = 667.9
  // The direction does not matter.
  assert.equal(progressRunSteps(-50, 300, 2), 1200);
  // A tiny or unmeasurable travel is still one step.
  for (const dpr of [1, 2, 3.25]) {
    assert.equal(progressRunSteps(0, 300, dpr), 1);
    assert.equal(progressRunSteps(0.001, 300, dpr), 1);
    assert.equal(progressRunSteps(100, 0, dpr), 1);
  }
  assert.equal(progressRunSteps(100, undefined, 2), 1);
  assert.equal(progressRunSteps(Number.NaN, 300, 2), 1);
  // A missing or broken devicePixelRatio counts as 1.
  assert.equal(progressRunSteps(100, 300, undefined), 1200);
  assert.equal(progressRunSteps(100, 300, 0), 1200);
  assert.equal(progressRunEasing(100, 300, 2), 'steps(2400)');
  assert.equal(progressRunEasing(0, 300, 2), 'steps(1)');
  // The band is 3 x as wide and moves a third of the percentage: the same travel in device pixels as a mover of the
  // track's width, so the same steps.
  for (const dpr of [1, 2, 3.25]) {
    for (const travel of [100, 61.8, 3.3]) {
      assert.equal(progressRunSteps(travel / PROGRESS_BAND_SPAN, 500 * PROGRESS_BAND_SPAN, dpr), progressRunSteps(travel, 500, dpr));
    }
  }
});

test('the thumb and the band stay within a quarter device pixel of the linear position, so of each other', async () => {
  const { progressRunSteps, PROGRESS_BAND_SPAN } = await import('../src/lib/progress-run.js');
  const thumbSize = 10; // --progress-thumb
  for (const dpr of [1, 2, 3.25]) {
    for (const track of [180, 412, 1337]) {
      for (const ratio of [0, 0.31, 0.9, 0.999]) {
        // Device pixels each element travels, and its steps (steps(n) = jump-end: floor(t x n) / n).
        const thumbTravel = (1 - ratio) * (track - thumbSize) * dpr;
        const bandTravel = (1 - ratio) * track * dpr;
        const thumbSteps = progressRunSteps((1 - ratio) * 100, track - thumbSize, dpr);
        const bandSteps = progressRunSteps(((1 - ratio) * 100) / PROGRESS_BAND_SPAN, track * PROGRESS_BAND_SPAN, dpr);
        let worst = 0;
        for (let i = 0; i <= 2000; i += 1) {
          const t = i / 2000;
          const thumbLag = thumbTravel * (t - Math.floor(t * thumbSteps) / thumbSteps);
          const bandLag = bandTravel * (t - Math.floor(t * bandSteps) / bandSteps);
          // Each lags the linear position by less than one step. A step is a quarter device pixel, up to 0.375 when
          // the whole run is only a device pixel or two (the step count is rounded).
          assert.ok(thumbLag >= 0 && thumbLag <= 0.375, `thumb lag ${thumbLag}`);
          assert.ok(bandLag >= 0 && bandLag <= 0.375, `band lag ${bandLag}`);
          worst = Math.max(worst, Math.abs(thumbLag - bandLag));
        }
        // So against the linear run the thumb and the band edge are never more than that apart: far below what is visible.
        assert.ok(worst <= 0.375, `dpr ${dpr}, track ${track}, ratio ${ratio}: ${worst}`);
      }
    }
  }
});

test('a size or devicePixelRatio change re-steps the running animations in place', async () => {
  const { progressRun } = await import('../src/lib/progress-run.js');
  const observers = [];
  const saved = { ResizeObserver: globalThis.ResizeObserver, devicePixelRatio: globalThis.devicePixelRatio };
  globalThis.ResizeObserver = class {
    constructor(callback) { this.callback = callback; this.observed = []; this.disconnected = false; observers.push(this); }
    observe(target, options) { this.observed.push({ target, options }); }
    disconnect() { this.disconnected = true; }
  };
  globalThis.devicePixelRatio = 2;
  try {
    const made = [];
    const element = (offsetWidth) => ({
      style: {},
      offsetWidth,
      animate(keyframes, timing) {
        const animation = { keyframes, timing, updates: [], cancelled: false, cancel() { this.cancelled = true; } };
        // What retime hands over: the new keyframes' easings (the positions and offsets stay the same).
        animation.effect = {
          setKeyframes: (next) => {
            assert.deepEqual(next.map((k) => [k.transform, k.offset]), keyframes.map((k) => [k.transform, k.offset]));
            animation.updates.push({ easing: next[0].easing });
          },
        };
        made.push(animation);
        return animation;
      },
    });
    const thumb = element(400);
    const band = element(1230);
    const node = { animate() {}, querySelector: (selector) => (selector === '.progress-thumb-mover' ? thumb : band) };
    const action = progressRun(node, { ratio: 0.5, remainingMs: 60000, key: 'a' });
    // thumb: 50% of 400 px x 2 = 400 device px; band: 16.667% of 1230 px x 2 = 410 device px.
    assert.equal(made[0].keyframes[0].easing, 'steps(1600)');
    assert.equal(made[1].keyframes[0].easing, 'steps(1640)');
    assert.equal(observers.length, 1);
    assert.equal(observers[0].observed[0].target, node);
    assert.deepEqual(observers[0].observed[0].options, { box: 'device-pixel-content-box' });
    // The observer's first report (same size) changes nothing.
    observers[0].callback();
    assert.deepEqual(made[0].updates, []);
    // Rotation: the bar is wider. Same animations (not restarted), new step counts.
    thumb.offsetWidth = 800;
    band.offsetWidth = 2430;
    observers[0].callback();
    assert.deepEqual(made[0].updates, [{ easing: 'steps(3200)' }]);
    assert.deepEqual(made[1].updates, [{ easing: 'steps(3240)' }]);
    assert.equal(made[0].cancelled, false);
    // Another screen: only devicePixelRatio changes.
    globalThis.devicePixelRatio = 3.25;
    observers[0].callback();
    assert.deepEqual(made[0].updates.at(-1), { easing: 'steps(5200)' });
    // The next run is measured with the current values.
    action.update({ ratio: 0.75, remainingMs: 30000, key: 'b' });
    assert.equal(made[2].keyframes[0].easing, 'steps(2600)');
    // Parked: nothing to re-step.
    action.update({ ratio: 0.75, remainingMs: null, key: 'parked' });
    observers[0].callback();
    assert.equal(made.length, 4);
    action.destroy();
    assert.equal(observers[0].disconnected, true);
  } finally {
    globalThis.ResizeObserver = saved.ResizeObserver;
    if (saved.devicePixelRatio === undefined) delete globalThis.devicePixelRatio;
    else globalThis.devicePixelRatio = saved.devicePixelRatio;
  }
});
