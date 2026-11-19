//! Automatic accent colour taken from the image the interface shows (ADR 0057).
//!
//! One implementation for Windows and Android: the image bytes the app already loads (the current track's cover, the
//! main background image) are handed to [`AccentService`], which picks the accent on a blocking worker and caches it
//! per image content. The pick is a hue vote over the image's coloured pixels (HSV); the winning hue is turned into an
//! HCT hue and the accent is the most colourful sRGB colour of that hue with a tone in [`ACCENT_TONE_RANGE`].
//!
//! The same vote also finds a secondary peak: the highest-voted hue at least [`SECONDARY_MIN_HUE_DISTANCE_DEG`] away
//! from the primary hue ([`PalettePick`] turns it into a colour by the accent rule).
//!
//! **The lighting's two colours** ([`LightColours`], OpenRGB; owner's decision) come from the same vote but are the
//! image's own colours, not made by the accent rule: the pixels of the primary peak (the same ±[`PEAK_RADIUS`] bins
//! the accent averages) give their circular mean hue, mean HSV saturation and mean HSV value, and the secondary peak
//! the same way. Without a second hue the secondary is the light primary's complement (HSV hue + 180°, same saturation
//! and value). The only change made to them: a colour whose HSV value is below [`LED_MIN_VALUE`] keeps its hue and
//! saturation and is raised to that value; any other colour is output as it is. When the accent in use is not an
//! image's pick (the user's fixed accent, the fallback), the lighting uses that accent and its [`complement_accent`]
//! unchanged ([`AccentService::light_colours_for`]).
//!
//! The distance and the minimum value are parameters ([`pick_light_colours_rgba_with`],
//! [`AccentService::set_secondary_min_hue_distance`], [`AccentService::set_led_min_value`]); the constants are their
//! defaults. The service keeps each picked image's hue vote, so a change applies to the next
//! [`AccentService::light_colours_for`] without decoding anything again.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use material_colors::color::{Argb, Rgb};
use material_colors::hct::Hct;

/// The image is downscaled to this square before counting.
pub const SAMPLE_SIZE: u32 = 96;
/// Pixels whose alpha is below this are not counted at all.
pub const MIN_ALPHA: u8 = 200;
/// Pixels below this HSV saturation (white, grey) do not vote.
pub const MIN_PIXEL_SATURATION: f64 = 0.25;
/// Pixels below this HSV value (black, very dark) do not vote.
pub const MIN_PIXEL_VALUE: f64 = 0.2;
/// Fewer coloured pixels than this share of the counted pixels: the image has no colour to take.
pub const MIN_COLOURED_SHARE: f64 = 0.02;
/// Circular triangular smoothing of the hue histogram: ±this many bins, weight `SMOOTH_RADIUS + 1 - |k|`.
pub const SMOOTH_RADIUS: i32 = 10;
/// The hue and saturation are averaged over the raw histogram within ±this many bins of the smoothed peak.
pub const PEAK_RADIUS: i32 = 15;
/// The HCT tone (lightness, 0..100) of a picked accent lies in this range (inclusive); the tone with the most chroma wins.
pub const ACCENT_TONE_RANGE: (f64, f64) = (70.0, 90.0);
/// The tones tried inside [`ACCENT_TONE_RANGE`] are this far apart.
pub const ACCENT_TONE_STEP: f64 = 1.0;
/// The chroma asked of the HCT solver; far above what sRGB can show, so the solver returns the most colourful colour
/// the gamut has at the hue and tone ("the closest available colour").
pub const REQUESTED_CHROMA: f64 = 200.0;
/// Default of the secondary colour's minimum hue distance (owner's decision: 50 degrees): the secondary hue is at
/// least this far (circular distance, in the vote's HSV hue) from the primary hue; pixels nearer than this do not
/// vote for it. Any vote above zero qualifies (owner's decision: no minimum count).
pub const SECONDARY_MIN_HUE_DISTANCE_DEG: f64 = 50.0;
/// Default of the lighting colours' minimum HSV value (0..=1, the largest channel / 255; owner-approved provisional
/// value): a light colour darker than this is raised to it, keeping its hue and saturation.
pub const LED_MIN_VALUE: f64 = 0.5;

/// The picked accent and the numbers behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentPick {
    pub rgb: [u8; 3],
    /// HCT hue of the accent in degrees (0..360).
    pub hue: f64,
    /// HCT chroma of the accent (the most the gamut allows at this hue within [`ACCENT_TONE_RANGE`]).
    pub chroma: f64,
}

impl AccentPick {
    /// `#RRGGBB`, upper case.
    pub fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.rgb[0], self.rgb[1], self.rgb[2])
    }
}

/// The accent and the one secondary colour that goes with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PalettePick {
    pub primary: AccentPick,
    /// From the image's second hue when `secondary_from_image`, otherwise the complement of `primary`.
    pub secondary: AccentPick,
    pub secondary_from_image: bool,
}

/// The lighting's two colours (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightColours {
    pub primary: [u8; 3],
    pub secondary: [u8; 3],
    /// The colours are an image's own colours (otherwise the accent in use and its [`complement_accent`]).
    pub from_image: bool,
    /// The secondary is the image's second hue (otherwise the complement of `primary`).
    pub secondary_from_image: bool,
}

impl LightColours {
    /// The accent in use when it is not an image's pick: the accent itself and its [`complement_accent`], unchanged
    /// (no minimum value).
    pub fn of_accent(accent: [u8; 3]) -> Self {
        Self {
            primary: accent,
            secondary: complement_accent(accent),
            from_image: false,
            secondary_from_image: false,
        }
    }
}

/// The lighting's two colours of RGBA pixels (already downscaled; any size) with the default distance and minimum
/// value. `None` when the image has no usable colour.
pub fn pick_light_colours_rgba(rgba: &[u8]) -> Option<LightColours> {
    pick_light_colours_rgba_with(rgba, SECONDARY_MIN_HUE_DISTANCE_DEG, LED_MIN_VALUE)
}

/// [`pick_light_colours_rgba`] with the secondary hue at least `min_hue_distance_deg` from the primary hue and the
/// colours raised to at least `min_value` (HSV value 0..=1).
pub fn pick_light_colours_rgba_with(
    rgba: &[u8],
    min_hue_distance_deg: f64,
    min_value: f64,
) -> Option<LightColours> {
    Some(Voted::new(HueVote::of_rgba(rgba)?).lights(min_hue_distance_deg, min_value))
}

/// Pick the accent from RGBA pixels (already downscaled; any size). `None` when the image has no usable colour.
pub fn pick_accent_rgba(rgba: &[u8]) -> Option<AccentPick> {
    pick_palette_rgba(rgba).map(|pick| pick.primary)
}

/// Pick the accent and the secondary colour from RGBA pixels (already downscaled; any size). `None` when the image
/// has no usable colour (the caller then uses its own accent and [`complement_accent`]). The secondary hue is at
/// least [`SECONDARY_MIN_HUE_DISTANCE_DEG`] from the primary hue.
pub fn pick_palette_rgba(rgba: &[u8]) -> Option<PalettePick> {
    pick_palette_rgba_with(rgba, SECONDARY_MIN_HUE_DISTANCE_DEG)
}

/// [`pick_palette_rgba`] with the secondary hue at least `min_hue_distance_deg` from the primary hue.
pub fn pick_palette_rgba_with(rgba: &[u8], min_hue_distance_deg: f64) -> Option<PalettePick> {
    Some(Voted::new(HueVote::of_rgba(rgba)?).palette(min_hue_distance_deg))
}

