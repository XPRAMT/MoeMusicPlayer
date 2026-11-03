//! Detects an exclusive stream whose device consumes frames far slower than its nominal rate (ADR 0020, 2026-11-04):
//! the buffer events come late (a 10 ms buffer raising its event every 15 ms), so the track plays at two thirds speed
//! although nothing underruns. Pausing and playing (release and reopen) always cured it, so the backend reopens the
//! stream when this fires.
//!
//! Pure on purpose: the render thread feeds every buffer event (its time since the stream started, and the frames the
//! device had consumed since the last event, which is what the render loop writes back to refill the buffer) and gets
//! `true` when the slowdown is established. No timer and no thread of its own.
//!
//! The rule: the stream is judged in buckets of [`BUCKET`]. A bucket's rate is the frames consumed over its wall time.
//! A bucket is slow when that rate is below [`SLOW_BELOW`] of the nominal rate. The detector fires after
//! [`SUSTAINED_BUCKETS`] slow buckets in a row, and then starts counting again (a stream that is still slow after the
//! reopen fires again only after another full sustained stretch). Buckets are not judged during the first [`WARM_UP`]
//! of a stream; a bucket that contains a gap between events longer than the stall limit (our own thread or the system
//! was suspended: the device kept consuming, so the measured rate says nothing) is dropped and breaks the streak.

use std::time::Duration;

/// Length of one judged bucket.
pub(crate) const BUCKET: Duration = Duration::from_secs(1);
/// A bucket below this share of the nominal rate is slow. The measured slowdown is 2/3 (0.667); ordinary event jitter
/// averages out over a second to well within a percent, so 80 % leaves a wide margin on both sides.
pub(crate) const SLOW_BELOW: f64 = 0.8;
/// Consecutive slow buckets before the slowdown counts. Together with [`WARM_UP`] a stream is never reopened in its
/// first 8 seconds, and a stretch shorter than 5 seconds (a track change, a seek, a device hiccup) never counts.
pub(crate) const SUSTAINED_BUCKETS: u32 = 5;
/// Time after the stream starts during which nothing is judged (the device settles, the first buffers are prefilled).
pub(crate) const WARM_UP: Duration = Duration::from_secs(3);
/// A gap between two events of at least this long breaks the measurement (see the module text). Never below this
/// floor, and never below four times the expected event interval of the stream.
pub(crate) const STALL_FLOOR: Duration = Duration::from_millis(250);

pub(crate) struct SlowdownDetector {
    nominal_rate: f64,
    stall_limit: Duration,
    last_at: Option<Duration>,
    bucket_start: Option<Duration>,
    bucket_frames: u64,
    bucket_stalled: bool,
    slow_in_a_row: u32,
    /// The consumption rate (frames per second) of the bucket that last made the detector fire.
    last_rate: u64,
}

impl SlowdownDetector {
    pub(crate) fn new(nominal_rate: u32, buffer_frames: usize) -> Self {
        let nominal = f64::from(nominal_rate.max(1));
        let expected = Duration::from_secs_f64(buffer_frames as f64 / nominal);
        Self {
            nominal_rate: nominal,
            stall_limit: STALL_FLOOR.max(expected * 4),
            last_at: None,
            bucket_start: None,
            bucket_frames: 0,
            bucket_stalled: false,
            slow_in_a_row: 0,
            last_rate: 0,
        }
    }

