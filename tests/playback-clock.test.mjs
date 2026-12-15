import assert from 'node:assert/strict';
import test from 'node:test';
import {
  CONVERGE_MS,
  IGNORE_DEVIATION_MS,
  JUMP_DEVIATION_MS,
  MAX_CONVERGE_RATE,
  MIN_CONVERGE_RATE,
  convergencePlan,
  correctPlaybackClock,
  estimatePlaybackPosition,
  msUntilPlaybackPosition,
  nextCuePosition,
  playbackClockPastEnd,
  playbackClockRunning,
  playbackProgressRun,
} from '../src/lib/playback-clock.ts';
import { progressRunSegments } from '../src/lib/progress-run.js';
import { playbackSeekDisplayPosition } from '../src/lib/playback-scrubber.ts';

const sample = (positionMs, playing = true, trackId = 'a', durationMs = 10_000) => ({ trackId, positionMs, playing, durationMs });
const close = (actual, expected, epsilon = 1e-6) => Math.abs(actual - expected) < epsilon;

/** The clock's speed between `from` and `to` (shown ms per wall ms), checked every millisecond. */
function speeds(clock, from, to) {
  const list = [];
  for (let t = from; t < to; t += 1) list.push(estimatePlaybackPosition(clock, t + 1) - estimatePlaybackPosition(clock, t));
  return list;
}

test('the rules: ignored below 30 ms, jumps beyond 1 s, rates 1/3 to 3', () => {
  assert.equal(IGNORE_DEVIATION_MS, 30);
  assert.equal(JUMP_DEVIATION_MS, 1000);
  assert.equal(CONVERGE_MS, 750);
  assert.equal(MIN_CONVERGE_RATE, 1 / 3);
  assert.equal(MAX_CONVERGE_RATE, 3);
});

test('a playing clock advances at rate 1 and a paused one stays put', () => {
  const playing = correctPlaybackClock(null, sample(1000), 0);
  assert.equal(estimatePlaybackPosition(playing, 500), 1500);
  const paused = correctPlaybackClock(null, sample(1000, false), 0);
  assert.equal(estimatePlaybackPosition(paused, 5000), 1000);
  assert.equal(estimatePlaybackPosition(null, 100), 0);
});

test('the estimate stays between 0 and the track length', () => {
  const clock = correctPlaybackClock(null, sample(9_900), 0);
  assert.equal(estimatePlaybackPosition(clock, 1000), 10_000);
  assert.equal(playbackClockPastEnd(clock, 1000), true);
  assert.equal(playbackClockPastEnd(clock, 50), false);
  assert.equal(estimatePlaybackPosition(correctPlaybackClock(null, sample(-50), 0), 0), 0);
  const unknown = correctPlaybackClock(null, sample(1000, true, 'a', null), 0);
  assert.equal(estimatePlaybackPosition(unknown, 1000), 2000);
  assert.equal(playbackClockPastEnd(unknown, 1e9), false);
});

test('a deviation under 30 ms is ignored', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  assert.equal(correctPlaybackClock(clock, sample(1520), 500), clock);
  assert.equal(correctPlaybackClock(clock, sample(1480), 500), clock);
});

test('convergencePlan: rate 1 + deviation / CONVERGE_MS within [1/3, 3], long enough to absorb all of it', () => {
  for (const deviation of [30, -30, 100, -100, 250, -250, 500, -500, 1000, -1000, 1500, 2000, -2000, 5000]) {
    const { rate, ms } = convergencePlan(deviation);
    assert.ok(rate >= MIN_CONVERGE_RATE && rate <= MAX_CONVERGE_RATE, `rate ${rate} for ${deviation}`);
    assert.ok(ms >= CONVERGE_MS - 1e-9, `at least CONVERGE_MS for ${deviation}`);
    assert.ok(close((rate - 1) * ms, deviation), `absorbs exactly ${deviation}: ${(rate - 1) * ms}`);
  }
  assert.deepEqual(convergencePlan(150), { rate: 1.2, ms: CONVERGE_MS });
  assert.ok(close(convergencePlan(1000).rate, 1 + 1000 / 750));
  assert.equal(convergencePlan(1000).ms, CONVERGE_MS);
  // Ahead of the real position by 1 s: never a negative or zero rate, 1/3 for 1000 / (1 - 1/3) = 1500 ms.
  assert.equal(convergencePlan(-1000).rate, 1 / 3);
  assert.ok(close(convergencePlan(-1000).ms, 1500));
  assert.ok(close(convergencePlan(-500).ms, 750), 'exactly at the lower limit');
  // Clamped at the top: 3 for deviation / 2.
  assert.equal(convergencePlan(3000).rate, 3);
  assert.ok(close(convergencePlan(3000).ms, 1500));
});

