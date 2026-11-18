import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  PROGRESS_BAND_SPAN,
  PROGRESS_STEPS_PER_DEVICE_PIXEL,
  progressRun,
  progressRunEasing,
  progressRunKeyframes,
  progressRunSegments,
  progressRunSteps,
} from '../src/lib/progress-run.js';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

test('the progress bar runs stepped compositor animations whose steps come from the track, measured only on start and resize', () => {
  const progress = read('src/lib/PlaybackProgress.svelte');
  const run = read('src/lib/progress-run.js');
  // One stepped compositor animation per run and element: every part of the run carries its own steps(n) keyframe
  // easing (progressRunEasing, from that part's ratio change across the track), set when the animation is created;
  // the effect easing is left at its default so time maps straight onto the keyframes. Never linear, no per-frame JS
  // and no timers.
  assert.match(run, /return `steps\(\$\{progressRunSteps\(ratioChange, trackWidthPx, devicePixelRatio\)\}\)`/);
  assert.match(run, /easing: progressRunEasing\(segment\.to - segment\.from, trackWidthPx, devicePixelRatio\)/);
  assert.match(run, /element\.animate\(keyframes, \{ duration, fill: 'forwards' \}\)/);
  assert.doesNotMatch(progress + run, /'linear'/);
  assert.doesNotMatch(run, /requestAnimationFrame|setInterval|setTimeout/);
  // The thumb and the band share one measurement: the track's width, read once per run start or size change. Never
  // an element's own width (that gave the thumb and the band different step counts and different step instants).
  assert.match(run, /node\.querySelector\('\.progress-track'\)/);
  assert.doesNotMatch(run, /element\.offsetWidth/);
  assert.match(run, /const trackWidthPx = trackWidth\(\);\s*if \(thumb\) start\(thumb, 'thumb', next\.remainingMs, trackWidthPx\);\s*if \(band\) start\(band, 'band', next\.remainingMs, trackWidthPx\);/);
  // Re-measured only when the bar's device pixel size changes, and the same code runs everywhere.
  assert.match(run, /new ResizeObserver\(retime\)/);
  assert.match(run, /box: 'device-pixel-content-box'/);
  assert.doesNotMatch(progress + run, /userAgent|isAndroid|isWindows|platform/i);
  // Only transform is animated: no custom property, width, left or gradient stops.
  assert.match(run, /transform: progressTransforms\(segment\.from\)\[part\]/);
  assert.doesNotMatch(run, /\bleft\b\s*:|\bwidth\b\s*:|--progress/);
});

test('the step count is half a device pixel of the track per step, at least one', () => {
  assert.equal(PROGRESS_STEPS_PER_DEVICE_PIXEL, 2);
  // travel in device px = |ratio change| x track width x dpr; 2 steps per device pixel.
  assert.equal(progressRunSteps(1, 300, 1), 600);
  assert.equal(progressRunSteps(1, 300, 2), 1200);
  assert.equal(progressRunSteps(1, 300, 3.25), 1950);
  assert.equal(progressRunSteps(0.5, 300, 3.25), 975);
  assert.equal(progressRunSteps(0.25, 333, 1), 167); // 83.25 device px x 2 = 166.5
  assert.equal(progressRunSteps(0.375, 411, 2), 617); // 308.25 x 2 = 616.5
  assert.equal(progressRunSteps(0.125, 411, 3.25), 334); // 166.97 x 2 = 333.9
  // The phone case that was measured: a 712.5 CSS px track at dpr 3.25, a whole run = 4631 device px.
  assert.equal(progressRunSteps(1, 712.5, 3.25), 4631);
  // The direction does not matter.
  assert.equal(progressRunSteps(-0.5, 300, 2), 600);
  // A tiny or unmeasurable travel is still one step.
  for (const dpr of [1, 2, 3.25]) {
    assert.equal(progressRunSteps(0, 300, dpr), 1);
    assert.equal(progressRunSteps(0.00001, 300, dpr), 1);
    assert.equal(progressRunSteps(1, 0, dpr), 1);
  }
  assert.equal(progressRunSteps(1, undefined, 2), 1);
  assert.equal(progressRunSteps(Number.NaN, 300, 2), 1);
  // A missing or broken devicePixelRatio counts as 1.
  assert.equal(progressRunSteps(1, 300, undefined), 600);
  assert.equal(progressRunSteps(1, 300, 0), 600);
  assert.equal(progressRunEasing(1, 300, 2), 'steps(1200)');
  assert.equal(progressRunEasing(0, 300, 2), 'steps(1)');
});

test('the thumb and the band get identical easings and offsets for every run, one part or two', () => {
  const runs = [
    progressRunSegments(0, 200_000, null),
    progressRunSegments(0.31, 120_000, null),
    progressRunSegments(0.5, 60_000, { ratio: 0.505, ms: 750 }),
    progressRunSegments(0.9, 9_000, { ratio: 0.901, ms: 750 }),
  ];
  for (const segments of runs) {
    for (const dpr of [1, 2, 3.25]) {
      for (const track of [180, 412, 712.5, 1337]) {
        const thumb = progressRunKeyframes(segments, 'thumb', track, dpr);
        const band = progressRunKeyframes(segments, 'band', track, dpr);
        assert.deepEqual(band.map((k) => [k.easing, k.offset]), thumb.map((k) => [k.easing, k.offset]));
        // Each part's n is its ratio change across the track at 2 steps per device pixel.
        segments.forEach((segment, i) => {
          assert.equal(thumb[i].easing, `steps(${Math.max(1, Math.round((segment.to - segment.from) * track * dpr * 2))})`);
        });
        // The transforms stay each element's own: the band moves a third of the percentage.
        assert.equal(band[0].transform, `translateX(${Number(((segments[0].from * 100) / PROGRESS_BAND_SPAN).toFixed(5))}%)`);
        assert.equal(thumb[0].transform, `translateX(${Number((segments[0].from * 100).toFixed(5))}%)`);
      }
    }
  }
});