    /// The device raised its buffer event `at` (time since the stream started) after consuming `frames`. `true`: the
    /// slowdown is established now.
    pub(crate) fn on_event(&mut self, at: Duration, frames: u64) -> bool {
        let gap = self.last_at.map(|last| at.saturating_sub(last));
        self.last_at = Some(at);
        if at < WARM_UP {
            return false;
        }
        let Some(start) = self.bucket_start else {
            self.begin_bucket(at);
            return false;
        };
        self.bucket_frames += frames;
        if gap.is_some_and(|gap| gap > self.stall_limit) {
            self.bucket_stalled = true;
        }
        let elapsed = at.saturating_sub(start);
        if elapsed < BUCKET {
            return false;
        }
        let rate = self.bucket_frames as f64 / elapsed.as_secs_f64();
        if self.bucket_stalled {
            self.slow_in_a_row = 0;
        } else if rate < self.nominal_rate * SLOW_BELOW {
            self.slow_in_a_row += 1;
        } else {
            self.slow_in_a_row = 0;
        }
        self.begin_bucket(at);
        if self.slow_in_a_row >= SUSTAINED_BUCKETS {
            self.slow_in_a_row = 0;
            self.last_rate = rate.round() as u64;
            return true;
        }
        false
    }

    fn begin_bucket(&mut self, at: Duration) {
        self.bucket_start = Some(at);
        self.bucket_frames = 0;
        self.bucket_stalled = false;
    }

