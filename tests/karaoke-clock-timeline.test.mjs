import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  correctPlaybackClock,
  estimatePlaybackPosition,
  playbackClockBend,
  playbackClockTimeAt,
  playbackClockTimeline,
  playbackProgressRun,
} from '../src/lib/playback-clock.ts';
import { karaokeLineAnimation } from '../src/lib/lyrics-word-highlight.js';

const sample = (positionMs, playing = true) => ({ trackId: 'a', positionMs, playing, durationMs: 600_000 });

/** Where a karaoke animation (delay, duration, linear keyframes of `[edge, progress]`) puts the edge `t` ms after it starts. */
function edgeAt(animation, t) {
  const progress = Math.min(1, Math.max(0, (t - animation.delayMs) / animation.durationMs));
  const points = animation.points;
  if (progress <= points[0][1]) return points[0][0];
  for (let i = 0; i + 1 < points.length; i += 1) {
    const [v0, p0] = points[i];
    const [v1, p1] = points[i + 1];
    if (progress <= p1 && p1 > p0) return v0 + ((v1 - v0) * (progress - p0)) / (p1 - p0);
  }
  return points[points.length - 1][0];
}

// A line of four words over 10–14 s of the track, with a gap before the last word.
const words = [{ s: 10_000, e: 11_000 }, { s: 11_000, e: 12_200 }, { s: 12_200, e: 12_800 }, { s: 13_200, e: 14_000 }];
const widths = [80, 120, 60, 100];
/** The edge the line shows at playback position `positionMs` (the rate-1 curve, laid out from position 0). */
const reference = karaokeLineAnimation(words, widths, 0, 0);
const edgeOfPosition = (positionMs) => edgeAt(reference, positionMs);

test('playbackClockTimeAt is the inverse of the estimate, through the bend of a correction', () => {
  const start = correctPlaybackClock(null, sample(10_000), 0);
  for (const deviation of [300, -300, 900, -900]) {
    const clock = correctPlaybackClock(start, sample(10_500 + deviation), 500);
    const bend = playbackClockBend(clock, 600);
    assert.ok(bend, `bend for ${deviation}`);
    // The same bend as the progress bar's run (one shared function).
    const run = playbackProgressRun(clock, 600);
    assert.ok(Math.abs(run.via.ratio * 600_000 - bend.positionMs) < 1e-6);
    assert.ok(Math.abs(run.via.ms - bend.ms) < 1e-9);
    const now = 600;
    const shown = estimatePlaybackPosition(clock, now);
    for (const target of [shown + 1, shown + 50, bend.positionMs, bend.positionMs + 10, shown + 3000]) {
      const wait = playbackClockTimeAt(clock, now, target);
      assert.ok(wait > 0);
      assert.ok(Math.abs(estimatePlaybackPosition(clock, now + wait) - target) < 1e-6, `${deviation}: ${target}`);
    }
    // Passed positions map backwards at rate 1, continuously at now.
    assert.equal(playbackClockTimeAt(clock, now, shown), 0);
    assert.ok(Math.abs(playbackClockTimeAt(clock, now, shown - 400) + 400) < 1e-9);
  }
  // No correction running: rate 1, no bend.
  assert.equal(playbackClockBend(start, 100), null);
  assert.equal(playbackClockTimeAt(start, 100, 12_000), 1900);
  // Not playing: no bend, mapped at rate 1 from the held position.
  const paused = correctPlaybackClock(start, sample(10_400, false), 500);
  assert.equal(playbackClockBend(paused, 600), null);
  assert.equal(playbackClockTimeAt(paused, 600, 11_000), 500);
});

