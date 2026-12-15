//! Native renderer of the Windows taskbar and floating lyrics windows (ADR 0034).
//!
//! All lyrics windows live on one dedicated UI thread (with its dispatcher queue) with one D3D11 device, one
//! Direct2D device, one DirectWrite factory and one Windows.UI.Composition compositor (one desktop window target per
//! window). Each lyric line is rasterised once (with its shadow or outline) into a cached `CompositionDrawingSurface`.
//! While a window moves, the renderer thread samples the plans (`sampling`) from its playback clock on every
//! composition frame (`DwmFlush`) and commits only values that changed by a device pixel (or 1/255 opacity); nothing
//! is rasterised per frame, and an idle renderer sleeps. The edge fade is one
//! `CompositionMaskBrush` per window over a `CompositionVisualSurface` of the content. A window is
//! re-planned only at a line change, a seek, pause/resume, a playback correction, new lyrics, a setting, or a
//! size/DPI change. The rules themselves are `player-lyrics-rules`. Needs Windows 10 1809 or later (otherwise no
//! lyrics windows are created).

pub mod pause_hide;
pub mod plan;
pub mod sampling;
pub mod shared_cache;

pub use player_lyrics_rules::{Align, Animation, TextEffect};

#[cfg(windows)]
mod karaoke_blend;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::NativeLyrics;

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    pub start_ms: f64,
    /// The line's own end time when its source gives one (SRT/ASS cue end, yrc/QRC line length, an enhanced LRC
    /// closing stamp), in the same lyrics time as `start_ms`; the continuous strip's end knot for a line without word
    /// times (ADR 0041 D10).
    pub end_ms: Option<f64>,
    pub text: String,
    pub translation: String,
    /// Word timing of the main text (ADR 0041), empty for a line-timed line; the words spell `text` (untrimmed).
    pub words: Vec<LyricWord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricWord {
    pub start_ms: f64,
    pub end_ms: f64,
    pub text: String,
}

/// The UTF-16 word ranges `(start, len)` in the trimmed text and the `(start, end)` times of the words the "none" mode
/// sweeps (`LyricLine::karaoke_words`).
pub type KaraokeWords = (Vec<(usize, usize)>, Vec<(f64, f64)>);

impl LyricLine {
    /// The UTF-16 ranges of the words in the trimmed text, when the line is word-timed and its words spell it.
    pub fn word_ranges(&self) -> Option<Vec<(usize, usize)>> {
        let words: Vec<&str> = self.words.iter().map(|w| w.text.as_str()).collect();
        player_lyrics_rules::word_utf16_ranges(&self.text, &words)
    }

    /// What the "none" mode sweeps (ADR 0041 D10): the UTF-16 ranges `(start, len)` in the trimmed text and the
    /// `(start, end)` times of the line's own words when they spell it; for a line without word times that has its own
    /// end time, one word spanning the whole trimmed text (`whole_line_word`). `None`: the line is not swept.
    pub fn karaoke_words(&self) -> Option<KaraokeWords> {
        if let Some(ranges) = self.word_ranges() {
            let times = self.words.iter().map(|w| (w.start_ms, w.end_ms)).collect();
            return Some((ranges, times));
        }
        let text = self.text.trim();
        if !self.words.is_empty() || text.is_empty() {
            return None;
        }
        let word = player_lyrics_rules::whole_line_word(self.start_ms, self.end_ms)?;
        Some((vec![(0, text.encode_utf16().count())], vec![word]))
    }
}

/// The lyrics of one track as the main window prepared them: synced lines only, Traditional Chinese already chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricsData {
    pub track_id: String,
    pub lines: Vec<LyricLine>,
    /// The lyrics' own offset (LRC `[offset:]`).
    pub offset_ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    Buffering,
    Stopped,
}

impl PlayState {
    pub fn parse(value: &str) -> Self {
        match value {
            "playing" => PlayState::Playing,
            "paused" => PlayState::Paused,
            "buffering" => PlayState::Buffering,
            _ => PlayState::Stopped,
        }
    }
    /// The lyrics show while a track is loaded (`getDisplayActiveLyricIndex`).
    pub fn shows_lyrics(self) -> bool {
        self != PlayState::Stopped
    }
}

