//! The band follower of the Now Playing visual effect, for drawings outside the page (the OpenRGB lighting, ADR 0061).
//!
//! A port of the page's `visualizerTimeConstants`, `stepVisualizerBands`, `visualizerLowMean`, `stepVisualizerBass`,
//! `visualizerTargetsFromBands` and `visualizerMixTargets` (`src/lib/now-playing-visualizer.js`); both are checked
//! against `tests/fixtures/visualizer-follower-vectors.json`, so the lights move exactly like the page's effect.
//! Every step is frame-rate independent (two steps of `dt / 2` equal one step of `dt`).

use crate::BANDS;

/// The bands the bass kick reads (the lowest six).
pub const BASS_BANDS: usize = 6;

/// Attack and release time constants (seconds) for a smoothing percentage: 0 follows the data at once; attack is
/// faster than release so beats still hit.
pub fn time_constants(smoothing_percent: f64) -> (f64, f64) {
    let s = if smoothing_percent.is_finite() {
        smoothing_percent.clamp(0.0, 100.0) / 100.0
    } else {
        0.0
    };
    let retention = 0.9 * s;
    let base = if retention > 0.0 {
        -1.0 / (60.0 * retention.ln())
    } else {
        0.0
    };
    (base / 2.5, base / 0.6)
}

fn follow_factor(dt: f64, tau: f64) -> f64 {
    if tau.is_nan() || tau <= 0.0 {
        return 1.0;
    }
    if dt.is_nan() || dt <= 0.0 {
        return 0.0;
    }
    1.0 - (-dt / tau).exp()
}

/// Moves `shown` toward `target` for `dt` seconds; a missing target counts as 0. Returns the mean shown level.
pub fn step_bands(shown: &mut [f32], target: &[f32], dt: f64, smoothing_percent: f64) -> f32 {
    let (attack_sec, release_sec) = time_constants(smoothing_percent);
    let attack = follow_factor(dt, attack_sec);
    let release = follow_factor(dt, release_sec);
    let mut sum = 0.0f64;
    for (index, value) in shown.iter_mut().enumerate() {
        let current = f64::from(*value);
        let goal = target.get(index).copied().map_or(0.0, f64::from);
        let factor = if goal > current { attack } else { release };
        let next = current + (goal - current) * factor;
        *value = next as f32;
        sum += next;
    }
    if shown.is_empty() {
        0.0
    } else {
        (sum / shown.len() as f64) as f32
    }
}

/// The mean of the lowest [`BASS_BANDS`] shown levels (one spectrum).
pub fn low_mean(shown: &[f32]) -> f32 {
    let sum: f64 = (0..BASS_BANDS)
        .map(|index| shown.get(index).copied().map_or(0.0, f64::from))
        .sum();
    (sum / BASS_BANDS as f64) as f32
}

fn per_frame_factor(k: f64, dt: f64) -> f64 {
    if dt > 0.0 {
        1.0 - (1.0 - k).powf(dt * 60.0)
    } else {
        0.0
    }
}

/// The bass kick: the part of the low mean above 0.45, doubled; rises with 0.5 and falls with 0.08 per 1/60 s.
pub fn step_bass(bass: f32, low_mean: f32, dt: f64) -> f32 {
    let bass = f64::from(bass);
    let low = f64::from(low_mean);
    let goal = (low - 0.45).max(0.0) * 2.0;
    let k = if low > bass { 0.5 } else { 0.08 };
    (bass + (goal - bass) * per_frame_factor(k, dt)) as f32
}

/// The 96 event bytes (left 48, then right 48) scaled by the sensitivity and mixed to one spectrum of 0..1 targets
/// (the mean of left and right). A shorter list (mono) feeds both channels; missing values count as 0.
pub fn mixed_targets(bands: &[u8], sensitivity_percent: f64) -> [f32; BANDS] {
    let gain = if sensitivity_percent.is_finite() {
        sensitivity_percent.max(0.0) / 100.0
    } else {
        0.0
    };
    let stereo = bands.len() > BANDS;
    let target = |index: usize| -> f32 {
        let source = if index < BANDS || stereo {
            index
        } else {
            index - BANDS
        };
        let raw = bands.get(source).copied().map_or(0.0, f64::from);
        ((raw / 255.0) * gain).clamp(0.0, 1.0) as f32
    };
    let mut out = [0.0f32; BANDS];
    for (index, value) in out.iter_mut().enumerate() {
        *value = (target(index) + target(index + BANDS)) / 2.0;
    }
    out
}

