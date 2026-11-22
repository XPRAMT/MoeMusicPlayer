//! The lighting effects engine (ADR 0066): 表演, 流光, 脈衝, 流星 and 頻譜 on every zone's virtual canvas.
//!
//! **One shared state, many canvases.** An [`EffectEngine`] holds everything that moves: a clock, the flow phase, the
//! rainbow drift, the smoothed loudness, a beat flash per onset group and the live beat events (light waves, comets,
//! sparkles). [`EffectEngine::advance`] steps it once per frame from the frame's spectrum and
//! [`BeatFrame`]; [`EffectEngine::render_device`] then only *samples* that state at each LED's place on its zone's
//! canvas. Every device therefore reacts to the same beat at the same moment, and no device has a rule of its own.
//!
//! **The virtual canvas.** A zone is drawn on a canvas of its own size ([`crate::lighting::zone_kind`]): a linear
//! zone is N×1, a matrix W×H (only the cells its map names have an LED), a single light 1×1. The longer side is the
//! *long axis*. A cell's place is measured in long-axis lengths: `u` runs 0..1 along the long axis (first LED to last),
//! `v` across it with the same scale and 0 in the middle, so circles are round on a matrix and a strip is the row
//! `v = 0`. A 1×1 canvas sits at the origin of every event: the centre for 流光 and 脈衝, the launch point for 流星.
//!
//! **The effects** (each defined in two dimensions; strips and single lights are special cases):
//! - [`EffectKind::Performance`] 表演: four layers, bottom to top. A slow flow whose crests rise from the floor glow
//!   with the loudness (its troughs stay at the floor glow, which alone is left in silence);
//!   a soft glow whose place along the long axis follows the pitch of the voice ([`VoiceInput::position`]) and whose
//!   brightness follows the singing level; fine shimmer from the high onsets and the high energy; and a highlight at
//!   a pseudo-random place for every drum hit ([`DrumFrame`]), wide for a kick, narrower for a snare. A single light
//!   shows only the drum hits over the floor glow, each hit in the colour of its own place, and of those only about
//!   [`EffectTuning::performance_single_hits_per_minute`]: while the drum hits of the last minute are more than that
//!   budget, only the strongest of them light it (no minimal gap; a song with fewer hits lights it on every one).
//!   The drums, the voice glow and the shimmer (聲部) can each be turned off ([`PerformanceParts`]); the flow stays.
//!   Prototypes for the voice glow, all off by default: it may leave an afterglow where it was
//!   ([`EffectTuning::performance_voice_trail_seconds`]; one strip of [`VOICE_TRAIL_CELLS`] cells along the long axis
//!   in the shared state, so every canvas shows the same one) and widen with the voice level
//!   ([`EffectTuning::performance_voice_loud_width`]). And the layers may share the channels anew: the colour belongs
//!   to the voice ([`EffectTuning::performance_voice_color`]: the glow's colour is the pitch, or a third colour, the
//!   one farthest round the colour wheel from the colours of the base ([`third_color`]); it covers the light under
//!   it, and a drum hit is a white flash over whatever colour its cell shows), on a single light too
//!   ([`EffectTuning::performance_single_voice`]).
//!   Prototypes for the layers' places, off by default too: the drum hits may light the ends of the long axis instead
//!   of pseudo-random places ([`EffectTuning::performance_hit_layout`], [`HitLayout`]: both ends, or the kick one end
//!   and the snare the other; nothing of them reaches the middle, [`EffectTuning::performance_hit_zone`]), and the
//!   layers may give way to one another instead of adding up ([`EffectTuning::performance_layers_yield`]: voice >
//!   drums > shimmer > base; then a drum hit dims the shimmer under it, the one case in which a beat takes light
//!   away).
//! - [`EffectKind::Flow`] 流光: colour waves travel along the long axis (slanted on a matrix). The waves move faster
//!   and are brighter when the music is louder and never stop (in silence they are the floor glow's colours alone);
//!   every beat brightens the whole canvas for a moment.
//! - [`EffectKind::Pulse`] 脈衝: every onset launches a ring from the centre outward (to both ends of a strip, a
//!   circle on a matrix) that fades; low, mid and high onsets have their own colours. Under it a dim ripple keeps
//!   moving outward.
//! - [`EffectKind::Comet`] 流星: a low onset launches a comet with a tail along the long axis (on a matrix several, on
//!   different rows at different speeds); a high onset lights a few small sparkles. Under it a dim flow keeps moving.
//! - [`EffectKind::Spectrum`] 頻譜: the drawing of [`crate::lighting`], unchanged.
//!
//! **Colour** ([`ColorMode`]): the accent alone (onset groups differ only in how much white is mixed in); the palette
//! (low onsets the accent, high onsets the secondary colour, mid onsets a mix; the flow alternates between the two);
//! or the rainbow (the hue changes across the canvas and drifts over time; onset groups are a fixed hue step apart).
//! 頻譜 keeps its own colouring by spectrum position ([`crate::lighting`]). In the palette the flowing base (the
//! flow's and 表演's alike, `palette_wave`) makes one crest the accent and the next the secondary colour and blends
//! smoothly between them (an even blend in the trough); the colours are sRGB values and [`crate::lighting`] turns
//! them linear before they reach the LEDs, so a blend at low brightness stays clean. In 表演 every layer of a cell
//! (the floor glow, the voice glow, the kicks, the snares, the twinkles and the sparkles) takes the base colour of
//! that cell, so a drum hit only brightens it. The palette and the rainbow share this rule: every layer takes the
//! colour of its place (`place_color`), the kicks and snares whiter by `performance_kick_white` /
//! `performance_snare_white`, the twinkles and sparkles by `performance_shimmer_white`. In the accent mode the layers
//! differ in how much white is mixed in (the kick the pure accent).
//!
//! **The dimmest any LED gets** is one number for every effect, [`EffectTuning::glow_min`] (not a user setting): the
//! floor glow, in the colour the base layer has at that place (the accent; in the rainbow the hue there; in the
//! palette the base's blend there; in 頻譜 the LED's own spectrum colour), so it never washes an LED toward the accent.
//! A single light and the LEDs no zone covers take the colour at the canvas centre (`u` 0.5, `v` 0; in the palette it
//! changes colour as the base flows past). In silence the base light is 0 ([`EffectTuning::quiet_level`]), so the
//! floor glow is all there is: an even glow whose colours keep flowing. With music the crests of the base rise from
//! it with the loudness.
//!
//! **Beats only add light.** A pixel is `floor × (1 − base) + base colour + beat colour`, then the brightness cap
//! (亮度: the last factor, on the sum after it is limited to full) and the fade, exactly where [`crate::lighting`]
//! applies them. `base` is the part that flows without beats; everything a beat causes is multiplied by the rhythm
//! strength (律動強度) and *added*, so a beat never makes any channel darker than the same frame without it, and at
//! strength 0 the effect still flows but ignores beats.
//!
//! **Properties.** Deterministic: the same inputs give the same frames (sparkle places and comet rows come from a
//! hash of the event's serial number, not from a random generator). Frame-rate independent: everything is integrated
//! from `dt` or evaluated from an event's age. Bounded: the events live in a fixed pool of [`EVENT_CAPACITY`] (a new
//! event replaces the oldest when it is full) and a frame costs at most `LEDs × live events`. Nothing allocates after
//! the first frame (the engine keeps a copy of the bands for 頻譜 in a buffer that grows once; the last minute's
//! drum hits for single lights sit in a window of fixed capacity, [`SINGLE_RATE_CAPACITY`]).
//!
//! Every fixed number is a field of [`EffectTuning`], which a caller may replace at any frame.

use std::collections::VecDeque;

use crate::lighting::{self, zone_kind, ColorMode, Palette, Rgb, Spectrum, ZoneKind};
use crate::protocol::{Device, Zone, MATRIX_NO_LED};
use player_visualizer::onset::{BeatFrame, DrumFrame, GROUPS};

/// The most beat events (waves, comets, sparkle bursts) alive at once; a new one replaces the oldest beyond that.
pub const EVENT_CAPACITY: usize = 48;
/// The most comets one low onset draws on a matrix ([`EffectTuning::comet_lanes`] is clamped to it).
pub const MAX_COMET_LANES: usize = 8;
/// The most sparkles one high onset lights on a canvas ([`EffectTuning::sparkle_max`] is clamped to it).
pub const MAX_SPARKLES: usize = 12;
/// The longest step one [`EffectEngine::advance`] takes; a longer `dt` (a stall, a resumed app) counts as this.
pub const MAX_STEP_SECONDS: f32 = 0.5;
/// An event older than this is dropped whatever the tuning says.
pub const MAX_EVENT_SECONDS: f32 = 30.0;
/// An event whose brightness fell under this share is dropped.
const DEAD_LEVEL: f32 = 1.0 / 512.0;

/// The lighting effect (燈效), one for all devices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EffectKind {
    /// 表演
    #[default]
    Performance,
    /// 流光
    Flow,
    /// 脈衝
    Pulse,
    /// 流星
    Comet,
    /// 頻譜
    Spectrum,
}

impl EffectKind {
    pub const ALL: [EffectKind; 5] = [
        EffectKind::Performance,
        EffectKind::Flow,
        EffectKind::Pulse,
        EffectKind::Comet,
        EffectKind::Spectrum,
    ];
}

/// 表演's parts (聲部) the user turned on (ADR 0066 D5); the flowing base is always drawn. A part that is off is not
/// fed: no drum hit or sparkle is launched for it, the voice glow follows silence and the twinkles see no high energy,
/// so nothing of it builds up while it is off. What it had already lit fades as it would have (no cut), and it comes
/// back with the next input once it is on again. Every other effect ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerformanceParts {
    /// 鼓: the kick and snare highlights (on a single light the only beat light).
    pub drums: bool,
    /// 人聲: the voice glow.
    pub voice: bool,
    /// 高音閃爍: the twinkles from the high energy and the sparkles of the high onsets.
    pub shimmer: bool,
}

impl PerformanceParts {
    /// Every part on (the default).
    pub const ALL: PerformanceParts = PerformanceParts {
        drums: true,
        voice: true,
        shimmer: true,
    };
    /// Every part off: only the flowing base.
    pub const NONE: PerformanceParts = PerformanceParts {
        drums: false,
        voice: false,
        shimmer: false,
    };
}

impl Default for PerformanceParts {
    fn default() -> Self {
        Self::ALL
    }
}

/// The user's settings of the effect. The defaults are provisional (ADR 0066 D5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectConfig {
    pub kind: EffectKind,
    /// The colour mode. It decides the colours of every effect; [`Palette::mode`] is not read by the engine.
    pub color_mode: ColorMode,
    /// 律動強度 0..1: how strongly beats add light. 0 ignores beats.
    pub rhythm: f32,
    /// 流動速度 0..1: scales every motion between [`EffectTuning::speed_scale_min`] and
    /// [`EffectTuning::speed_scale_max`].
    pub flow_speed: f32,
    /// 聲部: which parts of 表演 are drawn (the other effects ignore it).
    pub parts: PerformanceParts,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            kind: EffectKind::Performance,
            color_mode: ColorMode::Accent,
            rhythm: 0.7,
            flow_speed: 0.5,
            parts: PerformanceParts::ALL,
        }
    }
}