/// A reading of the audio engine's own clock: the backend's played position `position_ms` at the instant `at` it was
/// read (the engine's measured position advanced to that instant, `PlaybackSnapshot::position_now`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioClock {
    pub position_ms: f64,
    pub at: std::time::Instant,
    pub playing: bool,
}

/// Reads the audio engine's clock (cheap; called once per playback sample, `clock::SAMPLE_INTERVAL_MS`, and after a
/// change of track, state or a manual jump).
pub type ClockSource = std::sync::Arc<dyn Fn() -> Option<AudioClock> + Send + Sync>;

/// Reads what the audio engine is doing for 「暫停時隱藏」 (`None`: no player). Called on the renderer thread when it
/// starts following the engine and at each `NativeLyrics::activity_changed` wake-up, never per frame.
pub type ActivitySource = std::sync::Arc<dyn Fn() -> Option<pause_hide::Activity> + Send + Sync>;

/// One playback sample forwarded by the main window (ADR 0028): the track, state and duration of the glide's clock.
/// 「暫停時隱藏」 does not use it (it follows the engine through [`ActivitySource`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackSample {
    pub track_id: Option<String>,
    pub state: PlayState,
    pub position_ms: f64,
    pub duration_ms: Option<f64>,
    /// The page's count of manual jumps (a seek or track change the app itself sent, `force` of the page's clock); a
    /// new value makes the renderer's clock jump too. `None`: unknown.
    pub manual_jump_id: Option<u64>,
}

/// The look of one window, from `TaskbarLyricsSettings` / `FloatingLyricsSettings`.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub align: Align,
    /// CSS px of the main line (fitted to the height).
    pub font_size_px: f64,
    pub translation_scale_percent: f64,
    /// Text colour (custom, or black/white from the taskbar theme, chosen by the caller).
    pub color: [u8; 3],
    pub effect: TextEffect,
    pub show_translation: bool,
    /// Animation "none": the shown line's opacity; "continuous": the opacity at the strip's centre (1–100).
    pub main_opacity_percent: f64,
    /// "continuous": the opacity where the edge ramp starts (10–100); no effect in "none".
    pub secondary_opacity_percent: f64,
    /// Weight of the original text (100-1000); translation rows are `translation_weight` of it.
    pub font_weight: u16,
    /// Font family (ADR 0042); `None`, or a family DirectWrite does not have, draws in the default Segoe UI.
    pub font_family: Option<String>,
    pub animation: Animation,
    /// 「暫停時隱藏」: the window fades out while playback is paused or stopped (`pause_hide`).
    pub hide_when_paused: bool,
}

impl Look {
    /// Whether `other` differs only in what needs no new rasters or plans (the 「暫停時隱藏」 switch).
    pub fn same_drawing(&self, other: &Look) -> bool {
        Look {
            hide_when_paused: other.hide_when_paused,
            ..self.clone()
        } == *other
    }
}

/// The translation (and romanization) weight: 50 lighter than the original text, never below 1.
pub fn translation_weight(font_weight: u16) -> u16 {
    font_weight.saturating_sub(50).max(1)
}

/// DirectWrite's `DWRITE_FONT_WEIGHT` accepts 1..=999, so the setting's top value 1000 is drawn as 999.
pub fn dwrite_weight(weight: u16) -> i32 {
    i32::from(weight.clamp(1, 999))
}

/// The shadow or outline colour: the opposite of the text (`getTaskbarLyricsEffectRgb`).
pub fn effect_rgb(color: [u8; 3]) -> [u8; 3] {
    let brightness = 0.299 * color[0] as f64 + 0.587 * color[1] as f64 + 0.114 * color[2] as f64;
    if brightness >= 128.0 {
        [0, 0, 0]
    } else {
        [255, 255, 255]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Click-through, over a taskbar.
    Taskbar,
    /// The floating window: draggable (move mode) or click-through with a padlock button (fixed mode).
    Floating,
}

/// Floating-window chrome: the lock state and the padlock tooltips (already translated by the main window).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Chrome {
    pub locked: bool,
    /// Tooltip while locked (「解除鎖定（可移動）」).
    pub unlock_tip: String,
    /// Tooltip while movable (「鎖定位置（滑鼠穿透）」).
    pub lock_tip: String,
}

