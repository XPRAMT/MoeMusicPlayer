import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');

// The progress bar's step rules are in tests/progress-run-steps.test.mjs.
test('the marquees move on one shared 30 steps per second clock', () => {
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
