//! The music lighting: one colour per LED from the smoothed spectrum, decided only by each zone's type (ADR 0061).
//!
//! - **Single** (one LED, or a zone of type single): brightness = overall loudness + bass kick.
//! - **Linear** (N LEDs, and any zone type this app does not know): the 48 log-spaced bands resampled to N LEDs, low
//!   on the first LED, high on the last; brightness = that part's level.
//! - **Matrix** (W×H with a map): each column one part of the spectrum, a bar from the bottom row up (the top lit row
//!   partly lit); only cells the map names get a colour. A matrix zone without a map is drawn as linear.
//!
//! Colour ([`ColorMode`]): the accent; the palette, from the accent (low) to the secondary colour (high); or a rainbow
//! hue from red (low) to violet (high). A single LED takes its position or hue from the spectrum's centroid. Every
//! LED keeps at least the floor glow: its own colour (the colour it has at full level) at `floor`, so the floor
//! brightens without whitening; LEDs no zone covers take the colour of the spectrum's middle. `floor` is not part of
//! the [`Palette`]: it is the one number every effect shares ([`crate::effects::EffectTuning::glow_min`]), which the
//! engine passes in. The whole result is scaled by the brightness cap and by the fade.

use crate::protocol::{Device, Zone, MATRIX_NO_LED, ZONE_TYPE_MATRIX, ZONE_TYPE_SINGLE};

/// Hue of the highest band in the rainbow mode (degrees; 0 = red).
pub const RAINBOW_HIGH_HUE: f32 = 270.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };

    pub fn from_bytes(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
        }
    }

    /// `#RRGGBB` (or `RRGGBB`).
    pub fn parse_hex(value: &str) -> Option<Self> {
        let hex = value.trim().trim_start_matches('#');
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        Some(Self::from_bytes(byte(0)?, byte(2)?, byte(4)?))
    }

    pub fn scale(self, k: f32) -> Self {
        Self {
            r: self.r * k,
            g: self.g * k,
            b: self.b * k,
        }
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// Fully saturated colour of `hue` degrees.
    pub fn hue(hue: f32) -> Self {
        let h = hue.rem_euclid(360.0) / 60.0;
        let x = 1.0 - (h % 2.0 - 1.0).abs();
        let (r, g, b) = match h as u32 {
            0 => (1.0, x, 0.0),
            1 => (x, 1.0, 0.0),
            2 => (0.0, 1.0, x),
            3 => (0.0, x, 1.0),
            4 => (x, 0.0, 1.0),
            _ => (1.0, 0.0, x),
        };
        Self { r, g, b }
    }

    /// The hue of this colour in degrees (0..360), the inverse of [`Rgb::hue`] (which makes the full colour of a
    /// hue: `Rgb::hue(h).hue_degrees()` is `h`). `None` for a grey, which has no hue.
    pub fn hue_degrees(self) -> Option<f32> {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let range = max - min;
        if range.is_nan() || range <= f32::EPSILON {
            return None;
        }
        let sector = if max == self.r {
            (self.g - self.b) / range
        } else if max == self.g {
            2.0 + (self.b - self.r) / range
        } else {
            4.0 + (self.r - self.g) / range
        };
        Some((sector * 60.0).rem_euclid(360.0))
    }

    /// The protocol's `R | G << 8 | B << 16`.
    pub fn packed(self) -> u32 {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        byte(self.r) | (byte(self.g) << 8) | (byte(self.b) << 16)
    }
}

