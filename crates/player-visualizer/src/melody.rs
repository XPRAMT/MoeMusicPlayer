//! The voice / melody of the music from a frame's [`VoiceSpectrum`]: how strongly it sings and how high.
//!
//! Shared analysis like the bands and the beat events ([`crate::onset`]); the lighting reads it (ADR 0066). Pure and
//! single-threaded: a caller steps a [`MelodyTracker`] once per analysis frame with that frame's [`VoiceSpectrum`]
//! ([`crate::BandAnalyzer::stereo_bands_with_voice`]) and the seconds since the previous frame, and gets a
//! [`MelodyFrame`]. Everything works from the playing audio alone; the design and the defaults were chosen against
//! separated vocals of real songs (offline, not part of the app).
//!
//! The 48 band levels alone cannot do this (measured: their best combination follows the vocals far worse), so the
//! tracker reads the centre of the stereo image on a fine log-frequency grid instead.
//!
//! How a frame is made:
//! - **Pitch** (from [`VoiceSpectrum::centre`], the long FFT). The magnitudes are compressed (square root) and
//!   whitened: each grid point is divided by the mean of the points within [`MelodyParams::whiten_octaves`] around it
//!   (plus [`MelodyParams::whiten_floor`] of the frame's peak), so a loud region does not win by loudness alone. The
//!   **salience** of a candidate pitch is the sum of the whitened values at its first [`MelodyParams::harmonics`]
//!   harmonics, the `n`-th weighted by [`MelodyParams::harmonic_decay`]`^(n - 1)`; candidates run from
//!   [`MelodyParams::pitch_low_hz`] to [`MelodyParams::pitch_high_hz`]. The salience is smoothed over
//!   [`MelodyParams::salience_seconds`]. The pick is the candidate with the largest smoothed salience after two
//!   weights: candidates near the previous pick count up to [`MelodyParams::stay_ratio`] more (a bell
//!   [`MelodyParams::stay_semitones`] wide), and candidates far from the **register** (the slow mean of the picks
//!   while the voice sounds, time constant [`MelodyParams::register_seconds`]) count less (a bell
//!   [`MelodyParams::register_semitones`] wide). The pick is refined between grid points by a parabola.
//! - **Confidence**: how far the pick stands out, measured against how far it usually does in this song. The
//!   **stand-out ratio** of a frame is the picked salience over the mean salience of all candidates. Its usual value
//!   differs a lot from song to song (a dense arrangement gives every pitch less room), so a fixed scale is too strict
//!   for some songs and too loose for others. The **usual ratio** is therefore followed per song: the mean of the
//!   ratio's logarithm (a geometric mean, which a few very clear frames do not pull up) with time constant
//!   [`MelodyParams::confidence_usual_seconds`], moving only in frames whose unsmoothed level is at least
//!   [`MelodyParams::position_gate`] (so it describes the singing, and music without a voice barely moves it), and
//!   starting at [`MelodyParams::confidence_usual_start`]. The confidence is the frame's ratio over the usual ratio as
//!   it was before this frame, mapped from [`MelodyParams::confidence_low`]..[`MelodyParams::confidence_high`] to
//!   0..1. It tells how trustworthy the pitch is, not whether somebody sings. [`MelodyFrame::usual_stand_out`] tells
//!   the usual ratio.
//! - **Level** (from [`VoiceSpectrum::fast`], the short FFT, so it reacts within a frame or two). The loudness is the
//!   mean power of the grid points from [`MelodyParams::level_low_hz`] to [`MelodyParams::level_high_hz`] in dB (never
//!   under [`MelodyParams::level_floor_db`]). Two followers bracket it: the **floor** falls to it fast
//!   ([`MelodyParams::floor_fall_seconds`]) and rises slowly ([`MelodyParams::floor_rise_seconds`]), so it sits at the
//!   accompaniment's level between phrases; the **reference** rises fast ([`MelodyParams::reference_rise_seconds`])
//!   and falls very slowly ([`MelodyParams::reference_fall_seconds`]), so it sits at the loud singing. The level is 0
//!   at the floor plus [`MelodyParams::floor_margin_db`] and 1 at the reference minus
//!   [`MelodyParams::level_headroom_db`] (the two at least [`MelodyParams::level_span_db`] apart), then smoothed with
//!   [`MelodyParams::level_attack_seconds`] / [`MelodyParams::level_release_seconds`] (the slow attack keeps a drum hit
//!   in the centre from flashing the voice).
//! - **Position**: the picked pitch on a log scale from [`MelodyParams::position_low_hz`] (0) to
//!   [`MelodyParams::position_high_hz`] (1). It follows the pick with [`MelodyParams::position_seconds`] only while
//!   the unsmoothed level is at least [`MelodyParams::position_gate`]; otherwise it holds, so it does not wander in
//!   breaths and gaps.
//! - **Range** (a prototype, off by default): with [`MelodyParams::position_adaptive`] at 0.5 or more the position is
//!   measured in the singer's own recent range instead of that fixed one, so a song that uses a few notes still moves
//!   the position over most of 0..1. The range is two followers of the log pitch, a low and a high end. They only
//!   move in frames whose unsmoothed level is at least [`MelodyParams::position_gate`] and whose confidence is at
//!   least [`MelodyParams::range_confidence`]: a pitch outside the range pulls the end it passed out to it with
//!   [`MelodyParams::range_expand_seconds`], and a pitch inside draws both ends slowly toward it with
//!   [`MelodyParams::range_shrink_seconds`], so the range forgets notes that are no longer sung. The range the
//!   position is measured in is never narrower than [`MelodyParams::range_min_semitones`]: a narrower one is widened
//!   about its middle. It starts that wide around [`MelodyParams::register_start_hz`]. The followers run whether or
//!   not the position reads them, so turning it on in the middle of a song uses the range sung so far; the smoothing
//!   and the gate of the position are the same either way. [`MelodyFrame::range_low_hz`] and
//!   [`MelodyFrame::range_high_hz`] tell the pitches at position 0 and 1.
//!
//! Every smoothing is a time constant applied with the frame's time step, so the result does not depend on the frame
//! rate. The first frame after [`MelodyTracker::new`] / [`MelodyTracker::reset`], and a frame that comes more than
//! [`MelodyParams::max_gap_seconds`] after the previous one, start over (the range and the usual stand-out ratio
//! too: they are the starting ones again). A frame with a zero, negative or non-finite time step changes nothing and
//! returns the previous result.
//!
//! Nothing allocates; the same inputs always give the same outputs.

use crate::{VoiceSpectrum, VOICE_BINS, VOICE_BINS_PER_OCTAVE, VOICE_LOW_HZ};

/// The most harmonics a candidate's salience can sum ([`MelodyParams::harmonics`] is clamped to 1..=this).
pub const MAX_HARMONICS: usize = 8;