test('a 30–1000 ms deviation converges smoothly and lands on the real position', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  for (const deviation of [100, 250, 600, 1000]) {
    const behind = correctPlaybackClock(clock, sample(1500 + deviation), 500); // the clock is behind the shell
    assert.equal(estimatePlaybackPosition(behind, 500), 1500, 'no jump at the correction');
    assert.equal(behind.jumpId, clock.jumpId);
    assert.ok(close(estimatePlaybackPosition(behind, 500 + CONVERGE_MS), 1500 + deviation + CONVERGE_MS));
    assert.ok(close(estimatePlaybackPosition(behind, 2000 + CONVERGE_MS), 3000 + deviation + CONVERGE_MS), 'rate 1 afterwards');
    assert.ok(Math.max(...speeds(behind, 500, 2000)) <= MAX_CONVERGE_RATE + 1e-9);
  }
});

test('ahead of the real position the clock slows to at least 1/3, never stops and never moves back', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  for (const deviation of [-100, -500, -800, -1000]) {
    const ahead = correctPlaybackClock(clock, sample(1500 + deviation), 500);
    assert.equal(estimatePlaybackPosition(ahead, 500), 1500);
    assert.equal(ahead.jumpId, clock.jumpId);
    const { ms } = convergencePlan(deviation);
    for (const speed of speeds(ahead, 500, 500 + ms + 500)) {
      assert.ok(speed >= MIN_CONVERGE_RATE - 1e-9, `speed ${speed} at deviation ${deviation}`);
    }
    // At the end of the correction it is exactly on the real position, then at rate 1.
    assert.ok(close(estimatePlaybackPosition(ahead, 500 + ms), 1500 + deviation + ms), `${deviation}`);
  }
  const far = correctPlaybackClock(clock, sample(500), 500);
  assert.equal(far.rate, 1 / 3);
  assert.ok(close(far.convergeUntil - 500, 1500));
});

test('the 1000 ms threshold: up to 1 s either way converges, beyond it jumps', () => {
  const clock = correctPlaybackClock(null, sample(3000), 0); // estimate 3500 at 500
  for (const [position, jumps] of [[4500, false], [4501, true], [2500, false], [2499, true], [7000, true], [100, true]]) {
    const next = correctPlaybackClock(clock, sample(position), 500);
    assert.equal(next.jumpId, clock.jumpId + (jumps ? 1 : 0), `${position}`);
    assert.equal(estimatePlaybackPosition(next, 500), jumps ? position : 3500, `${position}`);
  }
});

test('a repeat back to the start, a new track and force (the app\'s own seek or track change) jump', () => {
  const clock = correctPlaybackClock(null, sample(9_800), 0);
  const repeated = correctPlaybackClock(clock, sample(100), 500);
  assert.equal(repeated.jumpId, clock.jumpId + 1);
  assert.equal(estimatePlaybackPosition(repeated, 500), 100);
  const other = correctPlaybackClock(clock, sample(9_900, true, 'b'), 100);
  assert.equal(other.jumpId, clock.jumpId + 1);
  assert.equal(estimatePlaybackPosition(other, 100), 9_900);
  // A forced sample jumps even when it is close; also while paused.
  const forced = correctPlaybackClock(clock, sample(9_500), 100, { force: true });
  assert.equal(forced.jumpId, clock.jumpId + 1);
  assert.equal(estimatePlaybackPosition(forced, 100), 9_500);
  const paused = correctPlaybackClock(clock, sample(9_850, false), 100);
  const forcedPaused = correctPlaybackClock(paused, sample(9_200, false), 200, { force: true });
  assert.equal(estimatePlaybackPosition(forcedPaused, 1000), 9_200);
});

test('a new duration does not jump', () => {
  const clock = correctPlaybackClock(null, sample(1000, true, 'a', null), 0);
  const known = correctPlaybackClock(clock, sample(1500, true, 'a', 20_000), 500);
  assert.equal(known.jumpId, clock.jumpId);
  assert.equal(known.durationMs, 20_000);
  assert.equal(estimatePlaybackPosition(known, 1000), 2000);
});