test('the thumb and the band step at the same instants and stay within a step of the linear position', () => {
  const thumbSize = 10; // --progress-thumb
  for (const dpr of [1, 2, 3.25]) {
    for (const track of [180, 412, 1337]) {
      for (const ratio of [0, 0.31, 0.9, 0.999]) {
        const [segment] = progressRunSegments(ratio, 10_000, null);
        const n = Number(/steps\((\d+)\)/.exec(progressRunKeyframes([segment], 'thumb', track, dpr)[0].easing)[1]);
        const bandN = Number(/steps\((\d+)\)/.exec(progressRunKeyframes([segment], 'band', track, dpr)[0].easing)[1]);
        // Same n, same duration and start: steps(n) = jump-end changes at t = k / n for both, so every step moves
        // both in the same frame.
        assert.equal(bandN, n);
        // Device pixels each element travels: the band's glow the track, the thumb a little less (track - thumb).
        const bandTravel = (1 - ratio) * track * dpr;
        const thumbTravel = (1 - ratio) * (track - thumbSize) * dpr;
        for (let i = 0; i <= 2000; i += 1) {
          const t = i / 2000;
          const stepped = Math.floor(t * n) / n;
          const bandLag = bandTravel * (t - stepped);
          const thumbLag = thumbTravel * (t - stepped);
          // Less than one step behind: half a device pixel, up to 0.75 when the whole run is only a device pixel or
          // so long (n is rounded); the thumb's steps are a little shorter.
          assert.ok(bandLag >= 0 && bandLag <= 0.75, `band lag ${bandLag}`);
          assert.ok(thumbLag >= 0 && thumbLag <= bandLag + 1e-12, `thumb lag ${thumbLag}`);
        }
      }
    }
  }
});

test('a size or devicePixelRatio change re-steps both running animations in place, together', () => {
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
    const thumb = element(390);
    const band = element(1200);
    const track = { offsetWidth: 400 };
    const elements = { '.progress-thumb-mover': thumb, '.progress-band': band, '.progress-track': track };
    const node = { animate() {}, querySelector: (selector) => elements[selector] ?? null };
    const action = progressRun(node, { ratio: 0.5, remainingMs: 60000, key: 'a' });
    // Both from the track: 0.5 of 400 px x 2 = 400 device px -> 800 steps.
    assert.equal(made[0].keyframes[0].easing, 'steps(800)');
    assert.equal(made[1].keyframes[0].easing, 'steps(800)');
    assert.equal(made[0].timing.duration, made[1].timing.duration);
    assert.equal(observers.length, 1);
    assert.equal(observers[0].observed[0].target, node);
    assert.deepEqual(observers[0].observed[0].options, { box: 'device-pixel-content-box' });
    // The observer's first report (same size) changes nothing.
    observers[0].callback();
    assert.deepEqual(made[0].updates, []);
    assert.deepEqual(made[1].updates, []);
    // Rotation: the bar is wider. Same animations (not restarted), the same new step count for both.
    track.offsetWidth = 800;
    observers[0].callback();
    assert.deepEqual(made[0].updates, [{ easing: 'steps(1600)' }]);
    assert.deepEqual(made[1].updates, [{ easing: 'steps(1600)' }]);
    assert.equal(made[0].cancelled, false);
    // Another screen: only devicePixelRatio changes.
    globalThis.devicePixelRatio = 3.25;
    observers[0].callback();
    assert.deepEqual(made[0].updates.at(-1), { easing: 'steps(2600)' });
    assert.deepEqual(made[1].updates.at(-1), { easing: 'steps(2600)' });
    // The next run is measured with the current values.
    action.update({ ratio: 0.75, remainingMs: 30000, key: 'b' });
    assert.equal(made[2].keyframes[0].easing, 'steps(1300)');
    assert.equal(made[3].keyframes[0].easing, 'steps(1300)');
    // Parked: nothing to re-step.
    action.update({ ratio: 0.75, remainingMs: null, key: 'parked' });
    track.offsetWidth = 500;
    observers[0].callback();
    assert.equal(made.length, 4);
    assert.deepEqual(made[2].updates, []);
    action.destroy();
    assert.equal(observers[0].disconnected, true);
  } finally {
    globalThis.ResizeObserver = saved.ResizeObserver;
    if (saved.devicePixelRatio === undefined) delete globalThis.devicePixelRatio;
    else globalThis.devicePixelRatio = saved.devicePixelRatio;
  }
});

test('without a measurable track the run still has one step, never zero and never linear', () => {
  const made = [];
  const element = () => ({ style: {}, animate(keyframes, timing) { const a = { keyframes, timing, cancel() {} }; made.push(a); return a; } });
  const thumb = element();
  const band = element();
  const node = { animate() {}, querySelector: (selector) => ({ '.progress-thumb-mover': thumb, '.progress-band': band })[selector] ?? null };
  const action = progressRun(node, { ratio: 0.25, remainingMs: 7500, key: 'a' });
  assert.equal(made.length, 2);
  assert.equal(made[0].keyframes[0].easing, 'steps(1)');
  assert.equal(made[1].keyframes[0].easing, 'steps(1)');
  action.destroy();
});