/// Every tunable of the tracker. A caller may pass different values on any frame; they apply from that frame on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MelodyParams {
    /// Lowest candidate pitch.
    pub pitch_low_hz: f32,
    /// Highest candidate pitch.
    pub pitch_high_hz: f32,
    /// Harmonics summed per candidate (rounded, 1..=[`MAX_HARMONICS`]).
    pub harmonics: f32,
    /// Weight of each further harmonic relative to the one before.
    pub harmonic_decay: f32,
    /// Width of the window whose mean a grid point is divided by.
    pub whiten_octaves: f32,
    /// Added to that mean: this share of the frame's largest compressed magnitude.
    pub whiten_floor: f32,
    /// Time constant of the salience smoothing.
    pub salience_seconds: f32,
    /// How much more a candidate at the previous pick counts.
    pub stay_ratio: f32,
    /// Width (standard deviation) of that preference.
    pub stay_semitones: f32,
    /// Width (standard deviation) of the preference for the register; 0 turns it off.
    pub register_semitones: f32,
    /// Time constant with which the register follows the picks while the voice sounds.
    pub register_seconds: f32,
    /// The register before anything was heard.
    pub register_start_hz: f32,
    /// The stand-out ratio (the picked salience over the mean salience), as a share of the song's usual one, that
    /// gives confidence 0.
    pub confidence_low: f32,
    /// The stand-out ratio, as a share of the song's usual one, that gives confidence 1.
    pub confidence_high: f32,
    /// Time constant with which the usual stand-out ratio follows the frames' ratios while the voice sounds.
    pub confidence_usual_seconds: f32,
    /// The usual stand-out ratio before anything was heard.
    pub confidence_usual_start: f32,
    /// Lower edge of the band whose power is the voice's loudness.
    pub level_low_hz: f32,
    /// Upper edge of that band.
    pub level_high_hz: f32,
    /// The loudness never reads under this (dB relative to full scale).
    pub level_floor_db: f32,
    /// Time constant of the floor when the loudness is under it.
    pub floor_fall_seconds: f32,
    /// Time constant of the floor when the loudness is over it.
    pub floor_rise_seconds: f32,
    /// The level is 0 up to this far above the floor.
    pub floor_margin_db: f32,
    /// Time constant of the reference when the loudness is over it.
    pub reference_rise_seconds: f32,
    /// Time constant of the reference when the loudness is under it.
    pub reference_fall_seconds: f32,
    /// The level is 1 from this far under the reference.
    pub level_headroom_db: f32,
    /// The smallest distance between the loudness of level 0 and of level 1.
    pub level_span_db: f32,
    /// Time constant of the level when it rises.
    pub level_attack_seconds: f32,
    /// Time constant of the level when it falls.
    pub level_release_seconds: f32,
    /// Time constant with which the position follows the picked pitch.
    pub position_seconds: f32,
    /// The position only moves while the unsmoothed level is at least this.
    pub position_gate: f32,
    /// The pitch at position 0.
    pub position_low_hz: f32,
    /// The pitch at position 1.
    pub position_high_hz: f32,
    /// 0.5 or more: the position is measured in the singer's recent range instead of
    /// `position_low_hz`..`position_high_hz`.
    pub position_adaptive: f32,
    /// The range only moves while the confidence is at least this (and the unsmoothed level at least
    /// `position_gate`).
    pub range_confidence: f32,
    /// Time constant with which an end of the range follows a pitch outside it.
    pub range_expand_seconds: f32,
    /// Time constant with which both ends of the range close in on a pitch inside it.
    pub range_shrink_seconds: f32,
    /// The range the position is measured in is at least this wide (widened about its middle), and starts this wide
    /// around `register_start_hz`.
    pub range_min_semitones: f32,
    /// A frame that comes later than this after the previous one starts over.
    pub max_gap_seconds: f32,
}

