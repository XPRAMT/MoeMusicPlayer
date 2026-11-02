//! Runtime diagnostics of an exclusive stream: how often the device raises its event, how many frames the render loop
//! writes per second, and how full the buffer is when it does. Cheap on purpose: the render thread updates plain
//! locals and publishes them into atomics about twice a second (no allocation, no locking); the owner reads the atomics
//! for the playback snapshot. Not shown in any UI.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How often the render thread publishes its statistics.
const PUBLISH_EVERY: Duration = Duration::from_millis(500);
/// Events per min/max window: the reported minimum and maximum cover the last completed window and the one being
/// filled, so at least this many events.
const WINDOW_EVENTS: u32 = 128;
/// Weight of a new interval in the moving average.
const INTERVAL_ALPHA: f64 = 0.05;
/// Weight of a new half-second sample in the written-frames rate.
const RATE_ALPHA: f64 = 0.5;

/// What an open stream reports, as plain numbers (0 means not known yet).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StatsSnapshot {
    pub(crate) buffer_frames: u64,
    pub(crate) period_hns: u64,
    pub(crate) default_period_hns: u64,
    pub(crate) min_period_hns: u64,
    pub(crate) interval_avg_us: u64,
    pub(crate) interval_min_us: u64,
    pub(crate) interval_max_us: u64,
    pub(crate) written_frames_per_second: u64,
    /// Events that found the whole buffer free / less than the whole buffer free.
    pub(crate) events_full: u64,
    pub(crate) events_partial: u64,
}

/// The published values.
#[derive(Default)]
pub(crate) struct RenderStats {
    buffer_frames: AtomicU64,
    period_hns: AtomicU64,
    default_period_hns: AtomicU64,
    min_period_hns: AtomicU64,
    interval_avg_us: AtomicU64,
    interval_min_us: AtomicU64,
    interval_max_us: AtomicU64,
    written_fps: AtomicU64,
    events_full: AtomicU64,
    events_partial: AtomicU64,
}

impl RenderStats {
    pub(crate) fn set_open(
        &self,
        buffer_frames: u64,
        period_hns: u64,
        default_hns: u64,
        min_hns: u64,
    ) {
        self.buffer_frames.store(buffer_frames, Ordering::Relaxed);
        self.period_hns.store(period_hns, Ordering::Relaxed);
        self.default_period_hns
            .store(default_hns, Ordering::Relaxed);
        self.min_period_hns.store(min_hns, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            buffer_frames: self.buffer_frames.load(Ordering::Relaxed),
            period_hns: self.period_hns.load(Ordering::Relaxed),
            default_period_hns: self.default_period_hns.load(Ordering::Relaxed),
            min_period_hns: self.min_period_hns.load(Ordering::Relaxed),
            interval_avg_us: self.interval_avg_us.load(Ordering::Relaxed),
            interval_min_us: self.interval_min_us.load(Ordering::Relaxed),
            interval_max_us: self.interval_max_us.load(Ordering::Relaxed),
            written_frames_per_second: self.written_fps.load(Ordering::Relaxed),
            events_full: self.events_full.load(Ordering::Relaxed),
            events_partial: self.events_partial.load(Ordering::Relaxed),
        }
    }
}

/// Moving average, minimum and maximum of the time between events.
#[derive(Clone, Debug, Default)]
pub(crate) struct IntervalStats {
    average_us: f64,
    window_min: u64,
    window_max: u64,
    window_count: u32,
    done_min: Option<u64>,
    done_max: u64,
    seen: u64,
}

impl IntervalStats {
    pub(crate) fn record(&mut self, interval: Duration) {
        let us = u64::try_from(interval.as_micros()).unwrap_or(u64::MAX);
        self.average_us = if self.seen == 0 {
            us as f64
        } else {
            self.average_us + (us as f64 - self.average_us) * INTERVAL_ALPHA
        };
        self.seen += 1;
        if self.window_count == 0 {
            self.window_min = us;
            self.window_max = us;
        } else {
            self.window_min = self.window_min.min(us);
            self.window_max = self.window_max.max(us);
        }
        self.window_count += 1;
        if self.window_count >= WINDOW_EVENTS {
            self.done_min = Some(self.window_min);
            self.done_max = self.window_max;
            self.window_count = 0;
        }
    }

    pub(crate) fn average_us(&self) -> u64 {
        self.average_us.round() as u64
    }

    /// The smallest interval of the last completed window and the one being filled.
    pub(crate) fn min_us(&self) -> u64 {
        match (self.done_min, self.window_count) {
            (Some(done), 0) => done,
            (Some(done), _) => done.min(self.window_min),
            (None, 0) => 0,
            (None, _) => self.window_min,
        }
    }

    /// The largest interval of the last completed window and the one being filled.
    pub(crate) fn max_us(&self) -> u64 {
        if self.window_count == 0 {
            self.done_max
        } else {
            self.done_max.max(self.window_max)
        }
    }
}