/// The standard sRGB decoding (IEC 61966-2-1): an encoded 0..1 value to the linear light a screen gives for it.
pub fn srgb_to_linear(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// The LED colour that looks like `color` does on a screen (ADR 0066 D11). An LED gives light in proportion to its
/// value while a screen decodes the value with the sRGB curve, so a colour sent as it is looks whiter on the LED. The
/// brightest channel `m` stays (the brightness does not change); each channel's share `c / m` goes through
/// [`srgb_to_linear`], so the weaker channels drop the way the screen drops them and the hue matches the screen's.
/// Black stays black; a grey (all channels equal) and a pure primary do not change.
pub fn screen_to_led(color: Rgb) -> Rgb {
    let m = color.r.max(color.g).max(color.b).min(1.0);
    if m <= 0.0 {
        return Rgb::BLACK;
    }
    let channel = |c: f32| m * srgb_to_linear(c / m);
    Rgb {
        r: channel(color.r),
        g: channel(color.g),
        b: channel(color.b),
    }
}

/// [`screen_to_led`] for one packed colour (`R | G << 8 | B << 16`).
pub fn screen_to_led_packed(packed: u32) -> u32 {
    let byte = |shift: u32| ((packed >> shift) & 0xFF) as u8;
    screen_to_led(Rgb::from_bytes(byte(0), byte(8), byte(16))).packed()
}

/// The last step before a drawn frame is sent to a device: every LED's screen colour becomes its LED colour
/// ([`screen_to_led`]). Only for the effect frames; the colours a device had before the lighting started are its
/// own LED values and are written back as they are, never through this.
pub fn frame_to_led(colors: &mut [u32]) {
    for color in colors {
        *color = screen_to_led_packed(*color);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    /// The accent alone.
    Accent,
    /// The rainbow.
    Rainbow,
    /// The accent together with the secondary colour (色盤).
    Palette,
}

/// Everything a frame is drawn from.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub mode: ColorMode,
    pub accent: Rgb,
    /// The secondary colour that goes with the accent (the image's second hue, or the accent's complement).
    pub secondary: Rgb,
    /// Brightness cap 0..1 (亮度): the last factor on every LED, after everything else was summed and limited to full.
    pub brightness: f32,
}

impl Palette {
    /// The colour at spectrum position `x` (0 = lowest band, 1 = highest).
    pub(crate) fn color_at(&self, x: f32) -> Rgb {
        match self.mode {
            ColorMode::Accent => self.accent,
            ColorMode::Palette => self.accent.mix(self.secondary, x),
            ColorMode::Rainbow => Rgb::hue(x.clamp(0.0, 1.0) * RAINBOW_HIGH_HUE),
        }
    }

    /// One LED: the floor glow (`floor` 0..1) in its own colour, rising to that colour at `intensity`, then the cap
    /// and the fade.
    fn led(&self, x: f32, intensity: f32, floor: f32, fade: f32) -> u32 {
        let color = self.color_at(x);
        color
            .scale(floor)
            .mix(color, intensity)
            .scale(self.brightness * fade.clamp(0.0, 1.0))
            .packed()
    }
}

/// The smoothed spectrum of one frame (`crate`'s caller owns the follower).
#[derive(Clone, Copy, Debug)]
pub struct Spectrum<'a> {
    /// 0..1 per band, low to high.
    pub bands: &'a [f32],
    /// Mean of the bands.
    pub mean: f32,
    /// The bass kick.
    pub bass: f32,
}