/// The hue vote of an image: per whole degree of HSV hue, how many coloured pixels have it, the sum of their
/// saturations and values, and the sums of the cosine and sine of their exact hues (for the lights' mean hue).
#[derive(Clone, Debug, PartialEq)]
struct HueVote {
    histogram: [f64; 360],
    saturation_sums: [f64; 360],
    value_sums: [f64; 360],
    hue_cos_sums: [f64; 360],
    hue_sin_sums: [f64; 360],
}

/// An HSV colour: hue in degrees (0..360), saturation and value 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    hue: f64,
    saturation: f64,
    value: f64,
}

impl Hsv {
    /// The opposite hue, same saturation and value.
    fn complement(self) -> Self {
        Self {
            hue: (self.hue + 180.0).rem_euclid(360.0),
            ..self
        }
    }

    /// The light colour: raised to `min_value` when darker, otherwise as it is.
    fn light_rgb(self, min_value: f64) -> [u8; 3] {
        let value = if self.value < min_value {
            min_value
        } else {
            self.value
        };
        hsv_to_rgb(self.hue, self.saturation, value)
    }
}

impl HueVote {
    /// `None` when the image has no usable colour.
    fn of_rgba(rgba: &[u8]) -> Option<Self> {
        let mut histogram = [0.0_f64; 360];
        let mut saturation_sums = [0.0_f64; 360];
        let mut value_sums = [0.0_f64; 360];
        let mut hue_cos_sums = [0.0_f64; 360];
        let mut hue_sin_sums = [0.0_f64; 360];
        let mut coloured = 0_u64;
        let mut total = 0_u64;
        for pixel in rgba.chunks_exact(4) {
            if pixel[3] < MIN_ALPHA {
                continue;
            }
            total += 1;
            let (r, g, b) = (
                f64::from(pixel[0]) / 255.0,
                f64::from(pixel[1]) / 255.0,
                f64::from(pixel[2]) / 255.0,
            );
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let delta = max - min;
            let saturation = if max > 0.0 { delta / max } else { 0.0 };
            if saturation < MIN_PIXEL_SATURATION || max < MIN_PIXEL_VALUE {
                continue;
            }
            let sector = if max == r {
                ((g - b) / delta) % 6.0
            } else if max == g {
                (b - r) / delta + 2.0
            } else {
                (r - g) / delta + 4.0
            };
            let hue = (sector * 60.0 + 360.0) % 360.0;
            let bin = (hue.floor() as usize).min(359);
            histogram[bin] += 1.0;
            saturation_sums[bin] += saturation;
            value_sums[bin] += max;
            let radians = hue.to_radians();
            hue_cos_sums[bin] += radians.cos();
            hue_sin_sums[bin] += radians.sin();
            coloured += 1;
        }
        if total == 0 || (coloured as f64) < total as f64 * MIN_COLOURED_SHARE {
            return None;
        }
        Some(Self {
            histogram,
            saturation_sums,
            value_sums,
            hue_cos_sums,
            hue_sin_sums,
        })
    }

    /// The image's own colour of a peak: over the bins within ±[`PEAK_RADIUS`] of it that `allowed` keeps, the
    /// circular mean of the pixels' exact hues and the mean of their saturations and values.
    fn peak_colour(&self, peak: usize, allowed: impl Fn(usize) -> bool) -> Hsv {
        let (mut sx, mut sy, mut weight, mut saturation_sum, mut value_sum) =
            (0.0, 0.0, 0.0, 0.0, 0.0);
        for k in -PEAK_RADIUS..=PEAK_RADIUS {
            let bin = bin_at(peak as i32 + k);
            if !allowed(bin) {
                continue;
            }
            sx += self.hue_cos_sums[bin];
            sy += self.hue_sin_sums[bin];
            weight += self.histogram[bin];
            saturation_sum += self.saturation_sums[bin];
            value_sum += self.value_sums[bin];
        }
        if weight <= 0.0 {
            return Hsv {
                hue: peak as f64,
                saturation: 0.0,
                value: 0.0,
            };
        }
        Hsv {
            hue: sy.atan2(sx).to_degrees().rem_euclid(360.0),
            saturation: (saturation_sum / weight).clamp(0.0, 1.0),
            value: (value_sum / weight).clamp(0.0, 1.0),
        }
    }

    /// The image's own colour of the winning hue (the same peak as [`primary`](Self::primary)).
    fn primary_colour(&self) -> Option<Hsv> {
        let (peak, _) = smoothed_peak(&self.histogram, |_| true)?;
        Some(self.peak_colour(peak, |_| true))
    }

    /// The image's own colour of the secondary peak (the same peak as [`secondary`](Self::secondary)).
    fn secondary_colour(&self, primary_hue: f64, min_distance: f64) -> Option<Hsv> {
        let far_enough = |bin: usize| hue_distance(bin as f64, primary_hue) >= min_distance;
        let (peak, _, _) = self.secondary_peak(primary_hue, min_distance)?;
        Some(self.peak_colour(peak, far_enough))
    }

    /// The secondary peak and the vote it was found in (the bins nearer than `min_distance` to `primary_hue` emptied).
    fn secondary_peak(
        &self,
        primary_hue: f64,
        min_distance: f64,
    ) -> Option<(usize, [f64; 360], [f64; 360])> {
        let far_enough = |bin: usize| hue_distance(bin as f64, primary_hue) >= min_distance;
        let mut histogram = self.histogram;
        let mut saturation_sums = self.saturation_sums;
        for bin in (0..360).filter(|bin| !far_enough(*bin)) {
            histogram[bin] = 0.0;
            saturation_sums[bin] = 0.0;
        }
        smoothed_peak(&histogram, far_enough)
            .filter(|(_, votes)| *votes > 0.0)
            .map(|(peak, _)| (peak, histogram, saturation_sums))
    }

    /// The winning hue of the vote (HSV degrees) and the accent made from it.
    fn primary(&self) -> Option<(f64, AccentPick)> {
        let (peak, _) = smoothed_peak(&self.histogram, |_| true)?;
        let (hue, saturation) = voted_colour(&self.histogram, &self.saturation_sums, peak);
        Some((hue, accent_of_voted_colour(hue, saturation)))
    }

    /// The secondary vote: only the pixels whose hue is at least `min_distance` from `primary_hue` count. `None`
    /// when no pixel is that far.
    fn secondary(&self, primary_hue: f64, min_distance: f64) -> Option<AccentPick> {
        self.secondary_peak(primary_hue, min_distance)
            .map(|(peak, histogram, saturation_sums)| {
                let (hue, saturation) = voted_colour(&histogram, &saturation_sums, peak);
                accent_of_voted_colour(hue, saturation)
            })
    }
}

/// A vote with its primary pick: what the service keeps per image, so the secondary colour can be taken again with
/// another minimum hue distance without the image.
#[derive(Clone, Debug, PartialEq)]
struct Voted {
    primary: AccentPick,
    /// The primary's hue in the vote (HSV degrees), which the secondary's distance is measured from.
    primary_hue: f64,
    /// The image's own colour of the primary peak (the lights' primary before the minimum value).
    primary_colour: Hsv,
    vote: HueVote,
}

impl Voted {
    fn new(vote: HueVote) -> Self {
        // A vote exists only with coloured pixels, so there is always a peak.
        let (primary_hue, primary) = vote
            .primary()
            .unwrap_or_else(|| (0.0, accent_of_voted_colour(0.0, 1.0)));
        let primary_colour = vote.primary_colour().unwrap_or(Hsv {
            hue: 0.0,
            saturation: 1.0,
            value: 1.0,
        });
        Self {
            primary,
            primary_hue,
            primary_colour,
            vote,
        }
    }

