import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import {
  LOOP_MARQUEE_SPEED_PX_PER_S,
  isLoopOverflowing,
  loopDistancePx,
  loopDurationSeconds,
  loopMarqueeLayout,
} from '../src/lib/loop-marquee-geometry.js';
import { spectrogramDuration, spectrogramFormatText, spectrogramInfoText } from '../src/lib/spectrogram-info.js';

test('the loop marquee speed is the decided one and the gap is one full-width character (1em)', () => {
  assert.equal(LOOP_MARQUEE_SPEED_PX_PER_S, 20);
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(css, /\.loop-marquee-copy \{\s*margin-left: 1em;/);
  assert.doesNotMatch(css, /--loop-marquee-gap/);
});

test('content that fits (within 1 px) does not loop', () => {
  assert.equal(isLoopOverflowing(200, 200), false);
  assert.equal(isLoopOverflowing(200, 201), false);
  assert.equal(isLoopOverflowing(200, 201.5), true);
  assert.deepEqual(loopMarqueeLayout(200, 150), { overflowing: false, distancePx: 0, durationS: 0 });
  assert.equal(isLoopOverflowing(Number.NaN, 300), false);
  assert.equal(isLoopOverflowing(200, -1), false);
});

test('one loop moves the content plus the gap (one full-width character = the font size), at constant speed', () => {
  assert.equal(loopDistancePx(280, 14), 294);
  assert.equal(loopDurationSeconds(280, 20), 15);
  assert.deepEqual(loopMarqueeLayout(100, 580, false, 20), { overflowing: true, distancePx: 600, durationS: 30 });
  // A smaller font has a smaller gap.
  assert.equal(loopMarqueeLayout(100, 580, false, 12).distancePx, 592);
  // Longer content: a longer cycle at the same speed.
  const short = loopMarqueeLayout(100, 280, false, 14);
  const long = loopMarqueeLayout(100, 580, false, 14);
  assert.equal(short.distancePx / short.durationS, long.distancePx / long.durationS);
  assert.ok(long.durationS > short.durationS);
});

test('reduced motion never loops', () => {
  assert.deepEqual(loopMarqueeLayout(100, 900, true), { overflowing: false, distancePx: 0, durationS: 0 });
});

test('the spectrogram info text uses the Now Playing format string and shows no analysis rate', () => {
  assert.equal(
    spectrogramInfoText({ codec: 'flac', sourceSampleRateHz: 48000, bitDepth: 24, bitrateBps: 1_600_000, channels: 2, durationMs: 184_000 }),
    'FLAC．48 kHz．24 bit．1.6 Mbps · 2 ch · 3:04',
  );
  // Lossy: no bit depth.
  assert.equal(
    spectrogramInfoText({ codec: 'mp3', sourceSampleRateHz: 44100, bitDepth: null, bitrateBps: 320_000, channels: 2, durationMs: 61_000 }),
    'MP3．44.1 kHz．320 kbps · 2 ch · 1:01',
  );
  // DSD keeps its 1 bit and shows MHz, never the 352800 Hz analysis rate.
  const dsd = spectrogramInfoText({ codec: 'dsd64', sourceSampleRateHz: 2_822_400, bitDepth: 1, bitrateBps: null, channels: 2, durationMs: 250_000 });
  assert.equal(dsd, 'DSD64．2.8 MHz．1 bit · 2 ch · 4:10');
  assert.doesNotMatch(dsd, /Hz\b(?<!MHz)/);
});

test('an unknown format shows nothing instead of a dash', () => {
  assert.equal(spectrogramFormatText({ codec: null, sourceSampleRateHz: null, bitDepth: null, bitrateBps: null }), '');
  assert.equal(
    spectrogramInfoText({ codec: null, sourceSampleRateHz: null, bitDepth: null, bitrateBps: null, channels: 1, durationMs: 5000 }),
    '1 ch · 0:05',
  );
  assert.equal(spectrogramDuration(Number.NaN), '0:00');
});

// ---- The shared clock (loop-marquee-clock.js): every marquee moves together, 30 steps per second.

const clockModule = () => import('../src/lib/loop-marquee-clock.js');

test('the clock steps 30 times per second; each step is the speed / 30 and lands on exact step instants', async () => {
  const c = await clockModule();
  assert.equal(c.LOOP_MARQUEE_STEPS_PER_S, 30);
  assert.equal(c.LOOP_MARQUEE_STEP_PX, LOOP_MARQUEE_SPEED_PX_PER_S / 30);
  assert.equal(c.loopMarqueeStepAt(0), 0);
  assert.equal(c.loopMarqueeStepAt(33.33), 0);
  assert.equal(c.loopMarqueeStepAt(100), 3); // exactly on a boundary: integer arithmetic, no 2.9999
  assert.equal(c.loopMarqueeStepAt(1000), 30);
  assert.equal(c.loopMarqueeStepAt(Number.NaN), 0);
  assert.equal(c.loopMarqueeStepTimeMs(30), 1000);
  // A frame up to the wake lead before a boundary already shows the next step.
  assert.equal(c.loopMarqueeFrameStep(100 - c.LOOP_MARQUEE_WAKE_LEAD_MS), 3);
  assert.equal(c.loopMarqueeFrameStep(100 - c.LOOP_MARQUEE_WAKE_LEAD_MS - 0.01), 2);
  // The timer wakes the lead before the next boundary.
  assert.equal(c.loopMarqueeWakeDelayMs(0), 1000 / 30 - c.LOOP_MARQUEE_WAKE_LEAD_MS);
  assert.ok(Math.abs(c.loopMarqueeWakeDelayMs(90) - (100 - 4 - 90)) < 1e-9);
  // Inside the lead of a boundary: sleep until the lead before the one after it.
  assert.ok(Math.abs(c.loopMarqueeWakeDelayMs(97) - ((1000 * 4) / 30 - 4 - 97)) < 1e-9);
  // After writing a step, the next wake-up is for the step after it, even when the frame ran late (no skipped step),
  // and at once when that step is already due.
  assert.ok(Math.abs(c.loopMarqueeWakeDelayMs(70, 2) - (100 - 4 - 70)) < 1e-9);
  assert.equal(c.loopMarqueeWakeDelayMs(150, 2), 0);
  for (let now = 0; now < 2000; now += 0.7) {
    const delay = c.loopMarqueeWakeDelayMs(now);
    assert.ok(delay >= 0 && delay <= 1000 / 30, `${now}: ${delay}`);
    // Waking after the delay (a real wake-up is never earlier than asked), the frame belongs to the next step.
    assert.equal(c.loopMarqueeFrameStep(now + delay + 1e-6), c.loopMarqueeFrameStep(now) + 1);
  }
});

test('the offset is the exact linear position for the step time and wraps seamlessly, without drift', async () => {
  const c = await clockModule();
  assert.equal(c.loopMarqueeOffsetPx(0, 300), 0);
  assert.equal(c.loopMarqueeOffsetPx(3, 300), 2);
  // One loop of 300 px at 20 px/s is 15 s = 450 steps: back at 0, then the same positions again.
  assert.equal(c.loopMarqueeOffsetPx(450, 300), 0);
  assert.equal(c.loopMarqueeOffsetPx(453, 300), 2);
  // After an hour of steps the position is still the exact one (no accumulated error).
  const steps = 30 * 3600 + 7;
  assert.ok(Math.abs(c.loopMarqueeOffsetPx(steps, 294) - (((steps * 20) / 30) % 294)) < 1e-6);
  // Non-integer distances (measured widths) wrap too.
  for (let s = 0; s < 2000; s += 1) {
    const offset = c.loopMarqueeOffsetPx(s, 123.45);
    assert.ok(offset >= 0 && offset < 123.45);
  }
  assert.equal(c.loopMarqueeOffsetPx(10, 0), 0);
  assert.equal(c.loopMarqueeOffsetPx(-5, 100), 0);
  assert.equal(c.loopMarqueeTransform(0), 'translateX(0px)');
  assert.equal(c.loopMarqueeTransform(2 / 3), 'translateX(-0.667px)');
  assert.equal(c.loopMarqueeTransform(Number.NaN), 'translateX(0px)');
});

test('a step moves only rendered overflowing marquees, and none while the page is hidden', async () => {
  const c = await clockModule();
  const a = { visible: true, distancePx: 100 };
  const b = { visible: false, distancePx: 100 };
  const fit = { visible: true, distancePx: 0 };
  assert.deepEqual(c.loopMarqueesToMove(true, [a, b, fit]), [a]);
  assert.deepEqual(c.loopMarqueesToMove(false, [a, b, fit]), []);
  assert.equal(c.loopMarqueeClockRuns(true, [b, fit]), false);
  assert.equal(c.loopMarqueeClockRuns(true, []), false);
  assert.equal(c.loopMarqueeClockRuns(true, [a]), true);
});

function fakeEnv() {
  const env = { time: 0, timers: new Map(), frames: new Map(), nextId: 1, listeners: new Map(), observers: [] };
  env.document = {
    visibilityState: 'visible',
    addEventListener: (type, listener) => env.listeners.set(type, listener),
    removeEventListener: (type, listener) => {
      if (env.listeners.get(type) === listener) env.listeners.delete(type);
    },
  };
  env.IntersectionObserver = class {
    constructor(callback) {
      this.callback = callback;
      this.targets = new Set();
      env.observers.push(this);
    }
    observe(target) { this.targets.add(target); }
    unobserve(target) { this.targets.delete(target); }
    disconnect() { this.targets.clear(); this.disconnected = true; }
  };
  env.now = () => env.time;
  env.setTimeout = (callback, delay) => {
    const id = env.nextId++;
    env.timers.set(id, { callback, at: env.time + delay });
    return id;
  };
  env.clearTimeout = (id) => env.timers.delete(id);
  env.requestAnimationFrame = (callback) => {
    const id = env.nextId++;
    env.frames.set(id, callback);
    return id;
  };
  env.cancelAnimationFrame = (id) => env.frames.delete(id);
  env.report = (target, isIntersecting) => env.observers.at(-1).callback([{ target, isIntersecting }]);
  // Run the pending timer at its time, then the frame it requested `frameDelay` ms later.
  env.step = (frameDelay = 2) => {
    const [[id, timer]] = [...env.timers];
    env.timers.delete(id);
    env.time = timer.at;
    timer.callback();
    const [[frameId, frame]] = [...env.frames];
    env.frames.delete(frameId);
    env.time += frameDelay;
    frame(env.time);
  };
  env.setVisibility = (state) => {
    env.document.visibilityState = state;
    env.listeners.get('visibilitychange')?.();
  };
  return env;
}

const fakeTrack = () => ({ style: { transform: '' } });

test('the clock holds no timer or frame while nothing visible moves, and wakes by itself on events', async () => {
  const { createLoopMarqueeClock } = await clockModule();
  const env = fakeEnv();
  const clock = createLoopMarqueeClock(env);
  assert.deepEqual(clock.pending(), { timer: false, frame: false });
  assert.equal(env.listeners.size, 0, 'no listener without a marquee');
  const clip = {};
  const track = fakeTrack();
  clock.set(clip, track, 300);
  // Overflowing but not yet reported as rendered: nothing scheduled.
  assert.equal(track.style.transform, 'translateX(0px)');
  assert.equal(env.timers.size + env.frames.size, 0);
  env.report(clip, true);
  assert.equal(env.timers.size, 1);
  // Not rendered (e.g. the workspace under Now Playing has content-visibility: hidden): back to sleep.
  env.report(clip, false);
  assert.equal(env.timers.size + env.frames.size, 0);
  env.report(clip, true);
  assert.equal(env.timers.size, 1);
  // Page hidden: nothing pending; visible again: one timer again.
  env.setVisibility('hidden');
  assert.equal(env.timers.size + env.frames.size, 0);
  env.setVisibility('visible');
  assert.equal(env.timers.size, 1);
  // Hidden while a frame is requested: the frame is cancelled too.
  const [[timerId, timer]] = [...env.timers];
  env.timers.delete(timerId);
  env.time = timer.at;
  timer.callback();
  assert.equal(env.frames.size, 1);
  env.setVisibility('hidden');
  assert.equal(env.timers.size + env.frames.size, 0);
  env.setVisibility('visible');
  // The last marquee goes away (fits again / destroyed): no timer, no listener, observer disconnected.
  clock.remove(clip);
  assert.equal(track.style.transform, '');
  assert.equal(env.timers.size + env.frames.size, 0);
  assert.equal(env.listeners.size, 0);
  assert.equal(env.observers.at(-1).disconnected, true);
});

test('one frame per step moves every rendered marquee to its exact position for that step', async () => {
  const c = await clockModule();
  const env = fakeEnv();
  const clock = c.createLoopMarqueeClock(env);
  const [clipA, clipB, clipC] = [{}, {}, {}];
  const [trackA, trackB, trackC] = [fakeTrack(), fakeTrack(), fakeTrack()];
  clock.set(clipA, trackA, 300);
  env.time = 50; // B starts later: its own loop starts at 0 then, on the same step instants as A.
  clock.set(clipB, trackB, 120);
  clock.set(clipC, trackC, 200);
  env.report(clipA, true);
  env.report(clipB, true);
  // C is never reported as rendered: it is never written.
  const startA = c.loopMarqueeFrameStep(0);
  const startB = c.loopMarqueeFrameStep(50);
  let previous = null;
  for (let i = 0; i < 100; i += 1) {
    env.step();
    const step = c.loopMarqueeFrameStep(env.time);
    // One frame per step, no step skipped.
    if (previous !== null) assert.equal(step, previous + 1);
    previous = step;
    assert.equal(trackA.style.transform, c.loopMarqueeTransform(c.loopMarqueeOffsetPx(step - startA, 300)));
    assert.equal(trackB.style.transform, c.loopMarqueeTransform(c.loopMarqueeOffsetPx(step - startB, 120)));
    assert.equal(trackC.style.transform, 'translateX(0px)');
    // The frame belongs to its step: no earlier than the wake-up lead before the boundary.
    assert.ok(env.time >= c.loopMarqueeStepTimeMs(step) - c.LOOP_MARQUEE_WAKE_LEAD_MS);
    assert.equal(env.timers.size, 1);
    assert.equal(env.frames.size, 0);
  }
  // n steps on, A has moved n x 20/30 px.
  const moved = previous - startA;
  assert.equal(trackA.style.transform, c.loopMarqueeTransform((moved * 20) / 30));
  // A changed distance (new text) restarts that marquee's loop from its beginning.
  clock.set(clipB, trackB, 150);
  assert.equal(trackB.style.transform, 'translateX(0px)');
  env.step();
  assert.equal(trackB.style.transform, 'translateX(-0.667px)');
  clock.remove(clipA);
  clock.remove(clipB);
  clock.remove(clipC);
  assert.equal(env.timers.size + env.frames.size, 0);
});
