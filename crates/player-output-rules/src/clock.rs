//! The playback clock shown between position readings (ADR 0028), one rule for every place that shows a moving
//! playback position: the page's progress bar and lyrics (`src/lib/playback-clock.ts`), the Windows native lyric
//! windows (`player-lyrics-native`) and the Android floating lyrics (`PlaybackClockRules.kt`). This is the reference:
//! `examples/generate_clock_vectors.rs` writes `tests/fixtures/playback-clock-vectors.json` from it, and the
//! TypeScript and Kotlin versions are checked against that file. The constants have the same names and values as in
//! `playback-clock.ts`.
//!
//! The shown position never moves back or skips (user decision), except for a jump: a manual seek or track change
//! (`force`), another track, or a sample more than [`JUMP_DEVIATION_MS`] away from the shown estimate (a seek nobody
//! told the reader about, a repeat back to the start). Any other deviation of at least [`IGNORE_DEVIATION_MS`] is
//! absorbed only by running faster or slower ([`convergence_plan`], never stopping, never backwards). Not playing
//! (paused, buffering, stopped) holds the estimate where it is shown, and playing again starts from there, applying
//! the resuming sample's own deviation at once.
//!
//! Times are milliseconds on any monotonic clock the caller chooses (`performance.now()`, an `Instant` epoch,
//! `System.nanoTime()` / 1e6), passed in explicitly.

/// A smaller deviation from the estimate is ignored.
pub const IGNORE_DEVIATION_MS: f64 = 30.0;
/// A deviation larger than this (either way) is taken as a seek nobody told the reader about: the clock jumps.
pub const JUMP_DEVIATION_MS: f64 = 1000.0;
/// A smooth correction lasts this long, unless its rate is clamped (then longer, see [`convergence_plan`]).
pub const CONVERGE_MS: f64 = 750.0;
/// The slowest a correction runs: the clock never stops or moves back while playing.
pub const MIN_CONVERGE_RATE: f64 = 1.0 / 3.0;
/// The fastest a correction runs.
pub const MAX_CONVERGE_RATE: f64 = 3.0;
/// How often a reader takes a playing sample (the page's `PLAYBACK_POLL_MS`): the rule above is laid out for one sample
/// per this much time, so every reader samples at this pace (and at once after a change of state, track or a seek).
pub const SAMPLE_INTERVAL_MS: f64 = 500.0;

/// The clock: the estimated position `base_ms` at `base_at`, running at `rate` until `converge_until`, then at 1.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackClock {
    pub track_id: Option<String>,
    /// Estimated position at `base_at`.
    pub base_ms: f64,
    pub base_at: f64,
    /// Rate until `converge_until` (1 when not converging).
    pub rate: f64,
    /// After this time the clock runs at 1 again.
    pub converge_until: f64,
    pub playing: bool,
    pub duration_ms: Option<f64>,
    /// Bumped on every jump; never by a correction or a pause.
    pub jump_id: u64,
    /// Bumped whenever a sample starts a smooth correction; never by an ignored sample.
    pub converge_id: u64,
}

/// One reading of the backend: its position at the moment it is applied (`now` of [`correct`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ClockSample {
    pub track_id: Option<String>,
    pub position_ms: f64,
    pub playing: bool,
    pub duration_ms: Option<f64>,
}

/// A smooth correction: `rate` for `ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConvergencePlan {
    pub rate: f64,
    pub ms: f64,
}

/// Where a running correction ends: the position the clock reaches at `converge_until` and the time until then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockBend {
    pub position_ms: f64,
    pub ms: f64,
}

pub fn clamp_to_duration(position_ms: f64, duration_ms: Option<f64>) -> f64 {
    let lower = if position_ms.is_finite() {
        position_ms.max(0.0)
    } else {
        0.0
    };
    match duration_ms {
        Some(d) if d > 0.0 => lower.min(d),
        _ => lower,
    }
}

impl PlaybackClock {
    /// True while the clock advances (playing).
    pub fn running(&self) -> bool {
        self.playing
    }

    /// Unclamped estimate (used to notice that the track should have ended).
    pub fn raw_position(&self, now: f64) -> f64 {
        if !self.running() {
            return self.base_ms;
        }
        let elapsed = (now - self.base_at).max(0.0);
        let converging = elapsed.min(self.converge_until - self.base_at).max(0.0);
        self.base_ms + converging * self.rate + (elapsed - converging)
    }