test('not playing holds the shown estimate; up to 1 s off changes nothing, more jumps', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  // Paused at 500: the backend says 1300, the clock shows 1500 and stays there (no step back to 1300).
  const paused = correctPlaybackClock(clock, sample(1300, false), 500);
  assert.equal(paused.playing, false);
  assert.equal(paused.jumpId, clock.jumpId);
  assert.equal(playbackClockRunning(paused), false);
  assert.equal(estimatePlaybackPosition(paused, 500), 1500);
  assert.equal(estimatePlaybackPosition(paused, 9000), 1500);
  assert.equal(msUntilPlaybackPosition(paused, 600, 2000), null);
  // Paused samples within 1 s: the same object (nothing reruns), whatever they say.
  for (const position of [1300, 1500, 2400, 600, 500]) assert.equal(correctPlaybackClock(paused, sample(position, false), 1000), paused);
  // Paused and seeked elsewhere by more than 1 s (an external seek): jumps, still paused.
  const seeked = correctPlaybackClock(paused, sample(4000, false), 1500);
  assert.equal(seeked.jumpId, paused.jumpId + 1);
  assert.equal(seeked.playing, false);
  assert.equal(estimatePlaybackPosition(seeked, 3000), 4000);
  assert.equal(correctPlaybackClock(paused, sample(400, false), 1500).jumpId, paused.jumpId + 1);
  // Pausing with a sample more than 1 s away jumps too (e.g. a stop that went back to 0).
  const stopped = correctPlaybackClock(clock, sample(0, false), 2000);
  assert.equal(stopped.jumpId, clock.jumpId + 1);
  assert.equal(estimatePlaybackPosition(stopped, 2500), 0);
});

test('playing again starts from the held position and absorbs the resuming sample at once', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  const paused = correctPlaybackClock(clock, sample(1300, false), 500); // held at 1500
  // The resuming sample says 1300: 200 ms behind the held 1500, slowed at once from 1500 (never back to 1300).
  const resumed = correctPlaybackClock(paused, sample(1300), 3000);
  assert.equal(resumed.playing, true);
  assert.equal(resumed.jumpId, paused.jumpId);
  assert.equal(resumed.convergeId, paused.convergeId + 1);
  assert.ok(close(resumed.rate, 1 - 200 / CONVERGE_MS));
  assert.equal(estimatePlaybackPosition(resumed, 3000), 1500);
  assert.ok(close(estimatePlaybackPosition(resumed, 3000 + CONVERGE_MS), 1300 + CONVERGE_MS), 'on the real position after the correction');
  for (const speed of speeds(resumed, 3000, 4000)) assert.ok(speed >= MIN_CONVERGE_RATE - 1e-9);
  // Ahead of the held position: faster at once.
  const behind = correctPlaybackClock(paused, sample(2100), 3000);
  assert.ok(close(behind.rate, 1 + 600 / CONVERGE_MS));
  assert.equal(estimatePlaybackPosition(behind, 3000), 1500);
  // A negligible deviation: rate 1 from the held position, no correction.
  const plain = correctPlaybackClock(paused, sample(1510), 3000);
  assert.equal(plain.rate, 1);
  assert.equal(plain.convergeId, paused.convergeId);
  assert.equal(estimatePlaybackPosition(plain, 3500), 2000);
  // Playing again more than 1 s away from the held position jumps.
  const far = correctPlaybackClock(paused, sample(3000), 3000);
  assert.equal(far.jumpId, paused.jumpId + 1);
  assert.equal(estimatePlaybackPosition(far, 3000), 3000);
});

test('a stalled backend (playing, position standing still) runs the clock at 1/3, then jumps once over 1 s', () => {
  // The backend says "playing" while the position is stuck at 1000 (e.g. a remote stream waiting for data).
  let clock = correctPlaybackClock(null, sample(1000), 0);
  const first = clock.jumpId;
  let last = -Infinity;
  let at = 400;
  for (; at <= 5000; at += 400) {
    const before = estimatePlaybackPosition(clock, at);
    clock = correctPlaybackClock(clock, sample(1000), at);
    if (before - 1000 > JUMP_DEVIATION_MS) break;
    assert.equal(clock.jumpId, first, `no jump at ${at} (${before - 1000} ahead)`);
    assert.ok(clock.rate >= MIN_CONVERGE_RATE - 1e-12 && clock.rate < 1, `slower, never stopped, at ${at}: ${clock.rate}`);
    assert.equal(playbackClockRunning(clock), true);
    for (let t = at; t < at + 400; t += 1) {
      const shown = estimatePlaybackPosition(clock, t);
      assert.ok(shown >= last - 1e-9, `moved back at ${t}`);
      if (t > at) assert.ok(shown - last >= MIN_CONVERGE_RATE - 1e-9, `slower than 1/3 at ${t}`);
      last = shown;
    }
  }
  // 1400, 1586.7, 1720, 1853.3, 1986.7, then 2120 at 2400: more than 1 s ahead of 1000, so it jumps back.
  assert.equal(at, 2400);
  assert.equal(clock.jumpId, first + 1);
  assert.equal(estimatePlaybackPosition(clock, 2400), 1000);
  // Moving again close by: corrected smoothly from where it is.
  const moving = correctPlaybackClock(clock, sample(1700), 2900);
  assert.equal(moving.jumpId, clock.jumpId);
  assert.equal(estimatePlaybackPosition(moving, 2900), 1500);
});