    fn lights(&self, min_hue_distance_deg: f64, min_value: f64) -> LightColours {
        let secondary = self
            .vote
            .secondary_colour(self.primary_hue, min_hue_distance_deg);
        LightColours {
            primary: self.primary_colour.light_rgb(min_value),
            secondary: secondary
                .unwrap_or_else(|| self.primary_colour.complement())
                .light_rgb(min_value),
            from_image: true,
            secondary_from_image: secondary.is_some(),
        }
    }

    fn palette(&self, min_hue_distance_deg: f64) -> PalettePick {
        let image_secondary = self.vote.secondary(self.primary_hue, min_hue_distance_deg);
        PalettePick {
            primary: self.primary,
            secondary: image_secondary.unwrap_or_else(|| complement_pick(self.primary.rgb)),
            secondary_from_image: image_secondary.is_some(),
        }
    }
}

/// Circular distance between two hues in degrees (0..=180).
pub fn hue_distance(a: f64, b: f64) -> f64 {
    let difference = (a - b).rem_euclid(360.0);
    difference.min(360.0 - difference)
}

/// The complement of an accent: its HCT hue + 180 degrees, made into a colour by the same rule as a picked accent (the
/// most colourful sRGB colour of that hue with a tone in [`ACCENT_TONE_RANGE`]). The secondary colour when there is
/// no image, or the image has no second hue.
pub fn complement_accent(rgb: [u8; 3]) -> [u8; 3] {
    complement_pick(rgb).rgb
}

fn complement_pick(rgb: [u8; 3]) -> AccentPick {
    let hue = Hct::new(Argb::new(255, rgb[0], rgb[1], rgb[2])).get_hue();
    accent_of_hct_hue((hue + 180.0).rem_euclid(360.0))
}

/// `#RRGGBB` (or `RRGGBB`) to bytes.
pub fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

fn bin_at(index: i32) -> usize {
    index.rem_euclid(360) as usize
}

/// The allowed bin with the most votes after the circular triangular smoothing (the first one on a tie), and its
/// smoothed votes.
fn smoothed_peak(histogram: &[f64; 360], allowed: impl Fn(usize) -> bool) -> Option<(usize, f64)> {
    let mut peak = None;
    let mut peak_value = f64::NEG_INFINITY;
    for hue in 0..360_i32 {
        if !allowed(hue as usize) {
            continue;
        }
        let mut sum = 0.0;
        for k in -SMOOTH_RADIUS..=SMOOTH_RADIUS {
            sum += histogram[bin_at(hue + k)] * f64::from(SMOOTH_RADIUS + 1 - k.abs());
        }
        if sum > peak_value {
            peak_value = sum;
            peak = Some(hue as usize);
        }
    }
    peak.map(|peak| (peak, peak_value))
}

/// The voted colour of a peak: the circular mean hue of the raw histogram within the [`PEAK_RADIUS`] bins around it
/// and the mean saturation of those bins.
fn voted_colour(histogram: &[f64; 360], saturation_sums: &[f64; 360], peak: usize) -> (f64, f64) {
    let (mut sx, mut sy, mut weight, mut saturation_sum) = (0.0, 0.0, 0.0, 0.0);
    for k in -PEAK_RADIUS..=PEAK_RADIUS {
        let bin = bin_at(peak as i32 + k);
        let count = histogram[bin];
        let radians = (bin as f64).to_radians();
        sx += radians.cos() * count;
        sy += radians.sin() * count;
        weight += count;
        saturation_sum += saturation_sums[bin];
    }
    let hue = (sy.atan2(sx).to_degrees() + 360.0) % 360.0;
    let saturation = (saturation_sum / weight).clamp(MIN_PIXEL_SATURATION, 1.0);
    (hue, saturation)
}

/// The voted colour at full value gives the HCT hue; the accent keeps that hue at the tone chosen in the range.
fn accent_of_voted_colour(hue: f64, saturation: f64) -> AccentPick {
    accent_of_hct_hue(Hct::new(Argb::from(hsv_full_value(hue, saturation))).get_hue())
}

fn accent_of_hct_hue(hue: f64) -> AccentPick {
    let accent = most_colourful_in_tone_range(hue);
    let argb = Argb::from(accent);
    AccentPick {
        rgb: [argb.red, argb.green, argb.blue],
        hue: accent.get_hue(),
        chroma: accent.get_chroma(),
    }
}

/// The most colourful sRGB colour of an HCT hue with a tone in [`ACCENT_TONE_RANGE`]: the tones are tried in
/// [`ACCENT_TONE_STEP`] steps and the first one with the largest chroma wins (the solver lowers the requested chroma
/// to what the gamut can show, so the colour is the closest available one).
fn most_colourful_in_tone_range(hue: f64) -> Hct {
    let (low, high) = ACCENT_TONE_RANGE;
    let mut best: Option<Hct> = None;
    let mut tone = low;
    while tone <= high + 1e-9 {
        let candidate = Hct::from(hue, REQUESTED_CHROMA, tone);
        if best.is_none_or(|current| candidate.get_chroma() > current.get_chroma() + 1e-9) {
            best = Some(candidate);
        }
        tone += ACCENT_TONE_STEP;
    }
    best.unwrap_or_else(|| Hct::from(hue, REQUESTED_CHROMA, low))
}

/// Decode encoded image bytes (JPEG, PNG, WebP, GIF, BMP), downscale to [`SAMPLE_SIZE`]² and pick the accent.
pub fn pick_accent_from_image_bytes(bytes: &[u8]) -> Option<AccentPick> {
    pick_palette_from_image_bytes(bytes).map(|pick| pick.primary)
}

/// Like [`pick_accent_from_image_bytes`], with the secondary colour.
pub fn pick_palette_from_image_bytes(bytes: &[u8]) -> Option<PalettePick> {
    Some(vote_of_image_bytes(bytes)?.palette(SECONDARY_MIN_HUE_DISTANCE_DEG))
}

fn vote_of_image_bytes(bytes: &[u8]) -> Option<Voted> {
    let image = image::load_from_memory(bytes).ok()?;
    let sample = image::imageops::thumbnail(&image, SAMPLE_SIZE, SAMPLE_SIZE);
    HueVote::of_rgba(sample.as_raw()).map(Voted::new)
}