/// What the renderer reports back (called on the renderer thread; keep it short).
pub trait Events: Send + Sync + 'static {
    /// The padlock was clicked.
    fn lock_clicked(&self, id: &str);
    /// The window moved (dragged); physical screen position of its top-left corner.
    fn moved(&self, id: &str, x: i32, y: i32);
    /// Whether the window now draws a translation line (the floating window fits its height to it).
    fn has_translation(&self, id: &str, has: bool);
    /// Something asked the window to close (WM_CLOSE, e.g. logoff): close the app the normal way.
    fn close_requested(&self, id: &str);
    /// A mouse drag of the window ended (move mode): the owner applies its placement rule to the final position.
    fn drag_ended(&self, _id: &str) {}
}

/// Floating layout constants (`FLOATING_LYRICS_LAYOUT`, floating_lyrics.rs).
pub const FLOATING_LINE_HEIGHT: f64 = 1.375;
pub const FLOATING_PANEL_LINE_HEIGHT: f64 = 1.875;
pub const FLOATING_SIDE_MARGIN_EM: f64 = 0.25;
pub const TASKBAR_LINE_HEIGHT: f64 = 1.4;
/// Taskbar lyrics: `padding: 0 4px`.
pub const TASKBAR_SIDE_PADDING_CSS: f64 = 4.0;

pub fn floating_lock_css(font_px: f64) -> f64 {
    (font_px.max(1.0) * FLOATING_LINE_HEIGHT).ceil().max(1.0)
}
pub fn floating_margin_css(font_px: f64) -> f64 {
    (font_px.max(1.0) * FLOATING_SIDE_MARGIN_EM).ceil().max(1.0)
}

/// Transparent room above (and below) a lyric area, as a share of that area's height: the window is text height x 1.5
/// and the area text height x 1.1, centred, so `(1 - 1.375 / 1.875) / 2` each side.
pub fn floating_room_share() -> f64 {
    (1.0 - FLOATING_LINE_HEIGHT / FLOATING_PANEL_LINE_HEIGHT) / 2.0
}

/// Height (CSS px) of the main row's slot in the lyric area: one line of the chosen font at text height x 1.1. The
/// first row sits in this slot whatever is drawn below it (ADR 0032).
pub fn floating_main_slot_css(font_px: f64) -> f64 {
    (font_px.max(1.0) * FLOATING_LINE_HEIGHT).ceil().max(1.0)
}

/// Transparent room above the lyric area (physical px): from the main row alone, so a translation row never moves the
/// first row. Only the room below follows the whole area (`floating_bottom_room_px`).
pub fn floating_top_room_px(font_px: f64, scale: f64) -> i32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (floating_main_slot_css(font_px) * scale * floating_room_share()).round() as i32
}

/// Transparent room below a lyric area `area_px` tall (physical px).
pub fn floating_bottom_room_px(area_px: i32) -> i32 {
    (f64::from(area_px.max(0)) * floating_room_share()).round() as i32
}

/// The lyric area's height in a window `window_h` tall whose room above is `top` (the inverse of the window height
/// `top + area + bottom_room(area)`); exact for a whole-pixel area.
pub fn floating_area_height_px(window_h: f64, top: f64) -> f64 {
    ((window_h - top) / (1.0 + floating_room_share()))
        .round()
        .max(1.0)
}

/// Top of the lock button (px from the window's top): centred on the lyric area.
pub fn floating_lock_top_px(top: i32, area_h: i32, size: i32) -> i32 {
    top + (area_h - size) / 2
}

