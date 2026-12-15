//! Automatic accent colour taken from the image the interface shows (ADR 0057).
//!
//! One implementation for Windows and Android: the image bytes the app already loads (the current track's cover, the
//! main background image) are handed to [`AccentService`], which picks the accent on a blocking worker and caches it
//! per image content. The pick is a hue vote over the image's coloured pixels (HSV); the winning hue is turned into an
//! HCT hue and the accent is the most colourful sRGB colour of that hue with a tone in [`ACCENT_TONE_RANGE`].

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

/// Pick the accent from RGBA pixels (already downscaled; any size). `None` when the image has no usable colour.
pub fn pick_accent_rgba(rgba: &[u8]) -> Option<AccentPick> {
    let mut histogram = [0.0_f64; 360];
    let mut saturation_sums = [0.0_f64; 360];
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
        coloured += 1;
    }
    if total == 0 || (coloured as f64) < total as f64 * MIN_COLOURED_SHARE {
        return None;
    }

    let bin_at = |index: i32| index.rem_euclid(360) as usize;
    let mut peak = 0_usize;
    let mut peak_value = f64::NEG_INFINITY;
    for hue in 0..360_i32 {
        let mut sum = 0.0;
        for k in -SMOOTH_RADIUS..=SMOOTH_RADIUS {
            sum += histogram[bin_at(hue + k)] * f64::from(SMOOTH_RADIUS + 1 - k.abs());
        }
        if sum > peak_value {
            peak_value = sum;
            peak = hue as usize;
        }
    }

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
    // The voted colour at full value gives the HCT hue; the accent keeps that hue at the fixed tone.
    let voted = Hct::new(Argb::from(hsv_full_value(hue, saturation)));
    let accent = most_colourful_in_tone_range(voted.get_hue());
    let argb = Argb::from(accent);
    Some(AccentPick {
        rgb: [argb.red, argb.green, argb.blue],
        hue: accent.get_hue(),
        chroma: accent.get_chroma(),
    })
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
    let image = image::load_from_memory(bytes).ok()?;
    let sample = image::imageops::thumbnail(&image, SAMPLE_SIZE, SAMPLE_SIZE);
    pick_accent_rgba(sample.as_raw())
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
    cache: HashMap<u64, Option<String>>,
    order: VecDeque<u64>,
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
                return cache.get(&content).cloned().flatten();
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
                pick_accent_from_image_bytes(&bytes).map(|pick| pick.hex())
            }
        };
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let std::collections::hash_map::Entry::Vacant(slot) = inner.cache.entry(content) {
            slot.insert(picked.clone());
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
        picked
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
