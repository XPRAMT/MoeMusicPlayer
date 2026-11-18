//! Beat events (onsets) from the band levels: one detector for the low, the mid and the high bands.
//!
//! Shared analysis like the bands themselves: the OpenRGB lighting reads it (ADR 0061), the page's effects may later.
//! Pure and single-threaded; a caller steps an [`OnsetDetector`] once per analysis frame with that frame's band levels
//! (0..1, one spectrum of [`BANDS`], e.g. [`crate::follower::mixed_targets`] at 100 % sensitivity) and the seconds
//! since the previous frame, and gets a [`BeatFrame`].
//!
//! How a frame is made, per group ([`GROUP_BANDS`]):
//! - Every band has a **lagged level** that follows the band with the time constant [`OnsetParams::lag_seconds`]. The
//!   group's **flux** is the mean over its bands of how far the level is above its lagged level (only rises count).
//!   Measuring the rise against a level that lags by time, not against the previous frame, makes the flux independent
//!   of the frame rate.
//! - The **threshold** is the running mean of the flux (time constant [`OnsetParams::mean_seconds`], taken before this
//!   frame) times [`OnsetParams::threshold_factor`] plus [`OnsetParams::threshold_floor`].
//! - An **onset** is a flux above the threshold while the group is armed and at least
//!   [`OnsetParams::refractory_seconds`] passed since its last onset. Any flux above the threshold disarms the group
//!   (also one that came too early: it is dropped, not delivered late); the group is armed again once the flux is back
//!   at or below the threshold times [`OnsetParams::rearm_ratio`]. So one drum hit, or the start of a held tone, gives
//!   one event.
//! - The **strength** is how far the flux was above the threshold, [`OnsetParams::strength_span`] mapping to 1.
//! - The **energy** is the mean level of the group, followed with separate attack and release time constants.
//!
//! The first frame after [`OnsetDetector::new`] / [`OnsetDetector::reset`], and a frame that comes more than
//! [`OnsetParams::max_gap_seconds`] after the previous one, only take over the levels (no onset): audio that is
//! already sounding when the analysis starts is not a beat. A frame with a zero, negative or non-finite time step
//! changes nothing and reports no onset. Silence has no flux, so it never gives an onset.
//!
//! Nothing allocates; the same inputs always give the same outputs.

use crate::BANDS;

/// The low group ends and the mid group starts near this frequency.
pub const LOW_MID_HZ: f32 = 250.0;
/// The mid group ends and the high group starts near this frequency.
pub const MID_HIGH_HZ: f32 = 2_000.0;
/// First band of the mid group: the band edge nearest [`LOW_MID_HZ`] (about 256 Hz with the bands' full 60 Hz–20 kHz
/// range; a sample rate under 40 kHz lowers the top edge and with it every edge).
pub const MID_FIRST_BAND: usize = 12;
/// First band of the high group: the band edge nearest [`MID_HIGH_HZ`] (about 2006 Hz).
pub const HIGH_FIRST_BAND: usize = 29;
/// Number of groups: low, mid, high.
pub const GROUPS: usize = 3;
/// The half-open band range of the low, the mid and the high group.
pub const GROUP_BANDS: [(usize, usize); GROUPS] = [
    (0, MID_FIRST_BAND),
    (MID_FIRST_BAND, HIGH_FIRST_BAND),
    (HIGH_FIRST_BAND, BANDS),
];

/// Default of [`OnsetParams::lag_seconds`].
pub const DEFAULT_LAG_SECONDS: f32 = 0.06;
/// Default of [`OnsetParams::mean_seconds`].
pub const DEFAULT_MEAN_SECONDS: f32 = 1.0;
/// Default of [`OnsetParams::threshold_factor`].
pub const DEFAULT_THRESHOLD_FACTOR: f32 = 1.5;
/// Default of [`OnsetParams::threshold_floor`].
pub const DEFAULT_THRESHOLD_FLOOR: f32 = 0.03;
/// Default of [`OnsetParams::refractory_seconds`].
pub const DEFAULT_REFRACTORY_SECONDS: f32 = 0.12;
/// Default of [`OnsetParams::rearm_ratio`].
pub const DEFAULT_REARM_RATIO: f32 = 0.7;
/// Default of [`OnsetParams::strength_span`].
pub const DEFAULT_STRENGTH_SPAN: f32 = 0.2;
/// Default of [`OnsetParams::energy_attack_seconds`].
pub const DEFAULT_ENERGY_ATTACK_SECONDS: f32 = 0.02;
/// Default of [`OnsetParams::energy_release_seconds`].
pub const DEFAULT_ENERGY_RELEASE_SECONDS: f32 = 0.2;
/// Default of [`OnsetParams::max_gap_seconds`].
pub const DEFAULT_MAX_GAP_SECONDS: f32 = 0.25;