/// HSV (hue in degrees, saturation and value 0..=1) to 8-bit sRGB, channels rounded.
fn hsv_to_rgb(hue: f64, saturation: f64, value: f64) -> [u8; 3] {
    let channel = |n: f64| {
        let k = (n + hue.rem_euclid(360.0) / 60.0) % 6.0;
        let amount = k.min(4.0 - k).clamp(0.0, 1.0);
        (255.0 * value * (1.0 - saturation * amount))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [channel(5.0), channel(3.0), channel(1.0)]
}

/// HSV with value 1 to 8-bit sRGB (channels rounded like the approved preview).
fn hsv_full_value(hue: f64, saturation: f64) -> Rgb {
    let channel = |n: f64| {
        let k = (n + hue / 60.0) % 6.0;
        let amount = k.min(4.0 - k).clamp(0.0, 1.0);
        (255.0 * (1.0 - saturation * amount)).round() as u8
    };
    Rgb::new(channel(5.0), channel(3.0), channel(1.0))
}

/// How many picked images the cache keeps (oldest dropped first).
pub const CACHE_CAPACITY: usize = 64;

#[derive(Default)]
struct Slot {
    tag: String,
    bytes: Option<Arc<Vec<u8>>>,
    content: Option<u64>,
}

#[derive(Default)]
struct Inner {
    slots: HashMap<String, Slot>,
    cache: HashMap<u64, Option<Arc<Voted>>>,
    order: VecDeque<u64>,
    /// The secondary colour's minimum hue distance when it is not the default.
    secondary_min_hue_distance: Option<f64>,
    /// The lighting colours' minimum HSV value when it is not the default.
    led_min_value: Option<f64>,
}

/// The image each slot last loaded and the accents already picked, by image content.
///
/// A command that hands the page an image (`library_get_track_artwork` for the cover, the main background commands)
/// [`stash`](Self::stash)es the same bytes under its slot; the page then asks for that slot's accent while it decodes
/// the image itself, so both are ready together. The bytes are read once; the pick is cached by content.
#[derive(Default)]
pub struct AccentService {
    inner: Mutex<Inner>,
    #[cfg(test)]
    computed: std::sync::atomic::AtomicUsize,
}

impl AccentService {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember the image a slot now shows (`tag` names it, e.g. the track ID). Empty bytes = the slot has no image.
    pub fn stash(&self, slot: &str, tag: &str, bytes: Vec<u8>) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.slots.insert(
            slot.to_owned(),
            Slot {
                tag: tag.to_owned(),
                bytes: (!bytes.is_empty()).then(|| Arc::new(bytes)),
                content: None,
            },
        );
    }

    /// The accent (`#RRGGBB`) of the image the slot last stashed under `tag`; `None` when the slot holds another image,
    /// no image, or an image without a usable colour. Decodes at most once per image content; call it off the async
    /// runtime (it may decode).
    pub fn accent(&self, slot: &str, tag: &str) -> Option<String> {
        let bytes = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let Inner { slots, cache, .. } = &mut *inner;
            let entry = slots.get_mut(slot).filter(|entry| entry.tag == tag)?;
            if let Some(content) = entry.content {
                return cache
                    .get(&content)
                    .and_then(Option::as_ref)
                    .map(|pick| pick.primary.hex());
            }
            entry.bytes.clone()?
        };
        let content = content_key(&bytes);
        let cached = {
            let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner.cache.get(&content).cloned()
        };
        let picked = match cached {
            Some(picked) => picked,
            None => {
                #[cfg(test)]
                self.computed
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                vote_of_image_bytes(&bytes).map(Arc::new)
            }
        };
        let primary = picked.as_ref().map(|pick| pick.primary.hex());
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let std::collections::hash_map::Entry::Vacant(slot) = inner.cache.entry(content) {
            slot.insert(picked);
            inner.order.push_back(content);
            while inner.order.len() > CACHE_CAPACITY {
                if let Some(oldest) = inner.order.pop_front() {
                    inner.cache.remove(&oldest);
                }
            }
        }
        // The bytes are no longer needed once picked; a repeated request for this image reads the cache.
        if let Some(entry) = inner.slots.get_mut(slot).filter(|entry| {
            entry.tag == tag && entry.bytes.as_ref().is_some_and(|b| Arc::ptr_eq(b, &bytes))
        }) {
            entry.bytes = None;
            entry.content = Some(content);
        }
        primary
    }

    /// The secondary colour's minimum hue distance in use (degrees; [`SECONDARY_MIN_HUE_DISTANCE_DEG`] unless
    /// [`set_secondary_min_hue_distance`](Self::set_secondary_min_hue_distance) changed it).
    pub fn secondary_min_hue_distance(&self) -> f64 {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner
            .secondary_min_hue_distance
            .unwrap_or(SECONDARY_MIN_HUE_DISTANCE_DEG)
    }

    /// Changes the secondary colour's minimum hue distance (clamped to 0..=180 degrees; a non-finite value means the
    /// default). Nothing is cached per distance: the service keeps each image's hue vote, and every later
    /// [`light_colours_for`](Self::light_colours_for) takes the secondary from that vote with the distance in use.
    pub fn set_secondary_min_hue_distance(&self, degrees: f64) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.secondary_min_hue_distance = degrees.is_finite().then(|| degrees.clamp(0.0, 180.0));
    }

    /// The lighting colours' minimum HSV value in use (0..=1; [`LED_MIN_VALUE`] unless
    /// [`set_led_min_value`](Self::set_led_min_value) changed it).
    pub fn led_min_value(&self) -> f64 {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.led_min_value.unwrap_or(LED_MIN_VALUE)
    }

    /// Changes the lighting colours' minimum HSV value (clamped to 0..=1; a non-finite value means the default). Like
    /// the hue distance it applies to every later [`light_colours_for`](Self::light_colours_for) from the kept votes.
    pub fn set_led_min_value(&self, value: f64) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.led_min_value = value.is_finite().then(|| value.clamp(0.0, 1.0));
    }

    /// The lighting's two colours for the accent in use (whatever chose it: an image pick, the fixed accent or the
    /// fallback). When the accent is the primary of an image this service picked (the slots' current images first,
    /// then the cached picks, newest first), that image's own colours with the hue distance and minimum value in use;
    /// otherwise the accent itself and its complement, unchanged ([`LightColours::of_accent`]). Never decodes.
    pub fn light_colours_for(&self, accent: [u8; 3]) -> LightColours {
        let (pick, distance, min_value) = {
            let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let mut slots: Vec<_> = inner.slots.iter().collect();
            slots.sort_by(|a, b| a.0.cmp(b.0));
            let pick = slots
                .into_iter()
                .filter_map(|(_, slot)| slot.content)
                .chain(inner.order.iter().rev().copied())
                .filter_map(|content| inner.cache.get(&content).cloned().flatten())
                .find(|pick| pick.primary.rgb == accent);
            let distance = inner
                .secondary_min_hue_distance
                .unwrap_or(SECONDARY_MIN_HUE_DISTANCE_DEG);
            let min_value = inner.led_min_value.unwrap_or(LED_MIN_VALUE);
            (pick, distance, min_value)
        };
        pick.map_or_else(
            || LightColours::of_accent(accent),
            |pick| pick.lights(distance, min_value),
        )
    }
}