macro_rules! melody_fields {
    ($( $name:ident = $default:expr; )*) => {
        impl Default for MelodyParams {
            fn default() -> Self {
                Self { $( $name: $default, )* }
            }
        }

        impl MelodyParams {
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

melody_fields! {
    pitch_low_hz = 120.0;
    pitch_high_hz = 1000.0;
    harmonics = 7.0;
    harmonic_decay = 0.75;
    whiten_octaves = 2.0;
    whiten_floor = 0.05;
    salience_seconds = 0.015;
    stay_ratio = 0.2;
    stay_semitones = 2.0;
    register_semitones = 18.0;
    register_seconds = 2.0;
    register_start_hz = 350.0;
    confidence_low = 0.65;
    confidence_high = 1.37;
    confidence_usual_seconds = 15.0;
    confidence_usual_start = 2.7;
    level_low_hz = 300.0;
    level_high_hz = 3000.0;
    level_floor_db = -50.0;
    floor_fall_seconds = 0.1;
    floor_rise_seconds = 24.0;
    floor_margin_db = 12.0;
    reference_rise_seconds = 0.3;
    reference_fall_seconds = 90.0;
    level_headroom_db = 3.0;
    level_span_db = 3.0;
    level_attack_seconds = 0.06;
    level_release_seconds = 0.1;
    position_seconds = 0.05;
    position_gate = 0.1;
    position_low_hz = 130.0;
    position_high_hz = 1050.0;
    position_adaptive = 0.0;
    range_confidence = 0.2;
    range_expand_seconds = 1.0;
    range_shrink_seconds = 25.0;
    range_min_semitones = 7.0;
    max_gap_seconds = 0.25;
}

/// The voice / melody of one analysis frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MelodyFrame {
    /// Singing strength, 0..1; near 0 in breaths and gaps.
    pub level: f32,
    /// Pitch height, 0..1 (log scale between [`MelodyFrame::range_low_hz`] and [`MelodyFrame::range_high_hz`]);
    /// smooth, holds while the level is low.
    pub position: f32,
    /// How clearly one pitch stands out for this song, 0..1.
    pub confidence: f32,
    /// The picked pitch of this frame, unsmoothed (0 before the first frame).
    pub pitch_hz: f32,
    /// The pitch at position 0 in this frame (0 before the first frame): [`MelodyParams::position_low_hz`], or the
    /// low end of the singer's recent range with [`MelodyParams::position_adaptive`].
    pub range_low_hz: f32,
    /// The pitch at position 1 in this frame (0 before the first frame): [`MelodyParams::position_high_hz`], or the
    /// high end of the singer's recent range with [`MelodyParams::position_adaptive`].
    pub range_high_hz: f32,
    /// The song's usual stand-out ratio the confidence of this frame was measured against (0 before the first
    /// frame).
    pub usual_stand_out: f32,
}

/// The tracker's state.
#[derive(Clone, Debug)]
pub struct MelodyTracker {
    /// Smoothed salience per grid point (only the candidates' points are used).
    salience: [f32; VOICE_BINS],
    /// The previous pick as a grid point; negative before the first one.
    pick: f32,
    /// The register as a (fractional) grid point.
    register: f32,
    floor_db: f32,
    reference_db: f32,
    /// The unsmoothed level of the previous frame.
    raw_level: f32,
    /// The ends of the singer's recent range, in octaves (the base-2 logarithm of the pitch in Hz).
    range_low: f32,
    range_high: f32,
    /// The usual stand-out ratio of the picks while the voice sounds.
    usual_stand_out: f32,
    /// Whether the position has taken over a pitch since the last start.
    placed: bool,
    primed: bool,
    last: MelodyFrame,
}

impl Default for MelodyTracker {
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

/// The (fractional) grid point of `hz`.
fn grid_point(hz: f32) -> f32 {
    VOICE_BINS_PER_OCTAVE as f32 * (hz.max(1.0) / VOICE_LOW_HZ).log2()
}

/// A bell of standard deviation `width` at `distance` from its centre; 1 everywhere when the width is not positive.
fn bell(distance: f32, width: f32) -> f32 {
    if width > 0.0 {
        let scaled = distance / width;
        (-0.5 * scaled * scaled).exp()
    } else {
        1.0
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// The usual stand-out ratio before anything was heard (positive, so it can be divided by).
fn usual_start(params: &MelodyParams) -> f32 {
    finite_or(params.confidence_usual_start, 1.0).max(1e-3)
}

/// The narrowest range the position is measured in, in octaves (never under a cent, so it can be divided by).
fn range_min_octaves(params: &MelodyParams) -> f32 {
    (finite_or(params.range_min_semitones, 0.0) / 12.0).max(1.0 / 1200.0)
}

impl MelodyTracker {
    pub fn new() -> Self {
        Self {
            salience: [0.0; VOICE_BINS],
            pick: -1.0,
            register: 0.0,
            floor_db: 0.0,
            reference_db: 0.0,
            raw_level: 0.0,
            range_low: 0.0,
            range_high: 0.0,
            usual_stand_out: 1.0,
            placed: false,
            primed: false,
            last: MelodyFrame::default(),
        }
    }

    /// Forgets everything: the next frame starts over.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One analysis frame: `voice` is the frame's [`VoiceSpectrum`], `dt` the seconds since the previous frame.
    pub fn step(&mut self, voice: &VoiceSpectrum, dt: f32, params: &MelodyParams) -> MelodyFrame {
        let start = !self.primed || dt > params.max_gap_seconds;
        if !start && (dt.is_nan() || dt <= 0.0) {
            return self.last;
        }
        if start {
            // Keeps the position (so a light does not jump after a pause) and nothing else.
            let position = self.last.position;
            let placed = self.placed;
            *self = Self::new();
            self.primed = true;
            self.placed = placed;
            self.last.position = position;
            self.register = grid_point(params.register_start_hz);
            let middle = finite_or(params.register_start_hz, VOICE_LOW_HZ)
                .max(1.0)
                .log2();
            let half = 0.5 * range_min_octaves(params);
            self.range_low = middle - half;
            self.range_high = middle + half;
            self.usual_stand_out = usual_start(params);
        }
        // A start takes the frame's values over without smoothing.
        let dt = if start { f32::INFINITY } else { dt };
        let semitone = VOICE_BINS_PER_OCTAVE as f32 / 12.0;

        // Compressed and whitened centre spectrum.
        let mut magnitude = [0.0f32; VOICE_BINS];
        let mut peak = 0.0f32;
        for (slot, &value) in magnitude.iter_mut().zip(voice.centre.iter()) {
            *slot = if value.is_finite() && value > 0.0 {
                value.sqrt()
            } else {
                0.0
            };
            peak = peak.max(*slot);
        }
        let half = ((finite_or(params.whiten_octaves, 0.0) * VOICE_BINS_PER_OCTAVE as f32 / 2.0)
            .round() as isize)
            .clamp(1, VOICE_BINS as isize);
        let offset = finite_or(params.whiten_floor, 0.0).max(0.0) * peak + 1e-9;
        let mut white = [0.0f32; VOICE_BINS];
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for &value in magnitude.iter().take(half as usize + 1) {
            sum += value;
            count += 1;
        }
        for k in 0..VOICE_BINS {
            white[k] = magnitude[k] / (sum.max(0.0) / count as f32 + offset);
            let enters = k as isize + half + 1;
            let leaves = k as isize - half;
            if enters < VOICE_BINS as isize {
                sum += magnitude[enters as usize];
                count += 1;
            }
            if leaves >= 0 {
                sum -= magnitude[leaves as usize];
                count -= 1;
            }
        }

        // Salience of every candidate, smoothed; the pick.
        let harmonics = (finite_or(params.harmonics, 1.0).round() as isize)
            .clamp(1, MAX_HARMONICS as isize) as usize;
        let mut offsets = [0usize; MAX_HARMONICS];
        let mut weights = [0.0f32; MAX_HARMONICS];
        let decay = finite_or(params.harmonic_decay, 0.0).max(0.0);
        let mut weight = 1.0f32;
        for harmonic in 0..harmonics {
            offsets[harmonic] =
                (VOICE_BINS_PER_OCTAVE as f32 * ((harmonic + 1) as f32).log2()).round() as usize;
            weights[harmonic] = weight;
            weight *= decay;
        }
        let low = (grid_point(finite_or(params.pitch_low_hz, VOICE_LOW_HZ)).ceil() as isize)
            .clamp(0, VOICE_BINS as isize - 1) as usize;
        let high = (grid_point(finite_or(params.pitch_high_hz, VOICE_LOW_HZ)).floor() as isize + 1)
            .clamp(low as isize + 1, VOICE_BINS as isize) as usize;
        let smooth = follow_factor(dt, params.salience_seconds);
        let stay_ratio = finite_or(params.stay_ratio, 0.0).max(0.0);
        let stay_width = finite_or(params.stay_semitones, 0.0) * semitone;
        let register_width = finite_or(params.register_semitones, 0.0) * semitone;
        let mut mean = 0.0f32;
        let mut pick = low;
        let mut best = -1.0f32;
        for k in low..high {
            let mut value = 0.0f32;
            for harmonic in 0..harmonics {
                if let Some(&bin) = white.get(k + offsets[harmonic]) {
                    value += weights[harmonic] * bin;
                }
            }
            let smoothed = &mut self.salience[k];
            *smoothed += (value - *smoothed) * smooth;
            mean += *smoothed;
            let mut score = *smoothed;
            if self.pick >= 0.0 && stay_ratio > 0.0 && stay_width > 0.0 {
                score *= 1.0 + stay_ratio * bell(k as f32 - self.pick, stay_width);
            }
            score *= bell(k as f32 - self.register, register_width);
            if score > best {
                best = score;
                pick = k;
            }
        }
        mean /= (high - low) as f32;
        self.pick = pick as f32;
        if self.raw_level > params.position_gate {
            self.register +=
                (pick as f32 - self.register) * follow_factor(dt, params.register_seconds);
        }
        let mut refined = pick as f32;
        if pick > low && pick + 1 < high {
            let (before, at, after) = (
                self.salience[pick - 1],
                self.salience[pick],
                self.salience[pick + 1],
            );
            let curve = before - 2.0 * at + after;
            if curve < 0.0 {
                refined += (0.5 * (before - after) / curve).clamp(-0.5, 0.5);
            }
        }
        let pitch_hz = VOICE_LOW_HZ * (refined / VOICE_BINS_PER_OCTAVE as f32).exp2();
        let stands_out = if mean > 0.0 {
            self.salience[pick] / mean
        } else {
            0.0
        };

        // Level from the fast spectrum's voice band.
        let band_low = (grid_point(finite_or(params.level_low_hz, VOICE_LOW_HZ)).round() as isize)
            .clamp(0, VOICE_BINS as isize - 1) as usize;
        let band_high = (grid_point(finite_or(params.level_high_hz, VOICE_LOW_HZ)).round() as isize)
            .clamp(band_low as isize + 1, VOICE_BINS as isize) as usize;
        let mut power = 0.0f32;
        for &value in &voice.fast[band_low..band_high] {
            if value.is_finite() {
                power += value * value;
            }
        }
        let floor_limit = finite_or(params.level_floor_db, -50.0);
        let loudness =
            (10.0 * (power / (band_high - band_low) as f32 + 1e-12).log10()).max(floor_limit);
        if start {
            self.floor_db = loudness;
            self.reference_db = loudness;
        }
        let reference_tau = if loudness > self.reference_db {
            params.reference_rise_seconds
        } else {
            params.reference_fall_seconds
        };
        self.reference_db += (loudness - self.reference_db) * follow_factor(dt, reference_tau);
        let floor_tau = if loudness < self.floor_db {
            params.floor_fall_seconds
        } else {
            params.floor_rise_seconds
        };
        self.floor_db += (loudness - self.floor_db) * follow_factor(dt, floor_tau);
        let zero_db = self.floor_db + params.floor_margin_db;
        let one_db = (self.reference_db - params.level_headroom_db)
            .max(zero_db + params.level_span_db.max(0.1));
        let raw_level = finite_or((loudness - zero_db) / (one_db - zero_db), 0.0).clamp(0.0, 1.0);
        self.raw_level = raw_level;
        let level_tau = if raw_level > self.last.level {
            params.level_attack_seconds
        } else {
            params.level_release_seconds
        };
        let level = if start {
            0.0
        } else {
            self.last.level + (raw_level - self.last.level) * follow_factor(dt, level_tau)
        };

        // Confidence: the frame's stand-out ratio against the usual one as it was before this frame. Then the usual one
        // follows the frame's (the mean of the logarithm), only while the voice sounds. A start keeps the starting
        // value (it has no time step to follow with).
        let usual = self.usual_stand_out;
        let confidence_span = params.confidence_high - params.confidence_low;
        let confidence = if confidence_span > 0.0 {
            finite_or(
                (stands_out / usual - params.confidence_low) / confidence_span,
                0.0,
            )
            .clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !start && raw_level >= params.position_gate && stands_out > 0.0 && stands_out.is_finite()
        {
            let step =
                (stands_out / usual).ln() * follow_factor(dt, params.confidence_usual_seconds);
            self.usual_stand_out = finite_or(usual * step.exp(), usual).max(1e-3);
        }

        // The singer's recent range: a pitch outside pulls that end out, a pitch inside draws both ends in slowly.
        // A start keeps the starting range (it has no time step to follow with).
        let pitch = pitch_hz.log2();
        if !start && raw_level >= params.position_gate && confidence >= params.range_confidence {
            let low_tau = if pitch < self.range_low {
                params.range_expand_seconds
            } else {
                params.range_shrink_seconds
            };
            self.range_low += (pitch - self.range_low) * follow_factor(dt, low_tau);
            let high_tau = if pitch > self.range_high {
                params.range_expand_seconds
            } else {
                params.range_shrink_seconds
            };
            self.range_high += (pitch - self.range_high) * follow_factor(dt, high_tau);
        }

        // Position: the pitch in the fixed range, or in the singer's recent one.
        let position_low = finite_or(params.position_low_hz, 1.0).max(1.0);
        let position_high = finite_or(params.position_high_hz, 2.0).max(1.0);
        let (target, range_low_hz, range_high_hz) = if params.position_adaptive >= 0.5 {
            let span = (self.range_high - self.range_low).max(range_min_octaves(params));
            let low = 0.5 * (self.range_low + self.range_high - span);
            (
                ((pitch - low) / span).clamp(0.0, 1.0),
                low.exp2(),
                (low + span).exp2(),
            )
        } else {
            let octaves = (position_high / position_low).log2();
            let target = if octaves > 0.0 {
                ((pitch_hz / position_low).log2() / octaves).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (target, position_low, position_high)
        };
        let mut position = self.last.position;
        if raw_level >= params.position_gate {
            if self.placed {
                position += (target - position) * follow_factor(dt, params.position_seconds);
            } else {
                position = target;
                self.placed = true;
            }
        }

        self.last = MelodyFrame {
            level: level.clamp(0.0, 1.0),
            position: position.clamp(0.0, 1.0),
            confidence,
            pitch_hz,
            range_low_hz,
            range_high_hz,
            usual_stand_out: usual,
        };
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{voice_bin_hz, BandAnalyzer};
    use std::time::Duration;

    #[test]
    fn every_field_is_reachable_by_name() {
        let defaults = MelodyParams::default();
        let mut params = defaults;
        // Naming every field here makes a new field a compile error until it is listed in `melody_fields!`.
        let MelodyParams {
            pitch_low_hz: _,
            pitch_high_hz: _,
            harmonics: _,
            harmonic_decay: _,
            whiten_octaves: _,
            whiten_floor: _,
            salience_seconds: _,
            stay_ratio: _,
            stay_semitones: _,
            register_semitones: _,
            register_seconds: _,
            register_start_hz: _,
            confidence_low: _,
            confidence_high: _,
            confidence_usual_seconds: _,
            confidence_usual_start: _,
            level_low_hz: _,
            level_high_hz: _,
            level_floor_db: _,
            floor_fall_seconds: _,
            floor_rise_seconds: _,
            floor_margin_db: _,
            reference_rise_seconds: _,
            reference_fall_seconds: _,
            level_headroom_db: _,
            level_span_db: _,
            level_attack_seconds: _,
            level_release_seconds: _,
            position_seconds: _,
            position_gate: _,
            position_low_hz: _,
            position_high_hz: _,
            position_adaptive: _,
            range_confidence: _,
            range_expand_seconds: _,
            range_shrink_seconds: _,
            range_min_semitones: _,
            max_gap_seconds: _,
        } = defaults;
        assert_eq!(MelodyParams::FIELDS.len(), 38);
        for (index, &(name, default)) in MelodyParams::FIELDS.iter().enumerate() {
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

    /// The flat accompaniment of [`spectrum`].
    const QUIET: f32 = 0.002;

    /// A quiet, flat accompaniment (in both spectra) plus, when `voice_hz` is given, a voice: harmonics falling by
    /// 6 dB each, spread over the neighbouring grid points like an FFT peak.
    fn spectrum(voice_hz: Option<f32>) -> VoiceSpectrum {
        spectrum_over(voice_hz, QUIET)
    }

    /// [`spectrum`] with a flat accompaniment of `centre` in the long window, the one the pitch is read from: the
    /// more of it, the less the voice stands out. The short window (the level) keeps the quiet one.
    fn spectrum_over(voice_hz: Option<f32>, centre: f32) -> VoiceSpectrum {
        let mut voice = VoiceSpectrum {
            centre: [centre; VOICE_BINS],
            fast: [QUIET; VOICE_BINS],
        };
        if let Some(hz) = voice_hz {
            for harmonic in 1..=10 {
                let point = grid_point(hz * harmonic as f32).round() as usize;
                let amplitude = 0.2 / (1 << (harmonic - 1)) as f32;
                for (offset, share) in [(0usize, 1.0f32), (1, 0.4)] {
                    for index in [point.wrapping_sub(offset), point + offset] {
                        if index < VOICE_BINS {
                            voice.centre[index] = voice.centre[index].max(amplitude * share);
                            voice.fast[index] = voice.fast[index].max(amplitude * share);
                        }
                    }
                }
            }
        }
        voice
    }

    fn expected_position(hz: f32, params: &MelodyParams) -> f32 {
        (hz / params.position_low_hz).log2()
            / (params.position_high_hz / params.position_low_hz).log2()
    }

    /// Steps a tracker at `frame_hz` for `seconds`; `voice(time)` is the sung pitch or `None`. Returns the frames.
    fn run(
        frame_hz: f64,
        seconds: f64,
        params: &MelodyParams,
        voice: impl Fn(f64) -> Option<f32>,
    ) -> Vec<(f64, MelodyFrame)> {
        run_over(frame_hz, seconds, params, |time| (voice(time), QUIET))
    }

    /// [`run`] with the accompaniment of the long window too: `song(time)` is the sung pitch and that accompaniment
    /// ([`spectrum_over`]).
    fn run_over(
        frame_hz: f64,
        seconds: f64,
        params: &MelodyParams,
        song: impl Fn(f64) -> (Option<f32>, f32),
    ) -> Vec<(f64, MelodyFrame)> {
        let mut tracker = MelodyTracker::new();
        (0..(seconds * frame_hz).round() as usize)
            .map(|frame| {
                let time = frame as f64 / frame_hz;
                let dt = if frame == 0 {
                    0.0
                } else {
                    (1.0 / frame_hz) as f32
                };
                let (voice, accompaniment) = song(time);
                let result = tracker.step(&spectrum_over(voice, accompaniment), dt, params);
                assert!((0.0..=1.0).contains(&result.level));
                assert!((0.0..=1.0).contains(&result.position));
                assert!((0.0..=1.0).contains(&result.confidence));
                (time, result)
            })
            .collect()
    }

    fn at(frames: &[(f64, MelodyFrame)], time: f64) -> MelodyFrame {
        frames
            .iter()
            .rev()
            .find(|(frame_time, _)| *frame_time <= time + 1e-9)
            .expect("a frame")
            .1
    }

    /// Accompaniment for a second, a phrase at 330 Hz for a second, a breath of half a second, a phrase at 660 Hz.
    fn two_phrases(time: f64) -> Option<f32> {
        match time {
            t if t < 1.0 => None,
            t if t < 2.0 => Some(330.0),
            t if t < 2.5 => None,
            _ => Some(660.0),
        }
    }

    #[test]
    fn the_level_follows_the_singing_and_the_position_the_pitch() {
        let params = MelodyParams::default();
        let frames = run(60.0, 3.5, &params, two_phrases);
        assert!(at(&frames, 0.9).level < 0.02, "accompaniment only");
        let first = at(&frames, 1.9);
        assert!(first.level > 0.9, "{first:?}");
        assert!(
            (first.pitch_hz / 330.0).log2().abs() < 1.0 / 24.0,
            "{first:?}"
        );
        assert!((first.position - expected_position(330.0, &params)).abs() < 0.02);
        assert!(first.confidence > 0.5, "{first:?}");
        // In the breath the level falls and the position holds.
        let breath = at(&frames, 2.45);
        assert!(breath.level < 0.05, "{breath:?}");
        assert!(
            (breath.position - first.position).abs() < 0.01,
            "{breath:?}"
        );
        let second = at(&frames, 3.4);
        assert!(second.level > 0.9, "{second:?}");
        assert!((second.position - expected_position(660.0, &params)).abs() < 0.02);
        assert!(second.position > first.position + 0.2);
        // The level reacts quickly: well up 0.1 s into the phrase, well down 0.2 s after it.
        assert!(at(&frames, 1.1).level > 0.6);
        assert!(at(&frames, 2.2).level < 0.3);
    }

    #[test]
    fn the_result_does_not_depend_on_the_frame_rate() {
        let params = MelodyParams::default();
        let reference = run(60.0, 3.5, &params, two_phrases);
        for frame_hz in [30.0, 144.0] {
            let frames = run(frame_hz, 3.5, &params, two_phrases);
            for time in [0.9, 1.5, 1.9, 2.45, 3.0, 3.4] {
                let (a, b) = (at(&reference, time), at(&frames, time));
                assert!(
                    (a.level - b.level).abs() < 0.08,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
                assert!(
                    (a.position - b.position).abs() < 0.03,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_rising_voice_moves_the_position_up_smoothly() {
        let params = MelodyParams::default();
        // One octave up in two seconds, after a second of accompaniment. It starts above `level_low_hz`: the test
        // voice's fundamental is its loudest partial by 6 dB, and without it in the level band the voice reads under
        // `floor_margin_db` over this (silent) accompaniment, so the level, and with it the position, would wait.
        let frames = run(60.0, 3.0, &params, |time| {
            (time >= 1.0).then(|| 330.0 * 2f32.powf((time as f32 - 1.0) / 2.0))
        });
        let mut last = at(&frames, 1.3).position;
        let mut largest_step = 0.0f32;
        for (time, frame) in frames.iter().filter(|(time, _)| *time > 1.3) {
            assert!(
                frame.position >= last - 0.005,
                "at {time}: {} after {last}",
                frame.position
            );
            largest_step = largest_step.max(frame.position - last);
            last = frame.position;
        }
        assert!(largest_step < 0.03, "{largest_step}");
        let end = at(&frames, 2.95);
        assert!((end.position - expected_position(330.0 * 2f32.powf(0.975), &params)).abs() < 0.03);
    }

    #[test]
    fn silence_gives_no_level_and_a_frame_without_time_changes_nothing() {
        let params = MelodyParams::default();
        let mut tracker = MelodyTracker::new();
        for frame in 0..300 {
            let dt = if frame == 0 { 0.0 } else { 1.0 / 60.0 };
            let result = tracker.step(&VoiceSpectrum::ZERO, dt, &params);
            assert_eq!(result.level, 0.0);
            assert_eq!(result.confidence, 0.0);
        }
        let mut tracker = MelodyTracker::new();
        tracker.step(&spectrum(None), 0.0, &params);
        for _ in 0..30 {
            tracker.step(&spectrum(Some(440.0)), 1.0 / 60.0, &params);
        }
        let before = tracker.clone();
        let last = before.last;
        for dt in [0.0, -1.0, f32::NAN] {
            assert_eq!(tracker.step(&spectrum(None), dt, &params), last);
            assert_eq!(tracker.salience, before.salience);
            assert_eq!(tracker.floor_db, before.floor_db);
        }
    }

    #[test]
    fn a_gap_or_a_reset_starts_over_but_keeps_the_position() {
        let params = MelodyParams::default();
        let mut tracker = MelodyTracker::new();
        tracker.step(&spectrum(None), 0.0, &params);
        let mut sung = MelodyFrame::default();
        for _ in 0..60 {
            sung = tracker.step(&spectrum(Some(500.0)), 1.0 / 60.0, &params);
        }
        assert!(sung.level > 0.9);
        // After a gap the voice that is already sounding is the new starting point: no level until it changes.
        let after = tracker.step(
            &spectrum(Some(500.0)),
            params.max_gap_seconds + 0.01,
            &params,
        );
        assert_eq!(after.level, 0.0);
        assert_eq!(after.position, sung.position);
        tracker.reset();
        let fresh = tracker.step(&spectrum(Some(500.0)), 1.0 / 60.0, &params);
        assert_eq!(fresh.level, 0.0);
    }

    #[test]
    fn the_parameters_apply_from_the_frame_they_are_passed_on() {
        let params = MelodyParams::default();
        let narrow = MelodyParams {
            position_low_hz: 220.0,
            position_high_hz: 880.0,
            ..params
        };
        let mut tracker = MelodyTracker::new();
        tracker.step(&spectrum(None), 0.0, &params);
        let mut frame = MelodyFrame::default();
        for _ in 0..60 {
            frame = tracker.step(&spectrum(Some(440.0)), 1.0 / 60.0, &params);
        }
        assert!((frame.position - expected_position(440.0, &params)).abs() < 0.02);
        for _ in 0..60 {
            frame = tracker.step(&spectrum(Some(440.0)), 1.0 / 60.0, &narrow);
        }
        assert!((frame.position - 0.5).abs() < 0.02, "{frame:?}");
    }

    fn adaptive() -> MelodyParams {
        MelodyParams {
            position_adaptive: 1.0,
            ..MelodyParams::default()
        }
    }

    /// The range before anything was sung: `range_min_semitones` wide around `register_start_hz`.
    fn starting_range(params: &MelodyParams) -> (f32, f32) {
        let half = params.range_min_semitones / 24.0;
        (
            params.register_start_hz * (-half).exp2(),
            params.register_start_hz * half.exp2(),
        )
    }

    fn octaves_apart(a: f32, b: f32) -> f32 {
        (a / b).log2().abs()
    }

    /// Accompaniment for a second, then phrases of 0.7 s with breaths of 0.3 s (a voice that never breathes becomes
    /// the accompaniment to the level): 330 Hz for two seconds, 660 Hz for seven, then 440 Hz.
    fn three_notes(time: f64) -> Option<f32> {
        if time < 1.0 || time.fract() >= 0.7 {
            return None;
        }
        Some(match time {
            t if t < 3.0 => 330.0,
            t if t < 10.0 => 660.0,
            _ => 440.0,
        })
    }

    #[test]
    fn the_adaptive_position_is_off_by_default_and_then_nothing_reads_the_range() {
        let params = MelodyParams::default();
        assert_eq!(params.position_adaptive, 0.0);
        // The range's own numbers change nothing while it is off: every value of every frame is the same.
        let other = MelodyParams {
            range_confidence: 0.0,
            range_expand_seconds: 0.1,
            range_shrink_seconds: 0.5,
            range_min_semitones: 3.0,
            ..params
        };
        let frames = run(60.0, 3.5, &params, two_phrases);
        let others = run(60.0, 3.5, &other, two_phrases);
        assert_eq!(frames, others);
        for (time, frame) in &frames {
            assert_eq!(frame.range_low_hz, params.position_low_hz, "at {time}");
            assert_eq!(frame.range_high_hz, params.position_high_hz, "at {time}");
        }
        // Turned on, the same song gives the same level, confidence and pitch; only the position differs.
        let moved = run(60.0, 3.5, &adaptive(), two_phrases);
        for ((time, fixed), (_, own)) in frames.iter().zip(&moved) {
            assert_eq!(fixed.level, own.level, "at {time}");
            assert_eq!(fixed.confidence, own.confidence, "at {time}");
            assert_eq!(fixed.pitch_hz, own.pitch_hz, "at {time}");
        }
        assert!(at(&moved, 3.4).position > at(&frames, 3.4).position + 0.2);
    }

    #[test]
    fn the_adaptive_range_grows_to_a_pitch_outside_it_and_closes_in_slowly() {
        let params = adaptive();
        let (start_low, start_high) = starting_range(&params);
        let frames = run(60.0, 11.0, &params, three_notes);
        // Before anybody sings: the starting range.
        let quiet = at(&frames, 0.9);
        assert!(
            octaves_apart(quiet.range_low_hz, start_low) < 1e-4,
            "{quiet:?}"
        );
        assert!(
            octaves_apart(quiet.range_high_hz, start_high) < 1e-4,
            "{quiet:?}"
        );
        // 330 Hz lies inside it, under the middle.
        let first = at(&frames, 2.65);
        assert!(first.level > 0.5, "{first:?}");
        assert!((0.3..0.45).contains(&first.position), "{first:?}");
        // 660 Hz lies above it: the position goes to the top at once and the high end follows within seconds.
        assert!(at(&frames, 3.3).position > 0.95);
        let mut last = at(&frames, 3.2).range_high_hz;
        for (time, frame) in frames
            .iter()
            .filter(|(time, _)| *time > 3.2 && *time < 10.0)
        {
            assert!(frame.range_high_hz >= last - 0.01, "at {time}: {frame:?}");
            assert!(frame.range_high_hz <= 660.0 * 1.02, "at {time}: {frame:?}");
            last = frame.range_high_hz;
        }
        // One second of singing (3.0 to 3.7 and 4.0 to 4.3) brings it most of the way.
        let after_one_second = at(&frames, 4.3).range_high_hz;
        assert!(
            after_one_second > start_high * 1.2 && after_one_second < 660.0 * 0.92,
            "{after_one_second}"
        );
        let grown = at(&frames, 9.65);
        assert!(
            octaves_apart(grown.range_high_hz, grown.pitch_hz) < 0.02,
            "{grown:?}"
        );
        assert!(grown.position > 0.95, "{grown:?}");
        // Meanwhile the low end only crept toward the sung pitch.
        assert!(
            grown.range_low_hz > first.range_low_hz && grown.range_low_hz < 360.0,
            "{grown:?}"
        );
        // 440 Hz lies inside: the position drops into the range, and the ends barely move.
        let inside = at(&frames, 10.65);
        assert!(inside.level > 0.5, "{inside:?}");
        assert!((0.2..0.7).contains(&inside.position), "{inside:?}");
        assert!(
            octaves_apart(inside.range_high_hz, grown.range_high_hz)
                < 0.06 * octaves_apart(grown.range_high_hz, inside.pitch_hz),
            "{inside:?}"
        );
        // With a short time constant the ends meet at the pitch, and the range keeps its smallest width around it.
        let quick = MelodyParams {
            range_shrink_seconds: 0.5,
            ..params
        };
        let closed = at(&run(60.0, 16.0, &quick, three_notes), 15.65);
        let half = (params.range_min_semitones / 24.0).exp2();
        assert!(
            octaves_apart(closed.range_low_hz, closed.pitch_hz / half) < 0.02,
            "{closed:?}"
        );
        assert!(
            octaves_apart(closed.range_high_hz, closed.pitch_hz * half) < 0.02,
            "{closed:?}"
        );
        assert!((closed.position - 0.5).abs() < 0.03, "{closed:?}");
        // A wider smallest width is kept the same way.
        let wide = MelodyParams {
            range_min_semitones: 12.0,
            ..quick
        };
        let closed = at(&run(60.0, 16.0, &wide, three_notes), 15.65);
        assert!(
            (octaves_apart(closed.range_high_hz, closed.range_low_hz) - 1.0).abs() < 1e-3,
            "{closed:?}"
        );
    }

    #[test]
    fn only_a_sure_and_sounding_voice_moves_the_range() {
        let params = adaptive();
        let (start_low, start_high) = starting_range(&params);
        let unmoved = |frames: &[(f64, MelodyFrame)]| {
            for (time, frame) in frames {
                assert!(
                    octaves_apart(frame.range_low_hz, start_low) < 1e-4
                        && octaves_apart(frame.range_high_hz, start_high) < 1e-4,
                    "at {time}: {frame:?}"
                );
            }
        };
        // Nobody sings.
        unmoved(&run(60.0, 3.0, &params, |_| None));
        // The pitch is never sure enough.
        let unsure = MelodyParams {
            range_confidence: 2.0,
            ..params
        };
        unmoved(&run(60.0, 11.0, &unsure, three_notes));
        // The level never opens the gate (the position does not move either).
        let gated = MelodyParams {
            position_gate: 2.0,
            ..params
        };
        unmoved(&run(60.0, 11.0, &gated, three_notes));
    }

    #[test]
    fn the_adaptive_range_does_not_depend_on_the_frame_rate() {
        let params = adaptive();
        let reference = run(60.0, 11.0, &params, three_notes);
        for frame_hz in [30.0, 144.0] {
            let frames = run(frame_hz, 11.0, &params, three_notes);
            for time in [0.9, 2.0, 2.65, 3.5, 4.3, 5.0, 9.65, 10.5, 10.65] {
                let (a, b) = (at(&reference, time), at(&frames, time));
                assert!(
                    (a.position - b.position).abs() < 0.03,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
                assert!(
                    octaves_apart(a.range_low_hz, b.range_low_hz) < 0.02
                        && octaves_apart(a.range_high_hz, b.range_high_hz) < 0.02,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_gap_or_a_reset_starts_the_range_over() {
        let params = adaptive();
        let (start_low, start_high) = starting_range(&params);
        let mut tracker = MelodyTracker::new();
        tracker.step(&spectrum(None), 0.0, &params);
        let mut sung = MelodyFrame::default();
        for _ in 0..240 {
            sung = tracker.step(&spectrum(Some(700.0)), 1.0 / 60.0, &params);
        }
        assert!(sung.range_high_hz > 600.0, "{sung:?}");
        let started = |frame: MelodyFrame| {
            assert!(
                octaves_apart(frame.range_low_hz, start_low) < 1e-4,
                "{frame:?}"
            );
            assert!(
                octaves_apart(frame.range_high_hz, start_high) < 1e-4,
                "{frame:?}"
            );
        };
        started(tracker.step(
            &spectrum(Some(700.0)),
            params.max_gap_seconds + 0.01,
            &params,
        ));
        let mut tracker = MelodyTracker::new();
        tracker.step(&spectrum(None), 0.0, &params);
        for _ in 0..240 {
            sung = tracker.step(&spectrum(Some(700.0)), 1.0 / 60.0, &params);
        }
        assert!(sung.range_high_hz > 600.0, "{sung:?}");
        tracker.reset();
        started(tracker.step(&spectrum(Some(700.0)), 1.0 / 60.0, &params));
        // The starting range follows its two numbers.
        let other = MelodyParams {
            register_start_hz: 500.0,
            range_min_semitones: 12.0,
            ..params
        };
        tracker.reset();
        let frame = tracker.step(&spectrum(None), 0.0, &other);
        assert!(octaves_apart(frame.range_low_hz, 500.0 / 2f32.sqrt()) < 1e-4);
        assert!(octaves_apart(frame.range_high_hz, 500.0 * 2f32.sqrt()) < 1e-4);
    }

    /// Accompaniment for a second, then phrases of 0.7 s at 440 Hz with breaths of 0.3 s.
    fn phrases(time: f64) -> Option<f32> {
        (time >= 1.0 && time.fract() < 0.7).then_some(440.0)
    }

    /// A thin and a dense arrangement for [`spectrum_over`]: the same voice stands out far more over the first.
    const THIN: f32 = 0.005;
    const DENSE: f32 = 0.02;

    /// The confidence of a frame that stands out exactly as much as usual.
    fn usual_confidence(params: &MelodyParams) -> f32 {
        (1.0 - params.confidence_low) / (params.confidence_high - params.confidence_low)
    }

    /// The follower turned off: the usual stand-out ratio stays the starting one.
    fn fixed_scale(params: MelodyParams) -> MelodyParams {
        MelodyParams {
            confidence_usual_seconds: 1e30,
            ..params
        }
    }

    #[test]
    fn the_confidence_is_measured_against_the_song_s_own_usual_stand_out() {
        // A short time constant, so a test song settles within seconds.
        let params = MelodyParams {
            confidence_usual_seconds: 2.0,
            ..MelodyParams::default()
        };
        let usual = usual_confidence(&params);
        assert!((0.3..0.7).contains(&usual), "{usual}");
        // On one fixed scale the dense song never gets sure, the thin one always is.
        let fixed = fixed_scale(params);
        let thin_fixed = at(&run_over(60.0, 30.0, &fixed, |t| (phrases(t), THIN)), 29.5);
        let dense_fixed = at(&run_over(60.0, 30.0, &fixed, |t| (phrases(t), DENSE)), 29.5);
        assert!(thin_fixed.confidence > 0.6, "{thin_fixed:?}");
        assert!(dense_fixed.confidence < 0.15, "{dense_fixed:?}");
        // Against its own usual ratio each song's ordinary frame gets the same, middling confidence.
        let thin = at(&run_over(60.0, 30.0, &params, |t| (phrases(t), THIN)), 29.5);
        let dense = at(
            &run_over(60.0, 30.0, &params, |t| (phrases(t), DENSE)),
            29.5,
        );
        assert!((thin.confidence - usual).abs() < 0.03, "{thin:?}");
        assert!((dense.confidence - usual).abs() < 0.03, "{dense:?}");
        assert!(thin.usual_stand_out > 2.9, "{thin:?}");
        assert!(dense.usual_stand_out < 2.1, "{dense:?}");
        // Nothing else of the frame depends on it.
        assert_eq!(dense.level, dense_fixed.level);
        assert_eq!(dense.position, dense_fixed.position);
        assert_eq!(dense.pitch_hz, dense_fixed.pitch_hz);
        // A frame that stands out less than the song's usual one is unsure, one that stands out more is sure.
        let thin_then_dense = run_over(60.0, 31.0, &params, |t| {
            (phrases(t), if t < 30.0 { THIN } else { DENSE })
        });
        assert!(at(&thin_then_dense, 30.2).confidence < 0.05);
        let dense_then_thin = run_over(60.0, 31.0, &params, |t| {
            (phrases(t), if t < 30.0 { DENSE } else { THIN })
        });
        assert!(at(&dense_then_thin, 30.2).confidence > 0.95);
    }

    #[test]
    fn the_usual_stand_out_starts_at_its_starting_value() {
        let params = MelodyParams::default();
        // Before the first frame there is none.
        assert_eq!(MelodyFrame::default().usual_stand_out, 0.0);
        let frames = run_over(60.0, 2.0, &params, |t| (phrases(t), THIN));
        assert_eq!(frames[0].1.usual_stand_out, params.confidence_usual_start);
        // The first sung frame is still measured against it.
        let first = frames
            .iter()
            .find(|(time, _)| *time >= 1.0)
            .expect("a sung frame")
            .1;
        assert_eq!(first.usual_stand_out, params.confidence_usual_start);
        // With the follower off it stays, and the confidence is the stand-out ratio on that one scale: another
        // starting value reads the same frame against another usual ratio.
        let fixed = fixed_scale(params);
        let other = MelodyParams {
            confidence_usual_start: 3.3,
            ..fixed
        };
        let a = run_over(60.0, 10.0, &fixed, |t| (phrases(t), THIN));
        let b = run_over(60.0, 10.0, &other, |t| (phrases(t), THIN));
        for (time, frame) in &a {
            assert_eq!(
                frame.usual_stand_out, params.confidence_usual_start,
                "at {time}"
            );
        }
        let (a, b) = (at(&a, 9.5), at(&b, 9.5));
        assert_eq!(b.usual_stand_out, 3.3);
        assert!(a.confidence > b.confidence + 0.1 && b.confidence > 0.1 && a.confidence < 0.9);
        let span = params.confidence_high - params.confidence_low;
        let ratio = |frame: MelodyFrame| {
            (frame.confidence * span + params.confidence_low) * frame.usual_stand_out
        };
        assert!((ratio(a) / ratio(b) - 1.0).abs() < 1e-3, "{a:?} {b:?}");
        // A starting value that cannot be divided by is not used as it is.
        for start in [0.0, -1.0] {
            let broken = MelodyParams {
                confidence_usual_start: start,
                ..params
            };
            for (_, frame) in run_over(60.0, 3.0, &broken, |t| (phrases(t), THIN)) {
                assert!(frame.usual_stand_out > 0.0 && frame.confidence.is_finite());
            }
        }
    }

    #[test]
    fn only_a_sounding_voice_moves_the_usual_stand_out() {
        let params = MelodyParams::default();
        let start = params.confidence_usual_start;
        // Nobody sings: it stays, however dense the accompaniment.
        for accompaniment in [QUIET, THIN, DENSE] {
            for (time, frame) in run_over(60.0, 5.0, &params, |_| (None, accompaniment)) {
                assert_eq!(frame.usual_stand_out, start, "at {time}");
            }
        }
        // The level never opens the gate.
        let gated = MelodyParams {
            position_gate: 2.0,
            ..params
        };
        for (time, frame) in run_over(60.0, 10.0, &gated, |t| (phrases(t), DENSE)) {
            assert_eq!(frame.usual_stand_out, start, "at {time}");
        }
        // The dense song's own ratio, from a quick follower.
        let quick = MelodyParams {
            confidence_usual_seconds: 0.5,
            ..params
        };
        let own = at(&run_over(60.0, 10.0, &quick, |t| (phrases(t), DENSE)), 9.65).usual_stand_out;
        assert!(own < 0.8 * start, "{own}");
        // Sung, it goes there with its time constant, counted in seconds of sounding voice: it holds in every
        // breath, and after 15 s of singing (21 phrases of 0.7 s and 0.3 s more, at 22.3 s) it has gone
        // 1 - 1/e of the way (in the logarithm).
        let frames = run_over(60.0, 23.0, &params, |t| (phrases(t), DENSE));
        let mut last = start;
        for (time, frame) in &frames {
            assert!(
                frame.usual_stand_out <= last,
                "at {time}: {} after {last}",
                frame.usual_stand_out
            );
            // The frame's value is the one from before it, so a breath's first frame may still differ.
            if *time > 2.0 && (0.75..0.98).contains(&time.fract()) {
                assert_eq!(frame.usual_stand_out, last, "at {time}");
            }
            last = frame.usual_stand_out;
        }
        let gone = (at(&frames, 22.3).usual_stand_out / start).ln() / (own / start).ln();
        assert!((gone - (1.0 - (-1.0f32).exp())).abs() < 0.03, "{gone}");
    }

    #[test]
    fn the_usual_stand_out_does_not_depend_on_the_frame_rate() {
        let params = MelodyParams {
            confidence_usual_seconds: 5.0,
            ..MelodyParams::default()
        };
        let song = |t: f64| (phrases(t), if t < 12.0 { DENSE } else { THIN });
        let reference = run_over(60.0, 24.0, &params, song);
        let moved = at(&reference, 11.5).usual_stand_out;
        assert!(moved < 0.9 * params.confidence_usual_start, "{moved}");
        for frame_hz in [30.0, 144.0] {
            let frames = run_over(frame_hz, 24.0, &params, song);
            for time in [0.9, 1.5, 3.5, 7.5, 11.5, 12.5, 16.5, 23.5] {
                let (a, b) = (at(&reference, time), at(&frames, time));
                assert!(
                    (a.usual_stand_out / b.usual_stand_out - 1.0).abs() < 0.01,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
                assert!(
                    (a.confidence - b.confidence).abs() < 0.03,
                    "{frame_hz} Hz at {time}: {a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_gap_or_a_reset_starts_the_usual_stand_out_over() {
        let params = MelodyParams {
            confidence_usual_seconds: 2.0,
            ..MelodyParams::default()
        };
        let start = params.confidence_usual_start;
        let sing = |tracker: &mut MelodyTracker| {
            tracker.step(&spectrum_over(None, DENSE), 0.0, &params);
            let mut sung = MelodyFrame::default();
            for _ in 0..300 {
                sung = tracker.step(&spectrum_over(Some(440.0), DENSE), 1.0 / 60.0, &params);
            }
            assert!(sung.usual_stand_out < 0.9 * start, "{sung:?}");
            sung
        };
        let mut tracker = MelodyTracker::new();
        let sung = sing(&mut tracker);
        // After a gap the frame is measured against the starting value again, so the same voice is less sure.
        let after = tracker.step(
            &spectrum_over(Some(440.0), DENSE),
            params.max_gap_seconds + 0.01,
            &params,
        );
        assert_eq!(after.usual_stand_out, start);
        assert!(after.confidence < sung.confidence - 0.1, "{after:?}");
        let mut tracker = MelodyTracker::new();
        sing(&mut tracker);
        tracker.reset();
        let fresh = tracker.step(&spectrum_over(Some(440.0), DENSE), 1.0 / 60.0, &params);
        assert_eq!(fresh.usual_stand_out, start);
        // The start takes the starting value of the frame it happens on.
        let other = MelodyParams {
            confidence_usual_start: 2.0,
            ..params
        };
        tracker.reset();
        assert_eq!(
            tracker
                .step(&spectrum_over(None, DENSE), 0.0, &other)
                .usual_stand_out,
            2.0
        );
    }

    fn tone(hz: f32, harmonics: usize, amplitude: f32, frames: usize, rate: u32) -> Vec<f32> {
        (0..frames)
            .map(|n| {
                (1..=harmonics)
                    .map(|h| {
                        amplitude / h as f32
                            * (2.0 * std::f32::consts::PI * hz * h as f32 * n as f32 / rate as f32)
                                .sin()
                    })
                    .sum()
            })
            .collect()
    }

    /// From PCM through the real analyzer: a voice in the centre is tracked although a louder instrument plays on
    /// the left only, at 44.1 and at 96 kHz.
    #[test]
    fn a_centre_voice_is_tracked_past_a_louder_side_instrument() {
        let params = MelodyParams::default();
        for rate in [44_100u32, 96_000] {
            let seconds = 3usize;
            let frames = rate as usize * seconds;
            let side = tone(196.0, 6, 0.3, frames, rate);
            let voice = tone(440.0, 6, 0.15, frames, rate);
            let mut analyzer = BandAnalyzer::new();
            let mut tracker = MelodyTracker::new();
            let per_frame = rate as usize / 60;
            let mut result = MelodyFrame::default();
            let mut quiet = MelodyFrame::default();
            for frame in 0..seconds * 60 {
                let range = frame * per_frame..(frame + 1) * per_frame;
                // The voice enters after one second.
                let sings = frame >= 60;
                let pcm: Vec<f32> = range
                    .flat_map(|n| {
                        let centre = if sings { voice[n] } else { 0.0 };
                        [side[n] + centre, centre]
                    })
                    .collect();
                analyzer.push_interleaved(&pcm, rate, 2);
                analyzer.advance(Duration::from_secs(1));
                let mut spectrum = VoiceSpectrum::ZERO;
                if analyzer.stereo_bands_with_voice(&mut spectrum).is_some() {
                    result = tracker.step(&spectrum, 1.0 / 60.0, &params);
                }
                if frame == 55 {
                    quiet = result;
                }
            }
            assert!(quiet.level < 0.05, "{rate}: {quiet:?}");
            assert!(result.level > 0.8, "{rate}: {result:?}");
            assert!(
                (result.pitch_hz / 440.0).log2().abs() < 1.0 / 12.0,
                "{rate}: {result:?}"
            );
            assert!((result.position - expected_position(440.0, &params)).abs() < 0.04);
        }
    }

    #[test]
    fn the_grid_point_of_a_frequency_matches_the_spectrum_grid() {
        for k in [0usize, 36, 100, VOICE_BINS - 1] {
            assert!((grid_point(voice_bin_hz(k)) - k as f32).abs() < 1e-3);
        }
    }
}