impl Spectrum<'_> {
    /// The mean level over band positions `[from, to)` (fractions of the band count, piecewise-constant bands).
    fn average(&self, from: f32, to: f32) -> f32 {
        let n = self.bands.len();
        if n == 0 {
            return 0.0;
        }
        let a = (from.clamp(0.0, 1.0) * n as f32).min(n as f32);
        let b = (to.clamp(0.0, 1.0) * n as f32).min(n as f32);
        if b - a < 1e-6 {
            let index = (a as usize).min(n - 1);
            return self.bands[index];
        }
        let mut sum = 0.0;
        let mut index = a.floor() as usize;
        while (index as f32) < b && index < n {
            let lo = (index as f32).max(a);
            let hi = ((index + 1) as f32).min(b);
            sum += self.bands[index] * (hi - lo).max(0.0);
            index += 1;
        }
        sum / (b - a)
    }

    /// Level of part `i` of `count` equal parts of the spectrum: the average for `count <= bands`, a linear
    /// interpolation between band centres for more parts than bands.
    pub fn part(&self, i: usize, count: usize) -> f32 {
        let n = self.bands.len();
        if count == 0 || n == 0 {
            return 0.0;
        }
        if count <= n {
            return self.average(i as f32 / count as f32, (i + 1) as f32 / count as f32);
        }
        let centre = (i as f32 + 0.5) / count as f32 * n as f32 - 0.5;
        let lo = centre.floor().clamp(0.0, (n - 1) as f32) as usize;
        let hi = (lo + 1).min(n - 1);
        let t = (centre - lo as f32).clamp(0.0, 1.0);
        self.bands[lo] + (self.bands[hi] - self.bands[lo]) * t
    }

    /// 0..1 position of the spectrum's centroid (0.5 when silent).
    pub fn centroid(&self) -> f32 {
        let n = self.bands.len();
        let total: f32 = self.bands.iter().sum();
        if n < 2 || total <= 1e-6 {
            return 0.5;
        }
        let weighted: f32 = self
            .bands
            .iter()
            .enumerate()
            .map(|(i, v)| i as f32 * v)
            .sum();
        (weighted / total / (n - 1) as f32).clamp(0.0, 1.0)
    }
}

/// How a zone is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    Single,
    Linear,
    Matrix,
}

pub fn zone_kind(zone: &Zone) -> ZoneKind {
    if zone.zone_type == ZONE_TYPE_SINGLE || zone.leds_count <= 1 {
        ZoneKind::Single
    } else if zone.zone_type == ZONE_TYPE_MATRIX && zone.matrix.is_some() {
        ZoneKind::Matrix
    } else {
        ZoneKind::Linear
    }
}

fn position(i: usize, count: usize) -> f32 {
    if count <= 1 {
        0.5
    } else {
        i as f32 / (count - 1) as f32
    }
}

pub(crate) fn draw_zone(
    zone: &Zone,
    spectrum: &Spectrum<'_>,
    palette: &Palette,
    floor: f32,
    fade: f32,
    out: &mut [u32],
) {
    match zone_kind(zone) {
        ZoneKind::Single => {
            let intensity = (spectrum.mean + spectrum.bass).clamp(0.0, 1.0);
            let color = palette.led(spectrum.centroid(), intensity, floor, fade);
            out.iter_mut().for_each(|led| *led = color);
        }
        ZoneKind::Linear => {
            let count = out.len();
            for (i, led) in out.iter_mut().enumerate() {
                *led = palette.led(position(i, count), spectrum.part(i, count), floor, fade);
            }
        }
        ZoneKind::Matrix => {
            let Some(matrix) = zone.matrix.as_ref() else {
                return;
            };
            let width = matrix.width as usize;
            let height = matrix.height as usize;
            let floor_only = palette.led(0.5, 0.0, floor, fade);
            out.iter_mut().for_each(|led| *led = floor_only);
            for x in 0..width {
                let lit = spectrum.part(x, width) * height as f32;
                let at = position(x, width);
                for y in 0..height {
                    let Some(&cell) = matrix.map.get(y * width + x) else {
                        continue;
                    };
                    if cell == MATRIX_NO_LED {
                        continue;
                    }
                    let Some(led) = out.get_mut(cell as usize) else {
                        continue;
                    };
                    let from_bottom = (height - 1 - y) as f32;
                    *led = palette.led(at, (lit - from_bottom).clamp(0.0, 1.0), floor, fade);
                }
            }
        }
    }
}

/// Calls `draw` with every zone of `device` and its part of `colors` (zones one after another in their order; a
/// zone that reaches past `colors` gets what is left, later zones nothing).
pub(crate) fn for_each_zone(
    device: &Device,
    colors: &mut [u32],
    mut draw: impl FnMut(&Zone, &mut [u32]),
) {
    let mut start = 0usize;
    for zone in &device.zones {
        let len = zone.leds_count as usize;
        let end = start.saturating_add(len).min(colors.len());
        if start >= end {
            break;
        }
        draw(zone, &mut colors[start..end]);
        start = end;
    }
}

