//! Automatic accent colour taken from the image the interface shows (ADR 0057).
//!
//! One implementation for Windows and Android: the image bytes the app already loads (the current track's cover, the
//! main background image) are handed to [`AccentService`], which picks the accent on a blocking worker and caches it
//! per image content. The pick is a hue vote over the image's coloured pixels (HSV), the saturation of the winning
//! colour kept in a range, and a perceived-lightness floor (OKLab L) so red, blue and purple do not turn dark.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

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
/// The output saturation is clamped to this range before the lightness floor.
pub const SATURATION_RANGE: (f64, f64) = (0.30, 1.00);
/// Perceived lightness floor (OKLab L) of the output colour.
pub const MIN_OKLAB_LIGHTNESS: f64 = 0.78;
/// The lightness floor lowers the saturation by this step, never below `MIN_FLOOR_SATURATION`.
pub const FLOOR_SATURATION_STEP: f64 = 0.01;
pub const MIN_FLOOR_SATURATION: f64 = 0.05;

/// The picked accent and the numbers behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentPick {
    pub rgb: [u8; 3],
    /// Hue in degrees (0..360).
    pub hue: f64,
    /// Output HSV saturation after the clamp and the lightness floor.
    pub saturation: f64,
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
    let mut saturation = (saturation_sum / weight).clamp(SATURATION_RANGE.0, SATURATION_RANGE.1);
    while saturation > MIN_FLOOR_SATURATION
        && oklab_lightness(hsv_full_value(hue, saturation)) < MIN_OKLAB_LIGHTNESS
    {
        saturation -= FLOOR_SATURATION_STEP;
    }
    Some(AccentPick {
        rgb: hsv_full_value(hue, saturation),
        hue,
        saturation,
    })
}

/// Decode encoded image bytes (JPEG, PNG, WebP, GIF, BMP), downscale to [`SAMPLE_SIZE`]² and pick the accent.
pub fn pick_accent_from_image_bytes(bytes: &[u8]) -> Option<AccentPick> {
    let image = image::load_from_memory(bytes).ok()?;
    let sample = image::imageops::thumbnail(&image, SAMPLE_SIZE, SAMPLE_SIZE);
    pick_accent_rgba(sample.as_raw())
}

/// HSV with value 1 to 8-bit sRGB (channels rounded like the approved preview).
fn hsv_full_value(hue: f64, saturation: f64) -> [u8; 3] {
    let channel = |n: f64| {
        let k = (n + hue / 60.0) % 6.0;
        let amount = k.min(4.0 - k).clamp(0.0, 1.0);
        (255.0 * (1.0 - saturation * amount)).round() as u8
    };
    [channel(5.0), channel(3.0), channel(1.0)]
}

fn srgb_to_linear(channel: f64) -> f64 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

/// OKLab L of an 8-bit sRGB colour.
pub fn oklab_lightness(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(|value| srgb_to_linear(f64::from(value) / 255.0));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s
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

    #[test]
    fn brown_hair_on_white_gives_orange() {
        // An anime-like cover: mostly white, brown hair, a little skin.
        let pick = pick_accent_rgba(&image(&[
            (WHITE, 0.55),
            ([150, 70, 45, 255], 0.30),
            ([240, 200, 180, 255], 0.15),
        ]))
        .unwrap();
        assert!((10.0..20.0).contains(&pick.hue), "hue {}", pick.hue);
        assert!(oklab_lightness(pick.rgb) >= MIN_OKLAB_LIGHTNESS);
    }

    #[test]
    fn red_is_lightened_by_the_lightness_floor() {
        let pick = pick_accent_rgba(&image(&[([255, 0, 0, 255], 1.0)])).unwrap();
        assert!(
            pick.hue.abs() < 0.5 || (pick.hue - 360.0).abs() < 0.5,
            "hue {}",
            pick.hue
        );
        assert!(
            (pick.saturation - 0.41).abs() < 0.015,
            "saturation {}",
            pick.saturation
        );
        assert!(oklab_lightness(pick.rgb) >= MIN_OKLAB_LIGHTNESS);
        assert_eq!(pick.rgb[0], 255);
    }

    #[test]
    fn blue_is_lightened_by_the_lightness_floor() {
        let pick = pick_accent_rgba(&image(&[([0, 0, 255, 255], 1.0)])).unwrap();
        assert!((pick.hue - 240.0).abs() < 0.5, "hue {}", pick.hue);
        assert!(
            (pick.saturation - 0.31).abs() < 0.015,
            "saturation {}",
            pick.saturation
        );
    }

    #[test]
    fn yellow_passes_the_lightness_floor_at_full_saturation() {
        let pick = pick_accent_rgba(&image(&[([255, 255, 0, 255], 1.0)])).unwrap();
        assert!(
            (pick.saturation - 1.0).abs() < 1e-9,
            "saturation {}",
            pick.saturation
        );
        assert_eq!(pick.hex(), "#FFFF00");
    }

    #[test]
    fn pale_colour_is_raised_to_the_minimum_saturation() {
        let pick = pick_accent_rgba(&image(&[([255, 191, 191, 255], 1.0)])).unwrap();
        assert!(
            (pick.saturation - 0.30).abs() < 1e-9,
            "saturation {}",
            pick.saturation
        );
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
        assert!((pick.hue - 120.0).abs() < 2.0, "hue {}", pick.hue);
    }

    #[test]
    fn hue_wraps_around_zero() {
        // Reds just below and above 0° vote for one peak; the mean stays near 0°, not 180°.
        let pick = pick_accent_rgba(&image(&[
            ([255, 0, 20, 255], 0.5),
            ([255, 20, 0, 255], 0.5),
        ]))
        .unwrap();
        assert!(pick.hue < 6.0 || pick.hue > 354.0, "hue {}", pick.hue);
    }

    #[test]
    fn decodes_and_downscales_encoded_images() {
        let encoded = png(&image(&[([255, 255, 0, 255], 1.0)]));
        assert_eq!(
            pick_accent_from_image_bytes(&encoded).unwrap().hex(),
            "#FFFF00"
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
            Some("#FFFF00")
        );
        // Asked again: from the cache.
        assert_eq!(
            service.accent("cover", "track-a").as_deref(),
            Some("#FFFF00")
        );
        // Another track with the same cover bytes: from the cache too.
        service.stash("cover", "track-b", yellow.clone());
        assert_eq!(
            service.accent("cover", "track-b").as_deref(),
            Some("#FFFF00")
        );
        // The same image as the main background: cached by content, not by slot.
        service.stash("main", "", yellow);
        assert_eq!(service.accent("main", "").as_deref(), Some("#FFFF00"));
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
        assert_eq!(service.accent("main", "").as_deref(), Some("#FFFF00"));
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
