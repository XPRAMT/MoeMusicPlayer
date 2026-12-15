//! Advancing a playback position that was read at one instant to a later instant, so a snapshot handed out later
//! still shows where playback is now (ADR 0028). Windows and Android both read the position where the audio is taken
//! (an output callback, a render thread, the output sink) together with the time of that reading, and both advance it
//! with this one rule wherever it is handed on (the snapshots, the native lyric clocks). The Kotlin mirror is
//! `PlaybackClockRules.extrapolatePositionMs`, checked against `tests/fixtures/playback-clock-vectors.json`.

/// A reading is advanced by at most this many of its intervals ([`reading_interval_ms`]): one interval is the normal
/// age of a reading, the second absorbs scheduling jitter; a reading older than that means the source stopped
/// measuring (a stalled callback, a blocked playback thread), so the position stands still instead of running ahead of
/// audio that is not playing.
pub const MAX_AGE_INTERVALS: u64 = 2;

/// The interval of a reading as its reader sees it: how often the source measures the position (`measure_ms`, the
/// output's pull or the sink's update, as measured) plus how often a measurement is handed on to the reader
/// (`delivery_ms`, the copy into the snapshot or the published clock). A reading is at most about this old when a
/// newer one is due.
pub fn reading_interval_ms(measure_ms: u64, delivery_ms: u64) -> u64 {
    measure_ms.saturating_add(delivery_ms)
}

/// The position at `now_nanos` of a position `reported_ms` read at `reported_at_nanos` (both on the same monotonic
/// clock, in nanoseconds), for a reading whose interval is `interval_ms` ([`reading_interval_ms`]).
///
/// - Only while `playing` does it advance, by the time since the reading times `speed`.
/// - It never goes below the reported position: a clock that went back, or a speed that is not a positive finite
///   number, leaves it as reported.
/// - It never goes past `duration_ms` (a reported position already past it is not pulled back).
/// - At most [`MAX_AGE_INTERVALS`] × `interval_ms` since the reading is counted (a stall stands still).
pub fn extrapolate_position_ms(
    reported_ms: u64,
    reported_at_nanos: u64,
    now_nanos: u64,
    speed: f64,
    duration_ms: Option<u64>,
    playing: bool,
    interval_ms: u64,
) -> u64 {
    if !playing || !speed.is_finite() || speed <= 0.0 || now_nanos <= reported_at_nanos {
        return reported_ms;
    }
    let max_age_nanos = interval_ms
        .saturating_mul(MAX_AGE_INTERVALS)
        .saturating_mul(1_000_000);
    let age_nanos = (now_nanos - reported_at_nanos).min(max_age_nanos);
    let advanced_ms = age_nanos as f64 / 1_000_000.0 * speed;
    let position = reported_ms.saturating_add(advanced_ms.round() as u64);
    match duration_ms {
        Some(duration) if position > duration => duration.max(reported_ms),
        _ => position,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn a_playing_position_advances_by_the_time_since_it_was_read() {
        assert_eq!(
            extrapolate_position_ms(
                1_000,
                5_000 * MS,
                5_133 * MS,
                1.0,
                Some(9_000),
                true,
                10_000
            ),
            1_133
        );
        // Sub-millisecond time since the reading rounds to the nearest millisecond.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, MS / 2 + 1, 1.0, None, true, 10_000),
            1_001
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 1.0, None, true, 10_000),
            1_200
        );
    }

    #[test]
    fn the_advance_follows_the_playback_speed() {
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 1.5, Some(9_000), true, 10_000),
            1_300
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 0.5, Some(9_000), true, 10_000),
            1_100
        );
        // A speed that makes no sense leaves the position as read.
        for speed in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                extrapolate_position_ms(1_000, 0, 200 * MS, speed, Some(9_000), true, 10_000),
                1_000
            );
        }
    }

    #[test]
    fn the_advance_stops_at_the_track_length() {
        assert_eq!(
            extrapolate_position_ms(8_900, 0, 500 * MS, 1.0, Some(9_000), true, 10_000),
            9_000
        );
        // A reported position already past the length is not pulled back.
        assert_eq!(
            extrapolate_position_ms(9_100, 0, 500 * MS, 1.0, Some(9_000), true, 10_000),
            9_100
        );
        assert_eq!(
            extrapolate_position_ms(8_900, 0, 500 * MS, 1.0, None, true, 10_000),
            9_400
        );
    }

    #[test]
    fn only_a_playing_position_advances() {
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 500 * MS, 1.0, Some(9_000), false, 10_000),
            1_000
        );
    }

    #[test]
    fn a_clock_before_the_reading_never_moves_the_position_back() {
        assert_eq!(
            extrapolate_position_ms(1_000, 500 * MS, 400 * MS, 1.0, Some(9_000), true, 10_000),
            1_000
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 500 * MS, 500 * MS, 1.0, Some(9_000), true, 10_000),
            1_000
        );
    }

    #[test]
    fn a_reading_older_than_two_intervals_stands_still_past_them() {
        // Within the limit the cap changes nothing.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 40 * MS, 1.0, Some(9_000), true, 50),
            1_040
        );
        // Past it the pulls stopped: the position goes no further than the limit.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 1.0, Some(9_000), true, 50),
            1_100
        );
        // The limit counts time, so the speed still scales what is counted.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 2.0, Some(9_000), true, 50),
            1_200
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 1.0, Some(9_000), true, 0),
            1_000
        );
    }
}