test('only a jump bumps jumpId; a smooth correction bumps convergeId instead', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  const smooth = correctPlaybackClock(clock, sample(1600), 500);
  assert.equal(smooth.jumpId, clock.jumpId);
  assert.equal(smooth.convergeId, clock.convergeId + 1);
  assert.equal(correctPlaybackClock(clock, sample(5000), 500).jumpId, clock.jumpId + 1);
  assert.equal(correctPlaybackClock(clock, sample(1500, false), 500).jumpId, clock.jumpId, 'a pause is not a jump');
});

test('msUntilPlaybackPosition wakes at the target, including during convergence', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  assert.equal(msUntilPlaybackPosition(clock, 0, 3000), 2000);
  assert.equal(msUntilPlaybackPosition(clock, 0, 500), 0);
  assert.equal(msUntilPlaybackPosition(correctPlaybackClock(null, sample(1000, false), 0), 0, 3000), null);
  for (const position of [1600, 2400, 600]) {
    const converging = correctPlaybackClock(clock, sample(position), 500);
    for (const target of [1600, 2400, 4000]) {
      const wait = msUntilPlaybackPosition(converging, 500, target);
      assert.ok(close(estimatePlaybackPosition(converging, 500 + wait), target), `target ${target} from ${position}`);
    }
  }
});

test('a drag draft still wins over the estimate', () => {
  const clock = correctPlaybackClock(null, sample(1000), 0);
  assert.equal(playbackSeekDisplayPosition(estimatePlaybackPosition(clock, 500), 10_000, 7000), 7000);
  assert.equal(playbackSeekDisplayPosition(estimatePlaybackPosition(clock, 500), 10_000, null), 1500);
});

test('nextCuePosition finds the next line start after the offset', () => {
  assert.equal(nextCuePosition([0, 1000, 2000], 0, 1000), 2000);
  assert.equal(nextCuePosition([0, 1000, 2000], 200, 500), 800);
  assert.equal(nextCuePosition([0, 1000], 0, 1500), null);
});

test('playbackProgressRun runs to the end only while playing', () => {
  const clock = correctPlaybackClock(null, sample(2500), 0);
  assert.deepEqual(playbackProgressRun(clock, 0), { ratio: 0.25, remainingMs: 7500, via: null });
  assert.deepEqual(playbackProgressRun(correctPlaybackClock(null, sample(2500, false), 0), 0), { ratio: 0.25, remainingMs: null, via: null });
  assert.deepEqual(playbackProgressRun(correctPlaybackClock(null, sample(2500, true, 'a', null), 0), 0), { ratio: 0, remainingMs: null, via: null });
});

test('buffering samples (not playing) hold the clock, and playing again starts from there', () => {
  // Buffering samples are not "playing" (App: isPlaying && state === 'playing') and come every 100 ms.
  let clock = correctPlaybackClock(null, sample(1000), 0);
  clock = correctPlaybackClock(clock, sample(1450, false), 500);
  const held = clock;
  for (let at = 600; at <= 1200; at += 100) {
    clock = correctPlaybackClock(clock, sample(1450, false), at);
    assert.equal(clock, held);
    assert.equal(estimatePlaybackPosition(clock, at), 1500);
  }
  clock = correctPlaybackClock(clock, sample(1450), 1300);
  assert.equal(clock.jumpId, held.jumpId);
  assert.equal(estimatePlaybackPosition(clock, 1300), 1500);
  // 50 ms ahead of the backend: slowed at once, on the backend's position after the correction.
  assert.ok(clock.rate < 1 && clock.rate > MIN_CONVERGE_RATE);
  assert.ok(close(estimatePlaybackPosition(clock, 1300 + CONVERGE_MS), 1450 + CONVERGE_MS));
});