fn content_key(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.len().hash(&mut hasher);
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    /// A test image: `(rgba, area share)` blocks filling `SAMPLE_SIZE`² pixels in order.
    fn image(parts: &[([u8; 4], f64)]) -> Vec<u8> {
        let total = (SAMPLE_SIZE * SAMPLE_SIZE) as usize;
        let mut pixels = Vec::with_capacity(total * 4);
        for (colour, share) in parts {
            let count = (total as f64 * share).round() as usize;
            for _ in 0..count {
                pixels.extend_from_slice(colour);
            }
        }
        while pixels.len() < total * 4 {
            pixels.extend_from_slice(&parts.last().unwrap().0);
        }
        pixels.truncate(total * 4);
        pixels
    }

    fn png(rgba: &[u8]) -> Vec<u8> {
        let buffer = image::RgbaImage::from_raw(SAMPLE_SIZE, SAMPLE_SIZE, rgba.to_vec()).unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        buffer.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// `(accent, complement)`, recorded from this implementation: the same hue-to-colour rule as the primary, whose
    /// values are checked against the reference implementation in `matches_the_reference_implementation`.
    const COMPLEMENTS: [(&str, &str); 5] = [
        ("#A9C3FE", "#FDC000"),
        ("#FF8A78", "#00EAFE"),
        ("#9DA3FF", "#FCE400"),
        ("#EAEA00", "#AAA0FF"),
        ("#00FF52", "#EC81FF"),
    ];

    #[test]
    fn white_grey_and_black_give_no_accent() {
        assert_eq!(pick_accent_rgba(&image(&[(WHITE, 1.0)])), None);
        assert_eq!(
            pick_accent_rgba(&image(&[
                (WHITE, 0.5),
                ([128, 128, 128, 255], 0.3),
                ([10, 0, 0, 255], 0.2)
            ])),
            None
        );
        // Transparent pixels are not counted at all.
        assert_eq!(pick_accent_rgba(&image(&[([255, 0, 0, 100], 1.0)])), None);
    }

    #[test]
    fn too_little_colour_gives_no_accent() {
        assert_eq!(
            pick_accent_rgba(&image(&[([255, 0, 0, 255], 0.01), (WHITE, 0.99)])),
            None
        );
        assert!(pick_accent_rgba(&image(&[([255, 0, 0, 255], 0.03), (WHITE, 0.97)])).is_some());
    }

    /// The expected accents were produced with Google's reference implementation (material-color-utilities 0.3.0,
    /// `Hct.fromInt` of the voted colour, then the tone 70..90 with the largest `Hct.from(hue, 200, tone)` chroma), so
    /// this checks the whole conversion.
    fn assert_accent(parts: &[([u8; 4], f64)], hex: &str, hue: f64, chroma: f64) {
        let pick = pick_accent_rgba(&image(parts)).unwrap();
        assert_eq!(pick.hex(), hex, "hex of {parts:?}");
        assert!((pick.hue - hue).abs() < 0.3, "hue {} want {hue}", pick.hue);
        assert!(
            (pick.chroma - chroma).abs() < 0.3,
            "chroma {} want {chroma}",
            pick.chroma
        );
    }

    fn tone_of(rgb: [u8; 3]) -> f64 {
        Hct::new(Argb::new(255, rgb[0], rgb[1], rgb[2])).get_tone()
    }

    #[test]
    fn brown_hair_on_white_gives_orange() {
        // An anime-like cover: mostly white, brown hair, a little skin.
        let pick = pick_accent_rgba(&image(&[
            (WHITE, 0.55),
            ([150, 70, 45, 255], 0.30),
            ([240, 200, 180, 255], 0.15),
        ]))
        .unwrap();
        assert!((30.0..40.0).contains(&pick.hue), "hue {}", pick.hue);
        // The reference value is #FF8B69 for a voted hue of exactly 14°; the vote's own mean differs by a rounding step.
        for (channel, want) in pick.rgb.into_iter().zip([0xFF, 0x8B, 0x69]) {
            assert!(channel.abs_diff(want) <= 1, "{}", pick.hex());
        }
    }

    #[test]
    fn every_accent_tone_is_inside_the_range() {
        for colour in [
            [255, 0, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
            [255, 191, 191],
        ] {
            let pick =
                pick_accent_rgba(&image(&[([colour[0], colour[1], colour[2], 255], 1.0)])).unwrap();
            let tone = tone_of(pick.rgb);
            assert!(
                (ACCENT_TONE_RANGE.0 - 0.3..=ACCENT_TONE_RANGE.1 + 0.3).contains(&tone),
                "{colour:?} gave {} tone {tone}",
                pick.hex(),
            );
        }
    }

    #[test]
    fn matches_the_reference_implementation() {
        // Reds, blues and pinks peak below the range, so they sit at its lower edge; yellow peaks above, so it sits at
        // the upper edge; green peaks inside.
        assert_accent(&[([255, 0, 0, 255], 1.0)], "#FF8A78", 27.5, 50.63);
        assert_accent(&[([0, 0, 255, 255], 1.0)], "#9DA3FF", 282.96, 49.26);
        assert_accent(&[([255, 255, 0, 255], 1.0)], "#EAEA00", 111.05, 71.63);
        assert_accent(&[([90, 160, 90, 255], 1.0)], "#00FF52", 146.26, 96.22);
        // A pale colour is as colourful as a vivid one: the chroma is the most the gamut has at the hue.
        assert_accent(&[([255, 191, 191, 255], 1.0)], "#FF888C", 17.28, 51.18);
    }

    #[test]
    fn tone_follows_where_the_hue_is_most_colourful() {
        let green = pick_accent_rgba(&image(&[([90, 160, 90, 255], 1.0)])).unwrap();
        let red = pick_accent_rgba(&image(&[([255, 0, 0, 255], 1.0)])).unwrap();
        let yellow = pick_accent_rgba(&image(&[([255, 255, 0, 255], 1.0)])).unwrap();
        assert!((tone_of(green.rgb) - 88.0).abs() < 0.3);
        assert!((tone_of(red.rgb) - ACCENT_TONE_RANGE.0).abs() < 0.3);
        assert!((tone_of(yellow.rgb) - ACCENT_TONE_RANGE.1).abs() < 0.3);
    }

    #[test]
    fn hue_covers_the_whole_circle() {
        use std::collections::HashSet;
        let mut accents = HashSet::new();
        for degrees in (0..360).step_by(10) {
            let h = f64::from(degrees) / 60.0;
            let channel = |n: f64| {
                let k = (n + h) % 6.0;
                (255.0 * (1.0 - k.min(4.0 - k).clamp(0.0, 1.0))).round() as u8
            };
            let colour = [channel(5.0), channel(3.0), channel(1.0), 255];
            let pick = pick_accent_rgba(&image(&[(colour, 1.0)])).unwrap();
            accents.insert(pick.hex());
        }
        assert_eq!(accents.len(), 36, "every sampled hue keeps its own accent");
    }

    #[test]
    fn the_largest_coloured_area_wins_over_a_more_saturated_small_one() {
        // A small vivid blue ribbon against a larger, duller green area.
        let pick = pick_accent_rgba(&image(&[
            ([0, 0, 255, 255], 0.05),
            ([90, 160, 90, 255], 0.35),
            (WHITE, 0.60),
        ]))
        .unwrap();
        // HSV green (120°) is HCT hue 146°; the vivid blue ribbon (HCT 283°) loses.
        assert!((pick.hue - 146.0).abs() < 3.0, "hue {}", pick.hue);
    }

    #[test]
    fn hue_wraps_around_zero() {
        // Reds just below and above 0° vote for one peak; the mean stays near 0° (HCT hue 27°), not 180°.
        let pick = pick_accent_rgba(&image(&[
            ([255, 0, 20, 255], 0.5),
            ([255, 20, 0, 255], 0.5),
        ]))
        .unwrap();
        assert!((20.0..35.0).contains(&pick.hue), "hue {}", pick.hue);
    }

    fn hct_hue(rgb: [u8; 3]) -> f64 {
        Hct::new(Argb::new(255, rgb[0], rgb[1], rgb[2])).get_hue()
    }

    fn hex(rgb: [u8; 3]) -> String {
        format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
    }

    #[test]
    fn hue_distance_is_circular() {
        assert_eq!(hue_distance(10.0, 40.0), 30.0);
        assert_eq!(hue_distance(350.0, 20.0), 30.0);
        assert_eq!(hue_distance(20.0, 350.0), 30.0);
        assert_eq!(hue_distance(0.0, 180.0), 180.0);
        assert_eq!(hue_distance(90.0, 90.0), 0.0);
        assert_eq!(hue_distance(725.0, 5.0), 0.0);
    }

    #[test]
    fn two_colours_give_the_other_colour_as_secondary() {
        // Mostly red with a smaller blue area: the secondary is the blue's own accent, the primary is unchanged.
        let pick = pick_palette_rgba(&image(&[
            ([255, 0, 0, 255], 0.6),
            ([0, 0, 255, 255], 0.3),
            (WHITE, 0.1),
        ]))
        .unwrap();
        assert_eq!(pick.primary.hex(), "#FF8A78");
        assert!(pick.secondary_from_image);
        assert_eq!(pick.secondary.hex(), "#9DA3FF");
        // Swapped areas swap the two.
        let pick = pick_palette_rgba(&image(&[
            ([255, 0, 0, 255], 0.3),
            ([0, 0, 255, 255], 0.6),
            (WHITE, 0.1),
        ]))
        .unwrap();
        assert_eq!(pick.primary.hex(), "#9DA3FF");
        assert_eq!(pick.secondary.hex(), "#FF8A78");
    }

    #[test]
    fn any_vote_above_zero_qualifies_as_secondary() {
        // 3 % red (just enough colour for a pick) plus 9 blue pixels: no minimum vote count.
        let mut pixels = image(&[([255, 0, 0, 255], 0.03), (WHITE, 0.97)]);
        let end = pixels.len();
        for pixel in pixels[end - 36..].chunks_exact_mut(4) {
            pixel.copy_from_slice(&[0, 0, 255, 255]);
        }
        let pick = pick_palette_rgba(&pixels).unwrap();
        assert_eq!(pick.primary.hex(), "#FF8A78");
        assert!(pick.secondary_from_image);
        assert_eq!(pick.secondary.hex(), "#9DA3FF");
    }

    #[test]
    fn a_hue_within_the_minimum_distance_is_skipped_for_a_farther_one() {
        // HSV hues: red 0 (primary), orange 20 (large, but nearer than 30), blue 240 (small).
        let primary_only = pick_palette_rgba(&image(&[([255, 0, 0, 255], 1.0)])).unwrap();
        let pick = pick_palette_rgba(&image(&[
            ([255, 0, 0, 255], 0.50),
            ([255, 85, 0, 255], 0.40),
            ([0, 0, 255, 255], 0.02),
            (WHITE, 0.08),
        ]))
        .unwrap();
        assert_eq!(pick.primary, primary_only.primary);
        assert!(pick.secondary_from_image);
        assert_eq!(pick.secondary.hex(), "#9DA3FF");
        // Without the blue there is no hue far enough: the secondary is the complement of the primary.
        let pick = pick_palette_rgba(&image(&[
            ([255, 0, 0, 255], 0.50),
            ([255, 85, 0, 255], 0.40),
            (WHITE, 0.10),
        ]))
        .unwrap();
        assert!(!pick.secondary_from_image);
        assert_eq!(pick.secondary.rgb, complement_accent(pick.primary.rgb));
    }

    #[test]
    fn a_hue_just_past_the_minimum_distance_qualifies() {
        // HSV hues 0 and 55: two separate peaks, and 55 is far enough from 0.
        let orange_only = pick_palette_rgba(&image(&[([255, 234, 0, 255], 1.0)])).unwrap();
        let pick = pick_palette_rgba(&image(&[
            ([255, 0, 0, 255], 0.6),
            ([255, 234, 0, 255], 0.4),
        ]))
        .unwrap();
        assert_eq!(pick.primary.hex(), "#FF8A78");
        assert!(pick.secondary_from_image);
        assert_eq!(pick.secondary, orange_only.primary);
    }

    #[test]
    fn a_single_hue_gives_the_complement_as_secondary() {
        for colour in [[255, 0, 0], [0, 0, 255], [255, 255, 0], [90, 160, 90]] {
            let pick = pick_palette_rgba(&image(&[([colour[0], colour[1], colour[2], 255], 1.0)]))
                .unwrap();
            assert!(!pick.secondary_from_image, "{colour:?}");
            assert_eq!(pick.secondary.rgb, complement_accent(pick.primary.rgb));
            let distance = hue_distance(pick.secondary.hue, pick.primary.hue);
            assert!(
                (distance - 180.0).abs() < 2.0,
                "{colour:?} distance {distance}"
            );
        }
    }

    #[test]
    fn a_greyscale_image_has_no_pick_and_the_accent_in_use_gives_the_complement() {
        assert_eq!(
            pick_palette_rgba(&image(&[(WHITE, 0.5), ([128, 128, 128, 255], 0.5)])),
            None
        );
        // The caller then uses its own accent (the default one here) and that accent's complement.
        let accent = parse_hex("#A9C3FE").unwrap();
        let service = AccentService::new();
        service.stash("cover", "t", png(&image(&[(WHITE, 1.0)])));
        assert_eq!(service.accent("cover", "t"), None);
        assert_eq!(
            service.light_colours_for(accent),
            LightColours::of_accent(accent)
        );
    }

    #[test]
    fn complement_is_opposite_in_hct_hue_and_inside_the_tone_range() {
        for accent in [
            [0xA9, 0xC3, 0xFE],
            [0xFF, 0x8A, 0x78],
            [0x9D, 0xA3, 0xFF],
            [0xEA, 0xEA, 0x00],
            [0x00, 0xFF, 0x52],
            [0x12, 0x34, 0x56],
            [0xFF, 0x00, 0x00],
        ] {
            let complement = complement_accent(accent);
            let distance = hue_distance(hct_hue(complement), hct_hue(accent));
            assert!(
                (distance - 180.0).abs() < 2.0,
                "{} -> {} distance {distance}",
                hex(accent),
                hex(complement)
            );
            let tone = tone_of(complement);
            assert!(
                (ACCENT_TONE_RANGE.0 - 0.3..=ACCENT_TONE_RANGE.1 + 0.3).contains(&tone),
                "{} -> {} tone {tone}",
                hex(accent),
                hex(complement)
            );
        }
    }

    #[test]
    fn complement_matches_the_recorded_values() {
        for (accent, complement) in COMPLEMENTS {
            assert_eq!(
                hex(complement_accent(parse_hex(accent).unwrap())),
                complement,
                "{accent}"
            );
        }
    }

    #[test]
    fn parses_hex_colours() {
        assert_eq!(parse_hex("#A9C3FE"), Some([0xA9, 0xC3, 0xFE]));
        assert_eq!(parse_hex(" a9c3fe "), Some([0xA9, 0xC3, 0xFE]));
        assert_eq!(parse_hex("#A9C3F"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);
        assert_eq!(parse_hex("#\u{e9}\u{e9}\u{e9}"), None);
    }

    #[test]
    fn service_gives_the_light_colours_of_the_accent_in_use() {
        let service = AccentService::new();
        let fixed = parse_hex("#A9C3FE").unwrap();
        // Nothing picked yet (fixed accent, or no image): the accent itself and its complement, unchanged.
        let lights = service.light_colours_for(fixed);
        assert_eq!(lights, LightColours::of_accent(fixed));
        assert_eq!(lights.primary, fixed);
        assert_eq!(lights.secondary, complement_accent(fixed));
        assert!(!lights.from_image);
        let red_and_blue = png(&image(&[
            ([255, 0, 0, 255], 0.6),
            ([0, 0, 255, 255], 0.3),
            (WHITE, 0.1),
        ]));
        service.stash("cover", "track-a", red_and_blue);
        let accent = parse_hex(&service.accent("cover", "track-a").unwrap()).unwrap();
        // The interface accent is the accent rule's colour, unchanged.
        assert_eq!(hex(accent), "#FF8A78");
        // The accent in use is this image's pick: the image's own two colours.
        let lights = service.light_colours_for(accent);
        assert_eq!(lights.primary, [255, 0, 0]);
        assert_eq!(lights.secondary, [0, 0, 255]);
        assert!(lights.from_image && lights.secondary_from_image);
        // The user's fixed accent is in use instead: the fixed accent and its complement, not the image's colours.
        assert_eq!(
            service.light_colours_for(fixed),
            LightColours::of_accent(fixed)
        );
        // The slot moved on to the next cover while the page still shows the old accent: still the old pick's.
        service.stash(
            "cover",
            "track-b",
            png(&image(&[([255, 255, 0, 255], 1.0)])),
        );
        assert_eq!(service.light_colours_for(accent), lights);
        // A single-hue image: its own colour and that colour's complement.
        let yellow = parse_hex(&service.accent("cover", "track-b").unwrap()).unwrap();
        let lights = service.light_colours_for(yellow);
        assert_eq!(lights.primary, [255, 255, 0]);
        assert_eq!(lights.secondary, [0, 0, 255]);
        assert!(lights.from_image && !lights.secondary_from_image);
    }

    /// HSV of 8-bit sRGB: (hue degrees, saturation, value).
    fn hsv_of(rgb: [u8; 3]) -> (f64, f64, f64) {
        let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        let saturation = if max > 0.0 { delta / max } else { 0.0 };
        let sector = if delta == 0.0 {
            0.0
        } else if max == r {
            ((g - b) / delta) % 6.0
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        };
        ((sector * 60.0).rem_euclid(360.0), saturation, max)
    }

    #[test]
    fn the_light_primary_is_the_mean_of_the_peak_pixels() {
        // Two reds of the same hue: saturation 1 and 2/3, value 1 and 0.6, equal areas. Mean: saturation 5/6, value 0.8.
        let lights = pick_light_colours_rgba(&image(&[
            ([255, 0, 0, 255], 0.45),
            ([153, 51, 51, 255], 0.45),
            (WHITE, 0.10),
        ]))
        .unwrap();
        assert_eq!(lights.primary, [204, 34, 34]);
        // Hues 0 and 348 in equal areas: the circular mean is 354, not 174.
        let lights =
            pick_light_colours_rgba(&image(&[([255, 0, 0, 255], 0.5), ([255, 0, 51, 255], 0.5)]))
                .unwrap();
        let (hue, saturation, value) = hsv_of(lights.primary);
        assert!((hue - 354.0).abs() < 1.0, "hue {hue}");
        assert!((saturation - 1.0).abs() < 0.01 && (value - 1.0).abs() < 0.01);
        // The secondary is the mean of its own peak's pixels the same way.
        let lights = pick_light_colours_rgba(&image(&[
            ([255, 0, 0, 255], 0.5),
            ([0, 0, 255, 255], 0.2),
            ([51, 51, 153, 255], 0.2),
            (WHITE, 0.1),
        ]))
        .unwrap();
        assert_eq!(lights.primary, [255, 0, 0]);
        assert!(lights.secondary_from_image);
        assert_eq!(lights.secondary, [34, 34, 204]);
    }

    #[test]
    fn a_light_colour_bright_enough_is_the_image_colour_itself() {
        for colour in [
            [200, 40, 60],
            [90, 160, 90],
            [0, 0, 255],
            [255, 191, 191],
            [128, 64, 100],
        ] {
            let lights =
                pick_light_colours_rgba(&image(&[([colour[0], colour[1], colour[2], 255], 1.0)]))
                    .unwrap();
            assert_eq!(lights.primary, colour);
        }
    }

    #[test]
    fn a_dark_light_colour_is_raised_to_the_minimum_value_keeping_hue_and_saturation() {
        // HSV value 100/255 = 0.39, saturation 0.8, hue 345.
        let dark = [100, 20, 40];
        let (hue, saturation, _) = hsv_of(dark);
        let pixels = image(&[([dark[0], dark[1], dark[2], 255], 1.0)]);
        let lights = pick_light_colours_rgba(&pixels).unwrap();
        assert_eq!(LED_MIN_VALUE, 0.5);
        let (lit_hue, lit_saturation, lit_value) = hsv_of(lights.primary);
        assert!(
            (lit_value - LED_MIN_VALUE).abs() < 0.005,
            "value {lit_value}"
        );
        assert!((lit_hue - hue).abs() < 1.0, "hue {lit_hue} want {hue}");
        assert!((lit_saturation - saturation).abs() < 0.01);
        // The minimum is a parameter: below the colour's value it changes nothing; above it raises further.
        let low =
            pick_light_colours_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG, 0.3).unwrap();
        assert_eq!(low.primary, dark);
        let none =
            pick_light_colours_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG, 0.0).unwrap();
        assert_eq!(none.primary, dark);
        let high =
            pick_light_colours_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG, 0.8).unwrap();
        let (high_hue, high_saturation, high_value) = hsv_of(high.primary);
        assert!((high_value - 0.8).abs() < 0.005);
        assert!((high_hue - hue).abs() < 1.0 && (high_saturation - saturation).abs() < 0.01);
    }

    #[test]
    fn without_a_second_hue_the_light_secondary_is_the_complement_of_the_light_primary() {
        let colour = [200, 40, 60];
        let (hue, saturation, value) = hsv_of(colour);
        let lights =
            pick_light_colours_rgba(&image(&[([colour[0], colour[1], colour[2], 255], 1.0)]))
                .unwrap();
        assert!(lights.from_image && !lights.secondary_from_image);
        let (c_hue, c_saturation, c_value) = hsv_of(lights.secondary);
        assert!(hue_distance(c_hue, hue + 180.0) < 1.0, "hue {c_hue}");
        assert!((c_saturation - saturation).abs() < 0.01);
        assert!((c_value - value).abs() < 0.005);
        // A dark colour: the complement is raised like the primary.
        let lights = pick_light_colours_rgba(&image(&[([100, 20, 40, 255], 1.0)])).unwrap();
        assert!((hsv_of(lights.secondary).2 - LED_MIN_VALUE).abs() < 0.005);
        // Too far a minimum hue distance: the complement too, the primary unchanged.
        let pixels = image(&[([255, 0, 0, 255], 0.6), ([0, 0, 255, 255], 0.4)]);
        let far = pick_light_colours_rgba_with(&pixels, 181.0, LED_MIN_VALUE).unwrap();
        assert!(!far.secondary_from_image);
        assert_eq!(far.primary, [255, 0, 0]);
        assert_eq!(far.secondary, [0, 255, 255]);
    }

    #[test]
    fn the_light_colours_leave_the_interface_accent_unchanged() {
        let pixels = image(&[
            ([255, 0, 0, 255], 0.6),
            ([0, 0, 255, 255], 0.3),
            (WHITE, 0.1),
        ]);
        let palette = pick_palette_rgba(&pixels).unwrap();
        assert_eq!(palette.primary.hex(), "#FF8A78");
        assert_eq!(palette.secondary.hex(), "#9DA3FF");
        assert_eq!(pick_accent_rgba(&pixels), Some(palette.primary));
        let lights = pick_light_colours_rgba(&pixels).unwrap();
        assert_eq!(
            (lights.primary, lights.secondary),
            ([255, 0, 0], [0, 0, 255])
        );
    }

    #[test]
    fn the_default_minimum_hue_distance_is_fifty_degrees() {
        assert_eq!(SECONDARY_MIN_HUE_DISTANCE_DEG, 50.0);
        // HSV hues: red 0 (primary), amber 40 (large, 40 degrees away), blue 240 (small).
        let pixels = image(&[
            ([255, 0, 0, 255], 0.50),
            ([255, 170, 0, 255], 0.40),
            ([0, 0, 255, 255], 0.02),
            (WHITE, 0.08),
        ]);
        let default = pick_palette_rgba(&pixels).unwrap();
        let thirty = pick_palette_rgba_with(&pixels, 30.0).unwrap();
        // 40 degrees is not enough by default: the far blue wins; at 30 degrees the amber would.
        assert!(default.secondary_from_image);
        assert!(thirty.secondary_from_image);
        assert_ne!(default.secondary, thirty.secondary);
        assert_eq!(
            Some(default),
            pick_palette_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG)
        );
        let blue_only = pick_palette_rgba(&image(&[([0, 0, 255, 255], 1.0)])).unwrap();
        assert_eq!(default.secondary, blue_only.primary);
    }

    #[test]
    fn the_minimum_hue_distance_is_a_parameter_and_applies_to_picked_images() {
        // HSV hues: red 0 (primary), orange 20 (large), blue 240 (small).
        let pixels = image(&[
            ([255, 0, 0, 255], 0.50),
            ([255, 85, 0, 255], 0.40),
            ([0, 0, 255, 255], 0.02),
            (WHITE, 0.08),
        ]);
        let default = pick_palette_rgba(&pixels).unwrap();
        assert_eq!(
            pick_palette_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG),
            Some(default)
        );
        assert_eq!(default.secondary.hex(), "#9DA3FF");
        // A smaller distance lets the orange in; the primary does not depend on the distance.
        let near = pick_palette_rgba_with(&pixels, 15.0).unwrap();
        assert_eq!(near.primary, default.primary);
        assert!(near.secondary_from_image);
        assert_ne!(near.secondary, default.secondary);
        // No hue is 181 degrees away: the complement.
        let none = pick_palette_rgba_with(&pixels, 181.0).unwrap();
        assert!(!none.secondary_from_image);
        assert_eq!(none.secondary.rgb, complement_accent(none.primary.rgb));

        // The service: an image picked before the change follows the new distance without being decoded again.
        let service = AccentService::new();
        assert_eq!(
            service.secondary_min_hue_distance(),
            SECONDARY_MIN_HUE_DISTANCE_DEG
        );
        service.stash("cover", "t", png(&pixels));
        let accent = parse_hex(&service.accent("cover", "t").unwrap()).unwrap();
        let light_default = pick_light_colours_rgba(&pixels).unwrap();
        let light_near = pick_light_colours_rgba_with(&pixels, 15.0, LED_MIN_VALUE).unwrap();
        assert_eq!(light_default.secondary, [0, 0, 255]);
        assert_eq!(light_near.secondary, [255, 85, 0]);
        assert_eq!(light_near.primary, light_default.primary);
        assert_eq!(service.light_colours_for(accent), light_default);
        service.set_secondary_min_hue_distance(15.0);
        assert_eq!(service.secondary_min_hue_distance(), 15.0);
        assert_eq!(service.light_colours_for(accent), light_near);
        service.set_secondary_min_hue_distance(500.0);
        assert_eq!(service.secondary_min_hue_distance(), 180.0);
        service.set_secondary_min_hue_distance(f64::NAN);
        assert_eq!(service.light_colours_for(accent), light_default);
        assert_eq!(service.computed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_minimum_value_is_adjustable_and_applies_to_picked_images() {
        let dark = [100, 20, 40];
        let pixels = image(&[([dark[0], dark[1], dark[2], 255], 1.0)]);
        let service = AccentService::new();
        assert_eq!(service.led_min_value(), LED_MIN_VALUE);
        service.stash("cover", "t", png(&pixels));
        let accent = parse_hex(&service.accent("cover", "t").unwrap()).unwrap();
        let raised = service.light_colours_for(accent);
        assert_eq!(raised, pick_light_colours_rgba(&pixels).unwrap());
        assert_ne!(raised.primary, dark);
        service.set_led_min_value(0.2);
        assert_eq!(service.led_min_value(), 0.2);
        assert_eq!(service.light_colours_for(accent).primary, dark);
        service.set_led_min_value(3.0);
        assert_eq!(service.led_min_value(), 1.0);
        assert_eq!(
            service.light_colours_for(accent),
            pick_light_colours_rgba_with(&pixels, SECONDARY_MIN_HUE_DISTANCE_DEG, 1.0).unwrap()
        );
        service.set_led_min_value(-1.0);
        assert_eq!(service.led_min_value(), 0.0);
        service.set_led_min_value(f64::INFINITY);
        assert_eq!(service.led_min_value(), LED_MIN_VALUE);
        assert_eq!(service.light_colours_for(accent), raised);
        // The minimum value never touches the interface accent or the fixed accent's colours.
        assert_eq!(hex(accent), pick_accent_rgba(&pixels).unwrap().hex());
        let fixed = [0x12, 0x10, 0x30];
        service.set_led_min_value(0.9);
        assert_eq!(
            service.light_colours_for(fixed),
            LightColours::of_accent(fixed)
        );
        assert_eq!(service.computed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn decodes_and_downscales_encoded_images() {
        let encoded = png(&image(&[([255, 255, 0, 255], 1.0)]));
        assert_eq!(
            pick_accent_from_image_bytes(&encoded).unwrap().hex(),
            "#EAEA00"
        );
        assert_eq!(pick_accent_from_image_bytes(b"not an image"), None);
    }

    #[test]
    fn service_picks_the_stashed_image_once_per_content() {
        let service = AccentService::new();
        let yellow = png(&image(&[([255, 255, 0, 255], 1.0)]));
        service.stash("cover", "track-a", yellow.clone());
        assert_eq!(
            service.accent("cover", "track-a").as_deref(),
            Some("#EAEA00")
        );
        // Asked again: from the cache.
        assert_eq!(
            service.accent("cover", "track-a").as_deref(),
            Some("#EAEA00")
        );
        // Another track with the same cover bytes: from the cache too.
        service.stash("cover", "track-b", yellow.clone());
        assert_eq!(
            service.accent("cover", "track-b").as_deref(),
            Some("#EAEA00")
        );
        // The same image as the main background: cached by content, not by slot.
        service.stash("main", "", yellow);
        assert_eq!(service.accent("main", "").as_deref(), Some("#EAEA00"));
        assert_eq!(service.computed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn service_answers_only_for_the_image_the_slot_holds() {
        let service = AccentService::new();
        let yellow = png(&image(&[([255, 255, 0, 255], 1.0)]));
        let white = png(&image(&[(WHITE, 1.0)]));
        assert_eq!(service.accent("cover", "track-a"), None);
        service.stash("cover", "track-a", yellow.clone());
        // A newer track replaced the cover: the older request gets nothing.
        service.stash("cover", "track-b", white);
        assert_eq!(service.accent("cover", "track-a"), None);
        assert_eq!(service.accent("cover", "track-b"), None);
        // The slots are separate: the cover and the main background keep their own images.
        service.stash("main", "", yellow);
        assert_eq!(service.accent("main", "").as_deref(), Some("#EAEA00"));
        assert_eq!(service.accent("cover", "track-b"), None);
        // No image.
        service.stash("main", "", Vec::new());
        assert_eq!(service.accent("main", ""), None);
    }

    #[test]
    fn cache_is_bounded() {
        let service = AccentService::new();
        for index in 0..(CACHE_CAPACITY + 10) {
            service.stash("main", "", vec![index as u8, 1, 2, 3]);
            assert_eq!(service.accent("main", ""), None);
        }
        let inner = service.inner.lock().unwrap();
        assert_eq!(inner.cache.len(), CACHE_CAPACITY);
        assert_eq!(inner.order.len(), CACHE_CAPACITY);
    }
}