/// The follower's state for one spectrum: the shown levels, their mean and the bass kick.
#[derive(Clone, Debug)]
pub struct Follower {
    pub shown: [f32; BANDS],
    pub mean: f32,
    pub bass: f32,
}

impl Default for Follower {
    fn default() -> Self {
        Self {
            shown: [0.0; BANDS],
            mean: 0.0,
            bass: 0.0,
        }
    }
}

impl Follower {
    /// One frame: `bands` are the event bytes, `dt` the seconds since the previous frame.
    pub fn step(
        &mut self,
        bands: &[u8],
        dt: f64,
        sensitivity_percent: f64,
        smoothing_percent: f64,
    ) {
        let targets = mixed_targets(bands, sensitivity_percent);
        self.mean = step_bands(&mut self.shown, &targets, dt, smoothing_percent);
        self.bass = step_bass(self.bass, low_mean(&self.shown), dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const TOLERANCE: f64 = 1e-5;

    fn vectors() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/visualizer-follower-vectors.json"
        ))
        .expect("vectors")
    }

    fn floats(value: &Value) -> Vec<f64> {
        value
            .as_array()
            .expect("array")
            .iter()
            .map(|v| v.as_f64().expect("number"))
            .collect()
    }

    fn close(actual: f64, expected: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "{what}: {actual} != {expected}"
        );
    }

    #[test]
    fn the_time_constants_match_the_page() {
        for case in vectors()["timeConstants"].as_array().unwrap() {
            let smoothing = case["smoothingPercent"].as_f64().unwrap();
            let (attack, release) = time_constants(smoothing);
            close(attack, case["attackSec"].as_f64().unwrap(), "attack");
            close(release, case["releaseSec"].as_f64().unwrap(), "release");
        }
    }

    #[test]
    fn the_band_steps_match_the_page() {
        for run in vectors()["bandSteps"].as_array().unwrap() {
            let smoothing = run["smoothingPercent"].as_f64().unwrap();
            let mut shown: Vec<f32> = floats(&run["start"]).iter().map(|&v| v as f32).collect();
            for step in run["steps"].as_array().unwrap() {
                let target: Vec<f32> = floats(&step["target"]).iter().map(|&v| v as f32).collect();
                let mean = step_bands(&mut shown, &target, step["dt"].as_f64().unwrap(), smoothing);
                for (actual, expected) in shown.iter().zip(floats(&step["shown"])) {
                    close(f64::from(*actual), expected, "shown");
                }
                close(f64::from(mean), step["mean"].as_f64().unwrap(), "mean");
            }
        }
    }

    #[test]
    fn the_bass_kick_matches_the_page() {
        let vectors = vectors();
        let mut bass = 0.0;
        for step in vectors["bass"].as_array().unwrap() {
            bass = step_bass(
                bass,
                step["lowMean"].as_f64().unwrap() as f32,
                step["dt"].as_f64().unwrap(),
            );
            close(f64::from(bass), step["bass"].as_f64().unwrap(), "bass");
        }
        for case in vectors["lowMeans"].as_array().unwrap() {
            let shown: Vec<f32> = floats(&case["shown"]).iter().map(|&v| v as f32).collect();
            close(
                f64::from(low_mean(&shown)),
                case["lowMean"].as_f64().unwrap(),
                "low mean",
            );
        }
    }

    #[test]
    fn the_targets_match_the_page() {
        let bands: Vec<u8> = (0..96).map(|i| ((i * 37) % 256) as u8).collect();
        for case in vectors()["targetCases"].as_array().unwrap() {
            let mixed = mixed_targets(&bands, case["sensitivityPercent"].as_f64().unwrap());
            for (actual, expected) in mixed.iter().zip(floats(&case["mixed"])) {
                close(f64::from(*actual), expected, "mixed");
            }
        }
    }

    #[test]
    fn two_half_steps_equal_one_step() {
        let mut once = Follower::default();
        let mut twice = Follower::default();
        let bands = [200u8; 96];
        once.step(&bands, 0.02, 100.0, 60.0);
        twice.step(&bands, 0.01, 100.0, 60.0);
        twice.step(&bands, 0.01, 100.0, 60.0);
        for (a, b) in once.shown.iter().zip(twice.shown.iter()) {
            assert!((a - b).abs() < 1e-5);
        }
    }
}