/// Every tunable of the detector (the same values for the three groups). A caller may pass different values on any
/// frame; they apply from that frame on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnsetParams {
    /// Time constant with which a band's lagged level follows the band; a rise is measured against it.
    pub lag_seconds: f32,
    /// Time constant of the running mean of the flux (the adaptive part of the threshold).
    pub mean_seconds: f32,
    /// The running mean of the flux is multiplied by this.
    pub threshold_factor: f32,
    /// Added to the threshold: the smallest flux (0..1) that can be an onset.
    pub threshold_floor: f32,
    /// The shortest time between two onsets of one group.
    pub refractory_seconds: f32,
    /// After a flux above the threshold the group is armed again when the flux is at or below the threshold times
    /// this (clamped to 0..1).
    pub rearm_ratio: f32,
    /// A flux this far above the threshold gives strength 1.
    pub strength_span: f32,
    /// Time constant of the energy when the group's mean level is above it.
    pub energy_attack_seconds: f32,
    /// Time constant of the energy when the group's mean level is below it.
    pub energy_release_seconds: f32,
    /// A frame that comes later than this after the previous one starts over (takes over the levels, no onset).
    pub max_gap_seconds: f32,
}

impl Default for OnsetParams {
    fn default() -> Self {
        Self {
            lag_seconds: DEFAULT_LAG_SECONDS,
            mean_seconds: DEFAULT_MEAN_SECONDS,
            threshold_factor: DEFAULT_THRESHOLD_FACTOR,
            threshold_floor: DEFAULT_THRESHOLD_FLOOR,
            refractory_seconds: DEFAULT_REFRACTORY_SECONDS,
            rearm_ratio: DEFAULT_REARM_RATIO,
            strength_span: DEFAULT_STRENGTH_SPAN,
            energy_attack_seconds: DEFAULT_ENERGY_ATTACK_SECONDS,
            energy_release_seconds: DEFAULT_ENERGY_RELEASE_SECONDS,
            max_gap_seconds: DEFAULT_MAX_GAP_SECONDS,
        }
    }
}

macro_rules! onset_fields {
    ($( $name:ident = $default:expr; )*) => {
        impl OnsetParams {
            /// Every field's name and default, in declaration order (for a caller that tunes them by name).
            pub const FIELDS: &'static [(&'static str, f32)] = &[
                $( (stringify!($name), $default), )*
            ];

            /// The value of the field called `name`.
            pub fn get(&self, name: &str) -> Option<f32> {
                match name {
                    $( stringify!($name) => Some(self.$name), )*
                    _ => None,
                }
            }

            /// Sets the field called `name`. `false` (and nothing changed) for an unknown name or a non-finite value.
            pub fn set(&mut self, name: &str, value: f32) -> bool {
                if !value.is_finite() {
                    return false;
                }
                match name {
                    $( stringify!($name) => { self.$name = value; true } )*
                    _ => false,
                }
            }
        }
    };
}

onset_fields! {
    lag_seconds = DEFAULT_LAG_SECONDS;
    mean_seconds = DEFAULT_MEAN_SECONDS;
    threshold_factor = DEFAULT_THRESHOLD_FACTOR;
    threshold_floor = DEFAULT_THRESHOLD_FLOOR;
    refractory_seconds = DEFAULT_REFRACTORY_SECONDS;
    rearm_ratio = DEFAULT_REARM_RATIO;
    strength_span = DEFAULT_STRENGTH_SPAN;
    energy_attack_seconds = DEFAULT_ENERGY_ATTACK_SECONDS;
    energy_release_seconds = DEFAULT_ENERGY_RELEASE_SECONDS;
    max_gap_seconds = DEFAULT_MAX_GAP_SECONDS;
}

