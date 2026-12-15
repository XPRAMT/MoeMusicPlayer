// Front-end playback clock (ADR 0028): the shell polls the playback snapshot only every 500 ms, so the progress bar
// and the lyrics advance between samples from a local estimate: the base position plus the time since then
// (performance.now()) at the clock's rate while playing, standing still otherwise.
// The shown position never moves back or skips (user decision), except for a jump: a manual seek or track change sent
// by the app (`force`), another track, or a sample more than JUMP_DEVIATION_MS away from the estimate (an external
// seek, a repeat back to the start). Any other deviation of at least IGNORE_DEVIATION_MS is absorbed only by running
// faster or slower (MIN_CONVERGE_RATE..MAX_CONVERGE_RATE, never stopping, never backwards). Not playing (paused,
// buffering, stopped) holds the estimate where it is shown, and playing again starts from there.
// The rule is shared (one rule for the page, the Windows native lyric windows and the Android floating lyrics): its
// reference is Rust `crates/player-output-rules/src/clock.rs`, and `tests/playback-clock-vectors.test.mjs` checks this
// file against the vectors generated from it; keep the constants and the behaviour in step.

import type { PlaybackSnapshot } from './ipc';

/** A smaller deviation from the estimate is ignored. */
export const IGNORE_DEVIATION_MS = 30;
/** A deviation larger than this (either way) is taken as a seek nobody told the page about: the clock jumps. */
export const JUMP_DEVIATION_MS = 1000;
/** A smooth correction lasts this long, unless its rate is clamped (then longer, see `convergencePlan`). */
export const CONVERGE_MS = 750;
/** The slowest a correction runs: the clock never stops or moves back while playing. */
export const MIN_CONVERGE_RATE = 1 / 3;
/** The fastest a correction runs. */
export const MAX_CONVERGE_RATE = 3;

export interface PlaybackClock {
  trackId: string | null;
  /** Estimated position at `baseAt`. */
  baseMs: number;
  /** performance.now() of `baseMs`. */
  baseAt: number;
  /** Rate until `convergeUntil` (1 when not converging). */
  rate: number;
  /** After this time the clock runs at 1 again. */
  convergeUntil: number;
  playing: boolean;
  durationMs: number | null;
  /** Bumped on every jump (manual seek, new track, deviation > JUMP_DEVIATION_MS); never by a correction or a pause. */
  jumpId: number;
  /**
   * Bumped whenever a sample starts a smooth correction; never by an ignored sample. The progress bar restarts its run
   * from the current estimate on it, so its compositor animation follows the converging rate (`playbackProgressRun`).
   */
  convergeId: number;
}

/** True while the clock advances (playing). */
export function playbackClockRunning(clock: PlaybackClock | null): boolean {
  return !!clock && clock.playing;
}

export interface PlaybackClockSample {
  trackId: string | null;
  positionMs: number;
  playing: boolean;
  durationMs: number | null;
}

/** What the main window forwards to the taskbar lyrics window after each sample (`taskbar-lyrics-playback`). */
export interface TaskbarLyricsPlayback {
  trackId: string | null;
  positionMs: number;
  durationMs: number | null;
  state: PlaybackSnapshot['state'];
  playing: boolean;
  /** How many manual jumps (`force`) the clock has taken: the native lyric windows jump when it changes. */
  manualJumpId: number;
}

export function clampToDuration(positionMs: number, durationMs: number | null): number {
  const lower = Math.max(0, Number.isFinite(positionMs) ? positionMs : 0);
  return durationMs != null && durationMs > 0 ? Math.min(lower, durationMs) : lower;
}

/** Unclamped estimate (used to notice that the track should have ended). */
export function rawPlaybackClockPosition(clock: PlaybackClock, now: number): number {
  if (!playbackClockRunning(clock)) return clock.baseMs;
  const elapsed = Math.max(0, now - clock.baseAt);
  const converging = Math.max(0, Math.min(elapsed, clock.convergeUntil - clock.baseAt));
  return clock.baseMs + converging * clock.rate + (elapsed - converging);
}

export function estimatePlaybackPosition(clock: PlaybackClock | null, now: number): number {
  if (!clock) return 0;
  return clampToDuration(rawPlaybackClockPosition(clock, now), clock.durationMs);
}

/** True when a playing estimate has run past the end of the track (the shell has probably moved on). */
export function playbackClockPastEnd(clock: PlaybackClock | null, now: number): boolean {
  return !!clock && playbackClockRunning(clock) && clock.durationMs != null && clock.durationMs > 0
    && rawPlaybackClockPosition(clock, now) >= clock.durationMs;
}

/**
 * How a deviation (sample − estimate, at least IGNORE_DEVIATION_MS either way) is absorbed: rate 1 + deviation /
 * CONVERGE_MS, clamped to MIN_CONVERGE_RATE..MAX_CONVERGE_RATE, for as long as it takes to absorb the whole deviation
 * at that rate (CONVERGE_MS unless clamped; e.g. 1000 ms ahead of the real position: 1/3 for 1500 ms).
 */
