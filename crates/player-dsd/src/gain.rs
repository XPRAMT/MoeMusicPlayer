//! The DSD gain curve, shared by both platforms (ADR 0016): the dB→linear mapping and the per-frame easing toward a
//! changed gain. Only WHERE the gain is applied differs: Windows multiplies it in [`crate::reader::DsdPcmReader`]
//! while converting (rodio plays that output almost at once), Android converts at a fixed 0 dB and the Kotlin
//! `DsdOutputGain` applies this same curve at the output stage (`OutputEffectsAudioSink`, around Media3's sink, after
//! its prebuffer), so a change is heard within the output buffer. `DsdGainRules.kt` mirrors this file; `examples/generate_vectors.rs` writes the
//! shared vectors `tests/fixtures/dsd-gain-vectors.json` both are checked against.

/// Time constant of the gain smoothing: when the gain setting changes while a track plays, the gain eases to the new
/// value instead of jumping.
pub const GAIN_SMOOTHING_SECONDS: f64 = 0.3;

/// The eased gain jumps to the target in ONE step once the remaining difference is at most this many dB. An `f32`
/// one-pole step `g += (target - g) * alpha` stalls short of the target (the step falls below the float spacing and is
/// rounded away, leaving 0.005-0.02 dB), and a change smaller than that would never move at all.
pub const GAIN_SNAP_DB: f32 = 0.05;

/// [`GAIN_SNAP_DB`] as a relative linear tolerance, `10^(GAIN_SNAP_DB / 20) - 1`. A literal (not computed at run time)
/// so Rust and Kotlin hold the identical `f32`; the test below checks it against the derivation.
pub const GAIN_SNAP_RELATIVE: f32 = 0.005_773_063;

/// Linear factor of a gain in dB.
pub fn db_to_linear(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}

/// Per-frame coefficient of the one-pole smoothing at `rate` frames per second.
pub fn smoothing_coefficient(rate: u32) -> f32 {
    (1.0 - (-1.0 / (GAIN_SMOOTHING_SECONDS * f64::from(rate))).exp()) as f32
}

/// One frame of easing from the linear gain `now` toward `target` (a no-op once they match). Within
/// [`GAIN_SNAP_DB`] of the target (`|now - target| <= target * GAIN_SNAP_RELATIVE`) the gain lands on `target`
/// exactly; this replaces the old absolute 1e-6 snap, which the relative test also covers.
pub fn step(now: f32, target: f32, coefficient: f32) -> f32 {
    if now == target {
        return now;
    }
    if target > 0.0 && (now - target).abs() <= target * GAIN_SNAP_RELATIVE {
        return target;
    }
    now + (target - now) * coefficient
}

/// The eased gain of one stream: [`GainRamp::next`] per frame, [`GainRamp::reset`] where the output restarts (the
/// Android processor resets on configure and on flush, i.e. a new track or a seek).
#[derive(Clone, Copy, Debug)]
pub struct GainRamp {
    now: f32,
    coefficient: f32,
}

impl GainRamp {
    /// A ramp at `rate` frames per second that starts at `target_db`.
    pub fn new(rate: u32, target_db: f32) -> Self {
        Self {
            now: db_to_linear(target_db),
            coefficient: smoothing_coefficient(rate),
        }
    }

    /// Jump to `target_db` without easing.
    pub fn reset(&mut self, target_db: f32) {
        self.now = db_to_linear(target_db);
    }

    /// Ease one frame toward the linear `target` and return the gain to apply to that frame.
    pub fn next(&mut self, target: f32) -> f32 {
        self.now = step(self.now, target, self.coefficient);
        self.now
    }

    pub fn now(&self) -> f32 {
        self.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_relative_tolerance_is_the_snap_distance_in_db() {
        let derived = 10_f64.powf(f64::from(GAIN_SNAP_DB) / 20.0) - 1.0;
        assert!((f64::from(GAIN_SNAP_RELATIVE) - derived).abs() < 1e-8);
    }

    #[test]
    fn a_ramp_ends_exactly_on_the_target_and_a_reset_jumps() {
        for rate in [44_100, 176_400] {
            let mut ramp = GainRamp::new(rate, 0.0);
            let target = db_to_linear(3.0);
            let mut frames = 0;
            while ramp.next(target) != target {
                frames += 1;
                assert!(frames < 2_000_000);
            }
            assert_eq!(ramp.now(), target);
        }
        let mut ramp = GainRamp::new(176_400, 3.0);
        ramp.reset(-6.0);
        assert_eq!(ramp.now(), db_to_linear(-6.0));
        // A tiny change snaps at once; one just past the distance still eases.
        let c = smoothing_coefficient(176_400);
        let at3 = db_to_linear(3.0);
        assert_eq!(step(at3, db_to_linear(3.01), c), db_to_linear(3.01));
        let past = db_to_linear(3.06);
        let next = step(at3, past, c);
        assert!(next > at3 && next < past);
    }
}