/// The spectrum drawing into `colors` (one per LED): LEDs no zone covers keep the floor glow (the middle's colour).
pub(crate) fn render_spectrum_into(
    device: &Device,
    spectrum: &Spectrum<'_>,
    palette: &Palette,
    floor: f32,
    fade: f32,
    colors: &mut [u32],
) {
    colors.fill(palette.led(0.5, 0.0, floor, fade));
    for_each_zone(device, colors, |zone, out| {
        draw_zone(zone, spectrum, palette, floor, fade, out);
    });
}

/// The 頻譜 effect: one colour per LED of `device` (its `led_count`), zones laid out one after another in their
/// order, over the floor glow `floor` (0..1). The app draws it through [`crate::effects::EffectEngine`], which
/// passes its [`crate::effects::EffectTuning::glow_min`] and draws the other effects itself.
pub fn render_device(
    device: &Device,
    spectrum: &Spectrum<'_>,
    palette: &Palette,
    floor: f32,
    fade: f32,
) -> Vec<u32> {
    let mut colors = vec![0; device.led_count];
    render_spectrum_into(device, spectrum, palette, floor, fade, &mut colors);
    colors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{parse_device, tests::keyboard_block, Matrix, ZONE_TYPE_LINEAR};

    fn palette(mode: ColorMode) -> Palette {
        Palette {
            mode,
            accent: Rgb::from_bytes(0, 0, 255),
            secondary: Rgb::from_bytes(255, 255, 0),
            brightness: 1.0,
        }
    }

    fn zone(zone_type: i32, leds: u32, matrix: Option<Matrix>) -> Zone {
        Zone {
            name: "z".into(),
            zone_type,
            leds_min: leds,
            leds_max: leds,
            leds_count: leds,
            matrix,
            flags: 0,
        }
    }

    fn device(zones: Vec<Zone>) -> Device {
        let mut device = parse_device(&keyboard_block(5), 5).unwrap();
        device.led_count = zones.iter().map(|z| z.leds_count as usize).sum();
        device.zones = zones;
        device
    }

    fn blue(color: u32) -> u32 {
        (color >> 16) & 0xFF
    }

    fn channels(packed: u32) -> [u32; 3] {
        [packed & 0xFF, (packed >> 8) & 0xFF, (packed >> 16) & 0xFF]
    }

    /// Screen colour `#RRGGBB` → the LED colour it is sent as (ADR 0066 D11).
    const LED_VECTORS: &[([u8; 3], [u8; 3])] = &[
        ([0x80, 0x5D, 0x75], [128, 62, 104]),
        ([0xFF, 0x00, 0x00], [255, 0, 0]),
        ([0x00, 0xFF, 0x00], [0, 255, 0]),
        ([0x00, 0x00, 0xFF], [0, 0, 255]),
        ([0xFF, 0xFF, 0xFF], [255, 255, 255]),
        ([0x40, 0x40, 0x40], [64, 64, 64]),
        ([0x00, 0x00, 0x00], [0, 0, 0]),
        ([0xFF, 0x80, 0x00], [255, 55, 0]),
        ([0xA9, 0xC3, 0xFE], [102, 140, 254]),
        ([0x10, 0x08, 0x02], [16, 3, 0]),
    ];

    #[test]
    fn the_srgb_curve_is_the_standard_one() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert!((srgb_to_linear(0.04045) - 0.04045 / 12.92).abs() < 1e-7);
        assert!((srgb_to_linear(0.5) - 0.214_041).abs() < 1e-5);
        // The two pieces meet at the threshold.
        let below = srgb_to_linear(0.04045);
        let above = ((0.04045f32 + 0.055) / 1.055).powf(2.4);
        assert!((below - above).abs() < 1e-5);
    }

    #[test]
    fn led_colours_follow_the_vectors() {
        for &(screen, led) in LED_VECTORS {
            let [r, g, b] = screen;
            let got = channels(screen_to_led_packed(Rgb::from_bytes(r, g, b).packed()));
            for (got, want) in got.iter().zip(led) {
                assert!(
                    got.abs_diff(u32::from(want)) <= 1,
                    "{screen:02X?}: got {got}, want {want}"
                );
            }
        }
    }

    #[test]
    fn the_brightest_channel_stays_and_the_others_only_drop_monotonically() {
        for m in [1u8, 7, 64, 128, 200, 255] {
            let mut last = 0;
            for c in 0..=m {
                for order in 0..3 {
                    let mut bytes = [c, c, c];
                    bytes[order] = m;
                    let led = channels(screen_to_led_packed(
                        Rgb::from_bytes(bytes[0], bytes[1], bytes[2]).packed(),
                    ));
                    assert_eq!(led[order], u32::from(m), "{bytes:?}");
                    for (k, &value) in led.iter().enumerate() {
                        assert!(value <= u32::from(bytes[k]), "{bytes:?} → {led:?}");
                    }
                }
                let weak = channels(screen_to_led_packed(Rgb::from_bytes(m, c, 0).packed()))[1];
                assert!(weak >= last, "m {m}, c {c}: {weak} < {last}");
                last = weak;
            }
        }
    }

    #[test]
    fn a_whole_frame_is_converted_led_by_led() {
        let screen = [
            Rgb::from_bytes(0x80, 0x5D, 0x75).packed(),
            Rgb::from_bytes(0xFF, 0xFF, 0xFF).packed(),
            0,
        ];
        let mut frame = screen;
        frame_to_led(&mut frame);
        assert_eq!(frame[0], screen_to_led_packed(screen[0]));
        assert_ne!(frame[0], screen[0]);
        assert_eq!(&frame[1..], &screen[1..]);
    }

    #[test]
    fn colours_pack_red_green_blue_low_to_high() {
        assert_eq!(Rgb::from_bytes(0x11, 0x22, 0x33).packed(), 0x0033_2211);
        assert_eq!(
            Rgb::parse_hex("#A9C3FE"),
            Some(Rgb::from_bytes(0xA9, 0xC3, 0xFE))
        );
        assert_eq!(Rgb::parse_hex("nope"), None);
        assert_eq!(Rgb::hue(0.0).packed(), 0x0000_00FF);
        assert_eq!(Rgb::hue(240.0).packed(), 0x00FF_0000);
    }

    #[test]
    fn the_hue_of_a_colour_is_the_inverse_of_the_colour_of_a_hue() {
        // Every hue comes back from its full colour (the whole wheel, the sector borders included).
        for step in 0..720 {
            let hue = step as f32 * 0.5;
            let back = Rgb::hue(hue)
                .hue_degrees()
                .expect("a full colour has a hue");
            assert!((back - hue).abs() < 1e-3, "{hue}: {back}");
        }
        // Dimmer and whiter colours keep their hue.
        for hue in [0.0f32, 37.0, 124.5, 200.0, 311.0] {
            let pale = Rgb::hue(hue).mix(
                Rgb {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                },
                0.6,
            );
            for color in [Rgb::hue(hue).scale(0.2), pale, pale.scale(0.5)] {
                let back = color.hue_degrees().expect("still a colour");
                assert!((back - hue).abs() < 1e-2, "{hue}: {back}");
            }
        }
        assert_eq!(Rgb::from_bytes(255, 0, 0).hue_degrees(), Some(0.0));
        assert_eq!(Rgb::from_bytes(0, 255, 0).hue_degrees(), Some(120.0));
        assert_eq!(Rgb::from_bytes(0, 0, 255).hue_degrees(), Some(240.0));
        assert_eq!(Rgb::from_bytes(255, 0, 255).hue_degrees(), Some(300.0));
        // A grey has no hue.
        assert_eq!(Rgb::BLACK.hue_degrees(), None);
        assert_eq!(Rgb::from_bytes(128, 128, 128).hue_degrees(), None);
        assert_eq!(Rgb::from_bytes(255, 255, 255).hue_degrees(), None);
    }

    #[test]
    fn a_linear_strip_puts_the_low_bands_first() {
        let mut bands = [0.0f32; 48];
        bands[..24].fill(1.0);
        let spectrum = Spectrum {
            bands: &bands,
            mean: 0.5,
            bass: 0.0,
        };
        let colors = render_device(
            &device(vec![zone(ZONE_TYPE_LINEAR, 4, None)]),
            &spectrum,
            &palette(ColorMode::Accent),
            0.0,
            1.0,
        );
        assert_eq!(
            colors.iter().map(|&c| blue(c)).collect::<Vec<_>>(),
            [255, 255, 0, 0]
        );
        // More LEDs than bands: still low first, no panic.
        let colors = render_device(
            &device(vec![zone(ZONE_TYPE_LINEAR, 100, None)]),
            &spectrum,
            &palette(ColorMode::Accent),
            0.0,
            1.0,
        );
        assert_eq!(blue(colors[0]), 255);
        assert_eq!(blue(colors[99]), 0);
    }

    #[test]
    fn a_single_led_follows_loudness_and_bass_and_the_fade() {
        let bands = [0.3f32; 48];
        let spectrum = Spectrum {
            bands: &bands,
            mean: 0.3,
            bass: 0.2,
        };
        let d = device(vec![zone(ZONE_TYPE_SINGLE, 1, None)]);
        assert_eq!(
            blue(render_device(&d, &spectrum, &palette(ColorMode::Accent), 0.0, 1.0)[0]),
            128
        );
        assert_eq!(
            blue(render_device(&d, &spectrum, &palette(ColorMode::Accent), 0.0, 0.5)[0]),
            64
        );
        assert_eq!(
            render_device(&d, &spectrum, &palette(ColorMode::Accent), 0.0, 0.0)[0],
            0
        );
    }

    #[test]
    fn the_floor_glow_and_the_cap_apply_to_every_led() {
        let bands = [0.0f32; 48];
        let spectrum = Spectrum {
            bands: &bands,
            mean: 0.0,
            bass: 0.0,
        };
        let d = device(vec![zone(ZONE_TYPE_LINEAR, 3, None)]);
        let mut p = palette(ColorMode::Accent);
        p.brightness = 0.5;
        let colors = render_device(&d, &spectrum, &p, 0.1, 1.0);
        assert!(colors
            .iter()
            .all(|&c| c == Rgb::from_bytes(0, 0, 255).scale(0.05).packed()));
        // In the rainbow each LED's floor is its own hue, not the accent.
        p.mode = ColorMode::Rainbow;
        let colors = render_device(&d, &spectrum, &p, 0.1, 1.0);
        for (i, &c) in colors.iter().enumerate() {
            let hue = Rgb::hue(position(i, 3) * RAINBOW_HIGH_HUE);
            assert_eq!(c, hue.scale(0.1).scale(0.5).packed());
        }
    }

    #[test]
    fn the_floor_glow_is_each_leds_own_colour() {
        // Silent with the floor at full: every LED shows the colour it has at full level (no whitening).
        let silent = [0.0f32; 48];
        let loud = [1.0f32; 48];
        let quiet = Spectrum {
            bands: &silent,
            mean: 0.0,
            bass: 0.0,
        };
        let full = Spectrum {
            bands: &loud,
            mean: 1.0,
            bass: 0.0,
        };
        let mut matrix_map: Vec<u32> = (0..12).collect();
        matrix_map[5] = MATRIX_NO_LED;
        let d = device(vec![
            zone(ZONE_TYPE_LINEAR, 8, None),
            zone(
                ZONE_TYPE_MATRIX,
                12,
                Some(Matrix {
                    height: 3,
                    width: 4,
                    map: matrix_map,
                }),
            ),
        ]);
        for mode in [ColorMode::Accent, ColorMode::Palette, ColorMode::Rainbow] {
            let p = palette(mode);
            let lit = render_device(&d, &full, &p, 0.0, 1.0);
            let floor_only = render_device(&d, &quiet, &p, 1.0, 1.0);
            // LED 13 has no cell: it keeps the middle's colour.
            for (i, (&a, &b)) in lit.iter().zip(&floor_only).enumerate() {
                if i != 13 {
                    assert_eq!(a, b, "{mode:?} LED {i}");
                }
            }
            assert_eq!(floor_only[13], p.color_at(0.5).packed(), "{mode:?}");
        }
        // A single LED keeps the colour of its centroid.
        let p = palette(ColorMode::Rainbow);
        let single = render_device(
            &device(vec![zone(ZONE_TYPE_SINGLE, 1, None)]),
            &quiet,
            &p,
            0.5,
            1.0,
        );
        assert_eq!(single[0], p.color_at(0.5).scale(0.5).packed());
    }

    #[test]
    fn a_matrix_draws_bars_from_the_bottom_only_on_mapped_cells() {
        // 2 columns x 3 rows; the top-right cell has no LED.
        let matrix = Matrix {
            height: 3,
            width: 2,
            map: vec![0, MATRIX_NO_LED, 1, 2, 3, 4],
        };
        let mut bands = [0.0f32; 48];
        bands[..24].fill(1.0); // left column full
        bands[24..].fill(0.5); // right column half: 1.5 rows
        let spectrum = Spectrum {
            bands: &bands,
            mean: 0.75,
            bass: 0.0,
        };
        let colors = render_device(
            &device(vec![zone(ZONE_TYPE_MATRIX, 5, Some(matrix))]),
            &spectrum,
            &palette(ColorMode::Accent),
            0.0,
            1.0,
        );
        let levels: Vec<u32> = colors.iter().map(|&c| blue(c)).collect();
        // LED 0 top-left, 1 middle-left, 2 middle-right, 3 bottom-left, 4 bottom-right.
        assert_eq!(levels, [255, 255, 128, 255, 255]);
    }

    #[test]
    fn palette_and_rainbow_run_from_low_to_high() {
        let bands = [1.0f32; 48];
        let spectrum = Spectrum {
            bands: &bands,
            mean: 1.0,
            bass: 0.0,
        };
        let d = device(vec![zone(ZONE_TYPE_LINEAR, 2, None)]);
        // Accent blue on the first LED, the secondary yellow on the last.
        let both = render_device(&d, &spectrum, &palette(ColorMode::Palette), 0.0, 1.0);
        assert_eq!(both, [0x00FF_0000, 0x0000_FFFF]);
        let rainbow = render_device(&d, &spectrum, &palette(ColorMode::Rainbow), 0.0, 1.0);
        assert_eq!(rainbow[0], 0x0000_00FF);
        assert_eq!(rainbow[1], Rgb::hue(RAINBOW_HIGH_HUE).packed());
        // A single LED takes the centroid: bass-heavy is red in the rainbow mode.
        let mut low = [0.0f32; 48];
        low[0] = 1.0;
        let spectrum = Spectrum {
            bands: &low,
            mean: 1.0,
            bass: 0.0,
        };
        let single = render_device(
            &device(vec![zone(ZONE_TYPE_SINGLE, 1, None)]),
            &spectrum,
            &palette(ColorMode::Rainbow),
            0.0,
            1.0,
        );
        assert_eq!(single[0], 0x0000_00FF);
    }

    #[test]
    fn zones_are_laid_out_in_order_and_short_devices_do_not_panic() {
        let bands = [1.0f32; 48];
        let spectrum = Spectrum {
            bands: &bands,
            mean: 1.0,
            bass: 0.0,
        };
        let mut d = device(vec![
            zone(ZONE_TYPE_SINGLE, 1, None),
            zone(ZONE_TYPE_LINEAR, 3, None),
        ]);
        assert_eq!(
            render_device(&d, &spectrum, &palette(ColorMode::Accent), 0.0, 1.0).len(),
            4
        );
        d.led_count = 2; // the server reports fewer LEDs than the zones claim
        assert_eq!(
            render_device(&d, &spectrum, &palette(ColorMode::Accent), 0.0, 1.0).len(),
            2
        );
    }
}