export function convergencePlan(deviation: number): { rate: number; ms: number } {
  const wanted = 1 + deviation / CONVERGE_MS;
  const rate = Math.min(MAX_CONVERGE_RATE, Math.max(MIN_CONVERGE_RATE, wanted));
  return { rate, ms: rate === wanted ? CONVERGE_MS : deviation / (rate - 1) };
}

function jump(sample: PlaybackClockSample, now: number, previous: PlaybackClock | null): PlaybackClock {
  return {
    jumpId: (previous?.jumpId ?? 0) + 1,
    convergeId: previous?.convergeId ?? 0,
    trackId: sample.trackId,
    baseMs: clampToDuration(sample.positionMs, sample.durationMs),
    baseAt: now,
    rate: 1,
    convergeUntil: now,
    playing: sample.playing,
    durationMs: sample.durationMs,
  };
}

/** Continue from `fromMs` at `now`: at rate 1 without a plan, or absorbing a deviation by `plan`. */
function continueFrom(
  clock: PlaybackClock,
  sample: PlaybackClockSample,
  now: number,
  fromMs: number,
  plan: { rate: number; ms: number } | null,
): PlaybackClock {
  return {
    ...clock,
    baseMs: clampToDuration(fromMs, sample.durationMs),
    baseAt: now,
    rate: plan ? plan.rate : 1,
    convergeUntil: plan ? now + plan.ms : now,
    convergeId: plan ? clock.convergeId + 1 : clock.convergeId,
    playing: sample.playing,
    durationMs: sample.durationMs,
  };
}

/**
 * Apply a sampled position (taken at `now`) to the clock. Jumps (`jumpId` +1): no clock yet, `force` (a seek or a
 * track change the app itself sent), another track, or a sample more than JUMP_DEVIATION_MS from the shown estimate,
 * whatever the play state. Otherwise the shown position stays continuous and never goes back:
 * - playing → not playing (pause, buffering, stop): held at the shown estimate; later not-playing samples change
 *   nothing (the same object is returned, so nothing reruns);
 * - not playing → playing: runs on from the held position; the resuming sample's own deviation is absorbed at once,
 *   as below (rate 1 when it is negligible);
 * - playing: a deviation under IGNORE_DEVIATION_MS is ignored, a larger one is absorbed by `convergencePlan` from the
 *   shown estimate (`convergeId` +1). A playing backend whose position stands still (a stall) is just a clock ahead of
 *   it: it slows to MIN_CONVERGE_RATE, and jumps back only once the gap exceeds JUMP_DEVIATION_MS.
 * A new duration is taken over without a jump (the estimate stays clamped to it).
 */
export function correctPlaybackClock(
  clock: PlaybackClock | null,
  sample: PlaybackClockSample,
  now: number,
  options: { force?: boolean } = {},
): PlaybackClock {
  if (!clock || options.force || clock.trackId !== sample.trackId) return jump(sample, now, clock);
  const shown = estimatePlaybackPosition(clock, now);
  const deviation = clampToDuration(sample.positionMs, sample.durationMs) - shown;
  if (Math.abs(deviation) > JUMP_DEVIATION_MS) return jump(sample, now, clock);
  const sameDuration = clock.durationMs === sample.durationMs;
  if (!sample.playing) {
    // Hold where it is shown; a clock that is not playing is never aligned with the backend.
    return !clock.playing && sameDuration ? clock : continueFrom(clock, sample, now, shown, null);
  }
  // Playing again: from the held position, absorbing this sample's deviation at once (1 when it is negligible).
  if (!clock.playing) {
    return continueFrom(clock, sample, now, shown, Math.abs(deviation) < IGNORE_DEVIATION_MS ? null : convergencePlan(deviation));
  }
  if (Math.abs(deviation) < IGNORE_DEVIATION_MS) return sameDuration ? clock : { ...clock, durationMs: sample.durationMs };
  // Catch up or fall back over the plan's time from where it is shown; the rate stays above 0, so it never moves back.
  return continueFrom(clock, sample, now, shown, convergencePlan(deviation));
}

/**
 * Milliseconds until the clock reaches `targetMs` (0 if it already has), or null when it is not running (not
 * playing). Used to wake a timer exactly when the next lyric line or the next whole second starts.
 */
export function msUntilPlaybackPosition(clock: PlaybackClock | null, now: number, targetMs: number): number | null {
  if (!clock || !playbackClockRunning(clock) || !Number.isFinite(targetMs)) return null;
  return Math.max(0, playbackClockTimeAt(clock, now, targetMs));
}

/**
 * Where a running smooth correction ends: the position the clock reaches at `convergeUntil` and the time until then.
 * Null when the clock is not playing or runs at rate 1. The clock moves at `clock.rate` from now up to this bend and
 * at rate 1 after it; the progress bar's run (`playbackProgressRun`'s `via`) and the karaoke sweep
 * (`playbackClockTimeline`) both bend here, so they equal the estimate at every moment.
 */