/// The singing voice (or lead melody) of one frame, for 表演. The estimator lives in the shared analysis; the caller
/// converts its result to this.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceInput {
    /// How loud the voice is, 0..1 (0 while breathing).
    pub level: f32,
    /// The pitch height, 0 (lowest) ..1 (highest).
    pub position: f32,
    /// How sure the estimator is of `position`, 0..1.
    pub confidence: f32,
}

impl VoiceInput {
    /// No voice.
    pub const SILENT: VoiceInput = VoiceInput {
        level: 0.0,
        position: 0.5,
        confidence: 0.0,
    };
}

impl Default for VoiceInput {
    fn default() -> Self {
        Self::SILENT
    }
}

/// One field of [`EffectTuning`]: its name and default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuningField {
    pub name: &'static str,
    pub default: f32,
}

macro_rules! effect_tuning {
    ($( $(#[$doc:meta])* $name:ident = $default:expr; )*) => {
        /// Every fixed number of the effects (not user settings). All fields are `f32`; lengths are in long-axis
        /// lengths of the canvas unless the name says `_leds`, times in seconds. [`EffectTuning::DEFAULT`] holds the
        /// defaults; [`EffectTuning::FIELDS`], [`EffectTuning::get`] and [`EffectTuning::set`] reach the fields by
        /// name for the live tuning command (ADR 0066 D6). The defaults are provisional until judged on real lights.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct EffectTuning {
            $( $(#[$doc])* pub $name: f32, )*
        }

        impl EffectTuning {
            /// The default of every field.
            pub const DEFAULT: EffectTuning = EffectTuning { $( $name: $default, )* };

            /// Every field with its default, in declaration order.
            pub const FIELDS: &'static [TuningField] = &[
                $( TuningField { name: stringify!($name), default: $default }, )*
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

effect_tuning! {
    // ---- shared ----
    /// Time constant with which the loudness follows the spectrum's mean level.
    loudness_seconds = 0.35;
    /// The spectrum's mean level times this (clamped to 1) is the loudness 0..1.
    loudness_gain = 2.0;
    /// Motion scale at 流動速度 0.
    speed_scale_min = 0.3;
    /// Motion scale at 流動速度 1.
    speed_scale_max = 2.0;
    /// Brightness of the weakest onset (strength 0) as a share of the strongest (strength 1).
    onset_min_amount = 0.55;
    /// The dimmest any LED gets, 0..1 (最暗亮度): the floor glow every LED keeps in the colour of its own place, under
    /// every effect (頻譜 included, [`crate::lighting`]) and on every canvas. The one number for it; not a user
    /// setting (ADR 0066 D5).
    glow_min = 0.10;
    /// Brightness of the beat-less base light in silence, as a share of its brightness at full loudness. 0: silence
    /// shows only the floor glow (`glow_min`).
    quiet_level = 0.0;
    /// Wavelengths of the flowing base light across the long axis (all three moving effects).
    flow_waves = 1.25;
    /// Wave cycles per second passing a fixed point in silence (at motion scale 1): the flow never stops.
    flow_cycles_quiet = 0.18;
    /// Wave cycles per second passing a fixed point at full loudness (at motion scale 1).
    flow_cycles_loud = 1.2;
    /// Exponent of the wave shape (1 = a cosine; larger = narrower bright bands).
    flow_sharpness = 1.6;

    // ---- colour ----
    /// Rainbow: degrees of hue per second every colour drifts.
    rainbow_drift_deg_per_s = 30.0;
    /// Rainbow: degrees of hue across one long-axis length.
    rainbow_span_deg = 360.0;
    /// Rainbow: degrees of hue between the low, the mid and the high onset group.
    rainbow_group_hue_deg = 100.0;
    /// Accent mode: share of white mixed into the colour of mid onsets.
    accent_mid_white = 0.15;
    /// Accent mode: share of white mixed into the colour of high onsets.
    accent_high_white = 0.35;
    /// Palette mode: where the colour of mid onsets lies between the accent (0) and the secondary colour (1).
    palette_mid_mix = 0.5;

    // ---- 流光 ----
    /// How much a matrix row is shifted along the long axis per long-axis length across it (the slant of the waves).
    flow_diagonal = 1.0;
    /// Brightness of the troughs between the waves.
    flow_base = 0.08;
    /// Brightness the wave crests add to the troughs.
    flow_depth = 0.5;
    /// Brightness a full-strength low onset adds to the whole canvas at 律動強度 1.
    flow_beat_boost = 0.7;
    /// Time constant with which that brightening fades.
    flow_beat_decay_seconds = 0.2;
    /// Weight of low onsets in the brightening.
    flow_beat_low = 1.0;
    /// Weight of mid onsets in the brightening.
    flow_beat_mid = 0.5;
    /// Weight of high onsets in the brightening.
    flow_beat_high = 0.3;

    // ---- 脈衝 ----
    /// Long-axis lengths per second a ring travels (at motion scale 1); a strip's end is 0.5 from the centre.
    pulse_speed = 1.1;
    /// Time constant with which a ring fades.
    pulse_decay_seconds = 0.45;
    /// Length of the glow a ring leaves behind it.
    pulse_trail = 0.13;
    /// Width of a ring's leading edge in LEDs (it keeps the movement smooth between LEDs).
    pulse_edge_leds = 1.0;
    /// Brightness of a ring from a low onset.
    pulse_low = 1.0;
    /// Brightness of a ring from a mid onset.
    pulse_mid = 0.75;
    /// Brightness of a ring from a high onset.
    pulse_high = 0.6;
    /// Brightness of the troughs of the dim ripple under the rings.
    pulse_base = 0.04;
    /// Brightness the crests of that ripple add.
    pulse_base_depth = 0.14;

    // ---- 流星 ----
    /// Long-axis lengths per second a comet travels (at motion scale 1).
    comet_speed = 1.5;
    /// Length over which a comet's tail fades to 1/e.
    comet_tail = 0.2;
    /// Width of a comet's leading edge in LEDs.
    comet_edge_leds = 1.0;
    /// Share of white mixed into a comet's head (fades along the tail).
    comet_head_white = 0.5;
    /// Comets one low onset launches on a matrix, each on its own row (at most [`MAX_COMET_LANES`] and the rows).
    comet_lanes = 3.0;
    /// The slowest of those comets is this share slower than the first.
    comet_lane_slowdown = 0.45;
    /// Brightness of the troughs of the dim flow under the comets.
    comet_base = 0.03;
    /// Brightness the crests of that flow add.
    comet_base_depth = 0.1;
    /// Sparkles one high onset lights per LED of the canvas (at least one).
    sparkle_density = 0.08;
    /// The most sparkles one high onset lights on a canvas (at most [`MAX_SPARKLES`]).
    sparkle_max = 6.0;
    /// Radius of a sparkle in LEDs (1 = one LED; larger also lights the neighbours dimly).
    sparkle_size_leds = 1.3;
    /// Time constant with which a sparkle fades.
    sparkle_decay_seconds = 0.16;
    /// Share of white mixed into a sparkle.
    sparkle_white = 0.5;
    /// Brightness of a sparkle from a full-strength onset.
    sparkle_amount = 1.0;

    // ---- 表演: base ----
    /// Brightness of the troughs of the dim flow under everything. 0: the troughs stay at the floor glow
    /// (`glow_min`), whatever the loudness.
    performance_base = 0.0;
    /// Brightness the crests of that flow add.
    performance_base_depth = 0.25;
    /// Wavelengths of that flow across the long axis. 2 (the owner's choice): the palette gives one crest the accent and
    /// the next the secondary colour, so its pattern spans 2 waves; with exactly 2 waves across the canvas each colour
    /// always covers half the long axis and both are on the lights at every moment.
    performance_base_waves = 2.0;
    /// Wave cycles per second passing a fixed point (at motion scale 1); it does not follow the loudness.
    performance_base_cycles = 0.12;

    // ---- 表演: voice glow ----
    /// Half width of the glow (where it fell to 1/e).
    performance_voice_width = 0.09;
    /// The glow is at least this many LEDs wide (half width), so a short strip still shows it.
    performance_voice_min_leds = 1.2;
    /// Brightness of the glow's centre at voice level 1.
    performance_voice_amount = 1.0;
    /// Accent and palette mode: share of white mixed into the glow.
    performance_voice_white = 0.35;
    /// Time constant of each of the two stages the glow's place glides through (critically damped: no overshoot).
    performance_voice_glide_seconds = 0.06;
    /// Time constant with which the glow brightens.
    performance_voice_attack_seconds = 0.04;
    /// Time constant with which the glow dims.
    performance_voice_release_seconds = 0.18;
    /// Under this confidence the glow keeps its place and is as dim as `performance_voice_unsure_level` says.
    performance_voice_confidence_min = 0.2;
    /// From this confidence on the glow has its full brightness.
    performance_voice_confidence_full = 0.6;
    /// Brightness of the glow at or under the minimal confidence, as a share of its full brightness.
    performance_voice_unsure_level = 0.4;
    /// While the glow is dimmer than this (voice level), a new pitch moves it at once instead of gliding.
    performance_voice_snap_level = 0.02;
    /// The glow's centre stays this far from both ends of the long axis.
    performance_voice_inset = 0.06;
    /// Matrix: half height of the glow as a share of half the short side.
    performance_voice_across = 1.2;
    /// Prototype: what the glow's half width gains at voice level 1 (in proportion to the level), so a louder voice is a
    /// wider glow; 0 = the same width at every level.
    performance_voice_loud_width = 0.0;
    /// Prototype: time constant with which the afterglow fades that the glow leaves where it was; 0 = no afterglow.
    performance_voice_trail_seconds = 0.0;
    /// Prototype: brightness of the afterglow as a share of the glow that left it.
    performance_voice_trail_level = 0.6;
    /// Prototype: where the voice glow takes its colour from, one of three (the nearest whole number, held to 0..2;
    /// [`VoiceColor`]). 0 = every layer takes the cell's own colour. 1 = the colour belongs to the voice: the glow
    /// takes the colour the colour mode's scale has at the pitch (the afterglow the one of the pitch that left it)
    /// with `performance_voice_white` of white, covers the light under it instead of adding to it (so
    /// `performance_voice_amount` caps its brightness), and a drum hit on it whitens that colour instead of the
    /// cell's own. 2 = as 1, but the voice's colour is the third colour ([`third_color`]): the full colour farthest
    /// round the colour wheel from the colours of the base, whatever the pitch, the same in the glow and the
    /// afterglow.
    performance_voice_color = 0.0;
    /// Prototype (on from 0.5): a single light (1×1 canvas) shows the voice too, as if the glow always reached it
    /// (brightness = the voice level, no afterglow), under the drum hits. 0 = a single light shows only the drum hits.
    performance_single_voice = 0.0;

    // ---- 表演: shimmer ----
    /// Twinkle slots per second: every cell may light once per slot.
    performance_shimmer_rate = 6.0;
    /// Share of the cells that twinkle in a slot at full high energy.
    performance_shimmer_density = 0.2;
    /// The high group's energy times this (clamped to 1) drives the twinkle.
    performance_shimmer_energy_gain = 2.0;
    /// Brightness of a twinkle at full high energy.
    performance_shimmer_amount = 0.25;
    /// Share of white mixed into the twinkles and the sparkles.
    performance_shimmer_white = 0.6;
    /// Sparkles one high onset lights per LED of the canvas (at least one).
    performance_sparkle_density = 0.1;
    /// The most sparkles one high onset lights on a canvas (at most [`MAX_SPARKLES`]).
    performance_sparkle_max = 4.0;
    /// Radius of a sparkle in LEDs.
    performance_sparkle_size_leds = 1.0;
    /// Time constant with which a sparkle fades.
    performance_sparkle_decay_seconds = 0.12;
    /// Brightness of a sparkle from a full-strength onset.
    performance_sparkle_amount = 0.5;

    // ---- 表演: drums ----
    /// Half width of a kick's highlight (where it fell to 1/e).
    performance_kick_width = 0.12;
    /// Half width of a snare's highlight.
    performance_snare_width = 0.08;
    /// A drum highlight is at least this many LEDs wide (half width).
    performance_hit_min_leds = 1.0;
    /// Brightness of a full-strength kick.
    performance_kick_amount = 1.0;
    /// Brightness of a full-strength snare.
    performance_snare_amount = 1.0;
    /// Time constant with which a kick fades.
    performance_kick_decay_seconds = 0.14;
    /// Time constant with which a snare fades.
    performance_snare_decay_seconds = 0.11;
    /// A high onset in the same frame adds this share of its brightness to the snare.
    performance_snare_high_boost = 0.3;
    /// Two consecutive drum hits are at least this far apart along the long axis (at most 0.45).
    performance_hit_min_distance = 0.25;
    /// A drum highlight's centre stays this far from both ends of the long axis.
    performance_hit_inset = 0.08;
    /// Prototype: where the drum hits are put along the long axis, one of three (the nearest whole number, held to
    /// 0..2; [`HitLayout`]). 0 = every hit at a pseudo-random place of its own (`performance_hit_min_distance`,
    /// `performance_hit_inset`). 1 = every hit lights both ends of the long axis. 2 = a kick lights the first end
    /// (`u` 0), a snare the last (`u` 1). Under 1 and 2 the light is brightest at the end itself, reaches the
    /// farther inward the stronger the hit, and is nothing from `performance_hit_zone` inward ([`end_window`]); the
    /// widths, the colours, the brightness and the fading are those of 0, and so is the place across a matrix.
    performance_hit_layout = 0.0;
    /// Prototype: how far from an end of the long axis the drum hits of `performance_hit_layout` 1 and 2 may reach
    /// (held to [`HIT_ZONE_MIN`]..[`HIT_ZONE_MAX`]); the strongest hit reaches all of it. From there inward they
    /// light nothing.
    performance_hit_zone = 0.20;
    /// Accent mode: share of white mixed into a snare (the kick is the pure accent).
    performance_accent_snare_white = 0.8;
    /// Palette and rainbow: share of white mixed into a kick (over the colour of its place).
    performance_kick_white = 0.15;
    /// Palette and rainbow: share of white mixed into a snare (over the colour of its place).
    performance_snare_white = 0.35;
    /// Rainbow: degrees of hue a snare is away from the hue of its place.
    performance_rainbow_snare_hue_deg = 0.0;
    /// A single light (1×1 canvas) takes about this many drum hits per minute, the strongest ones: a hit lights it
    /// when the hits of the last [`SINGLE_RATE_WINDOW_SECONDS`] (this one included) are no more than the budget for
    /// that span, or when fewer of them than the budget are stronger than this one. Strips and matrices take every
    /// hit; 0 = none.
    performance_single_hits_per_minute = 200.0;

    // ---- 表演: the layers together ----
    /// Prototype (on from 0.5; canvases with places only, a single light is untouched): the layers give way to one
    /// another instead of adding up, in the fixed rank voice > drums > shimmer > base. A drum hit keeps only the
    /// share of its light the voice leaves on that cell (1 − the voice's presence there: its brightness before
    /// `performance_voice_amount`, at most 1, whatever `performance_voice_color`); a twinkle or a sparkle keeps that
    /// share times what the drums leave (1 − the brightest live drum hit on that cell, at most 1). 0 = they add up.
    /// The base under the voice is `performance_voice_color`'s matter and does not change.
    performance_layers_yield = 0.0;
}

impl Default for EffectTuning {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl EffectTuning {
    /// Every field with its default.
    pub fn fields() -> &'static [TuningField] {
        Self::FIELDS
    }
}

/// 表演: the span of the past over which single lights keep to [`EffectTuning::performance_single_hits_per_minute`].
pub const SINGLE_RATE_WINDOW_SECONDS: f64 = 60.0;
/// 表演: until the clock has run this long the budget is that of this span, so the first hits still light.
const SINGLE_RATE_MIN_SECONDS: f64 = 1.0;
/// 表演: the most drum hits the window keeps (the oldest goes first); far above any song, so the memory is fixed.
const SINGLE_RATE_CAPACITY: usize = 2048;
/// 表演: cells of the voice glow's afterglow along the long axis (cell `i` lies at `u = i / (cells − 1)`).
pub const VOICE_TRAIL_CELLS: usize = 96;
/// 表演: an afterglow cell fainter than this is dark (far under anything a light shows).
const VOICE_TRAIL_DARK: f32 = 1e-6;

const LOW: u8 = 0;
const MID: u8 = 1;
const HIGH: u8 = 2;

#[derive(Clone, Copy, Debug)]
struct Event {
    alive: bool,
    /// The onset group that caused it.
    group: u8,
    /// Seconds since the onset.
    age: f32,
    /// The motion scale integrated since the onset (seconds at scale 1).
    travel: f32,
    /// Brightness from the onset's strength.
    amount: f32,
    /// The event's serial number: the source of its sparkle places and comet rows.
    seed: u32,
    /// 表演: the place of a drum hit along the long axis and across it, both 0..1.
    u: f32,
    v: f32,
    /// 表演: whether a drum hit also lights single lights (within the strongest of the last minute's budget).
    single: bool,
}

const NO_EVENT: Event = Event {
    alive: false,
    group: LOW,
    age: 0.0,
    travel: 0.0,
    amount: 0.0,
    seed: 0,
    u: 0.5,
    v: 0.5,
    single: false,
};

/// 表演: the centre of a drum hit along the long axis (its place `u` kept `performance_hit_inset` from both ends).
fn hit_centre(event: &Event, tuning: &EffectTuning) -> f32 {
    let inset = tuning.performance_hit_inset.clamp(0.0, 0.45);
    inset + event.u * (1.0 - 2.0 * inset)
}

/// 表演: the shortest and the longest end zone ([`EffectTuning::performance_hit_zone`] is held to them). The longest
/// leaves the middle of the long axis free of drum hits whatever the tuning says.
pub const HIT_ZONE_MIN: f32 = 0.02;
pub const HIT_ZONE_MAX: f32 = 0.45;
// The two end zones never meet.
const _: () = assert!(HIT_ZONE_MIN > 0.0 && HIT_ZONE_MIN <= HIT_ZONE_MAX && HIT_ZONE_MAX < 0.5);

/// 表演: where the drum hits are put along the long axis ([`EffectTuning::performance_hit_layout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitLayout {
    /// 0: every hit at a pseudo-random place of its own ([`hit_centre`]).
    Scattered,
    /// 1: every hit at both ends of the long axis.
    BothEnds,
    /// 2: a kick at the first end (`u` 0), a snare at the last (`u` 1).
    SplitEnds,
}

impl HitLayout {
    /// The choice `performance_hit_layout` makes: the nearest whole number, held to 0..2 (anything else is 0).
    pub fn of(tuning: &EffectTuning) -> Self {
        let choice = tuning.performance_hit_layout.round();
        if choice >= 2.0 {
            Self::SplitEnds
        } else if choice >= 1.0 {
            Self::BothEnds
        } else {
            Self::Scattered
        }
    }
}

/// 表演: the length of an end zone, `performance_hit_zone` held to [`HIT_ZONE_MIN`]..[`HIT_ZONE_MAX`] (a value that
/// is not a number counts as the shortest).
fn hit_zone(tuning: &EffectTuning) -> f32 {
    let zone = tuning.performance_hit_zone;
    if zone.is_nan() {
        HIT_ZONE_MIN
    } else {
        zone.clamp(HIT_ZONE_MIN, HIT_ZONE_MAX)
    }
}

/// 表演: what is left, 0..1, of a drum hit's light `distance` from the end of the long axis it lights, when it
/// reaches `reach` inward: all of it at the end itself, `(1 − (distance / reach)²)²` on the way, and exactly nothing
/// from `reach` on. Value and slope are continuous everywhere, so nothing shows an edge.
fn end_window(distance: f32, reach: f32) -> f32 {
    if reach.is_nan() || reach <= 0.0 || distance >= reach {
        return 0.0;
    }
    let x = distance.max(0.0) / reach;
    let rest = 1.0 - x * x;
    rest * rest
}

/// 表演: where the voice glow takes its colour from ([`EffectTuning::performance_voice_color`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceColor {
    /// 0: the colour of the cell it lies on, as every other layer (the voice adds its light).
    Own,
    /// 1: the colour the colour mode's scale has at the pitch (the voice covers the light under it).
    Pitch,
    /// 2: the third colour, [`third_color`] of the colours of the base (the voice covers the light under it).
    Third,
}

impl VoiceColor {
    /// The choice `performance_voice_color` makes: the nearest whole number, held to 0..2 (anything else is 0).
    pub fn of(tuning: &EffectTuning) -> Self {
        let choice = tuning.performance_voice_color.round();
        if choice >= 2.0 {
            Self::Third
        } else if choice >= 1.0 {
            Self::Pitch
        } else {
            Self::Own
        }
    }
}

/// The hue (degrees, 0..360) farthest round the colour wheel from the hues `first` and `second`: the middle of the
/// larger of the two arcs they cut the wheel into, where the distance to the nearer of the two is the largest there
/// is. Two equal arcs (opposite hues): the middle of the one that starts at `first` and runs toward larger hues, a
/// quarter turn from `first`. Equal hues leave one arc, the whole wheel: the complement.
pub fn farthest_hue(first: f32, second: f32) -> f32 {
    let first = first.rem_euclid(360.0);
    // The arc from `first` toward larger hues up to `second`; the other arc is the rest of the wheel.
    let ahead = (second - first).rem_euclid(360.0);
    let middle = if ahead >= 180.0 {
        first + 0.5 * ahead
    } else {
        first + 0.5 * ahead + 180.0
    };
    middle.rem_euclid(360.0)
}

/// The third colour beside `first` and `second`: the full colour ([`Rgb::hue`]) of the hue farthest from both of
/// theirs ([`farthest_hue`] of [`Rgb::hue_degrees`]). One colour given twice: its complement. A grey has no hue and
/// takes no part, so the third colour is the complement of the other; two greys count as hue 0 (red), as a grey does
/// by convention.
pub fn third_color(first: Rgb, second: Rgb) -> Rgb {
    let hue = match (first.hue_degrees(), second.hue_degrees()) {
        (Some(first), Some(second)) => farthest_hue(first, second),
        (Some(only), None) | (None, Some(only)) => farthest_hue(only, only),
        (None, None) => farthest_hue(0.0, 0.0),
    };
    Rgb::hue(hue)
}

/// 表演: the centre of the voice glow along the long axis (its place kept `performance_voice_inset` from both ends)
/// and its half width at the voice level `level`, before a canvas widens it to `performance_voice_min_leds`.
fn voice_glow(place: f32, level: f32, tuning: &EffectTuning) -> (f32, f32) {
    let inset = tuning.performance_voice_inset.clamp(0.0, 0.45);
    (
        inset + place * (1.0 - 2.0 * inset),
        tuning.performance_voice_width + tuning.performance_voice_loud_width * level,
    )
}

/// A well-mixed 32-bit hash of an event's serial number and an index.
/// The drums as the beat groups give them: kick = low onset, snare = mid onset (what [`EffectEngine::advance`] uses;
/// the app passes the detector's own [`DrumFrame`], whose snare is a broadband burst).
pub fn drums_of(beat: &BeatFrame) -> DrumFrame {
    DrumFrame {
        kick: beat.low,
        snare: beat.mid,
    }
}

fn hash(seed: u32, index: u32) -> u32 {
    let mut x = seed
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(index.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(0x6A09_E667);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

fn hash_unit(seed: u32, index: u32) -> f32 {
    (hash(seed, index) >> 8) as f32 / (1u32 << 24) as f32
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// What is left after `dt` of a decay with time constant `tau`.
fn decay(dt: f32, tau: f32) -> f32 {
    if tau.is_nan() || tau <= 0.0 {
        0.0
    } else {
        (-dt / tau).exp()
    }
}

/// Where `value` is after following, for `dt` (> 0) with time constant `tau`, a level that went in a straight line
/// `from` → `to`. Exact for that line, so a slow frame rate lags no more than a fast one.
fn follow_line(value: f32, from: f32, to: f32, dt: f32, tau: f32) -> f32 {
    if tau.is_nan() || tau <= 0.0 {
        return to;
    }
    let slope = (to - from) / dt * tau;
    to - slope + (value - from + slope) * decay(dt, tau)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn add(a: Rgb, b: Rgb, k: f32) -> Rgb {
    Rgb {
        r: a.r + b.r * k,
        g: a.g + b.g * k,
        b: a.b + b.b * k,
    }
}

const WHITE: Rgb = Rgb {
    r: 1.0,
    g: 1.0,
    b: 1.0,
};

/// The state every device's picture is sampled from. One engine serves all devices.
#[derive(Clone, Debug)]
pub struct EffectEngine {
    /// Seconds advanced since the start or the last reset.
    time: f64,
    /// Wave cycles of the flow that passed a fixed point.
    phase: f64,
    /// Degrees the rainbow drifted.
    drift: f64,
    /// The smoothed loudness 0..1.
    loudness: f32,
    /// The level the loudness followed in the last frame.
    target: f32,
    /// Whether the loudness took over a first frame.
    primed: bool,
    /// The fading brightening of the last onsets per group (流光).
    flash: [f32; GROUPS],
    events: [Event; EVENT_CAPACITY],
    /// Events launched so far (the next event's serial number).
    launched: u32,
    /// The effect the live events belong to.
    kind: EffectKind,
    /// The last frame's spectrum, for 頻譜.
    bands: Vec<f32>,
    mean: f32,
    bass: f32,
    /// 表演: wave cycles of the base flow that passed a fixed point.
    base_phase: f64,
    /// 表演: the smoothed voice level and the level it followed in the last frame.
    voice_level: f32,
    voice_level_target: f32,
    /// 表演: the glow's place 0..1, the stage before it, and the pitch they followed in the last frame.
    voice_place: f32,
    voice_stage: f32,
    voice_target: f32,
    voice_primed: bool,
    /// 表演: the afterglow the voice glow left along the long axis (a share of the glow's brightness per cell), and
    /// its largest cell. All dark while `performance_voice_trail_seconds` is not positive.
    voice_trail: [f32; VOICE_TRAIL_CELLS],
    voice_trail_peak: f32,
    /// 表演: per afterglow cell, the place 0..1 (the pitch height) the glow had when it left that cell's light.
    voice_trail_place: [f32; VOICE_TRAIL_CELLS],
    /// 表演: the high group's energy of the last frame.
    high_energy: f32,
    /// 表演: where the last drum hit was placed along the long axis.
    last_hit: f32,
    /// 表演: the clock and strength of every drum hit of the last [`SINGLE_RATE_WINDOW_SECONDS`], oldest first.
    single_window: VecDeque<(f64, f32)>,
}

impl Default for EffectEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectEngine {
    pub fn new() -> Self {
        Self {
            time: 0.0,
            phase: 0.0,
            drift: 0.0,
            loudness: 0.0,
            target: 0.0,
            primed: false,
            flash: [0.0; GROUPS],
            events: [NO_EVENT; EVENT_CAPACITY],
            launched: 0,
            kind: EffectKind::default(),
            bands: Vec::with_capacity(128),
            mean: 0.0,
            bass: 0.0,
            base_phase: 0.0,
            voice_level: 0.0,
            voice_level_target: 0.0,
            voice_place: 0.5,
            voice_stage: 0.5,
            voice_target: 0.5,
            voice_primed: false,
            voice_trail: [0.0; VOICE_TRAIL_CELLS],
            voice_trail_peak: 0.0,
            voice_trail_place: [0.5; VOICE_TRAIL_CELLS],
            high_energy: 0.0,
            last_hit: 0.5,
            single_window: VecDeque::with_capacity(SINGLE_RATE_CAPACITY),
        }
    }

    /// Back to the state of [`EffectEngine::new`] (keeps the band buffer's memory).
    pub fn reset(&mut self) {
        self.time = 0.0;
        self.phase = 0.0;
        self.drift = 0.0;
        self.loudness = 0.0;
        self.target = 0.0;
        self.primed = false;
        self.flash = [0.0; GROUPS];
        self.events = [NO_EVENT; EVENT_CAPACITY];
        self.launched = 0;
        self.bands.clear();
        self.mean = 0.0;
        self.bass = 0.0;
        self.base_phase = 0.0;
        self.voice_level = 0.0;
        self.voice_level_target = 0.0;
        self.voice_place = 0.5;
        self.voice_stage = 0.5;
        self.voice_target = 0.5;
        self.voice_primed = false;
        self.voice_trail = [0.0; VOICE_TRAIL_CELLS];
        self.voice_trail_peak = 0.0;
        self.voice_trail_place = [0.5; VOICE_TRAIL_CELLS];
        self.high_energy = 0.0;
        self.last_hit = 0.5;
        self.single_window.clear();
    }

    /// Seconds advanced so far.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The flow phase (流光's waves) and 表演's base phase, in cycles moved so far (not wrapped): they only grow while
    /// the clock moves, faster when loud and slower when quiet.
    pub fn phases(&self) -> (f64, f64) {
        (self.phase, self.base_phase)
    }

    /// The smoothed loudness 0..1.
    pub fn loudness(&self) -> f32 {
        self.loudness
    }

    /// Beat events alive now (at most [`EVENT_CAPACITY`]).
    pub fn live_events(&self) -> usize {
        self.events.iter().filter(|event| event.alive).count()
    }

    /// The smoothed voice level 0..1 and the place 0..1 of the voice glow (表演).
    pub fn voice(&self) -> (f32, f32) {
        (self.voice_level, self.voice_place)
    }

    /// [`EffectEngine::advance_with_voice`] without a voice ([`VoiceInput::SILENT`]) and with the drums read from the
    /// beat groups ([`drums_of`]: kick = low onset, snare = mid onset).
    pub fn advance(
        &mut self,
        dt: f32,
        spectrum: &Spectrum<'_>,
        beat: &BeatFrame,
        config: &EffectConfig,
        tuning: &EffectTuning,
    ) {
        let drums = drums_of(beat);
        self.advance_with_voice(
            dt,
            spectrum,
            beat,
            &drums,
            &VoiceInput::SILENT,
            config,
            tuning,
        );
    }

    /// One frame: moves everything by `dt` seconds (clamped to 0..[`MAX_STEP_SECONDS`]; a non-finite `dt` is 0), then
    /// launches the events of the onsets in `beat`, so a frame rendered right after shows an onset at its origin.
    /// Call it once per frame, before rendering the devices. Changing [`EffectConfig::kind`] drops the live events.
    /// `drums` (the frame's [`DrumFrame`], from the same detector as `beat`) are the kicks and snares of 表演, and
    /// `voice` moves its glow; the other effects read neither (their low, mid and high come from `beat`).
    #[allow(clippy::too_many_arguments)]
    pub fn advance_with_voice(
        &mut self,
        dt: f32,
        spectrum: &Spectrum<'_>,
        beat: &BeatFrame,
        drums: &DrumFrame,
        voice: &VoiceInput,
        config: &EffectConfig,
        tuning: &EffectTuning,
    ) {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_STEP_SECONDS)
        } else {
            0.0
        };
        self.bands.clear();
        self.bands.extend_from_slice(spectrum.bands);
        self.mean = spectrum.mean;
        self.bass = spectrum.bass;
        if config.kind != self.kind {
            self.kind = config.kind;
            self.events = [NO_EVENT; EVENT_CAPACITY];
            self.flash = [0.0; GROUPS];
        }

        // Loudness, then the flow phase from the mean of the speed before and after (so the phase barely depends on
        // the frame rate while the loudness changes).
        let target = unit(spectrum.mean * tuning.loudness_gain);
        let before = self.loudness;
        if !self.primed {
            self.loudness = target;
            self.primed = true;
        } else if dt > 0.0 {
            // The level between two frames counts as a straight line from the last frame's to this one's, and the
            // loudness follows that line exactly: a slow frame rate then lags no more than a fast one.
            self.loudness = unit(follow_line(
                before,
                self.target,
                target,
                dt,
                tuning.loudness_seconds,
            ));
        }
        self.target = target;
        let scale = lerp(
            tuning.speed_scale_min,
            tuning.speed_scale_max,
            unit(config.flow_speed),
        )
        .max(0.0);
        let cycles = |loudness: f32| {
            lerp(tuning.flow_cycles_quiet, tuning.flow_cycles_loud, loudness).max(0.0)
        };
        let dt64 = f64::from(dt);
        self.phase += dt64 * f64::from(scale * 0.5 * (cycles(before) + cycles(self.loudness)));
        self.drift =
            (self.drift + dt64 * f64::from(tuning.rainbow_drift_deg_per_s)).rem_euclid(360.0);
        self.base_phase += dt64 * f64::from(scale * tuning.performance_base_cycles.max(0.0));
        self.time += dt64;
        // 表演's parts that are off get no input (`PerformanceParts`): the voice glow follows silence (it fades out
        // and, once on again, appears where the voice is) and the twinkles see no high energy.
        let parts = config.parts;
        let voice = if parts.voice {
            voice
        } else {
            &VoiceInput::SILENT
        };
        self.follow_voice(dt, voice, tuning);
        self.high_energy = if parts.shimmer {
            unit(beat.high.energy)
        } else {
            0.0
        };

        let fade = decay(dt, tuning.flow_beat_decay_seconds);
        for flash in &mut self.flash {
            *flash *= fade;
        }
        let kind = self.kind;
        for event in &mut self.events {
            if !event.alive {
                continue;
            }
            event.age += dt;
            event.travel += dt * scale;
            event.alive = event_lives(kind, event, tuning);
        }

        let groups = beat.groups();
        for (flash, state) in self.flash.iter_mut().zip(&groups) {
            if state.onset {
                *flash = flash.max(lerp(
                    unit(tuning.onset_min_amount),
                    1.0,
                    unit(state.strength),
                ));
            }
        }
        // 表演's low and mid are the drums (kick, snare); every other effect launches from the beat groups.
        let hits = if kind == EffectKind::Performance {
            [drums.kick, drums.snare, beat.high]
        } else {
            groups
        };
        for (group, state) in hits.iter().enumerate() {
            if !state.onset {
                continue;
            }
            let mut amount = lerp(unit(tuning.onset_min_amount), 1.0, unit(state.strength));
            let group = group as u8;
            match kind {
                EffectKind::Pulse => {
                    self.launch(group, amount, 0.5, 0.5);
                }
                EffectKind::Comet if group != MID => {
                    self.launch(group, amount, 0.5, 0.5);
                }
                EffectKind::Performance if group == HIGH => {
                    if parts.shimmer {
                        self.launch(group, amount, 0.5, 0.5);
                    }
                }
                // Drums that are off launch nothing and do not count for single lights.
                EffectKind::Performance if !parts.drums => {}
                EffectKind::Performance => {
                    // Highs that start with a snare belong to it and strengthen it.
                    if group == MID && beat.high.onset {
                        let high =
                            lerp(unit(tuning.onset_min_amount), 1.0, unit(beat.high.strength));
                        amount = unit(amount + tuning.performance_snare_high_boost.max(0.0) * high);
                    }
                    // A pseudo-random place that is never near the previous hit's.
                    let apart = tuning.performance_hit_min_distance.clamp(0.0, 0.45);
                    let step = apart + hash_unit(self.launched, 3000) * (1.0 - 2.0 * apart);
                    let u = (self.last_hit + step).rem_euclid(1.0);
                    self.last_hit = u;
                    let single = self.single_takes(unit(state.strength), tuning);
                    let place = self.launch(group, amount, u, hash_unit(self.launched, 3001));
                    self.events[place].single = single;
                }
                EffectKind::Comet | EffectKind::Flow | EffectKind::Spectrum => {}
            }
        }
    }

    /// 表演: records a drum hit of `strength` in the window of the last [`SINGLE_RATE_WINDOW_SECONDS`] and says
    /// whether it lights single lights (kick and snare alike). The budget for the window is
    /// `performance_single_hits_per_minute` × its span (the clock so far, at least [`SINGLE_RATE_MIN_SECONDS`], at
    /// most the window) / 60: the hit lights them when the window holds no more hits than that, or when fewer hits
    /// than the budget are stronger than this one (equal ones do not count against it). So single lights keep the
    /// strongest hits, about that many per minute, with no minimal gap.
    fn single_takes(&mut self, strength: f32, tuning: &EffectTuning) -> bool {
        let start = self.time - SINGLE_RATE_WINDOW_SECONDS;
        while self
            .single_window
            .front()
            .is_some_and(|&(at, _)| at <= start)
        {
            self.single_window.pop_front();
        }
        if self.single_window.len() >= SINGLE_RATE_CAPACITY {
            self.single_window.pop_front();
        }
        self.single_window.push_back((self.time, strength));
        let rate = tuning.performance_single_hits_per_minute;
        let rate = if rate.is_finite() { rate.max(0.0) } else { 0.0 };
        let span = self
            .time
            .clamp(SINGLE_RATE_MIN_SECONDS, SINGLE_RATE_WINDOW_SECONDS);
        let budget = f64::from(rate) * span / 60.0;
        if self.single_window.len() as f64 <= budget {
            return true;
        }
        let stronger = self
            .single_window
            .iter()
            .filter(|&&(_, other)| other > strength)
            .count();
        (stronger as f64) < budget
    }

    /// 表演: the glow's brightness follows the voice level, its place glides to the pitch.
    fn follow_voice(&mut self, dt: f32, voice: &VoiceInput, tuning: &EffectTuning) {
        let low = unit(tuning.performance_voice_confidence_min);
        let full = unit(tuning.performance_voice_confidence_full).max(low + 1e-3);
        let confidence = unit(voice.confidence);
        let sure = unit((confidence - low) / (full - low));
        let level =
            unit(voice.level) * lerp(unit(tuning.performance_voice_unsure_level), 1.0, sure);
        // An unsure pitch does not move the glow.
        let target = if confidence >= low && voice.position.is_finite() {
            unit(voice.position)
        } else {
            self.voice_target
        };
        // Where the glow was and how bright, for the afterglow of the way it went in this frame.
        let (was_place, was_level) = (self.voice_place, self.voice_level);
        let mut glided = false;
        if !self.voice_primed {
            self.voice_primed = true;
            self.voice_level = level;
            self.voice_place = target;
            self.voice_stage = target;
        } else if dt > 0.0 {
            if self.voice_level < tuning.performance_voice_snap_level {
                // Nothing to see yet: the glow appears where the voice is instead of gliding there.
                self.voice_place = target;
                self.voice_stage = target;
            } else {
                glided = true;
                let tau = tuning.performance_voice_glide_seconds;
                let stage = follow_line(self.voice_stage, self.voice_target, target, dt, tau);
                self.voice_place = unit(follow_line(
                    self.voice_place,
                    self.voice_stage,
                    stage,
                    dt,
                    tau,
                ));
                self.voice_stage = stage;
            }
            let tau = if level > self.voice_level {
                tuning.performance_voice_attack_seconds
            } else {
                tuning.performance_voice_release_seconds
            };
            self.voice_level = unit(follow_line(
                self.voice_level,
                self.voice_level_target,
                level,
                dt,
                tau,
            ));
        }
        self.voice_level_target = level;
        self.voice_target = target;
        // A glow that appeared somewhere (the first frame, or while too dim to see) did not travel there.
        let from_place = if glided { was_place } else { self.voice_place };
        self.leave_voice_trail(dt, from_place, was_level, tuning);
    }

    /// 表演: fades the voice glow's afterglow by `dt` and lets the glow leave its light in it: every cell keeps the
    /// larger of what it had (faded with `performance_voice_trail_seconds`) and the glow there, `level × shape` with
    /// the glow's place, inset and width but not `performance_voice_min_leds` (which belongs to a canvas). Between
    /// two frames the glow counts as having gone in a straight line from `from_place` at `from_level` to where it is
    /// now (as [`follow_line`] takes its input): besides the glow of this frame, a cell takes the glow from the point
    /// of that way nearest to it, faded for the time since, so a slow frame rate leaves no gaps where the glow passed
    /// between two frames. Not positive `performance_voice_trail_seconds`: no afterglow at all. Beside its light every
    /// cell keeps the glow's place (the pitch height) at the moment that light was left, for the colour of the
    /// afterglow when the voice's colour is the pitch's (`performance_voice_color` 1): the place of the way's point
    /// for light left in passing.
    fn leave_voice_trail(
        &mut self,
        dt: f32,
        from_place: f32,
        from_level: f32,
        tuning: &EffectTuning,
    ) {
        let tau = tuning.performance_voice_trail_seconds;
        if tau.is_nan() || tau <= 0.0 {
            if self.voice_trail_peak > 0.0 {
                self.voice_trail = [0.0; VOICE_TRAIL_CELLS];
                self.voice_trail_peak = 0.0;
            }
            return;
        }
        let fade = decay(dt, tau);
        let (to_place, to_level) = (self.voice_place, self.voice_level);
        let from = voice_glow(from_place, from_level, tuning).0;
        let (to, to_width) = voice_glow(to_place, to_level, tuning);
        let way = to - from;
        let last = (VOICE_TRAIL_CELLS - 1) as f32;
        let mut peak = 0.0f32;
        let cells = self.voice_trail.iter_mut().zip(&mut self.voice_trail_place);
        for (index, (cell, held)) in cells.enumerate() {
            let u = index as f32 / last;
            let du = (u - to) / to_width.max(1e-4);
            let mut glow = to_level * (-du * du).exp();
            // The place (pitch height) of the glow that leaves this light.
            let mut place = to_place;
            // The share of the frame after which the glow was nearest to this cell; under 1: it passed the cell (or
            // left it behind) in this frame, and was there this bright, this long ago.
            let share = if way != 0.0 {
                ((u - from) / way).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if share < 1.0 {
                let level = lerp(from_level, to_level, share);
                let passing = lerp(from_place, to_place, share);
                let (centre, width) = voice_glow(passing, level, tuning);
                let du = (u - centre) / width.max(1e-4);
                let passed = level * (-du * du).exp() * decay((1.0 - share) * dt, tau);
                if passed > glow {
                    place = passing;
                }
                glow = glow.max(passed);
            }
            // The cell keeps the pitch of whichever light it keeps.
            let faded = *cell * fade;
            if glow >= faded {
                *held = place;
            }
            let value = faded.max(glow);
            *cell = if value >= VOICE_TRAIL_DARK {
                value
            } else {
                0.0
            };
            peak = peak.max(*cell);
        }
        self.voice_trail_peak = peak;
    }

    /// 表演: the afterglow at the place `u` along the long axis (a straight line between two cells).
    fn voice_trail_at(&self, u: f32) -> f32 {
        let x = unit(u) * (VOICE_TRAIL_CELLS - 1) as f32;
        let index = (x as usize).min(VOICE_TRAIL_CELLS - 2);
        lerp(
            self.voice_trail[index],
            self.voice_trail[index + 1],
            x - index as f32,
        )
    }

    /// 表演: the places (pitch heights) at which the afterglow at `u` was left: those of the two cells around `u`, and
    /// the share 0..1 of the second cell in the light of [`EffectEngine::voice_trail_at`] there.
    fn voice_trail_places_at(&self, u: f32) -> (f32, f32, f32) {
        let x = unit(u) * (VOICE_TRAIL_CELLS - 1) as f32;
        let index = (x as usize).min(VOICE_TRAIL_CELLS - 2);
        let share = x - index as f32;
        let first = self.voice_trail[index] * (1.0 - share);
        let second = self.voice_trail[index + 1] * share;
        let light = first + second;
        (
            self.voice_trail_place[index],
            self.voice_trail_place[index + 1],
            if light > 0.0 { second / light } else { 0.0 },
        )
    }

    /// Puts a new event into a free place, or in place of the oldest.
    /// Starts an event in a free slot (or the oldest one's) and returns the slot.
    fn launch(&mut self, group: u8, amount: f32, u: f32, v: f32) -> usize {
        let mut place = 0;
        let mut oldest = f32::NEG_INFINITY;
        for (index, event) in self.events.iter().enumerate() {
            if !event.alive {
                place = index;
                break;
            }
            if event.age > oldest {
                oldest = event.age;
                place = index;
            }
        }
        self.events[place] = Event {
            alive: true,
            group,
            age: 0.0,
            travel: 0.0,
            amount,
            seed: self.launched,
            u,
            v,
            single: false,
        };
        self.launched = self.launched.wrapping_add(1);
        place
    }

    /// One colour per LED of `device` into `out` (the protocol's packed colours, zones one after another in their
    /// order; LEDs no zone covers get the floor glow). `out` is normally `device.led_count` long; a shorter slice is
    /// filled as far as it goes. `reversed` flips the long axis of 表演, 流光 and 流星 for this device (脈衝 always spreads
    /// from the centre, 頻譜 is not flipped). `palette.mode` is ignored: the colour mode is `config.color_mode`.
    /// The floor glow ([`EffectTuning::glow_min`], for 頻譜 too), the brightness cap and `fade` (0..1) apply as in
    /// [`crate::lighting`].
    #[allow(clippy::too_many_arguments)]
    pub fn render_device(
        &self,
        device: &Device,
        palette: &Palette,
        config: &EffectConfig,
        tuning: &EffectTuning,
        reversed: bool,
        fade: f32,
        out: &mut [u32],
    ) {
        let palette = Palette {
            mode: config.color_mode,
            ..*palette
        };
        if config.kind == EffectKind::Spectrum {
            let spectrum = Spectrum {
                bands: &self.bands,
                mean: self.mean,
                bass: self.bass,
            };
            lighting::render_spectrum_into(
                device,
                &spectrum,
                &palette,
                glow_min(tuning),
                fade,
                out,
            );
            return;
        }
        let painter = Painter::new(self, &palette, config, tuning, reversed, fade);
        out.fill(painter.pack(painter.centre_floor(), Rgb::BLACK, 0.0, Rgb::BLACK));
        lighting::for_each_zone(device, out, |zone, leds| painter.zone(zone, leds));
    }

    /// [`EffectEngine::render_device`] for one zone: `out` holds the zone's LEDs.
    #[allow(clippy::too_many_arguments)]
    pub fn render_zone(
        &self,
        zone: &Zone,
        palette: &Palette,
        config: &EffectConfig,
        tuning: &EffectTuning,
        reversed: bool,
        fade: f32,
        out: &mut [u32],
    ) {
        let palette = Palette {
            mode: config.color_mode,
            ..*palette
        };
        if config.kind == EffectKind::Spectrum {
            let spectrum = Spectrum {
                bands: &self.bands,
                mean: self.mean,
                bass: self.bass,
            };
            lighting::draw_zone(zone, &spectrum, &palette, glow_min(tuning), fade, out);
            return;
        }
        let painter = Painter::new(self, &palette, config, tuning, reversed, fade);
        out.fill(painter.pack(painter.centre_floor(), Rgb::BLACK, 0.0, Rgb::BLACK));
        painter.zone(zone, out);
    }
}

/// The floor glow 0..1 every effect draws with: [`EffectTuning::glow_min`], read only here.
fn glow_min(tuning: &EffectTuning) -> f32 {
    unit(tuning.glow_min)
}

/// Whether an event can still light anything.
fn event_lives(kind: EffectKind, event: &Event, tuning: &EffectTuning) -> bool {
    if event.age > MAX_EVENT_SECONDS {
        return false;
    }
    match (kind, event.group) {
        (EffectKind::Pulse, _) => {
            // The farthest cell of a square matrix is 0.71 from the centre.
            decay(event.age, tuning.pulse_decay_seconds) >= DEAD_LEVEL
                && event.travel * tuning.pulse_speed <= 0.75 + 6.0 * tuning.pulse_trail.max(0.0)
        }
        (EffectKind::Comet, HIGH) => decay(event.age, tuning.sparkle_decay_seconds) >= DEAD_LEVEL,
        (EffectKind::Performance, group) => {
            decay(event.age, performance_decay_seconds(group, tuning)) >= DEAD_LEVEL
        }
        (EffectKind::Comet, _) => {
            let slowest = (1.0 - unit(tuning.comet_lane_slowdown)).max(0.1);
            event.travel * tuning.comet_speed * slowest <= 1.0 + 6.0 * tuning.comet_tail.max(0.0)
        }
        _ => false,
    }
}

/// 表演: the time constant with which the light of an event of `group` fades.
fn performance_decay_seconds(group: u8, tuning: &EffectTuning) -> f32 {
    match group {
        LOW => tuning.performance_kick_decay_seconds,
        MID => tuning.performance_snare_decay_seconds,
        _ => tuning.performance_sparkle_decay_seconds,
    }
}

/// A canvas: `long` cells along the long axis, `short` across it.
#[derive(Clone, Copy)]
struct Canvas {
    long: usize,
    short: usize,
}

/// 表演: what the voice (its glow or the afterglow, whichever is brighter) puts on one cell.
#[derive(Clone, Copy)]
struct VoiceLight {
    /// The voice's colour there.
    color: Rgb,
    /// The brightness it adds in that colour (`performance_voice_amount` included).
    amount: f32,
    /// How much of the cell the voice covers, 0..1: the light under it is dimmed by this share and a drum hit takes
    /// this share of the voice's colour. 0 while every layer takes the cell's own colour.
    cover: f32,
}

const NO_VOICE: VoiceLight = VoiceLight {
    color: Rgb::BLACK,
    amount: 0.0,
    cover: 0.0,
};

/// Everything that is the same for every LED of one device in one frame.
struct Painter<'a> {
    engine: &'a EffectEngine,
    palette: &'a Palette,
    tuning: &'a EffectTuning,
    kind: EffectKind,
    mode: ColorMode,
    rhythm: f32,
    reversed: bool,
    /// The floor glow 0..1, [`EffectTuning::glow_min`] (its colour is the base layer's colour at each place).
    floor: f32,
    /// Brightness cap times fade.
    gain: f32,
    /// Brightness of the base light from the loudness.
    level: f32,
    /// The flow phase modulo 2 cycles (the palette alternates every other wave).
    phase: f32,
    /// Rainbow hue at flow coordinate 0: the drift minus what the waves carried away.
    flow_hue: f32,
    /// Rainbow hue of the low onset group at position 0.
    drift_hue: f32,
    /// 流光: the brightening of the canvas by the beats.
    flash: f32,
    /// 表演: the base flow's phase modulo 2 cycles. The palette colours the crests in turn (accent, secondary), so
    /// the colour pattern repeats every 2 waves; wrapping at 1 would swap the two colours along the whole canvas at
    /// once each time the phase passes a whole number. The wrap only keeps `f32` precise; it must be a whole pattern.
    base_phase: f32,
    /// 表演: the clock in twinkle slots.
    twinkle: f64,
    /// 表演: the third colour of the accent mode and of the palette ([`Painter::third_color`]; the rainbow has one
    /// per cell).
    third: Rgb,
}

impl<'a> Painter<'a> {
    fn new(
        engine: &'a EffectEngine,
        palette: &'a Palette,
        config: &EffectConfig,
        tuning: &'a EffectTuning,
        reversed: bool,
        fade: f32,
    ) -> Self {
        let rhythm = unit(config.rhythm);
        let waves = f64::from(tuning.flow_waves.max(0.01));
        let carried = engine.phase / waves * f64::from(tuning.rainbow_span_deg);
        let flash = engine.flash[0] * tuning.flow_beat_low
            + engine.flash[1] * tuning.flow_beat_mid
            + engine.flash[2] * tuning.flow_beat_high;
        Self {
            engine,
            palette,
            tuning,
            kind: config.kind,
            mode: config.color_mode,
            rhythm,
            reversed: reversed && config.kind != EffectKind::Pulse,
            floor: glow_min(tuning),
            gain: palette.brightness * unit(fade),
            level: lerp(unit(tuning.quiet_level), 1.0, engine.loudness),
            phase: engine.phase.rem_euclid(2.0) as f32,
            flow_hue: (engine.drift - carried).rem_euclid(360.0) as f32,
            drift_hue: engine.drift as f32,
            flash: (flash * tuning.flow_beat_boost * rhythm).max(0.0),
            base_phase: engine.base_phase.rem_euclid(2.0) as f32,
            twinkle: engine.time * f64::from(tuning.performance_shimmer_rate.max(0.0)),
            third: match config.color_mode {
                ColorMode::Palette => third_color(palette.accent, palette.secondary),
                _ => third_color(palette.accent, palette.accent),
            },
        }
    }

    /// The pixel: the floor glow in `floor_color` under the base light, the beat light added (each channel at most
    /// full), then the cap and the fade.
    fn pack(&self, floor_color: Rgb, base: Rgb, base_level: f32, beat: Rgb) -> u32 {
        let floor = floor_color.scale(self.floor).scale(1.0 - unit(base_level));
        let sum = add(add(floor, base, 1.0), beat, 1.0);
        Rgb {
            r: sum.r.min(1.0),
            g: sum.g.min(1.0),
            b: sum.b.min(1.0),
        }
        .scale(self.gain)
        .packed()
    }

    /// The colour of onset group `group` at `position` (long-axis lengths; only the rainbow reads it).
    fn group_color(&self, group: u8, position: f32) -> Rgb {
        let t = self.tuning;
        match self.mode {
            ColorMode::Accent => {
                let white = match group {
                    LOW => 0.0,
                    MID => t.accent_mid_white,
                    _ => t.accent_high_white,
                };
                self.palette.accent.mix(WHITE, white)
            }
            ColorMode::Palette => {
                let mix = match group {
                    LOW => 0.0,
                    MID => t.palette_mid_mix,
                    _ => 1.0,
                };
                self.palette.accent.mix(self.palette.secondary, mix)
            }
            ColorMode::Rainbow => Rgb::hue(
                self.drift_hue
                    + t.rainbow_group_hue_deg * f32::from(group)
                    + t.rainbow_span_deg * position,
            ),
        }
    }

    /// The floor colour of a single light and of the LEDs no zone covers: the floor colour at the canvas centre.
    fn centre_floor(&self) -> Rgb {
        match self.kind {
            EffectKind::Performance => self.place_color(0.5, 0.0),
            _ => self.flow(0.0).2,
        }
    }

    /// The palette's colour at the wave coordinate `p` (wave cycles): the accent at every even crest, the secondary
    /// colour at every odd one, an even blend at the troughs between, changing smoothly in between. `cos(π·p)` has a
    /// period of 2, so a phase taken modulo 2 never makes it jump. The flow and 表演's base share it.
    fn palette_wave(&self, p: f32) -> Rgb {
        let mix = 0.5 - 0.5 * (std::f32::consts::PI * p).cos();
        self.palette.accent.mix(self.palette.secondary, mix)
    }

    /// The flowing base light at flow coordinate `s` (long-axis lengths; the waves move toward larger `s`): the wave
    /// height 0..1, the colour there and the floor glow's colour there (the same colour as the base).
    fn flow(&self, s: f32) -> (f32, Rgb, Rgb) {
        let t = self.tuning;
        let p = s * t.flow_waves - self.phase;
        let wave = (0.5 + 0.5 * (std::f32::consts::TAU * p).cos())
            .max(0.0)
            .powf(t.flow_sharpness.max(0.01));
        match self.mode {
            ColorMode::Accent => (wave, self.palette.accent, self.palette.accent),
            // One crest the accent, the next the secondary colour, blending smoothly between.
            ColorMode::Palette => {
                let color = self.palette_wave(p);
                (wave, color, color)
            }
            ColorMode::Rainbow => {
                let color = Rgb::hue(self.flow_hue + t.rainbow_span_deg * s);
                (wave, color, color)
            }
        }
    }

    /// 表演: the base wave's coordinate at the place `u` / `v` (wave cycles; a crest at every whole number, a trough
    /// halfway between).
    fn base_place(&self, u: f32, v: f32) -> f32 {
        let t = self.tuning;
        (u - 0.5 + v * t.flow_diagonal) * t.performance_base_waves - self.base_phase
    }

    /// 表演: the colour of the base at the place `u` / `v`; every layer of that cell takes it too. The palette makes
    /// the crests of the base wave the accent and the secondary colour in turn and blends smoothly between them
    /// (`palette_wave`, the flow's rule).
    fn place_color(&self, u: f32, v: f32) -> Rgb {
        match self.mode {
            ColorMode::Accent => self.palette.accent,
            ColorMode::Palette => self.palette_wave(self.base_place(u, v)),
            ColorMode::Rainbow => Rgb::hue(self.drift_hue + self.tuning.rainbow_span_deg * u),
        }
    }

    /// 表演 (`performance_voice_color` 1): the colour the colour mode's scale has at the pitch height `place`
    /// 0..1. The palette runs from the accent (lowest) to the secondary colour (highest); the rainbow takes the hue a
    /// cell at `place` along the long axis has (`place_color`); the accent mode has no scale, so it is the accent.
    fn pitch_color(&self, place: f32) -> Rgb {
        match self.mode {
            ColorMode::Palette => self.palette.accent.mix(self.palette.secondary, place),
            ColorMode::Accent | ColorMode::Rainbow => self.place_color(place, 0.0),
        }
    }

    /// 表演 (`performance_voice_color` 2): the third colour on a cell whose own colour is `own`, the colour farthest
    /// round the colour wheel from the colours the base uses ([`third_color`]). The palette's base uses the accent
    /// and the secondary colour, the accent mode's the accent alone (so it is the accent's complement); both have
    /// one third colour for the whole canvas. The rainbow's base uses every hue, so no hue is far from all of it:
    /// there the same rule is applied to the cell's own colour (its complement), a colour per cell.
    fn third_color(&self, own: Rgb) -> Rgb {
        match self.mode {
            ColorMode::Rainbow => third_color(own, own),
            ColorMode::Accent | ColorMode::Palette => self.third,
        }
    }

    /// 表演: the voice on a cell whose own colour is `own`, where the glow has the share `shape` of its brightness
    /// and the afterglow is `left` (0 = none; `performance_voice_trail_level` and the shape across included) at the
    /// place `u` along the long axis.
    ///
    /// By default the brighter of the two is added in the cell's own colour (whitened by `performance_voice_white`
    /// outside the rainbow). Under the other two choices of `performance_voice_color` the colour is the voice's,
    /// whitened by `performance_voice_white` in every mode, and it covers the cell by its brightness before
    /// `performance_voice_amount` (at most all of it). The two differ only in that colour: the pitch's
    /// (`pitch_color` of the glow's place, or for the afterglow of the place that left it), or the third colour
    /// (`third_color`: whatever the pitch, the glow and the afterglow alike).
    fn voice_light(&self, own: Rgb, shape: f32, left: f32, u: f32) -> VoiceLight {
        let t = self.tuning;
        let engine = self.engine;
        let level = engine.voice_level;
        let choice = VoiceColor::of(t);
        if choice == VoiceColor::Own {
            let mut glow = 0.0f32;
            if level > DEAD_LEVEL {
                glow = level * t.performance_voice_amount * shape;
            }
            if left > 0.0 {
                glow = glow.max(left * t.performance_voice_amount);
            }
            let color = match self.mode {
                ColorMode::Rainbow => own,
                _ => own.mix(WHITE, unit(t.performance_voice_white)),
            };
            return VoiceLight {
                color,
                amount: glow,
                cover: 0.0,
            };
        }
        let now = if level > DEAD_LEVEL {
            level * shape
        } else {
            0.0
        };
        let bright = now.max(left);
        if bright <= DEAD_LEVEL {
            return NO_VOICE;
        }
        let color = if choice == VoiceColor::Third {
            self.third_color(own)
        } else if left > now {
            // Between two afterglow cells: their colours in the shares of their light.
            let (first, second, share) = engine.voice_trail_places_at(u);
            self.pitch_color(first).mix(self.pitch_color(second), share)
        } else {
            self.pitch_color(engine.voice_place)
        };
        VoiceLight {
            color: color.mix(WHITE, unit(t.performance_voice_white)),
            amount: bright * t.performance_voice_amount,
            cover: unit(bright),
        }
    }

    fn zone(&self, zone: &Zone, out: &mut [u32]) {
        match zone_kind(zone) {
            ZoneKind::Single => {
                let color = self.cell(Canvas { long: 1, short: 1 }, 0, 0);
                out.fill(color);
            }
            ZoneKind::Linear => {
                let canvas = Canvas {
                    long: out.len(),
                    short: 1,
                };
                for (i, led) in out.iter_mut().enumerate() {
                    *led = self.cell(canvas, i, 0);
                }
            }
            ZoneKind::Matrix => {
                let Some(matrix) = zone.matrix.as_ref() else {
                    return;
                };
                let width = matrix.width as usize;
                let height = matrix.height as usize;
                let wide = width >= height;
                let canvas = Canvas {
                    long: width.max(height),
                    short: width.min(height),
                };
                for y in 0..height {
                    for x in 0..width {
                        let Some(&cell) = matrix.map.get(y * width + x) else {
                            continue;
                        };
                        if cell == MATRIX_NO_LED {
                            continue;
                        }
                        let Some(led) = out.get_mut(cell as usize) else {
                            continue;
                        };
                        let (along, across) = if wide { (x, y) } else { (y, x) };
                        *led = self.cell(canvas, along, across);
                    }
                }
            }
        }
    }

    /// The colour of the cell `along` (0..long) / `across` (0..short) of `canvas`.
    fn cell(&self, canvas: Canvas, along: usize, across: usize) -> u32 {
        let t = self.tuning;
        let single = canvas.long <= 1;
        let along = if self.reversed {
            canvas.long - 1 - along.min(canvas.long - 1)
        } else {
            along
        };
        // LEDs per long-axis length (1 for a single light, so `_leds` widths stay finite).
        let pitch = (canvas.long.max(2) - 1) as f32;
        let (u, v) = if single {
            (0.5, 0.0)
        } else {
            (
                along as f32 / pitch,
                (across as f32 - (canvas.short - 1) as f32 * 0.5) / pitch,
            )
        };
        match self.kind {
            EffectKind::Flow => {
                let (wave, color, floor) = self.flow(u - 0.5 + v * t.flow_diagonal);
                let level = unit((t.flow_base + t.flow_depth * wave) * self.level);
                self.pack(floor, color.scale(level), level, color.scale(self.flash))
            }
            EffectKind::Pulse => {
                let distance = ((u - 0.5) * (u - 0.5) + v * v).sqrt();
                let (wave, color, floor) = self.flow(distance);
                let level = unit((t.pulse_base + t.pulse_base_depth * wave) * self.level);
                let edge = (t.pulse_edge_leds / pitch).max(1e-4);
                let trail = t.pulse_trail.max(1e-4);
                let mut beat = Rgb::BLACK;
                for event in self.engine.events.iter().filter(|event| event.alive) {
                    let x = distance - event.travel * t.pulse_speed;
                    let shape = if x > 0.0 {
                        1.0 - x / edge
                    } else {
                        (x / trail).exp()
                    };
                    if shape <= DEAD_LEVEL {
                        continue;
                    }
                    let weight = match event.group {
                        LOW => t.pulse_low,
                        MID => t.pulse_mid,
                        _ => t.pulse_high,
                    };
                    let amount = event.amount
                        * weight
                        * decay(event.age, t.pulse_decay_seconds)
                        * shape
                        * self.rhythm;
                    beat = add(beat, self.group_color(event.group, distance), amount);
                }
                self.pack(floor, color.scale(level), level, beat)
            }
            EffectKind::Comet => {
                let (wave, color, floor) = self.flow(u - 0.5 + v * t.flow_diagonal);
                let level = unit((t.comet_base + t.comet_base_depth * wave) * self.level);
                // A single light sits where the comets are launched.
                let at = if single { 0.0 } else { u };
                let edge = (t.comet_edge_leds / pitch).max(1e-4);
                let tail = t.comet_tail.max(1e-4);
                let lanes = if canvas.short > 1 {
                    (t.comet_lanes.round().max(1.0) as usize)
                        .min(MAX_COMET_LANES)
                        .min(canvas.short)
                } else {
                    1
                };
                let cells = canvas.long * canvas.short;
                let sparkles = ((cells as f32 * t.sparkle_density).ceil().max(1.0) as usize)
                    .min(t.sparkle_max.round().max(1.0) as usize)
                    .min(MAX_SPARKLES);
                let size = t.sparkle_size_leds.max(1e-3);
                let mut beat = Rgb::BLACK;
                for event in self.engine.events.iter().filter(|event| event.alive) {
                    if event.group == HIGH {
                        let glow = event.amount
                            * t.sparkle_amount
                            * decay(event.age, t.sparkle_decay_seconds)
                            * self.rhythm;
                        if glow <= DEAD_LEVEL {
                            continue;
                        }
                        let mut shape = 0.0f32;
                        if single {
                            shape = 1.0;
                        } else {
                            for k in 0..sparkles as u32 {
                                let cu = hash(event.seed, 2 * k) as usize % canvas.long;
                                let cv = hash(event.seed, 2 * k + 1) as usize % canvas.short;
                                let du = along as f32 - cu as f32;
                                let dv = across as f32 - cv as f32;
                                let near = 1.0 - (du * du + dv * dv).sqrt() / size;
                                shape = shape.max(near);
                            }
                        }
                        if shape > 0.0 {
                            let color = self.group_color(HIGH, u).mix(WHITE, unit(t.sparkle_white));
                            beat = add(beat, color, glow * shape);
                        }
                        continue;
                    }
                    let run = event.travel * t.comet_speed;
                    let first_row = hash(event.seed, 1000) as usize % canvas.short;
                    for lane in 0..lanes {
                        let mut head = run;
                        if !single {
                            let row = (first_row + lane * canvas.short / lanes) % canvas.short;
                            if row != across {
                                continue;
                            }
                            if lane > 0 {
                                head *= 1.0
                                    - unit(t.comet_lane_slowdown)
                                        * hash_unit(event.seed, 2000 + lane as u32);
                            }
                        }
                        let x = at - head;
                        let (shape, heat) = if x > 0.0 {
                            (1.0 - x / edge, 1.0)
                        } else {
                            ((x / tail).exp(), (4.0 * x / tail).exp())
                        };
                        if shape <= DEAD_LEVEL {
                            continue;
                        }
                        let color = self
                            .group_color(LOW, at)
                            .mix(WHITE, unit(t.comet_head_white) * heat);
                        beat = add(beat, color, event.amount * shape * self.rhythm);
                    }
                }
                self.pack(floor, color.scale(level), level, beat)
            }
            EffectKind::Performance => self.performance(canvas, along, across, u, v),
            // Drawn by `lighting`; never reaches here.
            EffectKind::Spectrum => self.pack(Rgb::BLACK, Rgb::BLACK, 0.0, Rgb::BLACK),
        }
    }

    /// 表演: the colour of the drum hit `event` (kick or snare) at the place `u` / `v`. The palette and the rainbow
    /// take the colour of that place (`place_color`) with white mixed in, `performance_kick_white` for a kick and
    /// `performance_snare_white` for a snare (the rainbow's snare `performance_rainbow_snare_hue_deg` round the
    /// wheel), so a hit only brightens the colour its cell already has. The accent mode keeps the kick the pure
    /// accent and whitens the snare by `performance_accent_snare_white`. `voice` is the voice on that cell
    /// ([`NO_VOICE`] for none): where it covers the cell (`voice.cover`; `performance_voice_color` 1 and 2), that
    /// share of the colour under the white is the voice's, so the hit whitens the colour the cell shows.
    fn hit_color(&self, event: &Event, u: f32, v: f32, voice: &VoiceLight) -> Rgb {
        let t = self.tuning;
        let snare = event.group != LOW;
        let (color, white) = match self.mode {
            ColorMode::Accent if snare => (self.palette.accent, t.performance_accent_snare_white),
            ColorMode::Accent => (self.palette.accent, 0.0),
            ColorMode::Rainbow if snare => (
                Rgb::hue(
                    self.drift_hue + t.rainbow_span_deg * u + t.performance_rainbow_snare_hue_deg,
                ),
                t.performance_snare_white,
            ),
            _ if snare => (self.place_color(u, v), t.performance_snare_white),
            _ => (self.place_color(u, v), t.performance_kick_white),
        };
        let color = if voice.cover > 0.0 {
            color.mix(voice.color, voice.cover)
        } else {
            color
        };
        color.mix(WHITE, unit(white))
    }

    /// 表演: the brightness of a drum hit's centre now.
    fn hit_amount(&self, event: &Event) -> f32 {
        let t = self.tuning;
        let weight = match event.group {
            LOW => t.performance_kick_amount,
            _ => t.performance_snare_amount,
        };
        (event.amount
            * weight
            * decay(event.age, performance_decay_seconds(event.group, t))
            * self.rhythm)
            .max(0.0)
    }

    /// 表演: the share 0..1 of a drum hit's brightness the cell at `u` / `v` takes, on a canvas of `pitch` LEDs per
    /// long-axis length whose short side is `across_scale` long. A round highlight of the hit's width
    /// (`performance_kick_width` / `performance_snare_width`, at least `performance_hit_min_leds`) around its centre:
    /// across the long axis always the hit's own place, along it the place `layout` gives. Scattered: the hit's own
    /// place ([`hit_centre`]). At an end (both for [`HitLayout::BothEnds`], the nearer one counts; the kick's or the
    /// snare's for [`HitLayout::SplitEnds`]): the end itself, and the highlight is cut by [`end_window`] with the
    /// reach `performance_hit_zone` × the hit's strength (`Event::amount`), so a stronger hit reaches farther and
    /// none lights anything from the zone's inner edge inward.
    fn hit_shape(
        &self,
        event: &Event,
        layout: HitLayout,
        u: f32,
        v: f32,
        pitch: f32,
        across_scale: f32,
    ) -> f32 {
        let t = self.tuning;
        let width = match event.group {
            LOW => t.performance_kick_width,
            _ => t.performance_snare_width,
        }
        .max(t.performance_hit_min_leds / pitch)
        .max(1e-4);
        let du = match layout {
            HitLayout::Scattered => u - hit_centre(event, t),
            HitLayout::BothEnds => u.min(1.0 - u),
            HitLayout::SplitEnds if event.group == LOW => u,
            HitLayout::SplitEnds => 1.0 - u,
        };
        let dv = v - (event.v - 0.5) * across_scale;
        let shape = (-(du * du + dv * dv) / (width * width)).exp();
        if layout == HitLayout::Scattered {
            return shape;
        }
        shape * end_window(du, hit_zone(t) * unit(event.amount))
    }

    /// 表演 at the cell `along` / `across` (already reversed), which lies at `u` / `v`.
    fn performance(&self, canvas: Canvas, along: usize, across: usize, u: f32, v: f32) -> u32 {
        let t = self.tuning;
        let engine = self.engine;
        if canvas.long <= 1 {
            // A single light: only the drum hits over the floor glow (in the colour at the centre), and of those only
            // the ones marked `single` (within the strongest of the last minute's budget). In the palette every hit
            // takes the colour at the centre too, as the floor glow does, so a hit only brightens the light's colour;
            // in the rainbow each hit takes the hue of its own place, as its centre has on a strip, so successive
            // hits differ in hue.
            let own = self.place_color(0.5, 0.0);
            // `performance_single_voice`: the canvas has no places, so the glow always reaches its one cell (its
            // whole brightness, no afterglow); everything else is the voice's rule of every canvas.
            let voice = if t.performance_single_voice >= 0.5 && engine.voice_level > DEAD_LEVEL {
                self.voice_light(own, 1.0, 0.0, 0.5)
            } else {
                NO_VOICE
            };
            let mut beat = Rgb::BLACK;
            if voice.amount > DEAD_LEVEL {
                beat = add(beat, voice.color, voice.amount);
            }
            for event in engine.events.iter().filter(|event| event.alive) {
                if event.group != HIGH && event.single {
                    let place = match self.mode {
                        ColorMode::Rainbow => hit_centre(event, t),
                        _ => 0.5,
                    };
                    beat = add(
                        beat,
                        self.hit_color(event, place, 0.0, &voice),
                        self.hit_amount(event),
                    );
                }
            }
            return self.pack(own.scale(1.0 - voice.cover), Rgb::BLACK, 0.0, beat);
        }
        let pitch = (canvas.long - 1) as f32;
        let across_scale = (canvas.short - 1) as f32 / pitch;

        // 1. The base: a dim wave in the colour of its place (in the palette a smooth blend between crests).
        let p = self.base_place(u, v);
        let wave = (0.5 + 0.5 * (std::f32::consts::TAU * p).cos())
            .max(0.0)
            .powf(t.flow_sharpness.max(0.01));
        let level = unit((t.performance_base + t.performance_base_depth * wave) * self.level);
        let place_color = self.place_color(u, v);
        let mut light = Rgb::BLACK;

        // 2. The voice glow, and the afterglow it left where it was (the brighter of the two; both have the glow's
        // shape across a matrix).
        let trail = if t.performance_voice_trail_seconds > 0.0 && engine.voice_trail_peak > 0.0 {
            t.performance_voice_trail_level.max(0.0) * engine.voice_trail_at(u)
        } else {
            0.0
        };
        let mut voice = NO_VOICE;
        // The voice's presence on the cell, 0..1: the brighter of the glow and the afterglow before
        // `performance_voice_amount` (what `VoiceLight::cover` is where the voice covers, but whatever its colour).
        let mut presence = 0.0f32;
        if engine.voice_level > DEAD_LEVEL || trail > DEAD_LEVEL {
            let across = if canvas.short > 1 {
                let dv = v / (0.5 * across_scale * t.performance_voice_across).max(1e-4);
                (-dv * dv).exp()
            } else {
                1.0
            };
            let shape = if engine.voice_level > DEAD_LEVEL {
                let (centre, width) = voice_glow(engine.voice_place, engine.voice_level, t);
                let width = width.max(t.performance_voice_min_leds / pitch).max(1e-4);
                let du = (u - centre) / width;
                (-du * du).exp() * across
            } else {
                0.0
            };
            let left = if trail > DEAD_LEVEL {
                trail * across
            } else {
                0.0
            };
            voice = self.voice_light(place_color, shape, left, u);
            if voice.amount > DEAD_LEVEL {
                light = add(light, voice.color, voice.amount);
            }
            let bright = (engine.voice_level * shape).max(left);
            if bright > DEAD_LEVEL {
                presence = unit(bright);
            }
        }

        // `performance_layers_yield`: what the layers above the base keep of their light on this cell. The drums
        // keep what the voice leaves, the shimmer what the voice and the drums leave (the brightest live drum hit
        // here, as bright as it would be without the voice). Off: both keep everything (a factor of exactly 1).
        let layout = HitLayout::of(t);
        let (drums_keep, shimmer_keep) = if t.performance_layers_yield >= 0.5 {
            let mut drums = 0.0f32;
            for event in engine.events.iter().filter(|event| event.alive) {
                if event.group == HIGH {
                    continue;
                }
                let amount = self.hit_amount(event);
                if amount <= DEAD_LEVEL {
                    continue;
                }
                // Only what is drawn of a hit counts (as below).
                let shape = self.hit_shape(event, layout, u, v, pitch, across_scale);
                if shape > DEAD_LEVEL {
                    drums = drums.max(amount * shape);
                }
            }
            let under_voice = 1.0 - presence;
            (under_voice, under_voice * (1.0 - unit(drums)))
        } else {
            (1.0, 1.0)
        };

        // 3. The shimmer: twinkles from the high energy (every cell has its own slots), sparkles from high onsets,
        // both in the colour of the cell.
        let shimmer_color = place_color.mix(WHITE, unit(t.performance_shimmer_white));
        let cell = (across * canvas.long + along) as u32;
        let energy = unit(engine.high_energy * t.performance_shimmer_energy_gain) * self.rhythm;
        if energy > DEAD_LEVEL {
            let clock = self.twinkle + f64::from(hash_unit(cell, 4000));
            let slot = clock.floor();
            if hash_unit(cell, 5000u32.wrapping_add(slot as u32))
                < t.performance_shimmer_density * energy
            {
                let rise = (std::f32::consts::PI * (clock - slot) as f32).sin();
                let twinkle = energy * t.performance_shimmer_amount * rise * rise * shimmer_keep;
                if twinkle > DEAD_LEVEL {
                    light = add(light, shimmer_color, twinkle);
                }
            }
        }

        // 4. The drums (and the sparkles of the high onsets).
        let cells = canvas.long * canvas.short;
        let sparkles = ((cells as f32 * t.performance_sparkle_density)
            .ceil()
            .max(1.0) as usize)
            .min(t.performance_sparkle_max.round().max(1.0) as usize)
            .min(MAX_SPARKLES);
        let size = t.performance_sparkle_size_leds.max(1e-3);
        for event in engine.events.iter().filter(|event| event.alive) {
            if event.group == HIGH {
                let glow = (event.amount
                    * t.performance_sparkle_amount
                    * decay(event.age, t.performance_sparkle_decay_seconds)
                    * self.rhythm)
                    .max(0.0);
                if glow <= DEAD_LEVEL {
                    continue;
                }
                let mut shape = 0.0f32;
                for k in 0..sparkles as u32 {
                    let du = along as f32 - (hash(event.seed, 2 * k) as usize % canvas.long) as f32;
                    let dv = across as f32
                        - (hash(event.seed, 2 * k + 1) as usize % canvas.short) as f32;
                    shape = shape.max(1.0 - (du * du + dv * dv).sqrt() / size);
                }
                if shape > 0.0 {
                    light = add(light, shimmer_color, glow * shape * shimmer_keep);
                }
                continue;
            }
            let amount = self.hit_amount(event);
            if amount <= DEAD_LEVEL {
                continue;
            }
            let shape = self.hit_shape(event, layout, u, v, pitch, across_scale);
            if shape > DEAD_LEVEL {
                light = add(
                    light,
                    self.hit_color(event, u, v, &voice),
                    amount * shape * drums_keep,
                );
            }
        }
        // What the voice covers of the cell, the floor glow and the base under it lose.
        let keep = 1.0 - voice.cover;
        self.pack(
            place_color.scale(keep),
            place_color.scale(level).scale(keep),
            level,
            light,
        )
    }
}

#[cfg(test)]
mod tests;