    /// The shown position at `now`.
    pub fn estimate(&self, now: f64) -> f64 {
        clamp_to_duration(self.raw_position(now), self.duration_ms)
    }

    /// True when a playing estimate has run past the end of the track.
    pub fn past_end(&self, now: f64) -> bool {
        self.running()
            && self
                .duration_ms
                .is_some_and(|d| d > 0.0 && self.raw_position(now) >= d)
    }

    /// Where a running smooth correction ends; `None` when not playing or at rate 1.
    pub fn bend(&self, now: f64) -> Option<ClockBend> {
        if !self.running() {
            return None;
        }
        // `max` drops a NaN, so `left` is a number; a rate that is NaN or not positive has no bend either.
        let left = (self.converge_until - now.max(self.base_at)).max(0.0);
        if left <= 0.0 || self.rate == 1.0 || self.rate.is_nan() || self.rate <= 0.0 {
            return None;
        }
        Some(ClockBend {
            position_ms: self.raw_position(now) + left * self.rate,
            ms: left,
        })
    }

    /// Milliseconds from `now` until the clock reaches `position_ms` if it kept running as it is (through the bend of
    /// a running correction, then at rate 1); passed positions get negative times at rate 1.
    pub fn time_at(&self, now: f64, position_ms: f64) -> f64 {
        let raw = self.raw_position(now);
        if position_ms <= raw {
            return position_ms - raw;
        }
        match self.bend(now) {
            None => position_ms - raw,
            Some(bend) if position_ms <= bend.position_ms => (position_ms - raw) / self.rate,
            Some(bend) => bend.ms + (position_ms - bend.position_ms),
        }
    }

    /// Milliseconds until the clock reaches `target_ms` (0 if it already has); `None` when it is not playing.
    pub fn ms_until(&self, now: f64, target_ms: f64) -> Option<f64> {
        (self.running() && target_ms.is_finite()).then(|| self.time_at(now, target_ms).max(0.0))
    }
}

/// How a deviation (sample − estimate, at least [`IGNORE_DEVIATION_MS`] either way) is absorbed: rate 1 + deviation /
/// [`CONVERGE_MS`], clamped to [`MIN_CONVERGE_RATE`]..[`MAX_CONVERGE_RATE`], for as long as it takes to absorb the
/// whole deviation at that rate ([`CONVERGE_MS`] unless clamped).
pub fn convergence_plan(deviation: f64) -> ConvergencePlan {
    let wanted = 1.0 + deviation / CONVERGE_MS;
    let rate = wanted.clamp(MIN_CONVERGE_RATE, MAX_CONVERGE_RATE);
    ConvergencePlan {
        rate,
        ms: if rate == wanted {
            CONVERGE_MS
        } else {
            deviation / (rate - 1.0)
        },
    }
}

fn jump(sample: &ClockSample, now: f64, previous: Option<&PlaybackClock>) -> PlaybackClock {
    PlaybackClock {
        jump_id: previous.map_or(0, |c| c.jump_id) + 1,
        converge_id: previous.map_or(0, |c| c.converge_id),
        track_id: sample.track_id.clone(),
        base_ms: clamp_to_duration(sample.position_ms, sample.duration_ms),
        base_at: now,
        rate: 1.0,
        converge_until: now,
        playing: sample.playing,
        duration_ms: sample.duration_ms,
    }
}

fn continue_from(
    clock: &PlaybackClock,
    sample: &ClockSample,
    now: f64,
    from_ms: f64,
    plan: Option<ConvergencePlan>,
) -> PlaybackClock {
    PlaybackClock {
        base_ms: clamp_to_duration(from_ms, sample.duration_ms),
        base_at: now,
        rate: plan.map_or(1.0, |p| p.rate),
        converge_until: plan.map_or(now, |p| now + p.ms),
        converge_id: clock.converge_id + u64::from(plan.is_some()),
        playing: sample.playing,
        duration_ms: sample.duration_ms,
        ..clock.clone()
    }
}