export function playbackClockBend(clock: PlaybackClock | null, now: number): { positionMs: number; ms: number } | null {
  if (!clock || !playbackClockRunning(clock)) return null;
  const convergeLeft = Math.max(0, clock.convergeUntil - Math.max(now, clock.baseAt));
  if (!(convergeLeft > 0) || clock.rate === 1 || !(clock.rate > 0)) return null;
  return { positionMs: rawPlaybackClockPosition(clock, now) + convergeLeft * clock.rate, ms: convergeLeft };
}

/**
 * Milliseconds from `now` until the clock reaches `positionMs` if it kept running as it is (through the bend of a
 * running correction, then at rate 1). Positions already passed get negative times at rate 1, so the mapping is
 * continuous and increasing everywhere; a clock that is not playing is mapped at rate 1 from where it stands.
 */
export function playbackClockTimeAt(clock: PlaybackClock, now: number, positionMs: number): number {
  const raw = rawPlaybackClockPosition(clock, now);
  if (positionMs <= raw) return positionMs - raw;
  const bend = playbackClockBend(clock, now);
  if (!bend) return positionMs - raw;
  if (positionMs <= bend.positionMs) return (positionMs - raw) / clock.rate;
  return bend.ms + (positionMs - bend.positionMs);
}

/** How a compositor animation laid out in playback positions follows the clock: wall time per position, and its bend. */
export interface PlaybackClockTimeline {
  /** Milliseconds from the moment the timeline was taken until the clock reaches `positionMs` (negative: passed). */
  timeAt: (positionMs: number) => number;
  /**
   * The positions where the rate changes, in order (a keyframe must sit at each): during a correction the position now
   * (passed positions are mapped at rate 1, the rest at the converging rate) and the bend back to rate 1; empty at a
   * constant rate.
   */
  bendsMs: number[];
}

/** The clock's timeline at `now` (rate 1 from `positionMs` without a clock). Used by the karaoke sweep. */
export function playbackClockTimeline(clock: PlaybackClock | null, now: number, positionMs = 0): PlaybackClockTimeline {
  if (!clock) return { timeAt: (target) => target - positionMs, bendsMs: [] };
  const bend = playbackClockBend(clock, now);
  return {
    timeAt: (target) => playbackClockTimeAt(clock, now, target),
    bendsMs: bend ? [rawPlaybackClockPosition(clock, now), bend.positionMs] : [],
  };
}

/** The first playback position after `positionMs` at which a line starts (`startMs - offsetMs`), or null. */
export function nextCuePosition(startTimesMs: readonly number[], offsetMs: number, positionMs: number): number | null {
  const target = positionMs + offsetMs;
  let low = 0;
  let high = startTimesMs.length;
  while (low < high) {
    const middle = low + Math.floor((high - low) / 2);
    if (startTimesMs[middle] <= target) low = middle + 1; else high = middle;
  }
  return low < startTimesMs.length ? startTimesMs[low] - offsetMs : null;
}

/** A point the progress bar's run passes on its way to the end: the ratio reached `ms` after the run starts. */
export interface PlaybackProgressVia {
  ratio: number;
  ms: number;
}

export interface PlaybackProgressRun {
  /** Where the bar is now (0..1). */
  ratio: number;
  /** Time until it reaches the end, or null when it stands still. */
  remainingMs: number | null;
  /**
   * The end of a running smooth correction (the position at `convergeUntil`), when it ends before the track does:
   * the run goes from `ratio` to `via.ratio` in `via.ms` at the clock's converging rate, then to 1 at rate 1. Null
   * when the clock runs at rate 1, or the correction lasts to the end of the track (then the whole run is at the
   * converging rate).
   */
  via: PlaybackProgressVia | null;
}

/**
 * The progress bar's run from the clock as it is at `now` (null `remainingMs` when it should stand still: paused,
 * unknown length or already at the end). While a smooth correction runs the run has two parts
 * (`via`), so the bar's position equals `estimatePlaybackPosition(clock, t)` at every later t, as long as the clock
 * itself does not change.
 */
export function playbackProgressRun(clock: PlaybackClock | null, now: number): PlaybackProgressRun {
  if (!clock || clock.durationMs == null || clock.durationMs <= 0) return { ratio: 0, remainingMs: null, via: null };
  const durationMs = clock.durationMs;
  const position = estimatePlaybackPosition(clock, now);
  const ratio = Math.min(1, Math.max(0, position / durationMs));
  const left = durationMs - position;
  if (!playbackClockRunning(clock) || !(left > 0)) return { ratio, remainingMs: null, via: null };
  const bend = playbackClockBend(clock, now);
  if (!bend) return { ratio, remainingMs: left, via: null };
  // The track ends before the correction does: one run at the converging rate.
  if (bend.positionMs >= durationMs) return { ratio, remainingMs: left / clock.rate, via: null };
  return {
    ratio,
    remainingMs: bend.ms + (durationMs - bend.positionMs),
    via: { ratio: bend.positionMs / durationMs, ms: bend.ms },
  };
}
