// The page's playback clock (`src/lib/playback-clock.ts`) follows the shared clock rule, whose reference is Rust
// (`crates/player-output-rules/src/clock.rs`, ADR 0028); the vectors are generated from it
// (`cargo run -p player-output-rules --example generate_clock_vectors`) and checked by Rust and Kotlin too
// (`PlaybackClockRules.kt`), so the progress bar, the Now Playing lyrics, the Windows native lyric windows and the
// Android floating lyrics follow one rule.
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import {
  CONVERGE_MS,
  IGNORE_DEVIATION_MS,
  JUMP_DEVIATION_MS,
  MAX_CONVERGE_RATE,
  MIN_CONVERGE_RATE,
  correctPlaybackClock,
  estimatePlaybackPosition,
  playbackClockBend,
  playbackClockPastEnd,
  playbackClockTimeAt,
} from '../src/lib/playback-clock.ts';

const v = JSON.parse(readFileSync(new URL('./fixtures/playback-clock-vectors.json', import.meta.url), 'utf8'));
const close = (/** @type {number} */ a, /** @type {number} */ b, /** @type {string} */ what) =>
  assert.ok(Math.abs(a - b) < 1e-9, `${what}: ${a} != ${b}`);

test('the vectors come from the Rust generator', () => {
  assert.match(v.note, /cargo run -p player-output-rules --example generate_clock_vectors/);
});

test('the constants are the shared ones', () => {
  assert.equal(IGNORE_DEVIATION_MS, v.constants.IGNORE_DEVIATION_MS);
  assert.equal(JUMP_DEVIATION_MS, v.constants.JUMP_DEVIATION_MS);
  assert.equal(CONVERGE_MS, v.constants.CONVERGE_MS);
  assert.equal(MIN_CONVERGE_RATE, v.constants.MIN_CONVERGE_RATE);
  assert.equal(MAX_CONVERGE_RATE, v.constants.MAX_CONVERGE_RATE);
  // The page samples at the shared pace (`PLAYBACK_POLL_MS` in App.svelte).
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(app, new RegExp(`const PLAYBACK_POLL_MS = ${v.constants.SAMPLE_INTERVAL_MS};`));
});

test('the page clock replays the shared vectors', () => {
  assert.ok(v.clock.length >= 15);
  for (const c of v.clock) {
    /** @type {import('../src/lib/playback-clock.ts').PlaybackClock | null} */
    let clock = null;
    for (const [i, step] of c.steps.entries()) {
      const what = `${c.name} #${i}`;
      clock = correctPlaybackClock(clock, step.sample, step.at, { force: step.force });
      const e = step.clock;
      assert.equal(clock.trackId, e.trackId, what);
      close(clock.baseMs, e.baseMs, `${what} baseMs`);
      close(clock.baseAt, e.baseAt, `${what} baseAt`);
      close(clock.rate, e.rate, `${what} rate`);
      close(clock.convergeUntil, e.convergeUntil, `${what} convergeUntil`);
      assert.equal(clock.playing, e.playing, what);
      assert.equal(clock.durationMs, e.durationMs, what);
      assert.equal(clock.jumpId, e.jumpId, `${what} jumpId`);
      assert.equal(clock.convergeId, e.convergeId, `${what} convergeId`);
      assert.equal(playbackClockPastEnd(clock, step.at + 1600), step.pastEnd, `${what} pastEnd`);
      for (const [at, position] of step.estimates) close(estimatePlaybackPosition(clock, at), position, `${what} at ${at}`);
      const bend = playbackClockBend(clock, step.at);
      if (step.bend === null) assert.equal(bend, null, `${what} bend`);
      else {
        assert.ok(bend, `${what} bend`);
        close(bend.positionMs, step.bend.positionMs, `${what} bend position`);
        close(bend.ms, step.bend.ms, `${what} bend ms`);
      }
      for (const [position, ms] of step.timeAt) close(playbackClockTimeAt(clock, step.at, position), ms, `${what} timeAt ${position}`);
    }
  }
});