/** A small deterministic random source (mulberry32). */
function random(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Where the progress bar's run (restarted at `startedAt` from `run`) is `t` ms later, linear between its parts. */
function runPosition(run, startedAt, t, durationMs) {
  const segments = progressRunSegments(run.ratio, run.remainingMs, run.via);
  if (segments.length === 0) return run.ratio * durationMs;
  let left = t - startedAt;
  for (const segment of segments) {
    if (left <= segment.ms) return (segment.from + ((segment.to - segment.from) * left) / segment.ms) * durationMs;
    left -= segment.ms;
  }
  return durationMs;
}

test('simulation: noisy samples with ±200 ms steps, a pause and a resume never move the clock or the bar back', () => {
  const durationMs = 600_000;
  for (const seed of [1, 2, 3, 4, 5, 6, 7, 8]) {
    const next = random(seed);
    // The backend's real position: rate 1 while playing, ±200 ms steps (Android's correction after a start, a sink
    // moving onto the AudioTrack timestamp), paused from 12 s to 15 s.
    const steps = new Map([[2_000, 200], [5_500, -200], [8_000, 200], [16_500, -200], [21_000, 200], [24_000, -200]]);
    const playingAt = (t) => t < 12_000 || t >= 15_000;
    let real = 30_000;
    let clock = null;
    let run = null;
    let runStartedAt = 0;
    let lastClock = -Infinity;
    let lastBar = -Infinity;
    let wasPlaying = false;
    let firstJump = null;
    let nextSampleAt = 0;
    for (let t = 0; t <= 30_000; t += 1) {
      if (t > 0 && playingAt(t - 1)) real += 1;
      if (steps.has(t)) real += steps.get(t);
      if (t === nextSampleAt) {
        const noise = (next() - 0.5) * 60; // ±30 ms of reading jitter
        const updated = correctPlaybackClock(clock, sample(real + noise, playingAt(t), 'a', durationMs), t);
        if (updated !== clock) {
          clock = updated;
          // The component restarts the bar's run from the clock whenever the clock changes.
          run = playbackProgressRun(clock, t);
          runStartedAt = t;
        }
        firstJump ??= clock.jumpId;
        nextSampleAt += 450 + Math.floor(next() * 100); // about every 500 ms, never exact
      }
      const shown = estimatePlaybackPosition(clock, t);
      const bar = runPosition(run, runStartedAt, t, durationMs);
      assert.ok(Math.abs(bar - shown) < 1e-3, `seed ${seed}: bar ${bar} off the clock ${shown} at ${t}`);
      if (t > 0) {
        const step = shown - lastClock;
        assert.ok(step >= -1e-9, `seed ${seed}: clock moved back by ${-step} at ${t}`);
        assert.ok(step <= MAX_CONVERGE_RATE + 1e-9, `seed ${seed}: clock moved ${step} in 1 ms at ${t}`);
        // Over a millisecond in which the clock was playing all along, it ran at 1/3 or faster.
        if (wasPlaying && clock.playing) assert.ok(step >= MIN_CONVERGE_RATE - 1e-9, `seed ${seed}: playing clock slower than 1/3 at ${t}`);
        assert.ok(bar - lastBar >= -1e-3, `seed ${seed}: bar moved back at ${t}`);
        assert.ok(bar - lastBar <= MAX_CONVERGE_RATE + 1e-3, `seed ${seed}: bar moved ${bar - lastBar} in 1 ms at ${t}`);
      }
      lastClock = shown;
      lastBar = bar;
      wasPlaying = clock.playing;
    }
    assert.equal(clock.jumpId, firstJump, `seed ${seed}: never jumped`);
    // And it still follows the real position.
    assert.ok(Math.abs(estimatePlaybackPosition(clock, 30_000) - real) < 100, `seed ${seed}: ${estimatePlaybackPosition(clock, 30_000)} vs ${real}`);
  }
});

test('the app jumps the clock for its own seeks and track changes only', async () => {
  const { readFile } = await import('node:fs/promises');
  const app = await readFile(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(app, /correctPlaybackClock\(untrack\(\(\) => playbackClock\), sample, performance\.now\(\), \{ force: jump \}\)/);
  assert.match(app, /options\.seek === true \|\| options\.startsTrack === true \|\| options\.jumpsClock === true,/);
  assert.match(app, /seekPlayback\(0\), \{ jumpsClock: true \}\)/);
  assert.match(app, /seekPlayback\(positionMs, playback\?\.durationMs\), \{ seek: true \}\)/);
  // Play and pause are not jumps: the clock holds and resumes by itself.
  assert.match(app, /sendPlaybackCommand\(\(\) => invokeCommand\('playback_pause', \{\}\)\);/);
});