/// `fitTaskbarLyricsFontSize`: the chosen size, shrunk so the line(s) fit the height.
pub fn fit_font_size(
    font_px: f64,
    height_px: f64,
    translation_scale_percent: f64,
    line_height: f64,
) -> f64 {
    if height_px.is_nan() || height_px <= 0.0 {
        return font_px;
    }
    let lines = line_height * (1.0 + translation_scale_percent.max(0.0) / 100.0);
    font_px.min((height_px / lines).floor()).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, end_ms: Option<f64>, words: Vec<LyricWord>) -> LyricLine {
        LyricLine {
            start_ms: 1000.0,
            end_ms,
            text: text.to_owned(),
            translation: String::new(),
            words,
        }
    }

    #[test]
    fn a_line_with_its_own_end_is_swept_as_one_word_and_word_timed_lines_are_unchanged() {
        // Start and its own end, no word times: one word over the trimmed text.
        assert_eq!(
            line(" 君の声 ", Some(3000.0), Vec::new()).karaoke_words(),
            Some((vec![(0, 3)], vec![(1000.0, 3000.0)]))
        );
        // Neither words nor an end (or an end not after the start): not swept.
        assert_eq!(line("君の声", None, Vec::new()).karaoke_words(), None);
        assert_eq!(
            line("君の声", Some(1000.0), Vec::new()).karaoke_words(),
            None
        );
        // Word-timed: its own words, whatever its end.
        let words = vec![
            LyricWord {
                start_ms: 1000.0,
                end_ms: 1500.0,
                text: "君の".into(),
            },
            LyricWord {
                start_ms: 1500.0,
                end_ms: 2000.0,
                text: "声".into(),
            },
        ];
        assert_eq!(
            line("君の声", Some(3000.0), words).karaoke_words(),
            Some((
                vec![(0, 2), (2, 1)],
                vec![(1000.0, 1500.0), (1500.0, 2000.0)]
            ))
        );
    }

    #[test]
    fn fitting_and_effect_colour_match_the_js() {
        assert_eq!(fit_font_size(20.0, 48.0, 100.0, 1.4), 17.0);
        assert_eq!(fit_font_size(20.0, 0.0, 100.0, 1.4), 20.0);
        assert_eq!(fit_font_size(50.0, 2.0, 0.0, 1.4), 1.0);
        assert_eq!(effect_rgb([0, 225, 255]), [0, 0, 0]);
        assert_eq!(effect_rgb([20, 20, 20]), [255, 255, 255]);
        assert_eq!(floating_lock_css(28.0), 39.0);
        assert_eq!(floating_margin_css(28.0), 7.0);
    }

    #[test]
    fn the_room_above_the_area_ignores_the_translation_row() {
        // Main row 20 px: slot 28, room 28 * 2/15 = 3.7 -> 4; the area with a translation row is taller.
        let top = floating_top_room_px(20.0, 1.0);
        assert_eq!(top, 4);
        let (plain, translated) = (28, 28 + 25);
        assert_eq!(
            top + plain + floating_bottom_room_px(plain),
            32 + floating_bottom_room_px(28)
        );
        assert!(
            top + translated + floating_bottom_room_px(translated)
                > top + plain + floating_bottom_room_px(plain)
        );
        // The inverse recovers the area from the window height (to the pixel).
        for area in [28, 53, 61, 99, 140] {
            let window = top + area + floating_bottom_room_px(area);
            assert_eq!(
                floating_area_height_px(f64::from(window), f64::from(top)),
                f64::from(area)
            );
        }
        assert_eq!(floating_lock_top_px(4, 28, 28), 4);
        assert_eq!(floating_lock_top_px(4, 53, 28), 16);
    }

    #[test]
    fn weights_follow_the_original_and_fit_directwrite() {
        assert_eq!(translation_weight(550), 500);
        assert_eq!(translation_weight(100), 50);
        assert_eq!(translation_weight(1000), 950);
        assert_eq!(translation_weight(1), 1);
        assert_eq!(dwrite_weight(1000), 999);
        assert_eq!(dwrite_weight(550), 550);
        assert_eq!(dwrite_weight(0), 1);
    }
}