test('the karaoke curve on the clock timeline puts a keyframe at the bend and lands on the line end', () => {
  const start = correctPlaybackClock(null, sample(9_800), 0);
  const clock = correctPlaybackClock(start, sample(10_400 + 450), 600); // 450 ms behind: faster until convergeUntil
  const timeline = playbackClockTimeline(clock, 600);
  const animation = karaokeLineAnimation(words, widths, estimatePlaybackPosition(clock, 600), 0, false, [], timeline);
  assert.equal(timeline.bendsMs.length, 2, 'the position now and the end of the correction');
  const span = timeline.timeAt(14_000) - timeline.timeAt(10_000);
  for (const bendMs of timeline.bendsMs) {
    const share = (timeline.timeAt(bendMs) - timeline.timeAt(10_000)) / span;
    assert.ok(share > 0 && share < 1);
    assert.ok(animation.points.some(([, p]) => Math.abs(p - share) < 2e-4), `a point at ${bendMs}`);
  }
  // The line's start and end come when the clock reaches them.
  assert.equal(animation.delayMs, Math.round(timeline.timeAt(10_000)));
  assert.equal(animation.durationMs, Math.round(timeline.timeAt(14_000) - timeline.timeAt(10_000)));
  // Without a timeline nothing changes (rate 1 from the position).
  assert.deepEqual(karaokeLineAnimation(words, widths, 10_400, 0), karaokeLineAnimation(words, widths, 10_400, 0, false, [], null));
  assert.deepEqual(
    karaokeLineAnimation(words, widths, 10_400, 0),
    karaokeLineAnimation(words, widths, 10_400, 0, false, [], playbackClockTimeline(correctPlaybackClock(null, sample(10_400), 0), 0)),
  );
});

test('simulation: the sweep equals the clock estimate at every moment through corrections, never back', () => {
  // Samples every 500 ms with deviations to absorb (both ways, clamped and not); each new correction restarts the
  // sweep from the clock then (the action's `update` on a new `run`), as the progress bar does.
  const deviations = [0, 280, -150, 0, -700, 40, 600, -40, 0, -950, 0, 0];
  let real = 9_600;
  let clock = null;
  let animation = null;
  let startedAt = 0;
  let lastEdge = -Infinity;
  let restarts = 0;
  for (let t = 0; t <= deviations.length * 500; t += 1) {
    real += t > 0 ? 1 : 0;
    if (t % 500 === 0) {
      const deviation = deviations[t / 500] ?? 0;
      real += deviation;
      const previous = clock;
      clock = correctPlaybackClock(clock, sample(real), t);
      if (!previous || clock.convergeId !== previous.convergeId) {
        if (animation) {
          // The old run and the new one show the same edge at the restart: no skip.
          const before = edgeAt(animation, t - startedAt);
          const next = karaokeLineAnimation(words, widths, estimatePlaybackPosition(clock, t), 0, false, [], playbackClockTimeline(clock, t));
          assert.ok(Math.abs(edgeAt(next, 0) - before) < 2e-3, `skip at ${t}: ${before} → ${edgeAt(next, 0)}`);
          restarts += 1;
        }
        animation = karaokeLineAnimation(words, widths, estimatePlaybackPosition(clock, t), 0, false, [], playbackClockTimeline(clock, t));
        startedAt = t;
      }
    }
    assert.equal(clock.jumpId, 1, 'no jumps in this run');
    const edge = edgeAt(animation, t - startedAt);
    const expected = edgeOfPosition(estimatePlaybackPosition(clock, t));
    // Rounding: delay and duration are whole ms, points 1e-4: within a few ms of the clock at rate 3.
    assert.ok(Math.abs(edge - expected) < 2e-3, `off the clock at ${t}: ${edge} vs ${expected}`);
    assert.ok(edge >= lastEdge - 1e-3, `moved back at ${t}`);
    lastEdge = edge;
  }
  assert.ok(restarts >= 6, `${restarts} restarts`);
});

test('the view passes the clock timeline and restarts only the animations on a new correction', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.match(view, /const converge = playbackClock\?\.convergeId \?\? 0;/);
  assert.match(view, /timeline: playbackClockTimeline\(playbackClock, now\)/);
  assert.match(view, /run: String\(converge\),/);
  // The {#key} that rebuilds the line does not include the correction count.
  assert.match(view, /key: `\$\{index\}:\$\{jump\}:\$\{playing\}:\$\{offset\}:\$\{timedLayout\.generation\}`,/);
});