/// One group's result for a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GroupBeat {
    /// A beat started in this frame.
    pub onset: bool,
    /// How far the flux was above the threshold, 0..1; 0 without an onset.
    pub strength: f32,
    /// The group's smoothed mean level, 0..1.
    pub energy: f32,
}

/// The beat events of one analysis frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BeatFrame {
    pub low: GroupBeat,
    pub mid: GroupBeat,
    pub high: GroupBeat,
}

impl BeatFrame {
    /// The groups in the order of [`GROUP_BANDS`].
    pub fn groups(&self) -> [GroupBeat; GROUPS] {
        [self.low, self.mid, self.high]
    }

    /// For a reader that only keeps the newest frame: takes over the onsets of an `older` frame that was never read
    /// (the stronger strength wins), so replacing it does not lose a beat. The energies stay this frame's.
    pub fn keep_onsets_of(&mut self, older: &BeatFrame) {
        for (newer, older) in [
            (&mut self.low, &older.low),
            (&mut self.mid, &older.mid),
            (&mut self.high, &older.high),
        ] {
            if older.onset {
                newer.onset = true;
                newer.strength = newer.strength.max(older.strength);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct GroupState {
    /// Running mean of the flux.
    mean_flux: f32,
    /// Seconds since the last onset.
    since_onset: f32,
    armed: bool,
    energy: f32,
}

const GROUP_START: GroupState = GroupState {
    mean_flux: 0.0,
    since_onset: f32::INFINITY,
    armed: true,
    energy: 0.0,
};

/// The onset detectors of the three groups and the lagged band levels they share.
#[derive(Clone, Debug)]
pub struct OnsetDetector {
    lagged: [f32; BANDS],
    groups: [GroupState; GROUPS],
    /// Whether a frame's levels were taken over since the last reset.
    primed: bool,
}

impl Default for OnsetDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// The share of the way to the goal a follower with time constant `tau` moves in `dt` seconds.
fn follow_factor(dt: f32, tau: f32) -> f32 {
    if tau.is_nan() || tau <= 0.0 {
        return 1.0;
    }
    1.0 - (-dt / tau).exp()
}

fn level(bands: &[f32], index: usize) -> f32 {
    match bands.get(index) {
        Some(value) if value.is_finite() => value.clamp(0.0, 1.0),
        _ => 0.0,
    }
}

impl OnsetDetector {
    pub fn new() -> Self {
        Self {
            lagged: [0.0; BANDS],
            groups: [GROUP_START; GROUPS],
            primed: false,
        }
    }

    /// Forgets everything: the next frame only takes over its levels.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One analysis frame: `bands` are the [`BANDS`] levels (0..1; missing or non-finite values count as 0), `dt` the
    /// seconds since the previous frame.
    pub fn step(&mut self, bands: &[f32], dt: f32, params: &OnsetParams) -> BeatFrame {
        if !self.primed || dt > params.max_gap_seconds {
            self.prime(bands);
            return self.quiet_frame();
        }
        if dt.is_nan() || dt <= 0.0 {
            return self.quiet_frame();
        }
        let lag = follow_factor(dt, params.lag_seconds);
        let mean = follow_factor(dt, params.mean_seconds);
        let attack = follow_factor(dt, params.energy_attack_seconds);
        let release = follow_factor(dt, params.energy_release_seconds);
        let rearm_ratio = if params.rearm_ratio.is_nan() {
            1.0
        } else {
            params.rearm_ratio.clamp(0.0, 1.0)
        };
        let mut beats = [GroupBeat::default(); GROUPS];
        for (group, &(start, end)) in GROUP_BANDS.iter().enumerate() {
            let mut rise = 0.0f32;
            let mut sum = 0.0f32;
            for index in start..end {
                let now = level(bands, index);
                let lagged = &mut self.lagged[index];
                rise += (now - *lagged).max(0.0);
                sum += now;
                *lagged += (now - *lagged) * lag;
            }
            let count = (end - start) as f32;
            let flux = rise / count;
            let state = &mut self.groups[group];
            let threshold = state.mean_flux * params.threshold_factor + params.threshold_floor;
            state.since_onset += dt;
            let above = flux > 0.0 && flux > threshold;
            let onset = above && state.armed && state.since_onset >= params.refractory_seconds;
            if above {
                state.armed = false;
            } else if flux <= threshold * rearm_ratio {
                state.armed = true;
            }
            let mut strength = 0.0;
            if onset {
                state.since_onset = 0.0;
                strength = if params.strength_span > 0.0 {
                    ((flux - threshold) / params.strength_span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
            }
            state.mean_flux += (flux - state.mean_flux) * mean;
            let goal = sum / count;
            let factor = if goal > state.energy { attack } else { release };
            state.energy += (goal - state.energy) * factor;
            beats[group] = GroupBeat {
                onset,
                strength,
                energy: state.energy,
            };
        }
        BeatFrame {
            low: beats[0],
            mid: beats[1],
            high: beats[2],
        }
    }

    /// Starts over from `bands`: they become the lagged levels and the energies; what sounds now is not a beat.
    fn prime(&mut self, bands: &[f32]) {
        self.primed = true;
        for (index, lagged) in self.lagged.iter_mut().enumerate() {
            *lagged = level(bands, index);
        }
        for (state, &(start, end)) in self.groups.iter_mut().zip(GROUP_BANDS.iter()) {
            let sum: f32 = self.lagged[start..end].iter().sum();
            *state = GroupState {
                energy: sum / (end - start) as f32,
                ..GROUP_START
            };
        }
    }

    /// A frame without onsets that carries the current energies.
    fn quiet_frame(&self) -> BeatFrame {
        let quiet = |group: usize| GroupBeat {
            onset: false,
            strength: 0.0,
            energy: self.groups[group].energy,
        };
        BeatFrame {
            low: quiet(0),
            mid: quiet(1),
            high: quiet(2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_is_reachable_by_name() {
        let defaults = OnsetParams::default();
        let mut params = defaults;
        // Naming every field here makes a new field a compile error until it is listed in `onset_fields!`.
        let OnsetParams {
            lag_seconds: _,
            mean_seconds: _,
            threshold_factor: _,
            threshold_floor: _,
            refractory_seconds: _,
            rearm_ratio: _,
            strength_span: _,
            energy_attack_seconds: _,
            energy_release_seconds: _,
            max_gap_seconds: _,
        } = defaults;
        assert_eq!(OnsetParams::FIELDS.len(), 10);
        for (index, &(name, default)) in OnsetParams::FIELDS.iter().enumerate() {
            assert_eq!(defaults.get(name), Some(default), "{name}");
            let value = 100.0 + index as f32;
            assert!(params.set(name, value));
            assert_eq!(params.get(name), Some(value));
            assert!(!params.set(name, f32::NAN));
            assert_eq!(params.get(name), Some(value));
        }
        assert_eq!(params.get("nope"), None);
        assert!(!params.set("nope", 1.0));
    }
    use crate::{HIGH_HZ, LOW_HZ};
    use serde_json::Value;

    const LOW: usize = 0;
    const MID: usize = 1;
    const HIGH: usize = 2;

    /// Peak level and decay time constant of a synthetic drum hit.
    const HIT_PEAK: f32 = 0.9;
    const HIT_DECAY_SECONDS: f64 = 0.08;

    /// The level of a group's bands at `time`: [`HIT_PEAK`] at each hit, decaying exponentially after it.
    fn hit_level(hits: &[f64], time: f64, peak: f32, decay: f64) -> f32 {
        hits.iter()
            .rev()
            .find(|&&hit| hit <= time)
            .map_or(0.0, |&hit| peak * (-(time - hit) / decay).exp() as f32)
    }

    fn frame_of(levels: [f32; GROUPS]) -> [f32; BANDS] {
        let mut bands = [0.0; BANDS];
        for (&(start, end), level) in GROUP_BANDS.iter().zip(levels) {
            bands[start..end].fill(level);
        }
        bands
    }

    /// Steps a detector over `times` (seconds, ascending; the first one only primes) and returns, per group, the
    /// times of the frames with an onset.
    fn onsets(
        times: &[f64],
        params: &OnsetParams,
        levels: impl Fn(f64) -> [f32; GROUPS],
    ) -> [Vec<f64>; GROUPS] {
        let mut detector = OnsetDetector::new();
        let mut found: [Vec<f64>; GROUPS] = Default::default();
        let mut last = times[0];
        for &time in times {
            let beat = detector.step(&frame_of(levels(time)), (time - last) as f32, params);
            last = time;
            for (group, result) in beat.groups().iter().enumerate() {
                assert!((0.0..=1.0).contains(&result.strength));
                assert!((0.0..=1.0).contains(&result.energy));
                assert!(result.onset || result.strength == 0.0);
                if result.onset {
                    found[group].push(time);
                }
            }
        }
        found
    }

    fn steady(frame_hz: f64, seconds: f64) -> Vec<f64> {
        (0..(seconds * frame_hz).round() as usize)
            .map(|frame| frame as f64 / frame_hz)
            .collect()
    }

    /// Frame times whose steps alternate between 9 ms and 26 ms.
    fn jittered(seconds: f64) -> Vec<f64> {
        let mut times = vec![0.0];
        let mut time = 0.0;
        while time < seconds {
            time += if times.len().is_multiple_of(2) {
                0.009
            } else {
                0.026
            };
            times.push(time);
        }
        times
    }

    /// A kick every 0.5 s (120 BPM), the first at 0.26 s.
    fn kicks(seconds: f64) -> Vec<f64> {
        (0..)
            .map(|kick| 0.26 + 0.5 * kick as f64)
            .take_while(|&time| time < seconds - 0.1)
            .collect()
    }

    /// Exactly one onset per hit, in the frame of the hit or within `within` seconds after it.
    fn assert_one_per_hit(found: &[f64], hits: &[f64], within: f64, what: &str) {
        assert_eq!(found.len(), hits.len(), "{what}: {found:?} for {hits:?}");
        for (onset, hit) in found.iter().zip(hits) {
            assert!(
                *onset >= *hit && *onset <= *hit + within,
                "{what}: onset at {onset} for the hit at {hit}"
            );
        }
    }

    #[test]
    fn the_groups_split_at_the_band_edges_nearest_the_named_frequencies() {
        let edge = |band: usize| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(band as f32 / BANDS as f32);
        for (first_band, hz) in [(MID_FIRST_BAND, LOW_MID_HZ), (HIGH_FIRST_BAND, MID_HIGH_HZ)] {
            let distance = |band: usize| (edge(band) / hz).ln().abs();
            assert!(distance(first_band) < distance(first_band - 1));
            assert!(distance(first_band) < distance(first_band + 1));
        }
        assert_eq!(GROUP_BANDS[LOW].0, 0);
        assert_eq!(GROUP_BANDS[HIGH].1, BANDS);
        assert_eq!(GROUP_BANDS[LOW].1, GROUP_BANDS[MID].0);
        assert_eq!(GROUP_BANDS[MID].1, GROUP_BANDS[HIGH].0);
    }

    #[test]
    fn a_kick_pattern_gives_one_low_onset_per_kick_at_any_frame_rate() {
        let params = OnsetParams::default();
        let hits = kicks(8.0);
        assert_eq!(hits.len(), 16);
        let levels = |time: f64| {
            [
                hit_level(&hits, time, HIT_PEAK, HIT_DECAY_SECONDS),
                0.0,
                0.0,
            ]
        };
        for (what, times, within) in [
            ("60 Hz", steady(60.0, 8.0), 1.0 / 60.0),
            ("30 Hz", steady(30.0, 8.0), 1.0 / 30.0),
            ("144 Hz", steady(144.0, 8.0), 1.0 / 144.0),
            ("jittered", jittered(8.0), 0.026),
        ] {
            let found = onsets(&times, &params, levels);
            assert_one_per_hit(&found[LOW], &hits, within + 1e-9, what);
            assert!(found[MID].is_empty() && found[HIGH].is_empty(), "{what}");
        }
    }

    #[test]
    fn a_hi_hat_pattern_triggers_the_high_group_only() {
        let params = OnsetParams::default();
        // Eighth notes at 120 BPM, short hits.
        let hits: Vec<f64> = (0..30).map(|hit| 0.13 + 0.25 * hit as f64).collect();
        let levels = |time: f64| [0.0, 0.0, hit_level(&hits, time, 0.7, 0.03)];
        for (what, times, within) in [
            ("60 Hz", steady(60.0, 8.0), 1.0 / 60.0),
            ("30 Hz", steady(30.0, 8.0), 1.0 / 30.0),
        ] {
            let found = onsets(&times, &params, levels);
            assert_one_per_hit(&found[HIGH], &hits, within + 1e-9, what);
            assert!(found[LOW].is_empty() && found[MID].is_empty(), "{what}");
        }
    }

    #[test]
    fn a_sustained_tone_gives_one_onset_then_none() {
        let params = OnsetParams::default();
        let levels = |time: f64| [0.0, if time >= 0.5 { 0.8 } else { 0.0 }, 0.0];
        for times in [steady(60.0, 10.0), steady(30.0, 10.0), jittered(10.0)] {
            let found = onsets(&times, &params, levels);
            assert_eq!(found[MID].len(), 1, "{:?}", found[MID]);
            assert!((0.5..0.54).contains(&found[MID][0]));
            assert!(found[LOW].is_empty() && found[HIGH].is_empty());
        }
    }

    #[test]
    fn silence_and_a_frame_without_new_audio_give_no_onset() {
        let params = OnsetParams::default();
        let found = onsets(&steady(60.0, 5.0), &params, |_| [0.0; GROUPS]);
        assert!(found.iter().all(Vec::is_empty));

        // The same frame again with no time passed changes nothing, even in the middle of a hit.
        let mut detector = OnsetDetector::new();
        detector.step(&[0.0; BANDS], 0.0, &params);
        let loud = frame_of([0.9, 0.9, 0.9]);
        for dt in [0.0, -1.0, f32::NAN] {
            let before = detector.clone();
            let beat = detector.step(&loud, dt, &params);
            assert!(beat.groups().iter().all(|group| !group.onset), "{dt}");
            assert_eq!(detector.lagged, before.lagged);
        }
        let beat = detector.step(&loud, 1.0 / 60.0, &params);
        assert!(beat.groups().iter().all(|group| group.onset));
        // Repeating that frame as time goes on (nothing new) gives no further onset.
        for _ in 0..600 {
            let beat = detector.step(&loud, 1.0 / 60.0, &params);
            assert!(beat.groups().iter().all(|group| !group.onset));
        }
    }

    #[test]
    fn audio_already_sounding_at_the_start_or_after_a_gap_is_not_a_beat() {
        let params = OnsetParams::default();
        let loud = frame_of([0.9, 0.9, 0.9]);
        let mut detector = OnsetDetector::new();
        for dt in [0.0, 1.0 / 60.0, 1.0 / 60.0] {
            let beat = detector.step(&loud, dt, &params);
            assert!(beat.groups().iter().all(|group| !group.onset));
            assert!(beat.groups().iter().all(|group| group.energy > 0.89));
        }
        // Silence, then a gap longer than the limit: the loud frame after it only primes.
        for _ in 0..60 {
            detector.step(&[0.0; BANDS], 1.0 / 60.0, &params);
        }
        let beat = detector.step(&loud, params.max_gap_seconds + 0.01, &params);
        assert!(beat.groups().iter().all(|group| !group.onset));
        // Without the gap it is a beat; after a reset it is not.
        for _ in 0..60 {
            detector.step(&[0.0; BANDS], 1.0 / 60.0, &params);
        }
        let beat = detector.step(&loud, 1.0 / 60.0, &params);
        assert!(beat.groups().iter().all(|group| group.onset));
        detector.reset();
        let beat = detector.step(&loud, 1.0 / 60.0, &params);
        assert!(beat.groups().iter().all(|group| !group.onset));
    }

    #[test]
    fn the_refractory_time_drops_a_hit_that_comes_too_early() {
        // A short lag so the group is armed again long before the second hit: only the refractory time decides.
        let quick = OnsetParams {
            lag_seconds: 0.005,
            ..OnsetParams::default()
        };
        let hits = [0.2, 0.3, 1.0];
        let levels = |time: f64| [hit_level(&hits, time, HIT_PEAK, 0.01), 0.0, 0.0];
        let times = steady(120.0, 2.0);
        let found = onsets(&times, &quick, levels);
        assert_eq!(found[LOW].len(), 2, "{:?}", found[LOW]);
        assert!((found[LOW][0] - 0.2).abs() < 0.01 && (found[LOW][1] - 1.0).abs() < 0.01);
        // The dropped hit is not delivered once the refractory time ends.
        let short = OnsetParams {
            refractory_seconds: 0.05,
            ..quick
        };
        let found = onsets(&times, &short, levels);
        assert_eq!(found[LOW].len(), 3, "{:?}", found[LOW]);
    }

    #[test]
    fn the_parameters_apply_from_the_frame_they_are_passed_on() {
        // A soft hit is under a raised floor and over the default one.
        let hits = [0.5, 1.5];
        let levels = |time: f64| [0.0, hit_level(&hits, time, 0.2, HIT_DECAY_SECONDS), 0.0];
        let strict = OnsetParams {
            threshold_floor: 0.5,
            ..OnsetParams::default()
        };
        let mut detector = OnsetDetector::new();
        let mut found = Vec::new();
        for (frame, time) in steady(60.0, 2.5).into_iter().enumerate() {
            let params = if time < 1.0 {
                strict
            } else {
                OnsetParams::default()
            };
            let dt = if frame == 0 { 0.0 } else { 1.0 / 60.0 };
            if detector
                .step(&frame_of(levels(time)), dt, &params)
                .mid
                .onset
            {
                found.push(time);
            }
        }
        assert_one_per_hit(&found, &hits[1..], 1.0 / 60.0 + 1e-9, "after the change");
    }

    #[test]
    fn the_strength_grows_with_the_hit_and_the_energy_follows_the_level() {
        let params = OnsetParams::default();
        let strength_of = |peak: f32| {
            let mut detector = OnsetDetector::new();
            detector.step(&[0.0; BANDS], 0.0, &params);
            detector
                .step(&frame_of([peak, 0.0, 0.0]), 1.0 / 60.0, &params)
                .low
        };
        let (soft, medium, hard) = (strength_of(0.06), strength_of(0.12), strength_of(0.9));
        assert!(soft.onset && medium.onset && hard.onset);
        assert!(soft.strength > 0.0 && soft.strength < medium.strength);
        assert!(medium.strength < 1.0);
        assert_eq!(hard.strength, 1.0);
        assert!(!strength_of(0.02).onset, "under the floor");

        let mut detector = OnsetDetector::new();
        detector.step(&[0.0; BANDS], 0.0, &params);
        let mut beat = BeatFrame::default();
        for _ in 0..120 {
            beat = detector.step(&frame_of([0.0, 0.0, 0.6]), 1.0 / 60.0, &params);
        }
        assert!((beat.high.energy - 0.6).abs() < 1e-3);
        assert_eq!(beat.low.energy, 0.0);
        let after_attack = {
            let mut detector = OnsetDetector::new();
            detector.step(&[0.0; BANDS], 0.0, &params);
            detector
                .step(&frame_of([0.0, 0.0, 0.6]), 0.05, &params)
                .high
                .energy
        };
        let after_release = detector.step(&[0.0; BANDS], 0.05, &params).high.energy;
        assert!(after_attack > 0.5, "the attack is fast: {after_attack}");
        assert!(after_release > 0.4, "the release is slow: {after_release}");
    }

    #[test]
    fn an_unread_frame_hands_its_onsets_to_the_frame_that_replaces_it() {
        let older = BeatFrame {
            low: GroupBeat {
                onset: true,
                strength: 0.7,
                energy: 0.9,
            },
            high: GroupBeat {
                onset: true,
                strength: 0.2,
                energy: 0.1,
            },
            ..BeatFrame::default()
        };
        let mut newer = BeatFrame {
            low: GroupBeat {
                onset: false,
                strength: 0.0,
                energy: 0.5,
            },
            mid: GroupBeat {
                onset: false,
                strength: 0.0,
                energy: 0.3,
            },
            high: GroupBeat {
                onset: true,
                strength: 0.6,
                energy: 0.4,
            },
        };
        newer.keep_onsets_of(&older);
        assert_eq!(
            newer.low,
            GroupBeat {
                onset: true,
                strength: 0.7,
                energy: 0.5
            }
        );
        assert_eq!(
            newer.mid,
            GroupBeat {
                onset: false,
                strength: 0.0,
                energy: 0.3
            }
        );
        assert_eq!(
            newer.high,
            GroupBeat {
                onset: true,
                strength: 0.6,
                energy: 0.4
            }
        );
    }

    fn vectors() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/visualizer-onset-vectors.json"
        ))
        .expect("vectors")
    }

    #[test]
    fn shared_vectors() {
        let vectors = vectors();
        let number = |value: &Value| value.as_f64().expect("number");
        let groups = vectors["groups"].as_array().unwrap();
        assert_eq!(groups.len(), GROUPS);
        for (group, &(start, end)) in groups.iter().zip(GROUP_BANDS.iter()) {
            assert_eq!(group["firstBand"], start);
            assert_eq!(group["endBand"], end);
        }
        assert_eq!(number(&vectors["lowMidHz"]) as f32, LOW_MID_HZ);
        assert_eq!(number(&vectors["midHighHz"]) as f32, MID_HIGH_HZ);
        let defaults = &vectors["defaults"];
        let params = OnsetParams::default();
        for (name, value) in [
            ("lagSeconds", params.lag_seconds),
            ("meanSeconds", params.mean_seconds),
            ("thresholdFactor", params.threshold_factor),
            ("thresholdFloor", params.threshold_floor),
            ("refractorySeconds", params.refractory_seconds),
            ("rearmRatio", params.rearm_ratio),
            ("strengthSpan", params.strength_span),
            ("energyAttackSeconds", params.energy_attack_seconds),
            ("energyReleaseSeconds", params.energy_release_seconds),
            ("maxGapSeconds", params.max_gap_seconds),
        ] {
            assert_eq!(number(&defaults[name]) as f32, value, "{name}");
        }
        assert_eq!(defaults.as_object().unwrap().len(), 10);
        for case in vectors["sequences"].as_array().unwrap() {
            let frame_hz = number(&case["frameHz"]);
            let mut detector = OnsetDetector::new();
            let mut found: [Vec<u64>; GROUPS] = Default::default();
            let frames = case["frames"].as_u64().unwrap();
            let hits: Vec<Vec<f64>> = ["lowHits", "midHits", "highHits"]
                .iter()
                .map(|name| case[*name].as_array().unwrap().iter().map(number).collect())
                .collect();
            let peak = number(&case["peak"]) as f32;
            let decay = number(&case["decaySeconds"]);
            for frame in 0..frames {
                let time = frame as f64 / frame_hz;
                let levels = [
                    hit_level(&hits[LOW], time, peak, decay),
                    hit_level(&hits[MID], time, peak, decay),
                    hit_level(&hits[HIGH], time, peak, decay),
                ];
                let dt = if frame == 0 {
                    0.0
                } else {
                    (1.0 / frame_hz) as f32
                };
                let beat = detector.step(&frame_of(levels), dt, &params);
                for (group, result) in beat.groups().iter().enumerate() {
                    if result.onset {
                        found[group].push(frame);
                    }
                }
            }
            for (group, name) in ["lowOnsetFrames", "midOnsetFrames", "highOnsetFrames"]
                .iter()
                .enumerate()
            {
                let expected: Vec<u64> = case[*name]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_u64().unwrap())
                    .collect();
                assert_eq!(found[group], expected, "{} {name}", case["name"]);
            }
        }
    }
}