/// What the render thread keeps in locals; `maybe_publish` copies it into [`RenderStats`] about twice a second.
pub(crate) struct StatsRecorder {
    last_event: Option<Instant>,
    intervals: IntervalStats,
    buffer_frames: usize,
    events_full: u64,
    events_partial: u64,
    frames_since_publish: u64,
    last_publish: Instant,
    rate: f64,
}

impl StatsRecorder {
    pub(crate) fn new(now: Instant, buffer_frames: usize) -> Self {
        Self {
            last_event: None,
            intervals: IntervalStats::default(),
            buffer_frames,
            events_full: 0,
            events_partial: 0,
            frames_since_publish: 0,
            last_publish: now,
            rate: 0.0,
        }
    }

    /// The device raised its event; `free` frames could be written.
    pub(crate) fn on_event(&mut self, now: Instant, free: usize) {
        if let Some(last) = self.last_event {
            self.intervals.record(now.saturating_duration_since(last));
        }
        self.last_event = Some(now);
        if free >= self.buffer_frames {
            self.events_full += 1;
        } else {
            self.events_partial += 1;
        }
    }

    pub(crate) fn on_written(&mut self, frames: usize) {
        self.frames_since_publish += frames as u64;
    }

    /// Copy the numbers into the shared atomics when it is time.
    pub(crate) fn maybe_publish(&mut self, now: Instant, stats: &RenderStats) {
        let elapsed = now.saturating_duration_since(self.last_publish);
        if elapsed < PUBLISH_EVERY {
            return;
        }
        let sample = self.frames_since_publish as f64 / elapsed.as_secs_f64();
        self.rate = if self.rate == 0.0 {
            sample
        } else {
            self.rate + (sample - self.rate) * RATE_ALPHA
        };
        self.frames_since_publish = 0;
        self.last_publish = now;
        stats
            .interval_avg_us
            .store(self.intervals.average_us(), Ordering::Relaxed);
        stats
            .interval_min_us
            .store(self.intervals.min_us(), Ordering::Relaxed);
        stats
            .interval_max_us
            .store(self.intervals.max_us(), Ordering::Relaxed);
        stats
            .written_fps
            .store(self.rate.round() as u64, Ordering::Relaxed);
        stats.events_full.store(self.events_full, Ordering::Relaxed);
        stats
            .events_partial
            .store(self.events_partial, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_statistics_follow_the_events_and_cover_at_least_a_window() {
        let mut stats = IntervalStats::default();
        assert_eq!(
            (stats.average_us(), stats.min_us(), stats.max_us()),
            (0, 0, 0)
        );
        for _ in 0..200 {
            stats.record(Duration::from_millis(15));
        }
        assert_eq!(stats.average_us(), 15_000);
        assert_eq!((stats.min_us(), stats.max_us()), (15_000, 15_000));
        // One short and one long event inside a window show up as the minimum and the maximum.
        stats.record(Duration::from_millis(3));
        stats.record(Duration::from_millis(40));
        assert_eq!(stats.min_us(), 3_000);
        assert_eq!(stats.max_us(), 40_000);
        // The average moves only a little toward them.
        assert!((14_000..=16_500).contains(&stats.average_us()));
        // Two more full windows of ordinary events forget the outliers.
        for _ in 0..(2 * WINDOW_EVENTS) {
            stats.record(Duration::from_millis(15));
        }
        assert_eq!((stats.min_us(), stats.max_us()), (15_000, 15_000));
    }

    #[test]
    fn the_recorder_counts_full_and_partial_events_and_publishes_the_written_rate() {
        let start = Instant::now();
        let stats = RenderStats::default();
        let mut recorder = StatsRecorder::new(start, 441);
        // 15 ms apart, the buffer only 441 frames: 441 frames per event is 29 400 frames per second.
        for step in 0..=40_u32 {
            let now = start + Duration::from_millis(15) * step;
            recorder.on_event(now, if step % 10 == 0 { 300 } else { 441 });
            recorder.on_written(441);
            recorder.maybe_publish(now, &stats);
        }
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.interval_avg_us, 15_000);
        assert_eq!(
            (snapshot.interval_min_us, snapshot.interval_max_us),
            (15_000, 15_000)
        );
        // Published at step 34 (510 ms), so steps 0, 10, 20 and 30 are counted.
        assert_eq!(snapshot.events_partial, 4);
        let rate = snapshot.written_frames_per_second;
        assert!(
            (28_000..=31_000).contains(&rate),
            "written frames per second: {rate}"
        );
    }

    #[test]
    fn nothing_is_published_before_half_a_second() {
        let start = Instant::now();
        let stats = RenderStats::default();
        let mut recorder = StatsRecorder::new(start, 441);
        recorder.on_event(start + Duration::from_millis(10), 441);
        recorder.on_written(441);
        recorder.maybe_publish(start + Duration::from_millis(100), &stats);
        assert_eq!(stats.snapshot(), StatsSnapshot::default());
    }
}
