//! Advancing a playback position that was read at one instant to a later instant, so a snapshot handed out later
//! still shows where playback is now (ADR 0028). Windows and Android both read the position where the audio is taken
//! (an output callback, a render thread, the media service) together with the time of that reading, and both advance
//! it with this one rule when a snapshot is built.

/// The position at `now_nanos` of a position `reported_ms` read at `reported_at_nanos` (both on the same monotonic
/// clock, in nanoseconds).
///
/// - Only while `playing` does it advance, by the time since the reading times `speed`.
/// - It never goes below the reported position: a clock that went back, or a speed that is not a positive finite
///   number, leaves it as reported.
/// - It never goes past `duration_ms` (a reported position already past it is not pulled back).
/// - With `max_age_ms`, at most that much time since the reading is counted: the audio is taken in regular pulls, and a
///   reading older than that means the pulls stopped (the stream stalls), so the position stands still instead of
///   running ahead of audio that is not playing. `None`: the reading source reports a stall itself (no cap).
pub fn extrapolate_position_ms(
    reported_ms: u64,
    reported_at_nanos: u64,
    now_nanos: u64,
    speed: f64,
    duration_ms: Option<u64>,
    playing: bool,
    max_age_ms: Option<u64>,
) -> u64 {
    if !playing || !speed.is_finite() || speed <= 0.0 || now_nanos <= reported_at_nanos {
        return reported_ms;
    }
    let mut age_nanos = now_nanos - reported_at_nanos;
    if let Some(max_age_ms) = max_age_ms {
        age_nanos = age_nanos.min(max_age_ms.saturating_mul(1_000_000));
    }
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
            extrapolate_position_ms(1_000, 5_000 * MS, 5_133 * MS, 1.0, Some(9_000), true, None),
            1_133
        );
        // Sub-millisecond time since the reading rounds to the nearest millisecond.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, MS / 2 + 1, 1.0, None, true, None),
            1_001
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 1.0, None, true, None),
            1_200
        );
    }

    #[test]
    fn the_advance_follows_the_playback_speed() {
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 1.5, Some(9_000), true, None),
            1_300
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 200 * MS, 0.5, Some(9_000), true, None),
            1_100
        );
        // A speed that makes no sense leaves the position as read.
        for speed in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                extrapolate_position_ms(1_000, 0, 200 * MS, speed, Some(9_000), true, None),
                1_000
            );
        }
    }

    #[test]
    fn the_advance_stops_at_the_track_length() {
        assert_eq!(
            extrapolate_position_ms(8_900, 0, 500 * MS, 1.0, Some(9_000), true, None),
            9_000
        );
        // A reported position already past the length is not pulled back.
        assert_eq!(
            extrapolate_position_ms(9_100, 0, 500 * MS, 1.0, Some(9_000), true, None),
            9_100
        );
        assert_eq!(
            extrapolate_position_ms(8_900, 0, 500 * MS, 1.0, None, true, None),
            9_400
        );
    }

    #[test]
    fn only_a_playing_position_advances() {
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 500 * MS, 1.0, Some(9_000), false, None),
            1_000
        );
    }

    #[test]
    fn a_clock_before_the_reading_never_moves_the_position_back() {
        assert_eq!(
            extrapolate_position_ms(1_000, 500 * MS, 400 * MS, 1.0, Some(9_000), true, None),
            1_000
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 500 * MS, 500 * MS, 1.0, Some(9_000), true, None),
            1_000
        );
    }

    #[test]
    fn a_reading_older_than_its_age_limit_stands_still_past_the_limit() {
        // Within the limit the cap changes nothing.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 40 * MS, 1.0, Some(9_000), true, Some(100)),
            1_040
        );
        // Past it the pulls stopped: the position goes no further than the limit.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 1.0, Some(9_000), true, Some(100)),
            1_100
        );
        // The limit counts time, so the speed still scales what is counted.
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 2.0, Some(9_000), true, Some(100)),
            1_200
        );
        assert_eq!(
            extrapolate_position_ms(1_000, 0, 700 * MS, 1.0, Some(9_000), true, Some(0)),
            1_000
        );
    }
}