    /// Frames per second the device consumed in the stretch that last fired (0 = never fired).
    pub(crate) fn last_rate(&self) -> u64 {
        self.last_rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const BUFFER: usize = 480;

    /// Feed events at a fixed interval from `from` for `seconds`; each event consumed one buffer scaled by
    /// `frames_per_event`. Returns the times at which the detector fired and the time of the last event.
    fn run(
        detector: &mut SlowdownDetector,
        from: Duration,
        seconds: f64,
        interval: Duration,
        frames_per_event: u64,
    ) -> (Vec<Duration>, Duration) {
        let mut fired = Vec::new();
        let end = from + Duration::from_secs_f64(seconds);
        let mut at = from;
        while at < end {
            at += interval;
            if detector.on_event(at, frames_per_event) {
                fired.push(at);
            }
        }
        (fired, at)
    }

    fn fresh() -> SlowdownDetector {
        SlowdownDetector::new(RATE, BUFFER)
    }

    const HEALTHY: Duration = Duration::from_millis(10);
    const SLOW: Duration = Duration::from_millis(15);

    #[test]
    fn a_healthy_stream_never_fires() {
        let mut d = fresh();
        let (fired, _) = run(&mut d, Duration::ZERO, 120.0, HEALTHY, 480);
        assert!(fired.is_empty());
    }

    #[test]
    fn the_measured_two_thirds_cadence_fires_once_warm_up_and_five_slow_buckets_have_passed() {
        let mut d = fresh();
        // 480 frames every 15 ms is 32 000 frames per second against 48 000.
        let (fired, _) = run(&mut d, Duration::ZERO, 9.0, SLOW, 480);
        assert_eq!(fired.len(), 1, "{fired:?}");
        // Warm-up 3 s, then 5 buckets of about 1 s each.
        assert!(
            fired[0] >= Duration::from_secs(8) && fired[0] <= Duration::from_millis(8_100),
            "{:?}",
            fired[0]
        );
        let rate = d.last_rate();
        assert!((31_000..=33_000).contains(&rate), "rate {rate}");
    }

    #[test]
    fn a_stream_that_stays_slow_fires_again_only_after_another_full_stretch() {
        let mut d = fresh();
        let (fired, _) = run(&mut d, Duration::ZERO, 30.0, SLOW, 480);
        assert!(fired.len() >= 3, "{fired:?}");
        for pair in fired.windows(2) {
            let spacing = pair[1] - pair[0];
            assert!(
                spacing >= Duration::from_secs(5) && spacing <= Duration::from_millis(5_200),
                "{spacing:?}"
            );
        }
    }

    #[test]
    fn jitter_around_the_nominal_cadence_does_not_fire() {
        let mut d = fresh();
        let mut at = Duration::ZERO;
        let mut fired = false;
        // Alternating early and late events (6 ms / 14 ms) still average 10 ms.
        for step in 0..12_000_u32 {
            at += if step % 2 == 0 {
                Duration::from_millis(6)
            } else {
                Duration::from_millis(14)
            };
            fired |= d.on_event(at, 480);
        }
        assert!(!fired);
    }

    #[test]
    fn a_mild_deficit_inside_the_margin_does_not_fire_but_a_clear_one_does() {
        // 85 % of nominal: 480 frames every 11.76 ms.
        let mut d = fresh();
        let (fired, _) = run(
            &mut d,
            Duration::ZERO,
            60.0,
            Duration::from_micros(11_760),
            480,
        );
        assert!(fired.is_empty());
        // 75 % of nominal: 480 frames every 13.33 ms.
        let mut d = fresh();
        let (fired, _) = run(
            &mut d,
            Duration::ZERO,
            30.0,
            Duration::from_micros(13_330),
            480,
        );
        assert!(!fired.is_empty());
    }

    #[test]
    fn a_slow_start_up_that_recovers_is_never_judged() {
        let mut d = fresh();
        // Slow for the 2.9 s warm-up, then healthy: nothing was judged.
        let (mut fired, at) = run(&mut d, Duration::ZERO, 2.9, SLOW, 480);
        let (more, _) = run(&mut d, at, 60.0, HEALTHY, 480);
        fired.extend(more);
        assert!(fired.is_empty());
    }

    #[test]
    fn a_slow_stretch_shorter_than_the_sustained_time_does_not_fire() {
        let mut d = fresh();
        let (mut fired, at) = run(&mut d, Duration::ZERO, 10.0, HEALTHY, 480);
        // 4 slow seconds (a seek, a track change or a device hiccup), then healthy again.
        let (slow, at) = run(&mut d, at, 4.0, SLOW, 480);
        let (healthy, _) = run(&mut d, at, 30.0, HEALTHY, 480);
        fired.extend(slow);
        fired.extend(healthy);
        assert!(fired.is_empty());
    }

    #[test]
    fn a_gap_in_the_events_breaks_the_streak_instead_of_counting_as_slow() {
        let mut d = fresh();
        let (mut fired, at) = run(&mut d, Duration::ZERO, 3.5, HEALTHY, 480);
        // 4 slow buckets, a suspended second (no events: a pause of our thread, a system sleep), 4 more slow buckets.
        let (a, at) = run(&mut d, at, 4.0, SLOW, 480);
        fired.extend(a);
        let at = at + Duration::from_secs(2);
        let (b, at) = run(&mut d, at, 4.0, SLOW, 480);
        fired.extend(b);
        assert!(fired.is_empty(), "{fired:?}");
        // The stream that carries on slow after the gap fires after its own 5 buckets.
        let (c, _) = run(&mut d, at, 3.0, SLOW, 480);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn one_short_stall_in_a_healthy_stream_does_not_fire() {
        let mut d = fresh();
        let (mut fired, at) = run(&mut d, Duration::ZERO, 20.0, HEALTHY, 480);
        let at = at + Duration::from_millis(400);
        let (more, _) = run(&mut d, at, 20.0, HEALTHY, 480);
        fired.extend(more);
        assert!(fired.is_empty());
    }

    #[test]
    fn the_stall_limit_follows_a_long_buffer_period() {
        // A 100 ms buffer: intervals of 100 ms are normal and a 450 ms gap is not.
        let d = SlowdownDetector::new(48_000, 4_800);
        assert_eq!(d.stall_limit, Duration::from_millis(400));
        let d = SlowdownDetector::new(48_000, 480);
        assert_eq!(d.stall_limit, STALL_FLOOR);
    }

    #[test]
    fn a_stream_at_44_1_khz_is_judged_against_its_own_rate() {
        // 441 frames every 10 ms is healthy at 44.1 kHz.
        let mut d = SlowdownDetector::new(44_100, 441);
        let (fired, _) = run(&mut d, Duration::ZERO, 30.0, HEALTHY, 441);
        assert!(fired.is_empty());
        let mut d = SlowdownDetector::new(44_100, 441);
        let (fired, _) = run(&mut d, Duration::ZERO, 10.0, SLOW, 441);
        assert_eq!(fired.len(), 1);
    }
}
