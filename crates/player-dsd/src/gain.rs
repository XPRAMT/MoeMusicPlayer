//! The DSD gain curve, shared by both platforms (ADR 0016): the dB→linear mapping and the per-frame easing toward a
//! changed gain. Only WHERE the gain is applied differs: Windows multiplies it in [`crate::reader::DsdPcmReader`]
//! while converting (rodio plays that output almost at once), Android converts at a fixed 0 dB and the Kotlin
//! `DsdGainAudioProcessor` applies this same curve at the output stage, after Media3's prebuffer, so a change is heard
//! within the `AudioTrack` buffer. `DsdGainRules.kt` mirrors this file; `examples/generate_vectors.rs` writes the
//! shared vectors `tests/fixtures/dsd-gain-vectors.json` both are checked against.

/// Time constant of the gain smoothing: when the gain setting changes while a track plays, the gain eases to the new
/// value instead of jumping.
pub const GAIN_SMOOTHING_SECONDS: f64 = 0.3;

/// The eased gain snaps to the target once it is closer than this (linear).
pub const GAIN_SNAP_EPSILON: f32 = 1e-6;

/// Linear factor of a gain in dB.
pub fn db_to_linear(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}

/// Per-frame coefficient of the one-pole smoothing at `rate` frames per second.
pub fn smoothing_coefficient(rate: u32) -> f32 {
    (1.0 - (-1.0 / (GAIN_SMOOTHING_SECONDS * f64::from(rate))).exp()) as f32
}

/// One frame of easing from the linear gain `now` toward `target` (a no-op once they match).
pub fn step(now: f32, target: f32, coefficient: f32) -> f32 {
    if now == target {
        return now;
    }
    let next = now + (target - now) * coefficient;
    if (target - next).abs() < GAIN_SNAP_EPSILON {
        target
    } else {
        next
    }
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
    fn a_ramp_settles_next_to_the_target_and_a_reset_jumps() {
        let mut ramp = GainRamp::new(176_400, 0.0);
        let target = db_to_linear(3.0);
        let mut before = ramp.now();
        let mut frames = 0;
        loop {
            let gain = ramp.next(target);
            if gain == before {
                break;
            }
            before = gain;
            frames += 1;
            assert!(frames < 2_000_000);
        }
        // `f32` stops a few thousandths short (the step rounds away), well under 0.05 dB.
        assert!((20.0 * (target / ramp.now()).log10()).abs() < 0.05);
        ramp.reset(-6.0);
        assert_eq!(ramp.now(), db_to_linear(-6.0));
        assert_eq!(step(1.0 - 9e-7, 1.0, ramp.coefficient), 1.0);
    }
}