/// Apply a sample (its position at `now`) to the clock. Jumps (`jump_id` +1): no clock yet, `force` (a manual seek or
/// track change), another track, or a sample more than [`JUMP_DEVIATION_MS`] from the shown estimate, whatever the
/// play state. Otherwise the shown position stays continuous and never goes back:
/// - playing → not playing: held at the shown estimate; later not-playing samples change nothing;
/// - not playing → playing: runs on from the held position; the resuming sample's own deviation is absorbed at once
///   (rate 1 when it is negligible);
/// - playing: a deviation under [`IGNORE_DEVIATION_MS`] is ignored (the clock is returned unchanged), a larger one is
///   absorbed by [`convergence_plan`] from the shown estimate (`converge_id` +1).
///
/// A new duration is taken over without a jump.
pub fn correct(
    clock: Option<&PlaybackClock>,
    sample: &ClockSample,
    now: f64,
    force: bool,
) -> PlaybackClock {
    let Some(clock) = clock.filter(|c| !force && c.track_id == sample.track_id) else {
        return jump(sample, now, clock);
    };
    let shown = clock.estimate(now);
    let deviation = clamp_to_duration(sample.position_ms, sample.duration_ms) - shown;
    if deviation.abs() > JUMP_DEVIATION_MS {
        return jump(sample, now, Some(clock));
    }
    let same_duration = clock.duration_ms == sample.duration_ms;
    if !sample.playing {
        return if !clock.playing && same_duration {
            clock.clone()
        } else {
            continue_from(clock, sample, now, shown, None)
        };
    }
    let negligible = deviation.abs() < IGNORE_DEVIATION_MS;
    if !clock.playing {
        let plan = (!negligible).then(|| convergence_plan(deviation));
        return continue_from(clock, sample, now, shown, plan);
    }
    if negligible {
        return PlaybackClock {
            duration_ms: sample.duration_ms,
            ..clock.clone()
        };
    }
    continue_from(clock, sample, now, shown, Some(convergence_plan(deviation)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(position_ms: f64, playing: bool) -> ClockSample {
        ClockSample {
            track_id: Some("a".into()),
            position_ms,
            playing,
            duration_ms: Some(200_000.0),
        }
    }

    #[test]
    fn a_small_deviation_is_ignored_and_a_larger_one_changes_only_the_speed() {
        let c = correct(None, &sample(1_000.0, true), 0.0, false);
        assert_eq!(c.jump_id, 1);
        let same = correct(Some(&c), &sample(1_520.0, true), 500.0, false);
        assert_eq!(same, c);
        let slow = correct(Some(&c), &sample(1_300.0, true), 500.0, false);
        assert_eq!(slow.converge_id, 1);
        assert!((slow.rate - (1.0 - 200.0 / 750.0)).abs() < 1e-12);
        assert_eq!(slow.estimate(500.0), 1_500.0);
        assert!((slow.estimate(1_250.0) - 2_050.0).abs() < 1e-9);
    }

    #[test]
    fn a_clock_far_ahead_slows_to_a_third_for_longer_and_never_goes_back() {
        let c = correct(None, &sample(1_000.0, true), 0.0, false);
        let slow = correct(Some(&c), &sample(500.0, true), 500.0, false);
        assert_eq!(slow.rate, MIN_CONVERGE_RATE);
        assert!((slow.converge_until - 500.0 - 1_500.0).abs() < 1e-9);
        let mut last = slow.estimate(500.0);
        for t in 501..3_000 {
            let p = slow.estimate(t as f64);
            assert!(p > last);
            last = p;
        }
    }

    #[test]
    fn jumps_only_when_forced_or_past_a_second() {
        let c = correct(None, &sample(1_000.0, true), 0.0, false);
        let fast = correct(Some(&c), &sample(2_500.0, true), 500.0, false);
        assert!((fast.rate - (1.0 + 1_000.0 / 750.0)).abs() < 1e-12);
        assert_eq!(
            correct(Some(&c), &sample(2_501.0, true), 500.0, false).jump_id,
            2
        );
        assert_eq!(
            correct(Some(&c), &sample(1_500.0, true), 500.0, true).jump_id,
            2
        );
    }

    #[test]
    fn a_pause_holds_where_it_is_shown_and_a_resume_starts_from_there() {
        let c = correct(None, &sample(1_000.0, true), 0.0, false);
        let paused = correct(Some(&c), &sample(1_400.0, false), 500.0, false);
        assert_eq!(paused.estimate(9_000.0), 1_500.0);
        assert_eq!(
            correct(Some(&paused), &sample(1_400.0, false), 1_000.0, false),
            paused
        );
        let resumed = correct(Some(&paused), &sample(1_400.0, true), 2_000.0, false);
        assert_eq!(resumed.estimate(2_000.0), 1_500.0);
        assert!(resumed.rate < 1.0);
    }
}
