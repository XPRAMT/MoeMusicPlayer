use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use player_core::{
    LibraryRoot, MediaLocator, MediaSourceKind, PlaylistId, ShuffleMode, ShufflePreference,
    SourceId,
};
use serde::{Deserialize, Serialize};

const SETTINGS_SCHEMA_VERSION: u32 = 9;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    pub background_hex: String,
    /// The fixed accent; with `accent_mode` = auto it is the fallback when no image colour is available.
    pub accent_hex: String,
    /// Where the accent comes from (ADR 0057): automatic = the visible image's colour. A missing or unknown value
    /// loads as the default.
    #[serde(default, deserialize_with = "deserialize_accent_mode")]
    pub accent_mode: AccentMode,
    /// Opacity multiplier for shared control and surface borders (0–100).
    #[serde(default = "default_border_opacity_percent")]
    pub border_opacity_percent: u8,
    /// Opacity multiplier for shared content separators (0–100).
    #[serde(default = "default_divider_opacity_percent")]
    pub divider_opacity_percent: u8,
    #[serde(default)]
    pub color_mode: ThemeColorMode,
    #[serde(default)]
    pub background_opacity_text_color: BackgroundOpacityTextColor,
    /// Main-window target clarity for automatic image opacity (0–100).
    #[serde(default = "default_main_background_clarity_percent")]
    pub main_background_clarity_percent: u8,
    /// Now Playing cover target clarity for automatic image opacity (0–100).
    #[serde(default = "default_cover_background_clarity_percent")]
    pub cover_background_clarity_percent: u8,
    #[serde(default = "default_quick_settings_opacity_percent")]
    pub quick_settings_opacity_percent: u8,
    /// Backdrop blur for the Now Playing quick-settings drawer.
    #[serde(default = "default_quick_settings_blur_px")]
    pub quick_settings_blur_px: u8,
    /// Main-window photo background blur. The image itself lives at `UserData/background`.
    #[serde(default = "default_main_background_blur_px")]
    pub main_background_blur_px: u8,
    /// Image opacity percent (0–100). UI label is 背景透明度.
    #[serde(
        default = "default_main_background_opacity_percent",
        alias = "mainBackgroundBrightnessPercent"
    )]
    pub main_background_opacity_percent: u8,
    /// Main-window background source. Legacy settings are resolved in `SettingsStore::open`.
    #[serde(default = "legacy_main_background_mode")]
    pub main_background_mode: MainBackgroundMode,
    /// Recursive image folder for slideshow mode.
    #[serde(default)]
    pub slideshow_folder: Option<StoredPath>,
    /// Slideshow interval in minutes (1–120).
    #[serde(default = "default_slideshow_interval_minutes")]
    pub slideshow_interval_minutes: u8,
    #[serde(default)]
    pub slideshow_order: SlideshowOrder,
    /// Relative-luminance Y threshold (0–100). At/above → black text; below → white text.
    #[serde(default = "default_auto_text_color_threshold_percent")]
    pub auto_text_color_threshold_percent: u8,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeColorMode {
    AutoTextColor,
    #[default]
    AutoBackgroundOpacity,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccentMode {
    Fixed,
    #[default]
    Auto,
}

pub(crate) fn deserialize_accent_mode<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<AccentMode, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default())
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundOpacityTextColor {
    #[default]
    White,
    Black,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MainBackgroundMode {
    /// Compatibility default for pre-v9 settings; open() resolves this based on the legacy image.
    #[default]
    SingleImage,
    Solid,
    Slideshow,
    AlbumCover,
    SystemWallpaper,
}

fn legacy_main_background_mode() -> MainBackgroundMode {
    MainBackgroundMode::SingleImage
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SlideshowOrder {
    #[default]
    Sequential,
    Random,
}

fn default_main_background_clarity_percent() -> u8 {
    65
}

fn default_cover_background_clarity_percent() -> u8 {
    50
}

fn default_slideshow_interval_minutes() -> u8 {
    2
}

fn default_quick_settings_opacity_percent() -> u8 {
    20
}

fn default_quick_settings_blur_px() -> u8 {
    5
}

fn default_main_background_blur_px() -> u8 {
    5
}

fn default_main_background_opacity_percent() -> u8 {
    60
}

fn default_auto_text_color_threshold_percent() -> u8 {
    50
}

fn default_border_opacity_percent() -> u8 {
    10
}

fn default_divider_opacity_percent() -> u8 {
    10
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            background_hex: "#000000".to_owned(),
            accent_hex: "#A9C3FE".to_owned(),
            accent_mode: AccentMode::default(),
            border_opacity_percent: default_border_opacity_percent(),
            divider_opacity_percent: default_divider_opacity_percent(),
            color_mode: ThemeColorMode::default(),
            background_opacity_text_color: BackgroundOpacityTextColor::default(),
            main_background_clarity_percent: default_main_background_clarity_percent(),
            cover_background_clarity_percent: default_cover_background_clarity_percent(),
            quick_settings_opacity_percent: default_quick_settings_opacity_percent(),
            quick_settings_blur_px: default_quick_settings_blur_px(),
            main_background_blur_px: default_main_background_blur_px(),
            main_background_opacity_percent: default_main_background_opacity_percent(),
            main_background_mode: MainBackgroundMode::Solid,
            slideshow_folder: None,
            slideshow_interval_minutes: default_slideshow_interval_minutes(),
            slideshow_order: SlideshowOrder::default(),
            auto_text_color_threshold_percent: default_auto_text_color_threshold_percent(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", from = "RawLyricsPreferences")]
pub struct LyricsPreferences {
    pub show_translation: bool,
    pub show_romanization: bool,
    /// Playing page: opacity of the current line (1–100).
    pub main_opacity_percent: u8,
    /// Playing page: opacity of the other lines (10–100).
    pub secondary_opacity_percent: u8,
    pub primary_font_size_px: u8,
    /// Translation and romanization size as a percent of `primary_font_size_px` (1–100).
    pub auxiliary_scale_percent: u8,
    /// Weight of the original text, 100–1000 (translation and romanization are 50 lighter).
    pub font_weight: u16,
    /// Font family of the playing page's lyrics (ADR 0042); `None`: the default font.
    pub font_family: Option<String>,
    pub line_gap_px: u8,
    pub text_effect: LyricsTextEffect,
    /// Display-only Simplified-to-Traditional conversion. Not written into lyric files.
    pub simplified_to_traditional: bool,
}

/// Wire form of [`LyricsPreferences`]: every field is optional so older files load, and
/// the former absolute `auxiliaryFontSizePx` is migrated to `auxiliaryScalePercent`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLyricsPreferences {
    show_translation: Option<bool>,
    show_romanization: Option<bool>,
    main_opacity_percent: Option<u8>,
    secondary_opacity_percent: Option<u8>,
    primary_font_size_px: Option<u8>,
    auxiliary_scale_percent: Option<u8>,
    auxiliary_font_size_px: Option<u8>,
    font_weight: Option<u16>,
    font_family: Option<serde_json::Value>,
    line_gap_px: Option<u8>,
    text_effect: Option<LyricsTextEffect>,
    simplified_to_traditional: Option<bool>,
}

/// round(auxiliary px / primary px × 100), clamped to 1–100 (18 / 20 → 90).
fn migrate_auxiliary_scale_percent(primary_px: u8, auxiliary_px: u8) -> u8 {
    let primary = f64::from(primary_px.max(1));
    let scale = (f64::from(auxiliary_px) / primary * 100.0).round();
    scale.clamp(1.0, 100.0) as u8
}

fn default_auxiliary_scale_percent() -> u8 {
    90
}

/// Lyrics font weight (the original text; translation and romanization are 50 lighter), per lyrics tab.
pub const LYRICS_FONT_WEIGHT_RANGE: (u16, u16) = (100, 1000);

pub fn default_lyrics_font_weight() -> u16 {
    500
}

/// Longest stored font family name; a longer one is treated as none.
pub const FONT_FAMILY_MAX_CHARS: usize = 256;

/// A stored font family (ADR 0042): only the family name, trimmed; empty or too long is `None`, the default font.
/// A family that is not installed is kept (each place falls back to the default font when it draws).
pub fn normalize_font_family(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty() && value.chars().count() <= FONT_FAMILY_MAX_CHARS).then(|| value.to_owned())
}

/// Anything but a usable string is the default font.
fn lenient_font_family(value: Option<&serde_json::Value>) -> Option<String> {
    normalize_font_family(value.and_then(serde_json::Value::as_str))
}

fn deserialize_font_family<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(lenient_font_family(value.as_ref()))
}

impl From<RawLyricsPreferences> for LyricsPreferences {
    fn from(raw: RawLyricsPreferences) -> Self {
        let defaults = Self::default();
        let primary_font_size_px = raw
            .primary_font_size_px
            .unwrap_or(defaults.primary_font_size_px);
        let auxiliary_scale_percent =
            match (raw.auxiliary_scale_percent, raw.auxiliary_font_size_px) {
                (Some(scale), _) => scale,
                (None, Some(px)) => migrate_auxiliary_scale_percent(primary_font_size_px, px),
                (None, None) => defaults.auxiliary_scale_percent,
            };
        Self {
            show_translation: raw.show_translation.unwrap_or(defaults.show_translation),
            show_romanization: raw.show_romanization.unwrap_or(defaults.show_romanization),
            main_opacity_percent: raw
                .main_opacity_percent
                .unwrap_or(defaults.main_opacity_percent),
            secondary_opacity_percent: raw
                .secondary_opacity_percent
                .unwrap_or(defaults.secondary_opacity_percent),
            primary_font_size_px,
            auxiliary_scale_percent,
            font_weight: raw
                .font_weight
                .unwrap_or(defaults.font_weight)
                .clamp(LYRICS_FONT_WEIGHT_RANGE.0, LYRICS_FONT_WEIGHT_RANGE.1),
            font_family: lenient_font_family(raw.font_family.as_ref()),
            line_gap_px: raw.line_gap_px.unwrap_or(defaults.line_gap_px),
            text_effect: raw.text_effect.unwrap_or(defaults.text_effect),
            simplified_to_traditional: raw
                .simplified_to_traditional
                .unwrap_or(defaults.simplified_to_traditional),
        }
    }
}

fn default_simplified_to_traditional() -> bool {
    true
}

fn default_line_gap_px() -> u8 {
    10
}

impl Default for LyricsPreferences {
    fn default() -> Self {
        Self {
            show_translation: true,
            show_romanization: false,
            main_opacity_percent: default_main_opacity_percent(),
            secondary_opacity_percent: default_secondary_opacity_percent(),
            primary_font_size_px: 20,
            auxiliary_scale_percent: default_auxiliary_scale_percent(),
            font_weight: default_lyrics_font_weight(),
            font_family: None,
            line_gap_px: default_line_gap_px(),
            text_effect: default_lyrics_text_effect(),
            simplified_to_traditional: default_simplified_to_traditional(),
        }
    }
}

impl LyricsPreferences {
    fn validate(&self) -> Result<(), SettingsError> {
        if !(1..=100).contains(&self.main_opacity_percent) {
            return Err(SettingsError::InvalidData(
                "mainOpacityPercent must be between 1 and 100".into(),
            ));
        }
        if !(1..=100).contains(&self.secondary_opacity_percent) {
            return Err(SettingsError::InvalidData(
                "secondaryOpacityPercent must be between 1 and 100".into(),
            ));
        }
        if !(1..=50).contains(&self.primary_font_size_px) {
            return Err(SettingsError::InvalidData(
                "primaryFontSizePx must be between 1 and 50".into(),
            ));
        }
        if !(1..=100).contains(&self.auxiliary_scale_percent) {
            return Err(SettingsError::InvalidData(
                "auxiliaryScalePercent must be between 1 and 100".into(),
            ));
        }
        if !(LYRICS_FONT_WEIGHT_RANGE.0..=LYRICS_FONT_WEIGHT_RANGE.1).contains(&self.font_weight) {
            return Err(SettingsError::InvalidData(
                "fontWeight must be between 100 and 1000".into(),
            ));
        }
        if self.line_gap_px > 50 {
            return Err(SettingsError::InvalidData(
                "lineGapPx must be between 0 and 50".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverCornerStyle {
    #[default]
    Rounded,
    Square,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimelineStyle {
    #[default]
    Edge,
}

impl<'de> Deserialize<'de> for TimelineStyle {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            // The line look is gone. Older line/bar/minimal values stay valid and become edge.
            "edge" | "line" | "bar" | "minimal" => Ok(Self::Edge),
            other => Err(serde::de::Error::unknown_variant(other, &["edge", "line"])),
        }
    }
}

fn default_timeline_style() -> TimelineStyle {
    TimelineStyle::Edge
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsTextEffect {
    #[default]
    Shadow,
    Stroke,
    None,
}

/// How the taskbar / floating lyrics move between lines (ADR 0032). `None`: one line at a time (the old look);
/// `Continuous`: every line joined into one strip that scrolls with playback.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsAnimation {
    #[default]
    None,
    Continuous,
}

fn default_lyrics_text_effect() -> LyricsTextEffect {
    LyricsTextEffect::Shadow
}

fn default_cover_corner_style() -> CoverCornerStyle {
    CoverCornerStyle::Rounded
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingAppearancePreferences {
    pub background_blur_px: u8,
    /// Cover backdrop image opacity percent (0–100). UI label is 封面背景透明度.
    #[serde(
        default = "default_background_opacity_percent",
        alias = "backgroundBrightnessPercent"
    )]
    pub background_opacity_percent: u8,
    #[serde(default = "default_cover_corner_style")]
    pub cover_corner_style: CoverCornerStyle,
    #[serde(default = "default_timeline_style")]
    pub timeline_style: TimelineStyle,
}

fn default_background_opacity_percent() -> u8 {
    80
}

impl Default for NowPlayingAppearancePreferences {
    fn default() -> Self {
        Self {
            background_blur_px: 10,
            background_opacity_percent: default_background_opacity_percent(),
            cover_corner_style: CoverCornerStyle::Rounded,
            timeline_style: TimelineStyle::Edge,
        }
    }
}

impl NowPlayingAppearancePreferences {
    fn validate(&self) -> Result<(), SettingsError> {
        if self.background_blur_px > 50 {
            return Err(SettingsError::InvalidData(
                "backgroundBlurPx must be between 0 and 50".into(),
            ));
        }
        if self.background_opacity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "backgroundOpacityPercent must be between 0 and 100".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackListColumnId {
    Title,
    /// Renderer label for the tag-derived `ARTIST` value.
    Artist,
    Album,
    Year,
    CreatedAt,
    /// The modified time of the file.
    ModifiedAt,
    AudioFormat,
    Duration,
    PlayCount,
    /// The library source (folder or server) of a track; hidden unless the user turns it on.
    Source,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackListColumnPreference {
    pub id: TrackListColumnId,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackListFlexibleWidths {
    pub title: u32,
    pub artist: u32,
    pub album: u32,
    /// The library "source" column; settings saved before it existed get the default.
    #[serde(default = "default_source_column_width")]
    pub source: u32,
}

fn default_source_column_width() -> u32 {
    140
}

impl Default for TrackListFlexibleWidths {
    fn default() -> Self {
        Self {
            title: 184,
            artist: 144,
            album: 257,
            source: default_source_column_width(),
        }
    }
}

impl TrackListFlexibleWidths {
    pub(crate) fn clamp(self) -> Self {
        const MIN: u32 = 80;
        const MAX: u32 = 800;
        Self {
            title: self.title.clamp(MIN, MAX),
            artist: self.artist.clamp(MIN, MAX),
            album: self.album.clamp(MIN, MAX),
            source: self.source.clamp(MIN, MAX),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LibrarySortDirection {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryListSort {
    pub field: TrackListColumnId,
    pub direction: LibrarySortDirection,
}

impl Default for LibraryListSort {
    fn default() -> Self {
        Self {
            field: TrackListColumnId::CreatedAt,
            direction: LibrarySortDirection::Asc,
        }
    }
}

/// Configurable information columns. Row index and play action are deliberately absent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackListColumnSettings {
    /// Column order is represented by array order and must contain every information column once.
    pub columns: Vec<TrackListColumnPreference>,
    #[serde(default)]
    pub widths: TrackListFlexibleWidths,
    #[serde(default)]
    pub library_sort: LibraryListSort,
    #[serde(default = "default_track_row_height_px")]
    pub row_height_px: u8,
    /// Album home cards fill the row; each card is at most this many CSS px wide.
    #[serde(default = "default_album_card_max_width_px")]
    pub album_card_max_width_px: u16,
    /// Group headings and quick-index grouping across sortable lists.
    #[serde(default = "default_grouping_enabled")]
    pub grouping_enabled: bool,
    /// How text is elided when a shared list cell is narrower than its content.
    #[serde(default = "default_track_text_overflow_mode")]
    pub text_overflow_mode: TrackTextOverflowMode,
}

/// Persisted sort selection for the artist index list.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistListSort {
    pub field: ArtistListSortField,
    pub direction: ArtistListSortDirection,
}

impl Default for ArtistListSort {
    fn default() -> Self {
        Self {
            field: ArtistListSortField::Title,
            direction: ArtistListSortDirection::Asc,
        }
    }
}

/// Persisted sort selection for the album index page.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumIndexSort {
    pub field: AlbumIndexSortField,
    pub direction: ArtistListSortDirection,
}

impl Default for AlbumIndexSort {
    fn default() -> Self {
        Self {
            field: AlbumIndexSortField::Title,
            direction: ArtistListSortDirection::Asc,
        }
    }
}

/// Persisted sort selection for tracks inside an album detail page.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDetailSort {
    pub field: AlbumDetailSortField,
    pub direction: LibrarySortDirection,
}

impl Default for AlbumDetailSort {
    fn default() -> Self {
        Self {
            field: AlbumDetailSortField::Position,
            direction: LibrarySortDirection::Asc,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AlbumDetailSortField {
    Position,
    Title,
    Artist,
    Album,
    Year,
    CreatedAt,
    ModifiedAt,
    Source,
    AudioFormat,
    Duration,
    PlayCount,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AlbumIndexSortField {
    Title,
    Duration,
    Played,
    TrackCount,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtistListSortField {
    Title,
    TrackCount,
    AlbumCount,
    /// Legacy wire name retained: `duration` means actual accumulated play time.
    Duration,
    TrackDuration,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtistListSortDirection {
    Asc,
    Desc,
}

fn default_track_row_height_px() -> u8 {
    50
}

pub(crate) const MIN_ALBUM_CARD_MAX_WIDTH_PX: u16 = 100;
pub(crate) const MAX_ALBUM_CARD_MAX_WIDTH_PX: u16 = 500;

fn default_album_card_max_width_px() -> u16 {
    200
}

pub(crate) fn clamp_album_card_max_width_px(value: u16) -> u16 {
    value.clamp(MIN_ALBUM_CARD_MAX_WIDTH_PX, MAX_ALBUM_CARD_MAX_WIDTH_PX)
}

fn default_grouping_enabled() -> bool {
    true
}

fn default_track_text_overflow_mode() -> TrackTextOverflowMode {
    TrackTextOverflowMode::Marquee
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackTextOverflowMode {
    #[default]
    Marquee,
    Middle,
    End,
}

/// Whether the "created" column (新增時間) is on by default: Android's storage records no creation time, so there it is
/// off and the modified time is on instead (the other way round on Windows).
fn default_created_column_visible() -> bool {
    !cfg!(target_os = "android")
}

fn default_modified_column_visible() -> bool {
    cfg!(target_os = "android")
}

impl Default for TrackListColumnSettings {
    fn default() -> Self {
        Self {
            columns: [
                TrackListColumnId::Title,
                TrackListColumnId::Artist,
                TrackListColumnId::Album,
                TrackListColumnId::Year,
                TrackListColumnId::CreatedAt,
                TrackListColumnId::ModifiedAt,
                TrackListColumnId::Duration,
                TrackListColumnId::AudioFormat,
                TrackListColumnId::PlayCount,
                TrackListColumnId::Source,
            ]
            .into_iter()
            .map(|id| TrackListColumnPreference {
                id,
                visible: match id {
                    TrackListColumnId::Source => false,
                    TrackListColumnId::CreatedAt => default_created_column_visible(),
                    TrackListColumnId::ModifiedAt => default_modified_column_visible(),
                    _ => true,
                },
            })
            .collect(),
            widths: TrackListFlexibleWidths::default(),
            library_sort: LibraryListSort::default(),
            row_height_px: default_track_row_height_px(),
            album_card_max_width_px: default_album_card_max_width_px(),
            grouping_enabled: default_grouping_enabled(),
            text_overflow_mode: default_track_text_overflow_mode(),
        }
    }
}

impl TrackListColumnSettings {
    /// The eight columns that existed before the source column, each exactly once.
    fn validate_core(&self) -> Result<(), SettingsError> {
        use TrackListColumnId::{
            Album, Artist, AudioFormat, CreatedAt, Duration, PlayCount, Title, Year,
        };
        const REQUIRED: [TrackListColumnId; 8] = [
            Title,
            Artist,
            Album,
            Year,
            CreatedAt,
            AudioFormat,
            Duration,
            PlayCount,
        ];
        let actual = self
            .columns
            .iter()
            .map(|column| column.id)
            .collect::<std::collections::HashSet<_>>();
        if self.columns.len() != REQUIRED.len()
            || actual.len() != REQUIRED.len()
            || REQUIRED.iter().any(|id| !actual.contains(id))
        {
            return Err(SettingsError::InvalidData(
                "track list columns are not the original eight".into(),
            ));
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), SettingsError> {
        use TrackListColumnId::{
            Album, Artist, AudioFormat, CreatedAt, Duration, ModifiedAt, PlayCount, Source, Title,
            Year,
        };

        const REQUIRED: [TrackListColumnId; 10] = [
            Title,
            Artist,
            Album,
            Year,
            CreatedAt,
            ModifiedAt,
            AudioFormat,
            Duration,
            PlayCount,
            Source,
        ];
        let actual = self
            .columns
            .iter()
            .map(|column| column.id)
            .collect::<std::collections::HashSet<_>>();
        if self.columns.len() != REQUIRED.len()
            || actual.len() != REQUIRED.len()
            || REQUIRED.iter().any(|id| !actual.contains(id))
        {
            return Err(SettingsError::InvalidData(
                "track list columns must contain title, artist, album, year, createdAt, modifiedAt, audioFormat, duration, playCount, and source exactly once".into(),
            ));
        }
        Ok(())
    }

    fn normalize(mut self) -> Self {
        self.widths = self.widths.clamp();
        self.row_height_px = self.row_height_px.clamp(30, 60);
        self.album_card_max_width_px = clamp_album_card_max_width_px(self.album_card_max_width_px);
        self
    }
}

/// Accept persisted preferences that predate the createdAt, modifiedAt or source columns. The newest columns are taken
/// out first: a file without the modified column gets it (after the created column, on by default on Android only), one
/// without the source column gets it (hidden) at the end, and the rest is repaired exactly as before.
fn repair_track_list_columns(settings: TrackListColumnSettings) -> TrackListColumnSettings {
    let find = |id: TrackListColumnId| {
        settings
            .columns
            .iter()
            .find(|column| column.id == id)
            .cloned()
    };
    let source = find(TrackListColumnId::Source).unwrap_or(TrackListColumnPreference {
        id: TrackListColumnId::Source,
        visible: false,
    });
    let modified = find(TrackListColumnId::ModifiedAt).unwrap_or(TrackListColumnPreference {
        id: TrackListColumnId::ModifiedAt,
        visible: default_modified_column_visible(),
    });
    let mut core = settings;
    core.columns.retain(|column| {
        column.id != TrackListColumnId::Source && column.id != TrackListColumnId::ModifiedAt
    });
    let mut repaired = repair_core_track_list_columns(core);
    repaired.columns.retain(|column| {
        column.id != TrackListColumnId::Source && column.id != TrackListColumnId::ModifiedAt
    });
    let after_created = repaired
        .columns
        .iter()
        .position(|column| column.id == TrackListColumnId::CreatedAt)
        .map_or(repaired.columns.len(), |index| index + 1);
    repaired.columns.insert(after_created, modified);
    repaired.columns.push(source);
    repaired.normalize()
}

/// The repair of the eight columns that existed before the source column.
fn repair_core_track_list_columns(settings: TrackListColumnSettings) -> TrackListColumnSettings {
    use TrackListColumnId::{
        Album, Artist, AudioFormat, CreatedAt, Duration, PlayCount, Title, Year,
    };

    if settings.validate_core().is_ok() {
        return settings;
    }

    const LEGACY_WITH_PLAY_COUNT: [TrackListColumnId; 7] =
        [Title, Artist, Album, Year, AudioFormat, Duration, PlayCount];
    const LEGACY_WITHOUT_PLAY_COUNT: [TrackListColumnId; 6] =
        [Title, Artist, Album, Year, AudioFormat, Duration];
    let ids: Vec<_> = settings.columns.iter().map(|column| column.id).collect();
    let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
    let matches_legacy = (ids.len() == LEGACY_WITH_PLAY_COUNT.len()
        && unique.len() == LEGACY_WITH_PLAY_COUNT.len()
        && LEGACY_WITH_PLAY_COUNT.iter().all(|id| unique.contains(id)))
        || (ids.len() == LEGACY_WITHOUT_PLAY_COUNT.len()
            && unique.len() == LEGACY_WITHOUT_PLAY_COUNT.len()
            && LEGACY_WITHOUT_PLAY_COUNT
                .iter()
                .all(|id| unique.contains(id)));
    if matches_legacy && !unique.contains(&CreatedAt) {
        let mut columns = settings.columns;
        // Preserve the user's existing column order and visibility while introducing
        // the new field at its documented default position.
        let insertion = columns
            .iter()
            .position(|column| column.id == AudioFormat)
            .unwrap_or(columns.len());
        columns.insert(
            insertion,
            TrackListColumnPreference {
                id: CreatedAt,
                visible: true,
            },
        );
        if !unique.contains(&PlayCount) {
            columns.push(TrackListColumnPreference {
                id: PlayCount,
                visible: true,
            });
        }
        return TrackListColumnSettings {
            columns,
            widths: settings.widths.clamp(),
            library_sort: settings.library_sort,
            row_height_px: settings.row_height_px.clamp(30, 60),
            album_card_max_width_px: clamp_album_card_max_width_px(
                settings.album_card_max_width_px,
            ),
            grouping_enabled: settings.grouping_enabled,
            text_overflow_mode: settings.text_overflow_mode,
        };
    }

    TrackListColumnSettings::default()
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NowPlayingLayout {
    A,
    B,
}

/// How Windows playback converts tracks whose sample rate differs from the
/// output. Both modes use WASAPI shared mode; neither is bit-perfect.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ResamplingMode {
    /// Open the stream at the track's rate; the Windows audio engine converts.
    WindowsBuiltin,
    /// Keep the mix rate and convert in-app with the FFT resampler.
    #[default]
    HighQuality,
}

/// Which online lyric sources the search queries (Settings → lyrics → search). Every source is on by default; the
/// AMLL word-timed upgrade only runs when both `qqmusic` and `amllQrc` are on (it needs QQ hits).
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsSearchSettings {
    /// Master switch ("online search"): off means no request at all; the four flags below keep their saved values.
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub netease: bool,
    #[serde(default = "default_true")]
    pub qqmusic: bool,
    #[serde(default = "default_true")]
    pub hanser_lyrics: bool,
    #[serde(default = "default_true")]
    pub amll_qrc: bool,
}

fn default_true() -> bool {
    true
}

impl Default for LyricsSearchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            netease: true,
            qqmusic: true,
            hanser_lyrics: true,
            amll_qrc: true,
        }
    }
}

impl LyricsSearchSettings {
    /// No source would be asked at all (master switch off, or every source off).
    pub fn none_enabled(&self) -> bool {
        !self.enabled || !(self.netease || self.qqmusic || self.hanser_lyrics)
    }

    /// The AMLL upgrade is asked only for QQ hits, so it needs QQ on as well.
    pub fn amll_enabled(&self) -> bool {
        self.enabled && self.qqmusic && self.amll_qrc
    }
}

/// Missing, malformed or non-boolean values fall back to "on", flag by flag.
fn lenient_lyrics_search(value: Option<serde_json::Value>) -> LyricsSearchSettings {
    let object = value.as_ref().and_then(serde_json::Value::as_object);
    let flag = |name: &str| {
        object
            .and_then(|object| object.get(name))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    };
    LyricsSearchSettings {
        enabled: flag("enabled"),
        netease: flag("netease"),
        qqmusic: flag("qqmusic"),
        hanser_lyrics: flag("hanserLyrics"),
        amll_qrc: flag("amllQrc"),
    }
}

/// The one switch of the local lyrics (Settings → lyrics → search → local). Like the online switches it governs only the
/// AUTOMATIC lookup (a track starts, `lyrics_get_track`); a manual action (the candidate list, a search or retry in the
/// picker, picking a local row) always reads every kind. Embedded lyrics are always read (cheap), so the only switch is
/// the sidecar file beside the audio file (`.lrc`, `.qrc`, `.ass`, `.srt`). On by default.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsLocalSearchSettings {
    #[serde(default = "default_true")]
    pub sidecar: bool,
}

impl Default for LyricsLocalSearchSettings {
    fn default() -> Self {
        Self { sidecar: true }
    }
}

impl LyricsLocalSearchSettings {
    /// What an automatic lookup may read now: the embedded lyrics always, the sidecar when its switch is on.
    pub fn kinds(&self) -> player_core::LocalLyricsKinds {
        player_core::LocalLyricsKinds {
            embedded: true,
            sidecar: self.sidecar,
        }
    }
}

/// A missing, malformed or non-boolean `sidecar` falls back to "on". Fields of earlier shapes (`enabled`, `embedded`) are
/// ignored and are gone from the file at the next save.
fn lenient_lyrics_local_search(value: Option<serde_json::Value>) -> LyricsLocalSearchSettings {
    LyricsLocalSearchSettings {
        sidecar: value
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .and_then(|object| object.get("sidecar"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
    }
}

/// An unknown or malformed stored value falls back to the default instead of
/// rejecting the whole settings file.
/// Now Playing cover size remembered across restarts. Only a **shrunk** cover is remembered (0.5 to 1, 1 = original
/// size): an enlarged cover, and any pan, is not saved, so the next start begins at the original size. Within a run the
/// zoom (enlarged or shrunk) stays until the user double-clicks the cover.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverZoomSettings {
    pub scale: f32,
}

impl CoverZoomSettings {
    pub const SCALE_RANGE: (f32, f32) = (0.5, 1.0);

    /// A scale above 1 (an enlarged cover) or a non-finite one is not remembered: it becomes 1.
    pub fn normalized(self) -> Self {
        let scale = if self.scale.is_finite() {
            self.scale.clamp(Self::SCALE_RANGE.0, Self::SCALE_RANGE.1)
        } else {
            1.0
        };
        Self { scale }
    }
}

impl Default for CoverZoomSettings {
    fn default() -> Self {
        Self { scale: 1.0 }
    }
}

/// Missing or malformed values (and the pan fields an earlier build wrote) are ignored.
fn lenient_cover_zoom(value: Option<serde_json::Value>) -> CoverZoomSettings {
    let defaults = CoverZoomSettings::default();
    let scale = value
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .and_then(|object| object.get("scale"))
        .and_then(serde_json::Value::as_f64)
        .map_or(defaults.scale, |scale| scale as f32);
    CoverZoomSettings { scale }.normalized()
}

/// The drawing style of the Now Playing visual effect. `ribbons` is not offered while it is redesigned: its drawing
/// code stays, but a stored `ribbons` reads as `ring` ([`VisualizerStyle::shown`]).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerStyle {
    Ribbons,
    Particles,
    #[default]
    Ring,
    /// Community MilkDrop presets drawn by Butterchurn (ADR 0058).
    Milkdrop,
    /// One or two horizontal waveforms along the window (ADR 0059).
    Waveform,
}

impl VisualizerStyle {
    /// The style as it is used: the hidden `ribbons` is read as `ring`, so nobody is left on a style that has no entry.
    pub fn shown(self) -> Self {
        match self {
            Self::Ribbons => Self::Ring,
            style => style,
        }
    }
}

/// Where the peaks of one waveform line point (in the horizontal picture; vertical: up = right). The fill always lies
/// on the other side of the line.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerWaveSingleDirection {
    #[default]
    Up,
    Down,
}

/// Where the peaks of two waveform lines point: away from their centre or toward it. The fill always lies on the
/// other side of each line (outward: between the lines; inward: from each window edge to its line).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerWavePairDirection {
    #[default]
    Outward,
    Inward,
}

/// Which window axis the waveform's frequency axis runs along: `horizontal` puts the bands from left to right with the
/// peaks pointing up; `vertical` puts them from top to bottom with the peaks pointing right (the horizontal picture
/// turned 90 degrees clockwise).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerWaveOrientation {
    #[default]
    Horizontal,
    Vertical,
}

/// The shape drawn through the 48 band values: a smooth curve or 48 steps without gaps. A stored shape that is not
/// one of these (the removed `"bars"` included) reads as the default curve.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerWaveShape {
    #[default]
    Curve,
    Steps,
}

/// How the `milkdrop` style picks its preset: it cycles through the installed presets, or stays on one.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerPresetMode {
    #[default]
    Cycle,
    Fixed,
}

/// How the particles spread: away from the cover centre, toward it, or all in one direction (`angleDeg`).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerSpreadMode {
    #[default]
    Outward,
    Inward,
    Linear,
}

/// Settings of the ribbons style. Every style stores only the settings it uses (the table in ADR 0056).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerRibbons {
    pub speed_percent: u8,
    pub opacity_percent: u8,
    pub smoothing_percent: u8,
}

/// Settings of the particles style; `angle_deg` is used only in the `linear` spread mode.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerParticles {
    pub speed_percent: u8,
    pub opacity_percent: u8,
    pub smoothing_percent: u8,
    pub spread_mode: VisualizerSpreadMode,
    /// Direction in the `linear` spread mode, degrees counter-clockwise from the right (0-360).
    pub angle_deg: u16,
}

/// Settings of the ring style. The ring measures each band against its own running mean, which cancels a
/// sensitivity gain, so it has none.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerRing {
    pub speed_percent: u8,
    pub opacity_percent: u8,
    pub smoothing_percent: u8,
}

/// Settings of the milkdrop style (ADR 0058). It reads the waveform, not the bands, so it has no speed, sensitivity or
/// smoothing. Which presets exist is data on disk (the `milkdrop-presets` folder), not a setting; `fixed_preset` names
/// the one chosen in the `fixed` mode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerMilkdrop {
    pub opacity_percent: u8,
    pub preset_mode: VisualizerPresetMode,
    /// The preset used in the `fixed` mode (a name from the installed presets); `None` = none chosen.
    pub fixed_preset: Option<String>,
    /// Seconds a preset is shown in the `cycle` mode before the next one blends in.
    pub cycle_seconds: u16,
    /// Seconds a blend between two presets takes (0 = cut).
    pub blend_seconds: u8,
}

/// Settings of the waveform style (ADR 0059). `height_percent` is the height of the curve at a full-scale band as a
/// share of the window height. The centre is a share of the window height measured from the waveform's base, the side
/// opposite its peaks (only the page turns it into a drawing position), and each line count keeps its own (owner's
/// decision): `position_percent` for one line (up: 0 = bottom edge; down: 0 = top edge), `pair_position_percent` for
/// two outward lines (0 = bottom edge); two inward lines use neither. `lane_count` 1 draws the left/right mix on the
/// centre; 2 draws the left channel above the centre and the right channel below it, `gap_percent` (share of the
/// window height) apart. `fill` false draws thin lines; a fill is always dense at its far boundary and fades toward
/// the line (owner's decision: the former `fillStyle` choice is gone, a stored `fillStyle` is ignored and not written
/// again).
/// `single_direction` (one line) and `pair_direction` (two lines) choose where the peaks point; both are kept when the
/// line count changes, and the fill always lies on the side opposite the peaks. `frequency_scale` shows the frequency labels (Hz, on the band
/// scale of the drawing) along the bottom of the window (vertical: the left edge). `orientation` turns the picture
/// (vertical: bottom / top become left / right, a peak up / down points right / left); `flip` puts
/// the low bands at the right (vertical: the bottom) instead of the left (the top). `shape` is the shape drawn
/// through the bands; `glow_percent` scales the thin line's glow (0..=100, default 50 by the owner's decision; 100 = the original look, used only without a fill).
/// The thin line's thickness is fixed (a stored `lineWidthPercent` from an older file is ignored and not written
/// again). The colour is always the flowing gradient from the text colour to the accent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerWaveform {
    pub height_percent: u8,
    pub speed_percent: u8,
    pub opacity_percent: u8,
    pub smoothing_percent: u8,
    pub lane_count: u8,
    pub fill: bool,
    pub single_direction: VisualizerWaveSingleDirection,
    pub pair_direction: VisualizerWavePairDirection,
    pub position_percent: u8,
    pub pair_position_percent: u8,
    pub gap_percent: u8,
    pub frequency_scale: bool,
    pub orientation: VisualizerWaveOrientation,
    pub flip: bool,
    pub shape: VisualizerWaveShape,
    pub glow_percent: u8,
}

/// The real-time visual effect of the Now Playing page (ADR 0056), drawn over the whole window behind every control.
/// Every style keeps its own settings; `enabled` and `style` are global. The page keeps the same defaults
/// (`tests/fixtures/visualizer-settings-defaults.json` holds both copies' values).
/// A file written before the per-style split (the settings at the top level of `visualizer`) is read once: each
/// style takes the values it uses, and the next save writes only the new shape. Fields that are no longer used
/// (`widthMode`, `widthPercent` of the removed side zones) are ignored when loading.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VisualizerSettings {
    pub enabled: bool,
    pub style: VisualizerStyle,
    pub ribbons: VisualizerRibbons,
    pub particles: VisualizerParticles,
    pub ring: VisualizerRing,
    pub milkdrop: VisualizerMilkdrop,
    pub waveform: VisualizerWaveform,
}

impl VisualizerSettings {
    /// Height of the waveform style's curve at a full-scale band, as a share of the window height.
    pub const HEIGHT_PERCENT_RANGE: (u8, u8) = (1, 100);
    /// The waveform centre (one line: `position_percent`; two outward lines: `pair_position_percent`), as a share of
    /// the window height.
    pub const POSITION_PERCENT_RANGE: (u8, u8) = (0, 100);
    /// The distance between the rest lines of two waveform lanes, as a share of the window height.
    pub const GAP_PERCENT_RANGE: (u8, u8) = (0, 100);
    /// How many waveform lanes are drawn.
    pub const LANE_COUNT_RANGE: (u8, u8) = (1, 2);
    /// Strength of the glow around the waveform's thin line (100 = the original glow, 0 = none).
    pub const GLOW_PERCENT_RANGE: (u8, u8) = (0, 100);
    /// Speed of the motion (100 = the approved preview).
    pub const SPEED_PERCENT_RANGE: (u8, u8) = (10, 200);
    pub const OPACITY_PERCENT_RANGE: (u8, u8) = (1, 100);
    /// How slowly the drawn levels follow the bands (0 = no smoothing).
    pub const SMOOTHING_PERCENT_RANGE: (u8, u8) = (0, 100);
    pub const ANGLE_DEG_RANGE: (u16, u16) = (0, 360);
    /// Seconds a milkdrop preset is shown in the `cycle` mode.
    pub const CYCLE_SECONDS_RANGE: (u16, u16) = (5, 600);
    /// Seconds a milkdrop blend takes.
    pub const BLEND_SECONDS_RANGE: (u8, u8) = (0, 10);
    /// Longest `fixedPreset` (characters); a longer or empty value means none.
    pub const FIXED_PRESET_MAX_CHARS: usize = 200;

    /// A `fixedPreset` as stored: empty or too long means none.
    fn normalized_preset(name: Option<String>) -> Option<String> {
        name.filter(|name| !name.is_empty() && name.chars().count() <= Self::FIXED_PRESET_MAX_CHARS)
    }

    pub fn normalized(self) -> Self {
        let within = |value: u8, (low, high): (u8, u8)| value.clamp(low, high);
        let speed = |value| within(value, Self::SPEED_PERCENT_RANGE);
        let opacity = |value| within(value, Self::OPACITY_PERCENT_RANGE);
        let smoothing = |value| within(value, Self::SMOOTHING_PERCENT_RANGE);
        Self {
            ribbons: VisualizerRibbons {
                speed_percent: speed(self.ribbons.speed_percent),
                opacity_percent: opacity(self.ribbons.opacity_percent),
                smoothing_percent: smoothing(self.ribbons.smoothing_percent),
            },
            particles: VisualizerParticles {
                speed_percent: speed(self.particles.speed_percent),
                opacity_percent: opacity(self.particles.opacity_percent),
                smoothing_percent: smoothing(self.particles.smoothing_percent),
                angle_deg: self
                    .particles
                    .angle_deg
                    .clamp(Self::ANGLE_DEG_RANGE.0, Self::ANGLE_DEG_RANGE.1),
                ..self.particles
            },
            ring: VisualizerRing {
                speed_percent: speed(self.ring.speed_percent),
                opacity_percent: opacity(self.ring.opacity_percent),
                smoothing_percent: smoothing(self.ring.smoothing_percent),
            },
            milkdrop: VisualizerMilkdrop {
                opacity_percent: opacity(self.milkdrop.opacity_percent),
                preset_mode: self.milkdrop.preset_mode,
                fixed_preset: Self::normalized_preset(self.milkdrop.fixed_preset),
                cycle_seconds: self
                    .milkdrop
                    .cycle_seconds
                    .clamp(Self::CYCLE_SECONDS_RANGE.0, Self::CYCLE_SECONDS_RANGE.1),
                blend_seconds: within(self.milkdrop.blend_seconds, Self::BLEND_SECONDS_RANGE),
            },
            waveform: VisualizerWaveform {
                height_percent: within(self.waveform.height_percent, Self::HEIGHT_PERCENT_RANGE),
                speed_percent: speed(self.waveform.speed_percent),
                opacity_percent: opacity(self.waveform.opacity_percent),
                smoothing_percent: smoothing(self.waveform.smoothing_percent),
                lane_count: within(self.waveform.lane_count, Self::LANE_COUNT_RANGE),
                position_percent: within(
                    self.waveform.position_percent,
                    Self::POSITION_PERCENT_RANGE,
                ),
                pair_position_percent: within(
                    self.waveform.pair_position_percent,
                    Self::POSITION_PERCENT_RANGE,
                ),
                gap_percent: within(self.waveform.gap_percent, Self::GAP_PERCENT_RANGE),
                glow_percent: within(self.waveform.glow_percent, Self::GLOW_PERCENT_RANGE),
                ..self.waveform
            },
            style: self.style.shown(),
            ..self
        }
    }
}

impl Default for VisualizerRibbons {
    fn default() -> Self {
        Self {
            speed_percent: 100,
            opacity_percent: 85,
            smoothing_percent: 60,
        }
    }
}

impl Default for VisualizerParticles {
    fn default() -> Self {
        Self {
            speed_percent: 100,
            opacity_percent: 85,
            smoothing_percent: 60,
            spread_mode: VisualizerSpreadMode::Outward,
            angle_deg: 90,
        }
    }
}

impl Default for VisualizerRing {
    fn default() -> Self {
        Self {
            speed_percent: 100,
            opacity_percent: 85,
            smoothing_percent: 60,
        }
    }
}

impl Default for VisualizerMilkdrop {
    fn default() -> Self {
        Self {
            opacity_percent: 100,
            preset_mode: VisualizerPresetMode::Cycle,
            fixed_preset: None,
            cycle_seconds: 30,
            blend_seconds: 3,
        }
    }
}

/// The rest lines of the two lanes in a file written before the centre and the gap (the old defaults).
const LEGACY_WAVE_LANE_POSITIONS: [u8; 2] = [75, 25];

impl Default for VisualizerWaveform {
    fn default() -> Self {
        Self {
            height_percent: 18,
            speed_percent: 100,
            opacity_percent: 85,
            smoothing_percent: 60,
            lane_count: 1,
            fill: true,
            single_direction: VisualizerWaveSingleDirection::Up,
            pair_direction: VisualizerWavePairDirection::Outward,
            position_percent: 0,
            pair_position_percent: 50,
            gap_percent: 50,
            frequency_scale: false,
            orientation: VisualizerWaveOrientation::Horizontal,
            flip: false,
            shape: VisualizerWaveShape::Curve,
            glow_percent: 50,
        }
    }
}

impl Default for VisualizerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            style: VisualizerStyle::Ring,
            ribbons: VisualizerRibbons::default(),
            particles: VisualizerParticles::default(),
            ring: VisualizerRing::default(),
            milkdrop: VisualizerMilkdrop::default(),
            waveform: VisualizerWaveform::default(),
        }
    }
}

type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Field by field: a missing or malformed value takes its default, a number out of range is clamped. A style's value
/// comes from its own object; when that has none, from the old top-level key of the same setting (the file written
/// before the per-style split), so an old file seeds every style once (`particleDirection` became `spreadMode`,
/// `particleAngleDeg` became `angleDeg`). The removed sound sensitivity (`sensitivityPercent`, older
/// `intensityPercent`) is ignored when loading and not written again: the effect is always at 100 % (no gain).
pub fn lenient_visualizer(value: Option<&serde_json::Value>) -> VisualizerSettings {
    let defaults = VisualizerSettings::default();
    let root = value.and_then(serde_json::Value::as_object);
    let global = |name: &str| root.and_then(|object| object.get(name));
    let style_object = |name: &str| global(name).and_then(serde_json::Value::as_object);
    // The value of `name` in the style's object, else the old top-level `legacy` key.
    fn find<'a>(
        style: Option<&'a JsonObject>,
        root: Option<&'a JsonObject>,
        name: &str,
        legacy: &str,
    ) -> Option<&'a serde_json::Value> {
        style
            .and_then(|object| object.get(name))
            .or_else(|| root.and_then(|object| object.get(legacy)))
    }
    let number = |style: Option<&JsonObject>, name: &str, legacy: &str| {
        find(style, root, name, legacy)
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .map(f64::round)
    };
    let percent = |style: Option<&JsonObject>, name: &str, legacy: &str, default: u8| {
        number(style, name, legacy).map_or(default, |value| value.clamp(0.0, 255.0) as u8)
    };
    fn choice<T: serde::de::DeserializeOwned>(value: Option<&serde_json::Value>) -> Option<T> {
        value.and_then(|value| serde_json::from_value(value.clone()).ok())
    }
    let (ribbons, particles, ring) = (
        style_object("ribbons"),
        style_object("particles"),
        style_object("ring"),
    );
    let milkdrop = style_object("milkdrop");
    // The milkdrop style is newer than the per-style split: its values only come from its own object.
    let milkdrop_value = |name: &str| milkdrop.and_then(|object| object.get(name));
    let milkdrop_number = |name: &str, low: f64, high: f64| {
        milkdrop_value(name)
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .map(|value| value.round().clamp(low, high))
    };
    let d_milkdrop = defaults.milkdrop.clone();
    // The waveform style is newer than the per-style split: its values only come from its own object.
    let waveform = style_object("waveform");
    let waveform_number = |name: &str, default: u8| {
        waveform
            .and_then(|object| object.get(name))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .map_or(default, |value| value.round().clamp(0.0, 255.0) as u8)
    };
    let d_waveform = defaults.waveform;
    // Only a whole number counts (clamped to 1 or 2); anything else takes the default.
    let lane_count = waveform
        .and_then(|object| object.get("laneCount"))
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite() && value.fract() == 0.0)
        .map_or(d_waveform.lane_count, |value| {
            value.clamp(
                f64::from(VisualizerSettings::LANE_COUNT_RANGE.0),
                f64::from(VisualizerSettings::LANE_COUNT_RANGE.1),
            ) as u8
        });
    // The two centres (one line: `positionPercent`; two lines: `pairPositionPercent`) and the gap. A file written
    // before them stored a rest line per lane (`lanes[i].positionPercent`) and is read once like the page does
    // (`normalizeWaveCenterAndGap`): the gap is the distance between the two lines; the centre is lane 1's number with
    // one lane and the midpoint of the two lines (rounded) with two lanes, and it goes to the centre of the line count
    // the file stored (the other centre is its default). A missing or malformed old lane takes that lane's old default.
    // A present `positionPercent` / `pairPositionPercent` / `gapPercent` wins over the old lanes (malformed: the
    // default); the next save drops `lanes`. A file with only `positionPercent` keeps it as the one-line centre as it
    // is, and two lines take the default.
    let percent_in = |value: Option<&serde_json::Value>, (low, high): (u8, u8), default: u8| {
        value
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .map_or(default, |value| {
                value.round().clamp(f64::from(low), f64::from(high)) as u8
            })
    };
    let old_lanes = waveform
        .and_then(|object| object.get("lanes"))
        .and_then(serde_json::Value::as_array);
    let old_lane = |lanes: &[serde_json::Value], index: usize| {
        percent_in(
            lanes
                .get(index)
                .and_then(serde_json::Value::as_object)
                .and_then(|object| object.get("positionPercent")),
            VisualizerSettings::POSITION_PERCENT_RANGE,
            LEGACY_WAVE_LANE_POSITIONS[index],
        )
    };
    let old_layout = old_lanes.map(|lanes| {
        let (first, second) = (old_lane(lanes, 0), old_lane(lanes, 1));
        let center = if lane_count == 2 {
            ((f64::from(first) + f64::from(second)) / 2.0).round() as u8
        } else {
            first
        };
        (center, first.abs_diff(second))
    });
    let old_gap = old_layout.map_or(d_waveform.gap_percent, |(_, gap)| gap);
    // The old centre of the line count the file stored (`pair`: two lines), if any.
    let old_center = |pair: bool| {
        old_layout
            .filter(|_| (lane_count == 2) == pair)
            .map(|(center, _)| center)
    };
    let waveform_field = |name: &str| waveform.and_then(|object| object.get(name));
    let center = |name: &str, pair: bool, default: u8| {
        waveform_field(name).map_or(old_center(pair).unwrap_or(default), |value| {
            percent_in(
                Some(value),
                VisualizerSettings::POSITION_PERCENT_RANGE,
                default,
            )
        })
    };
    let position_percent = center("positionPercent", false, d_waveform.position_percent);
    let pair_position_percent = center(
        "pairPositionPercent",
        true,
        d_waveform.pair_position_percent,
    );
    let gap_percent = waveform_field("gapPercent").map_or(old_gap, |value| {
        percent_in(
            Some(value),
            VisualizerSettings::GAP_PERCENT_RANGE,
            d_waveform.gap_percent,
        )
    });
    let (d_ribbons, d_particles, d_ring) = (defaults.ribbons, defaults.particles, defaults.ring);
    VisualizerSettings {
        enabled: global("enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.enabled),
        style: choice(global("style")).unwrap_or(defaults.style),
        ribbons: VisualizerRibbons {
            speed_percent: percent(
                ribbons,
                "speedPercent",
                "speedPercent",
                d_ribbons.speed_percent,
            ),
            opacity_percent: percent(
                ribbons,
                "opacityPercent",
                "opacityPercent",
                d_ribbons.opacity_percent,
            ),
            smoothing_percent: percent(
                ribbons,
                "smoothingPercent",
                "smoothingPercent",
                d_ribbons.smoothing_percent,
            ),
        },
        particles: VisualizerParticles {
            speed_percent: percent(
                particles,
                "speedPercent",
                "speedPercent",
                d_particles.speed_percent,
            ),
            opacity_percent: percent(
                particles,
                "opacityPercent",
                "opacityPercent",
                d_particles.opacity_percent,
            ),
            smoothing_percent: percent(
                particles,
                "smoothingPercent",
                "smoothingPercent",
                d_particles.smoothing_percent,
            ),
            spread_mode: choice(find(particles, root, "spreadMode", "particleDirection"))
                .unwrap_or(d_particles.spread_mode),
            angle_deg: number(particles, "angleDeg", "particleAngleDeg")
                .map_or(d_particles.angle_deg, |value| {
                    value.clamp(0.0, f64::from(u16::MAX)) as u16
                }),
        },
        ring: VisualizerRing {
            speed_percent: percent(ring, "speedPercent", "speedPercent", d_ring.speed_percent),
            opacity_percent: percent(
                ring,
                "opacityPercent",
                "opacityPercent",
                d_ring.opacity_percent,
            ),
            smoothing_percent: percent(
                ring,
                "smoothingPercent",
                "smoothingPercent",
                d_ring.smoothing_percent,
            ),
        },
        milkdrop: VisualizerMilkdrop {
            opacity_percent: milkdrop_number("opacityPercent", 0.0, 255.0)
                .map_or(d_milkdrop.opacity_percent, |value| value as u8),
            preset_mode: choice(milkdrop_value("presetMode")).unwrap_or(d_milkdrop.preset_mode),
            fixed_preset: match milkdrop_value("fixedPreset") {
                Some(serde_json::Value::String(name)) => {
                    VisualizerSettings::normalized_preset(Some(name.clone()))
                }
                _ => d_milkdrop.fixed_preset,
            },
            cycle_seconds: milkdrop_number("cycleSeconds", 0.0, f64::from(u16::MAX))
                .map_or(d_milkdrop.cycle_seconds, |value| value as u16),
            blend_seconds: milkdrop_number("blendSeconds", 0.0, 255.0)
                .map_or(d_milkdrop.blend_seconds, |value| value as u8),
        },
        waveform: VisualizerWaveform {
            height_percent: waveform_number("heightPercent", d_waveform.height_percent),
            speed_percent: waveform_number("speedPercent", d_waveform.speed_percent),
            opacity_percent: waveform_number("opacityPercent", d_waveform.opacity_percent),
            smoothing_percent: waveform_number("smoothingPercent", d_waveform.smoothing_percent),
            lane_count,
            fill: waveform
                .and_then(|object| object.get("fill"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(d_waveform.fill),
            single_direction: choice(waveform.and_then(|object| object.get("singleDirection")))
                .unwrap_or(d_waveform.single_direction),
            pair_direction: choice(waveform.and_then(|object| object.get("pairDirection")))
                .unwrap_or(d_waveform.pair_direction),
            position_percent,
            pair_position_percent,
            gap_percent,
            frequency_scale: waveform
                .and_then(|object| object.get("frequencyScale"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(d_waveform.frequency_scale),
            orientation: choice(waveform.and_then(|object| object.get("orientation")))
                .unwrap_or(d_waveform.orientation),
            flip: waveform
                .and_then(|object| object.get("flip"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(d_waveform.flip),
            shape: choice(waveform.and_then(|object| object.get("shape")))
                .unwrap_or(d_waveform.shape),
            glow_percent: waveform_number("glowPercent", d_waveform.glow_percent),
        },
    }
    .normalized()
}

fn deserialize_visualizer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<VisualizerSettings, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(lenient_visualizer(value.as_ref()))
}

/// Which lighting effect is drawn (ADR 0066 D1): the performance (the default), colour flowing along the strip, a
/// wave from the centre on every beat, comets fired by the bass, or the band spectrum of ADR 0061. The settings page
/// offers only the performance and the spectrum (the owner's decision); a stored `flow`, `pulse` or `comet` stays
/// valid and is drawn as that effect.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenRgbEffectKind {
    Performance,
    Flow,
    Pulse,
    Comet,
    Spectrum,
}

/// How the OpenRGB lighting colours the LEDs (ADR 0066 D4): the palette (the accent the page really uses, automatic
/// accent included, and its secondary colour) or a rainbow whose hue drifts with time. `gradient` (ADR 0061, replaced
/// by the palette) and `accent` (the accent alone, removed from the settings by the owner's decision) are read as
/// `palette` and saved as `palette` from then on.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenRgbColorMode {
    #[serde(alias = "gradient", alias = "accent")]
    Palette,
    Rainbow,
}

/// The lighting's own look and response (not the page effect's): the effect and its colours, how strongly beats show
/// and how fast colour moves, the brightness cap, smoothing (the page's follower with this value), and which parts
/// (聲部) of the performance are drawn: its drums, voice glow and shimmer, each on by default (a file without them
/// reads them as on; the flowing base is always drawn). There is no sound sensitivity (removed, the owner's
/// decision): the lighting reacts at 100 % (`OPENRGB_SENSITIVITY_PERCENT` in openrgb.rs). Nor a floor glow setting
/// (removed, the owner's decision): the dimmest brightness is one fixed number for every effect
/// (`EffectTuning::glow_min` in `player-openrgb`). A stored `sensitivityPercent` or `floorPercent` is ignored and
/// not written back.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenRgbEffect {
    pub kind: OpenRgbEffectKind,
    pub color_mode: OpenRgbColorMode,
    pub rhythm_percent: u8,
    pub flow_speed_percent: u8,
    pub brightness_percent: u8,
    pub smoothing_percent: u8,
    /// 表演 › 聲部 › 鼓: the kick and snare highlights.
    pub performance_drums: bool,
    /// 表演 › 聲部 › 人聲: the voice glow.
    pub performance_voice: bool,
    /// 表演 › 聲部 › 高音閃爍: the twinkles and sparkles of the highs.
    pub performance_shimmer: bool,
}

impl OpenRgbEffect {
    pub const BRIGHTNESS_PERCENT_RANGE: (u8, u8) = (1, 100);
    pub const SMOOTHING_PERCENT_RANGE: (u8, u8) = VisualizerSettings::SMOOTHING_PERCENT_RANGE;
    pub const RHYTHM_PERCENT_RANGE: (u8, u8) = (0, 100);
    pub const FLOW_SPEED_PERCENT_RANGE: (u8, u8) = (0, 100);
    // Provisional defaults (ADR 0066 D5): the owner fixes them after seeing the real lights. The performance is the
    // default effect (the owner's decision).
    pub const DEFAULT_KIND: OpenRgbEffectKind = OpenRgbEffectKind::Performance;
    pub const DEFAULT_COLOR_MODE: OpenRgbColorMode = OpenRgbColorMode::Palette;
    pub const DEFAULT_RHYTHM_PERCENT: u8 = 70;
    pub const DEFAULT_FLOW_SPEED_PERCENT: u8 = 50;
    /// Every part of the performance (drums, voice, shimmer) is on by default.
    pub const DEFAULT_PERFORMANCE_PART: bool = true;

    pub fn normalized(self) -> Self {
        let within = |value: u8, (low, high): (u8, u8)| value.clamp(low, high);
        Self {
            kind: self.kind,
            color_mode: self.color_mode,
            rhythm_percent: within(self.rhythm_percent, Self::RHYTHM_PERCENT_RANGE),
            flow_speed_percent: within(self.flow_speed_percent, Self::FLOW_SPEED_PERCENT_RANGE),
            brightness_percent: within(self.brightness_percent, Self::BRIGHTNESS_PERCENT_RANGE),
            smoothing_percent: within(self.smoothing_percent, Self::SMOOTHING_PERCENT_RANGE),
            ..self
        }
    }
}

impl Default for OpenRgbEffect {
    /// Smoothing starts at the visual effect's default.
    fn default() -> Self {
        let visualizer = VisualizerParticles::default();
        Self {
            kind: Self::DEFAULT_KIND,
            color_mode: Self::DEFAULT_COLOR_MODE,
            rhythm_percent: Self::DEFAULT_RHYTHM_PERCENT,
            flow_speed_percent: Self::DEFAULT_FLOW_SPEED_PERCENT,
            brightness_percent: 100,
            smoothing_percent: visualizer.smoothing_percent,
            performance_drums: Self::DEFAULT_PERFORMANCE_PART,
            performance_voice: Self::DEFAULT_PERFORMANCE_PART,
            performance_shimmer: Self::DEFAULT_PERFORMANCE_PART,
        }
    }
}

/// One device's choices, keyed by the device's name and location (OpenRGB's index changes after a rescan): its check
/// box and whether moving effects run from its last LED to its first (ADR 0066 D5; an entry without it is not
/// reversed).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbDeviceChoice {
    pub name: String,
    pub location: String,
    pub enabled: bool,
    #[serde(default)]
    pub reversed: bool,
}

/// OpenRGB music lighting (ADR 0061). A device that is not in `devices` is checked.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OpenRgbSettings {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub devices: Vec<OpenRgbDeviceChoice>,
    pub effect: OpenRgbEffect,
}

impl OpenRgbSettings {
    pub const DEFAULT_HOST: &'static str = "127.0.0.1";
    pub const DEFAULT_PORT: u16 = 6742;
    /// Longest host name kept (a DNS name is at most 253 characters).
    pub const HOST_MAX_CHARS: usize = 253;
    /// Most device entries kept.
    pub const DEVICES_MAX: usize = 256;

    /// Whether the device `name` at `location` is checked (a new device is).
    pub fn device_enabled(&self, name: &str, location: &str) -> bool {
        self.devices
            .iter()
            .find(|choice| choice.name == name && choice.location == location)
            .is_none_or(|choice| choice.enabled)
    }

    /// Whether the device `name` at `location` runs its moving effects backwards (a new device does not).
    pub fn device_reversed(&self, name: &str, location: &str) -> bool {
        self.devices
            .iter()
            .any(|choice| choice.name == name && choice.location == location && choice.reversed)
    }
}

impl Default for OpenRgbSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            host: Self::DEFAULT_HOST.to_owned(),
            port: Self::DEFAULT_PORT,
            devices: Vec::new(),
            effect: OpenRgbEffect::default(),
        }
    }
}

/// The `openrgb` value of a settings file or of the settings command: missing or malformed fields take their
/// defaults, numbers are clamped, malformed device entries are dropped (the first entry of a name and location wins).
pub fn lenient_openrgb(value: Option<&serde_json::Value>) -> OpenRgbSettings {
    let defaults = OpenRgbSettings::default();
    let root = value.and_then(serde_json::Value::as_object);
    let field = |object: Option<&JsonObject>, name: &str| object.and_then(|o| o.get(name)).cloned();
    let number = |object: Option<&JsonObject>, name: &str| {
        field(object, name)
            .and_then(|value| value.as_f64())
            .filter(|value| value.is_finite())
            .map(f64::round)
    };
    let percent = |object: Option<&JsonObject>, name: &str, default: u8| {
        number(object, name).map_or(default, |value| value.clamp(0.0, 255.0) as u8)
    };
    let flag = |object: Option<&JsonObject>, name: &str, default: bool| {
        field(object, name)
            .and_then(|value| value.as_bool())
            .unwrap_or(default)
    };
    let host = field(root, "host")
        .and_then(|value| value.as_str().map(|host| host.trim().to_owned()))
        .filter(|host| {
            !host.is_empty()
                && host.chars().count() <= OpenRgbSettings::HOST_MAX_CHARS
                && !host.chars().any(|c| c.is_whitespace() || c.is_control())
        })
        .unwrap_or_else(|| defaults.host.clone());
    let port = number(root, "port")
        .filter(|port| (1.0..=65535.0).contains(port))
        .map_or(defaults.port, |port| port as u16);
    let mut devices: Vec<OpenRgbDeviceChoice> = Vec::new();
    if let Some(serde_json::Value::Array(list)) = field(root, "devices") {
        for entry in list {
            let Ok(choice) = serde_json::from_value::<OpenRgbDeviceChoice>(entry) else {
                continue;
            };
            if devices.len() >= OpenRgbSettings::DEVICES_MAX
                || devices
                    .iter()
                    .any(|seen| seen.name == choice.name && seen.location == choice.location)
            {
                continue;
            }
            devices.push(choice);
        }
    }
    let effect_value = field(root, "effect");
    let effect = effect_value.as_ref().and_then(serde_json::Value::as_object);
    let d = defaults.effect;
    OpenRgbSettings {
        enabled: field(root, "enabled")
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.enabled),
        host,
        port,
        devices,
        effect: OpenRgbEffect {
            kind: field(effect, "kind")
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or(d.kind),
            color_mode: field(effect, "colorMode")
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or(d.color_mode),
            rhythm_percent: percent(effect, "rhythmPercent", d.rhythm_percent),
            flow_speed_percent: percent(effect, "flowSpeedPercent", d.flow_speed_percent),
            brightness_percent: percent(effect, "brightnessPercent", d.brightness_percent),
            smoothing_percent: percent(effect, "smoothingPercent", d.smoothing_percent),
            performance_drums: flag(effect, "performanceDrums", d.performance_drums),
            performance_voice: flag(effect, "performanceVoice", d.performance_voice),
            performance_shimmer: flag(effect, "performanceShimmer", d.performance_shimmer),
        }
        .normalized(),
    }
}

fn deserialize_openrgb<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<OpenRgbSettings, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(lenient_openrgb(value.as_ref()))
}

/// Choices made inside panels and dialogs that the user sees again next time (moved here from the page's
/// localStorage): the spectrogram options and A/B compare view (ADR 0013), the cover edit options of the song details
/// panel, the dragged width of the artist column and the last tab of Settings -> lyrics. `None` means never chosen
/// (the page then uses its defaults, and an old localStorage value is carried over once). Every value is normalized
/// with the same rules as the page (`spectrogram-settings.js`, `spectrogram-compare.js`, `cover-edit-options.js`,
/// `ArtistIndex.svelte`, `normalizeLyricsSettingsTab`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPreferences {
    pub spectrogram: Option<SpectrogramPreferences>,
    pub spectrogram_compare: Option<SpectrogramComparePreferences>,
    pub cover_edit: Option<CoverEditPreferences>,
    pub artist_index_title_width_px: Option<u16>,
    pub lyrics_settings_tab: Option<String>,
    /// The last sub-tab of Settings -> 播放 (`appearance`, `shuffle`, `effects` or `rgb`).
    pub now_playing_settings_tab: Option<String>,
    /// The last sub-tab of Settings -> 輸出 (`sound` or `rgb`).
    pub output_settings_tab: Option<String>,
}

/// Which channel the spectrogram shows: `mix`, `separate`, or `channel` with its index.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrogramChannel {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrogramPreferences {
    pub fft_size: u32,
    pub window: String,
    pub colormap: String,
    pub channel: SpectrogramChannel,
    /// -200 to -1 dB; the ceiling is always 0 dB.
    pub db_floor: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrogramComparePreferences {
    pub mode: String,
    /// 0 to 1.
    pub opacity_b: f64,
    pub difference: bool,
    /// 0 to 1.
    pub wipe: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverEditPreferences {
    /// 1 to 100.
    pub jpeg_quality: u8,
    pub auto_resize: bool,
    /// 64 to 10000.
    pub short_edge_px: u16,
}

pub const SPECTROGRAM_FFT_SIZES: [u32; 5] = [1024, 2048, 4096, 8192, 16384];
pub const SPECTROGRAM_WINDOWS: [&str; 5] = [
    "hann",
    "hamming",
    "blackman",
    "blackmanHarris",
    "rectangular",
];
pub const SPECTROGRAM_COLORMAPS: [&str; 6] =
    ["spek", "fire", "magma", "inferno", "viridis", "grayscale"];
pub const SPECTROGRAM_COMPARE_MODES: [&str; 5] = ["single", "sideH", "sideV", "overlay", "wipe"];
pub const LYRICS_SETTINGS_TABS: [&str; 4] = ["search", "general", "taskbar", "floating"];
pub const NOW_PLAYING_SETTINGS_TABS: [&str; 4] = ["appearance", "shuffle", "effects", "rgb"];
/// The sub-tabs of Settings -> 輸出 (`sound`: the output devices; `rgb`: OpenRGB, ADR 0061).
pub const OUTPUT_SETTINGS_TABS: [&str; 2] = ["sound", "rgb"];
pub const ARTIST_INDEX_TITLE_WIDTH_RANGE: (u16, u16) = (120, 1200);

fn finite_number(value: Option<&serde_json::Value>) -> Option<f64> {
    value
        .and_then(serde_json::Value::as_f64)
        .filter(|number| number.is_finite())
}

fn listed(value: Option<&serde_json::Value>, choices: &[&str], fallback: &str) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|text| choices.contains(text))
        .unwrap_or(fallback)
        .to_owned()
}

fn normalize_spectrogram(value: &serde_json::Value) -> Option<SpectrogramPreferences> {
    let object = value.as_object()?;
    let fft_size = object
        .get("fftSize")
        .and_then(serde_json::Value::as_u64)
        .and_then(|size| u32::try_from(size).ok())
        .filter(|size| SPECTROGRAM_FFT_SIZES.contains(size))
        .unwrap_or(4096);
    let channel_object = object.get("channel").and_then(serde_json::Value::as_object);
    let channel_mode = channel_object
        .and_then(|channel| channel.get("mode"))
        .and_then(serde_json::Value::as_str);
    let channel_index = channel_object
        .and_then(|channel| channel.get("index"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|index| u32::try_from(index).ok());
    let channel = match (channel_mode, channel_index) {
        (Some("separate"), _) => SpectrogramChannel {
            mode: "separate".to_owned(),
            index: None,
        },
        (Some("channel"), Some(index)) => SpectrogramChannel {
            mode: "channel".to_owned(),
            index: Some(index),
        },
        (Some("mix"), _) => SpectrogramChannel {
            mode: "mix".to_owned(),
            index: None,
        },
        _ => SpectrogramChannel {
            mode: "channel".to_owned(),
            index: Some(0),
        },
    };
    Some(SpectrogramPreferences {
        fft_size,
        window: listed(object.get("window"), &SPECTROGRAM_WINDOWS, "hann"),
        colormap: listed(object.get("colormap"), &SPECTROGRAM_COLORMAPS, "spek"),
        channel,
        db_floor: finite_number(object.get("dbFloor")).map_or(-120.0, |db| db.clamp(-200.0, -1.0)),
    })
}

fn normalize_spectrogram_compare(
    value: &serde_json::Value,
) -> Option<SpectrogramComparePreferences> {
    let object = value.as_object()?;
    let unit =
        |key: &str| finite_number(object.get(key)).map_or(0.5, |number| number.clamp(0.0, 1.0));
    Some(SpectrogramComparePreferences {
        mode: listed(object.get("mode"), &SPECTROGRAM_COMPARE_MODES, "single"),
        opacity_b: unit("opacityB"),
        difference: object
            .get("difference")
            .and_then(serde_json::Value::as_bool)
            == Some(true),
        wipe: unit("wipe"),
    })
}

fn normalize_cover_edit(value: &serde_json::Value) -> Option<CoverEditPreferences> {
    let object = value.as_object()?;
    Some(CoverEditPreferences {
        jpeg_quality: finite_number(object.get("jpegQuality"))
            .map_or(100, |quality| quality.round().clamp(1.0, 100.0) as u8),
        auto_resize: object
            .get("autoResize")
            .and_then(serde_json::Value::as_bool)
            == Some(true),
        short_edge_px: finite_number(object.get("shortEdgePx"))
            .map_or(2160, |edge| edge.round().clamp(64.0, 10000.0) as u16),
    })
}

fn normalize_artist_title_width(value: &serde_json::Value) -> Option<u16> {
    let (min, max) = ARTIST_INDEX_TITLE_WIDTH_RANGE;
    finite_number(Some(value))
        .filter(|width| *width > 0.0)
        .map(|width| width.round().clamp(f64::from(min), f64::from(max)) as u16)
}

fn normalize_lyrics_settings_tab(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .filter(|tab| LYRICS_SETTINGS_TABS.contains(tab))
        .map(str::to_owned)
}

fn normalize_now_playing_settings_tab(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .filter(|tab| NOW_PLAYING_SETTINGS_TABS.contains(tab))
        .map(str::to_owned)
}

fn normalize_output_settings_tab(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .filter(|tab| OUTPUT_SETTINGS_TABS.contains(tab))
        .map(str::to_owned)
}

/// Shuffle preference and randomness (ADR 0005). Unknown preference keys fall back to `less`,
/// a missing or malformed percent to 20, and the percent is clamped to 1..=100.
pub fn lenient_shuffle_mode(value: Option<serde_json::Value>) -> ShuffleMode {
    let Some(serde_json::Value::Object(object)) = value else {
        return ShuffleMode::default();
    };
    let preference = object
        .get("preference")
        .and_then(serde_json::Value::as_str)
        .and_then(ShufflePreference::from_key)
        .unwrap_or_default();
    let percent = object
        .get("randomnessPercent")
        .and_then(serde_json::Value::as_f64)
        .filter(|percent| percent.is_finite())
        .map_or(ShuffleMode::default().randomness_percent, |percent| {
            percent.round().clamp(0.0, 255.0) as u8
        });
    ShuffleMode::new(preference, percent)
}

/// Reads the stored object leniently: a missing or malformed key is `None` (never chosen).
pub fn lenient_ui_preferences(value: Option<serde_json::Value>) -> UiPreferences {
    let Some(serde_json::Value::Object(object)) = value else {
        return UiPreferences::default();
    };
    UiPreferences {
        spectrogram: object.get("spectrogram").and_then(normalize_spectrogram),
        spectrogram_compare: object
            .get("spectrogramCompare")
            .and_then(normalize_spectrogram_compare),
        cover_edit: object.get("coverEdit").and_then(normalize_cover_edit),
        artist_index_title_width_px: object
            .get("artistIndexTitleWidthPx")
            .and_then(normalize_artist_title_width),
        lyrics_settings_tab: object
            .get("lyricsSettingsTab")
            .and_then(normalize_lyrics_settings_tab),
        now_playing_settings_tab: object
            .get("nowPlayingSettingsTab")
            .and_then(normalize_now_playing_settings_tab),
        output_settings_tab: object
            .get("outputSettingsTab")
            .and_then(normalize_output_settings_tab),
    }
}

/// A change from the page: only the keys it carries change (`null` forgets the value); each is normalized.
pub fn apply_ui_preferences_patch(
    current: &UiPreferences,
    patch: &serde_json::Value,
) -> UiPreferences {
    let mut merged = match serde_json::to_value(current) {
        Ok(serde_json::Value::Object(object)) => object,
        _ => serde_json::Map::new(),
    };
    if let Some(changes) = patch.as_object() {
        for (key, value) in changes {
            merged.insert(key.clone(), value.clone());
        }
    }
    lenient_ui_preferences(Some(serde_json::Value::Object(merged)))
}
/// The main pages the app can restore at the next start (ADR 0053). The same list lives in
/// `src/lib/start-page.js` (`START_PAGE_VIEWS`); `tests/start-page.test.mjs` checks they match.
pub const LAST_PAGE_VIEWS: [&str; 8] = [
    "library",
    "artists",
    "artist-detail",
    "albums",
    "album-detail",
    "playlists",
    "queue",
    "settings",
];
/// The settings tabs that can be restored (stable ids; same list as `START_PAGE_SETTINGS_SECTIONS`).
pub const LAST_PAGE_SETTINGS_SECTIONS: [&str; 8] = [
    "appearance",
    "track-columns",
    "now-playing",
    "lyrics",
    "playback",
    "shortcuts",
    "sources",
    "about",
];
const LAST_PAGE_KEY_MAX_CHARS: usize = 1024;

/// The page the app was on when it last ran, restored at the next start: the main page, the open playlist, album
/// or artist detail (by identity key), the settings tab, and whether the Now Playing page was open. Never the
/// scroll position, the search text or a dialog.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastPageSettings {
    pub view: String,
    pub playlist_id: Option<String>,
    pub settings_section: Option<String>,
    pub artist_key: Option<String>,
    pub album_key: Option<String>,
    pub now_playing: bool,
}

impl Default for LastPageSettings {
    fn default() -> Self {
        Self {
            view: "library".to_owned(),
            playlist_id: None,
            settings_section: None,
            artist_key: None,
            album_key: None,
            now_playing: false,
        }
    }
}

fn last_page_key(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty() && text.chars().count() <= LAST_PAGE_KEY_MAX_CHARS)
}

impl LastPageSettings {
    /// Keeps only what the chosen view needs; an unknown view, or a view whose target is missing, becomes the
    /// default start page (the library).
    pub fn normalized(self) -> Self {
        if !LAST_PAGE_VIEWS.contains(&self.view.as_str()) {
            return Self::default();
        }
        let mut page = Self {
            view: self.view,
            now_playing: self.now_playing,
            ..Self::default()
        };
        match page.view.as_str() {
            "playlists" => page.playlist_id = last_page_key(self.playlist_id),
            "artist-detail" => page.artist_key = last_page_key(self.artist_key),
            "album-detail" => page.album_key = last_page_key(self.album_key),
            "settings" => {
                page.settings_section = self
                    .settings_section
                    .filter(|id| LAST_PAGE_SETTINGS_SECTIONS.contains(&id.as_str()));
            }
            _ => {}
        }
        let missing_target = (page.view == "playlists" && page.playlist_id.is_none())
            || (page.view == "artist-detail" && page.artist_key.is_none())
            || (page.view == "album-detail" && page.album_key.is_none());
        if missing_target {
            return Self::default();
        }
        page
    }
}

/// Missing or malformed values (or fields from another version) are ignored; a damaged value is the library.
fn lenient_last_page(value: Option<serde_json::Value>) -> LastPageSettings {
    let Some(object) = value.as_ref().and_then(serde_json::Value::as_object) else {
        return LastPageSettings::default();
    };
    let text = |name: &str| {
        object
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    LastPageSettings {
        view: text("view").unwrap_or_default(),
        playlist_id: text("playlistId"),
        settings_section: text("settingsSection"),
        artist_key: text("artistKey"),
        album_key: text("albumKey"),
        now_playing: object
            .get("nowPlaying")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
    .normalized()
}

/// Where the text sits inside that stretch.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskbarLyricsAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// Which taskbars show lyrics (ADR 0031).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskbarLyricsDisplayMode {
    /// Every monitor's taskbar.
    #[default]
    All,
    /// Only the taskbar on the monitor the main player window is on; follows the window.
    PlayerMonitor,
    /// The monitors in `customMonitors`.
    Custom,
}

/// Interface language (ADR 0019): follow the system, or a fixed language.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum UiLanguage {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "ja")]
    Ja,
    #[serde(rename = "en")]
    En,
}

/// An unknown or malformed value falls back to following the system.
fn lenient_language(value: Option<serde_json::Value>) -> UiLanguage {
    value
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

/// Lyrics drawn on the free part of the Windows taskbar (ADR 0018). Stored everywhere so the file stays portable.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskbarLyricsSettings {
    pub enabled: bool,
    pub align: TaskbarLyricsAlign,
    /// CSS px of the main line.
    pub font_size_px: u8,
    /// Size of the translation line as a percentage of the main line (100 = the same size).
    pub translation_scale_percent: u8,
    /// False: black or white by the taskbar's own light/dark theme.
    pub use_custom_color: bool,
    /// `#rrggbb`.
    pub custom_color: String,
    /// A second, smaller line with the translation when the lyrics have one.
    pub show_translation: bool,
    /// Shadow, outline or nothing, the same choices as the lyrics on the Now Playing page. The effect colour is the
    /// opposite of the text colour (black behind light text, white behind dark text). Default none: the text as it was.
    #[serde(default = "default_taskbar_lyrics_text_effect")]
    pub text_effect: LyricsTextEffect,
    /// Which taskbars show lyrics (ADR 0031). Older files without it show them on every taskbar.
    #[serde(default)]
    pub display_mode: TaskbarLyricsDisplayMode,
    /// Stable monitor ids (`DisplayMonitor::id`) chosen in `Custom` mode; kept while a monitor is unplugged.
    #[serde(default)]
    pub custom_monitors: Vec<String>,
    /// Main opacity, 1–100: the shown line in animation "none", the centre of the strip in "continuous" (ADR 0041
    /// D10). Files without it use the default; the former `opacityPercent` is ignored.
    #[serde(default = "default_main_opacity_percent")]
    pub main_opacity_percent: u8,
    /// Secondary opacity, 10–100: where the strip's edge ramp starts in "continuous"; no effect in "none".
    #[serde(default = "default_secondary_opacity_percent")]
    pub secondary_opacity_percent: u8,
    /// Weight of the original text, 100–1000; translation rows are 50 lighter. Files without it use 500.
    #[serde(default = "default_lyrics_font_weight")]
    pub font_weight: u16,
    /// Font family (ADR 0042); `None`: the default font. Saved apart per lyrics tab.
    #[serde(default, deserialize_with = "deserialize_font_family")]
    pub font_family: Option<String>,
    /// Line animation; older files without it keep the one-line-at-a-time look.
    #[serde(default)]
    pub animation: LyricsAnimation,
    /// 「暫停時隱藏」: the windows fade out while playback is paused or stopped and back in when it plays (track
    /// changes, buffering and seeking never hide them). Files without it have it on.
    #[serde(default = "default_hide_when_paused")]
    pub hide_when_paused: bool,
}

/// 「暫停時隱藏」 is on unless the user turned it off (taskbar and floating lyrics, each saved apart).
pub fn default_hide_when_paused() -> bool {
    true
}

fn default_main_opacity_percent() -> u8 {
    100
}

fn default_secondary_opacity_percent() -> u8 {
    50
}

fn default_floating_lyrics_width_px() -> u16 {
    FloatingLyricsSettings::DEFAULT_WIDTH_PX
}

impl TaskbarLyricsSettings {
    pub const MAX_CUSTOM_MONITORS: usize = 32;
    pub const FONT_SIZE_RANGE_PX: (u8, u8) = (1, 50);
    pub const DEFAULT_FONT_SIZE_PX: u8 = 20;
    pub const TRANSLATION_SCALE_RANGE_PERCENT: (u8, u8) = (1, 100);
    pub const DEFAULT_TRANSLATION_SCALE_PERCENT: u8 = 100;
    pub const DEFAULT_CUSTOM_COLOR: &'static str = "#00e1ff";
    pub const MAIN_OPACITY_RANGE_PERCENT: (u8, u8) = (1, 100);
    pub const SECONDARY_OPACITY_RANGE_PERCENT: (u8, u8) = (1, 100);

    pub fn normalized(mut self) -> Self {
        self.font_size_px = self
            .font_size_px
            .clamp(Self::FONT_SIZE_RANGE_PX.0, Self::FONT_SIZE_RANGE_PX.1);
        self.main_opacity_percent = self.main_opacity_percent.clamp(
            Self::MAIN_OPACITY_RANGE_PERCENT.0,
            Self::MAIN_OPACITY_RANGE_PERCENT.1,
        );
        self.secondary_opacity_percent = self.secondary_opacity_percent.clamp(
            Self::SECONDARY_OPACITY_RANGE_PERCENT.0,
            Self::SECONDARY_OPACITY_RANGE_PERCENT.1,
        );
        self.font_weight = self
            .font_weight
            .clamp(LYRICS_FONT_WEIGHT_RANGE.0, LYRICS_FONT_WEIGHT_RANGE.1);
        self.font_family = normalize_font_family(self.font_family.as_deref());
        self.translation_scale_percent = self.translation_scale_percent.clamp(
            Self::TRANSLATION_SCALE_RANGE_PERCENT.0,
            Self::TRANSLATION_SCALE_RANGE_PERCENT.1,
        );
        if !is_hex_color(&self.custom_color) {
            self.custom_color = Self::DEFAULT_CUSTOM_COLOR.to_owned();
        }
        self.custom_color.make_ascii_lowercase();
        let mut monitors: Vec<String> = Vec::with_capacity(self.custom_monitors.len());
        for id in std::mem::take(&mut self.custom_monitors) {
            let id = id.trim().to_owned();
            if !id.is_empty() && id.len() <= 512 && !monitors.contains(&id) {
                monitors.push(id);
            }
        }
        monitors.truncate(Self::MAX_CUSTOM_MONITORS);
        self.custom_monitors = monitors;
        self
    }
}

impl Default for TaskbarLyricsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            align: TaskbarLyricsAlign::default(),
            font_size_px: Self::DEFAULT_FONT_SIZE_PX,
            translation_scale_percent: Self::DEFAULT_TRANSLATION_SCALE_PERCENT,
            use_custom_color: false,
            custom_color: Self::DEFAULT_CUSTOM_COLOR.to_owned(),
            show_translation: false,
            text_effect: default_taskbar_lyrics_text_effect(),
            display_mode: TaskbarLyricsDisplayMode::default(),
            custom_monitors: Vec::new(),
            main_opacity_percent: default_main_opacity_percent(),
            secondary_opacity_percent: default_secondary_opacity_percent(),
            font_weight: default_lyrics_font_weight(),
            font_family: None,
            animation: LyricsAnimation::None,
            hide_when_paused: default_hide_when_paused(),
        }
    }
}

fn default_taskbar_lyrics_text_effect() -> LyricsTextEffect {
    LyricsTextEffect::Shadow
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Saved place of the floating lyrics panel (ADR 0032): the lyric area's top-left as a ratio of the screen, `x =
/// (areaX - screenLeft) / screenWidth`, `y` likewise (`player_lyrics_rules::position_ratio`). The screen is the whole
/// virtual desktop on Windows and the display in that orientation on Android; a restored position is always clamped so
/// the lyric area stays visible.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct FloatingLyricsPosition {
    pub x: f64,
    pub y: f64,
}

impl FloatingLyricsPosition {
    /// Ratios outside this range (or not finite) are dropped: a saved area origin is on the screen (0..1); the slack
    /// covers a desktop that shrank since.
    pub const RATIO_RANGE: (f64, f64) = (-1.0, 2.0);

    pub fn is_valid(self) -> bool {
        let (low, high) = Self::RATIO_RANGE;
        [self.x, self.y]
            .iter()
            .all(|value| value.is_finite() && (low..=high).contains(value))
    }
}

/// What `floatingLyrics.position` is measured in. Written with every file; a file without it is older and holds integer
/// physical pixels of the Windows virtual desktop, converted once when it is read (see `lenient_floating_lyrics`).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum FloatingLyricsPositionUnit {
    #[default]
    #[serde(rename = "screenRatio")]
    ScreenRatio,
}

/// The old position (before `positionUnit`): the lyric area's top-left in physical pixels of the Windows virtual desktop.
#[derive(Clone, Copy, Debug, Deserialize)]
struct LegacyFloatingLyricsPosition {
    x: i32,
    y: i32,
}

/// Floating lyrics (ADR 0032): the same look options as the taskbar lyrics, saved separately, plus the move/fixed
/// mode and the panel position (both platforms). `locked`, `position` and `landscapePosition` change only through their
/// own commands (Windows) or the overlay's saves over JNI (Android, `android_floating`), never from the settings page.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FloatingLyricsSettings {
    pub enabled: bool,
    pub align: TaskbarLyricsAlign,
    pub font_size_px: u8,
    pub translation_scale_percent: u8,
    pub use_custom_color: bool,
    pub custom_color: String,
    pub show_translation: bool,
    pub text_effect: LyricsTextEffect,
    /// Main and secondary opacity (see `TaskbarLyricsSettings`), saved apart from the taskbar lyrics'.
    #[serde(default = "default_main_opacity_percent")]
    pub main_opacity_percent: u8,
    #[serde(default = "default_secondary_opacity_percent")]
    pub secondary_opacity_percent: u8,
    /// Weight of the original text (see `TaskbarLyricsSettings`), saved apart from the taskbar lyrics'.
    #[serde(default = "default_lyrics_font_weight")]
    pub font_weight: u16,
    /// Font family (see `TaskbarLyricsSettings`), saved apart from the taskbar lyrics'.
    #[serde(default, deserialize_with = "deserialize_font_family")]
    pub font_family: Option<String>,
    /// Panel width: CSS px on Windows, dp on Android; narrowed to the screen when wider.
    #[serde(default = "default_floating_lyrics_width_px")]
    pub width_px: u16,
    /// Android only: the width while the phone is landscape (`width_px` is the portrait one there).
    #[serde(default = "default_floating_lyrics_width_px")]
    pub landscape_width_px: u16,
    /// Line animation, saved apart from the taskbar lyrics'.
    #[serde(default)]
    pub animation: LyricsAnimation,
    /// 「暫停時隱藏」 (see `TaskbarLyricsSettings`), saved apart from the taskbar lyrics'.
    #[serde(default = "default_hide_when_paused")]
    pub hide_when_paused: bool,
    /// Fixed mode: click-through, only the unlock button reacts. False: move mode (draggable).
    #[serde(default)]
    pub locked: bool,
    /// None: centred (Windows: on the primary monitor). On Android the portrait position.
    #[serde(default)]
    pub position: Option<FloatingLyricsPosition>,
    /// Android only: the landscape position (`position` is the portrait one there); Windows ignores it.
    #[serde(default)]
    pub landscape_position: Option<FloatingLyricsPosition>,
    /// The unit of the positions (always the screen ratio; its absence marks an older file, see the type).
    #[serde(default)]
    pub position_unit: FloatingLyricsPositionUnit,
}

impl FloatingLyricsSettings {
    pub const DEFAULT_FONT_SIZE_PX: u8 = 28;
    pub const DEFAULT_TRANSLATION_SCALE_PERCENT: u8 = 80;
    pub const DEFAULT_WIDTH_PX: u16 = 800;
    /// Stored range; the page and the window also keep the lyric area within the current screen's width.
    pub const WIDTH_RANGE_PX: (u16, u16) = (100, 8192);
    /// Far outside any real desktop; such an old pixel position is dropped instead of converted.
    pub const LEGACY_POSITION_LIMIT: i32 = 1_000_000;

    pub fn normalized(mut self) -> Self {
        let look = TaskbarLyricsSettings {
            font_size_px: self.font_size_px,
            translation_scale_percent: self.translation_scale_percent,
            custom_color: std::mem::take(&mut self.custom_color),
            main_opacity_percent: self.main_opacity_percent,
            secondary_opacity_percent: self.secondary_opacity_percent,
            font_weight: self.font_weight,
            font_family: self.font_family.take(),
            ..TaskbarLyricsSettings::default()
        }
        .normalized();
        self.font_size_px = look.font_size_px;
        self.main_opacity_percent = look.main_opacity_percent;
        self.secondary_opacity_percent = look.secondary_opacity_percent;
        self.font_weight = look.font_weight;
        self.font_family = look.font_family;
        self.width_px = self
            .width_px
            .clamp(Self::WIDTH_RANGE_PX.0, Self::WIDTH_RANGE_PX.1);
        self.landscape_width_px = self
            .landscape_width_px
            .clamp(Self::WIDTH_RANGE_PX.0, Self::WIDTH_RANGE_PX.1);
        self.translation_scale_percent = look.translation_scale_percent;
        self.custom_color = look.custom_color;
        self.position = self.position.filter(|position| position.is_valid());
        self.landscape_position = self
            .landscape_position
            .filter(|position| position.is_valid());
        self.position_unit = FloatingLyricsPositionUnit::ScreenRatio;
        self
    }
}

impl Default for FloatingLyricsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            align: TaskbarLyricsAlign::default(),
            font_size_px: Self::DEFAULT_FONT_SIZE_PX,
            translation_scale_percent: Self::DEFAULT_TRANSLATION_SCALE_PERCENT,
            use_custom_color: false,
            custom_color: TaskbarLyricsSettings::DEFAULT_CUSTOM_COLOR.to_owned(),
            show_translation: true,
            text_effect: LyricsTextEffect::Shadow,
            main_opacity_percent: default_main_opacity_percent(),
            secondary_opacity_percent: default_secondary_opacity_percent(),
            font_weight: default_lyrics_font_weight(),
            font_family: None,
            width_px: Self::DEFAULT_WIDTH_PX,
            landscape_width_px: Self::DEFAULT_WIDTH_PX,
            animation: LyricsAnimation::None,
            hide_when_paused: default_hide_when_paused(),
            locked: false,
            position: None,
            landscape_position: None,
            position_unit: FloatingLyricsPositionUnit::ScreenRatio,
        }
    }
}

/// Whether a stored `floatingLyrics` still holds an old pixel position (a position and no `positionUnit`): reading it
/// converts it, so the file is written back once.
fn floating_lyrics_has_legacy_position(value: Option<&serde_json::Value>) -> bool {
    value
        .and_then(serde_json::Value::as_object)
        .is_some_and(|object| {
            !object.contains_key("positionUnit")
                && object
                    .get("position")
                    .is_some_and(|position| !position.is_null())
        })
}

/// The bounds old pixel positions are converted with: the Windows virtual desktop now. None elsewhere (Android never
/// used the old field, so such a value is a Windows desktop position and is dropped there).
fn legacy_position_desktop() -> Option<player_lyrics_rules::PxBounds> {
    #[cfg(target_os = "windows")]
    return crate::floating_lyrics::virtual_desktop();
    #[cfg(not(target_os = "windows"))]
    None
}

/// What the settings page may change: everything but `locked`, `position` and `landscapePosition`, which keep the
/// `stored` values (they change only through their own commands or the Android overlay's saves).
pub fn page_floating_lyrics(
    stored: &FloatingLyricsSettings,
    requested: FloatingLyricsSettings,
) -> FloatingLyricsSettings {
    FloatingLyricsSettings {
        locked: stored.locked,
        position: stored.position,
        landscape_position: stored.landscape_position,
        ..requested
    }
}

/// Missing, malformed or out-of-range values fall back to the floating defaults field by field.
pub(crate) fn lenient_floating_lyrics(value: Option<serde_json::Value>) -> FloatingLyricsSettings {
    let desktop = if floating_lyrics_has_legacy_position(value.as_ref()) {
        legacy_position_desktop()
    } else {
        None
    };
    lenient_floating_lyrics_with(value, desktop)
}

/// The old pixel position as a ratio of `desktop` (None: dropped, the panel is centred).
fn legacy_floating_position(
    value: Option<serde_json::Value>,
    desktop: Option<player_lyrics_rules::PxBounds>,
) -> Option<FloatingLyricsPosition> {
    let legacy: LegacyFloatingLyricsPosition = serde_json::from_value(value?).ok()?;
    let limit = FloatingLyricsSettings::LEGACY_POSITION_LIMIT;
    if legacy.x.abs() > limit || legacy.y.abs() > limit {
        return None;
    }
    let desktop = desktop?;
    Some(FloatingLyricsPosition {
        x: player_lyrics_rules::position_ratio(legacy.x, desktop.left, desktop.width())?,
        y: player_lyrics_rules::position_ratio(legacy.y, desktop.top, desktop.height())?,
    })
}

/// `lenient_floating_lyrics` with the desktop old pixel positions are converted with. The unit is told by the
/// `positionUnit` marker, never guessed from the values: with it the positions are ratios; without it the file is
/// older, `position` is integer desktop pixels (converted with `desktop`) and there is no landscape position.
fn lenient_floating_lyrics_with(
    value: Option<serde_json::Value>,
    desktop: Option<player_lyrics_rules::PxBounds>,
) -> FloatingLyricsSettings {
    let defaults = FloatingLyricsSettings::default();
    let Some(object) = value.as_ref().and_then(serde_json::Value::as_object) else {
        return defaults;
    };
    let field = |name: &str| object.get(name).cloned();
    let flag = |name: &str, fallback: bool| {
        field(name)
            .and_then(|value| value.as_bool())
            .unwrap_or(fallback)
    };
    let byte = |name: &str, fallback: u8| {
        field(name)
            .and_then(|value| value.as_u64())
            .map_or(fallback, |value| value.min(255) as u8)
    };
    let ratio_unit = field("positionUnit")
        .and_then(|value| serde_json::from_value::<FloatingLyricsPositionUnit>(value).ok())
        .is_some();
    let ratio = |name: &str| {
        field(name).and_then(|value| serde_json::from_value::<FloatingLyricsPosition>(value).ok())
    };
    FloatingLyricsSettings {
        enabled: flag("enabled", defaults.enabled),
        align: field("align")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.align),
        font_size_px: byte("fontSizePx", defaults.font_size_px),
        translation_scale_percent: byte(
            "translationScalePercent",
            defaults.translation_scale_percent,
        ),
        use_custom_color: flag("useCustomColor", defaults.use_custom_color),
        custom_color: field("customColor")
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or(defaults.custom_color),
        show_translation: flag("showTranslation", defaults.show_translation),
        text_effect: field("textEffect")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.text_effect),
        main_opacity_percent: byte("mainOpacityPercent", defaults.main_opacity_percent),
        secondary_opacity_percent: byte(
            "secondaryOpacityPercent",
            defaults.secondary_opacity_percent,
        ),
        font_weight: field("fontWeight")
            .and_then(|value| value.as_u64())
            .map_or(defaults.font_weight, |value| {
                value.min(u64::from(u16::MAX)) as u16
            }),
        font_family: lenient_font_family(object.get("fontFamily")),
        width_px: field("widthPx")
            .and_then(|value| value.as_u64())
            .map_or(defaults.width_px, |value| {
                value.min(u64::from(u16::MAX)) as u16
            }),
        landscape_width_px: field("landscapeWidthPx")
            .and_then(|value| value.as_u64())
            .map_or(defaults.landscape_width_px, |value| {
                value.min(u64::from(u16::MAX)) as u16
            }),
        animation: field("animation")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.animation),
        hide_when_paused: flag("hideWhenPaused", defaults.hide_when_paused),
        locked: flag("locked", defaults.locked),
        position: if ratio_unit {
            ratio("position")
        } else {
            legacy_floating_position(field("position"), desktop)
        },
        landscape_position: if ratio_unit {
            ratio("landscapePosition")
        } else {
            None
        },
        position_unit: FloatingLyricsPositionUnit::ScreenRatio,
    }
    .normalized()
}

/// Missing, malformed or out-of-range values fall back to the defaults field by field.
fn lenient_taskbar_lyrics(value: Option<serde_json::Value>) -> TaskbarLyricsSettings {
    let defaults = TaskbarLyricsSettings::default();
    let Some(object) = value.as_ref().and_then(serde_json::Value::as_object) else {
        return defaults;
    };
    let field = |name: &str| object.get(name).cloned();
    TaskbarLyricsSettings {
        enabled: field("enabled")
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.enabled),
        align: field("align")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.align),
        font_size_px: field("fontSizePx")
            .and_then(|value| value.as_u64())
            .map_or(defaults.font_size_px, |size| size.min(255) as u8),
        translation_scale_percent: field("translationScalePercent")
            .and_then(|value| value.as_u64())
            .map_or(defaults.translation_scale_percent, |scale| {
                scale.min(255) as u8
            }),
        use_custom_color: field("useCustomColor")
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.use_custom_color),
        custom_color: field("customColor")
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or(defaults.custom_color),
        show_translation: field("showTranslation")
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.show_translation),
        text_effect: field("textEffect")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.text_effect),
        display_mode: field("displayMode")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.display_mode),
        main_opacity_percent: field("mainOpacityPercent")
            .and_then(|value| value.as_u64())
            .map_or(defaults.main_opacity_percent, |value| value.min(255) as u8),
        secondary_opacity_percent: field("secondaryOpacityPercent")
            .and_then(|value| value.as_u64())
            .map_or(defaults.secondary_opacity_percent, |value| {
                value.min(255) as u8
            }),
        font_weight: field("fontWeight")
            .and_then(|value| value.as_u64())
            .map_or(defaults.font_weight, |value| {
                value.min(u64::from(u16::MAX)) as u16
            }),
        font_family: lenient_font_family(object.get("fontFamily")),
        animation: field("animation")
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(defaults.animation),
        hide_when_paused: field("hideWhenPaused")
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.hide_when_paused),
        custom_monitors: field("customMonitors")
            .and_then(|value| value.as_array().cloned())
            .map(|ids| {
                ids.into_iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or(defaults.custom_monitors),
    }
    .normalized()
}

/// DSD→PCM playback settings (Windows; stored everywhere so the file stays portable): the digital gain in dB
/// (1 to 6) and the PCM rate DSD is converted to (176.4 or 352.8 kHz).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DsdPlaybackSettings {
    pub gain_db: f32,
    pub output_rate_hz: u32,
    /// Send DSD to the device as DoP in exclusive mode instead of converting it to PCM (the gain and the rate above
    /// then do not apply). Default off.
    #[serde(default)]
    pub dop: bool,
    /// Android: send a DSF's raw DSD to the USB audio device in exclusive mode instead of converting it to PCM (the
    /// gain, the rate above and the app volume then do not apply; ADR 0049). Default off.
    #[serde(default)]
    pub native_passthrough: bool,
    /// Never send a DSD256 track natively (DoP on Windows, raw slots on Android): it is converted to PCM instead.
    /// DSD64 and DSD128 are unaffected. Default off.
    #[serde(default)]
    pub no_native_dsd256: bool,
    /// How the four DSD bytes of a 32-bit slot are laid out for native passthrough (hidden, no UI; ADR 0049).
    #[serde(default)]
    pub native_byte_order: DsdNativeByteOrder,
}

/// `"a"`: the oldest DSD byte first on the wire (default); `"b"`: the 32-bit word reversed.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum DsdNativeByteOrder {
    #[default]
    #[serde(rename = "a")]
    A,
    #[serde(rename = "b")]
    B,
}

impl DsdNativeByteOrder {
    /// `"b"` (any case) is [`B`](Self::B); anything else is the default.
    pub fn from_text(text: &str) -> Self {
        if text.trim().eq_ignore_ascii_case("b") {
            Self::B
        } else {
            Self::A
        }
    }
}

impl DsdPlaybackSettings {
    pub const GAIN_RANGE_DB: (f32, f32) = (0.0, 6.0);
    pub const OUTPUT_RATES_HZ: [u32; 2] = [176_400, 352_800];
    pub const DEFAULT_GAIN_DB: f32 = 3.0;

    /// A gain outside the range is clamped (a non-finite one becomes the default); an unsupported rate becomes 176.4 kHz.
    pub fn normalized(self) -> Self {
        let gain_db = if self.gain_db.is_finite() {
            self.gain_db
                .clamp(Self::GAIN_RANGE_DB.0, Self::GAIN_RANGE_DB.1)
        } else {
            Self::DEFAULT_GAIN_DB
        };
        let output_rate_hz = if Self::OUTPUT_RATES_HZ.contains(&self.output_rate_hz) {
            self.output_rate_hz
        } else {
            Self::OUTPUT_RATES_HZ[0]
        };
        Self {
            gain_db,
            output_rate_hz,
            dop: self.dop,
            native_passthrough: self.native_passthrough,
            no_native_dsd256: self.no_native_dsd256,
            native_byte_order: self.native_byte_order,
        }
    }
}

impl Default for DsdPlaybackSettings {
    fn default() -> Self {
        Self {
            gain_db: Self::DEFAULT_GAIN_DB,
            output_rate_hz: Self::OUTPUT_RATES_HZ[0],
            dop: false,
            native_passthrough: false,
            no_native_dsd256: false,
            native_byte_order: DsdNativeByteOrder::A,
        }
    }
}

/// Missing, malformed or out-of-range values fall back to the defaults field by field.
fn lenient_dsd_settings(value: Option<serde_json::Value>) -> DsdPlaybackSettings {
    let defaults = DsdPlaybackSettings::default();
    let Some(object) = value.as_ref().and_then(serde_json::Value::as_object) else {
        return defaults;
    };
    DsdPlaybackSettings {
        gain_db: object
            .get("gainDb")
            .and_then(serde_json::Value::as_f64)
            .map_or(defaults.gain_db, |gain| gain as f32),
        output_rate_hz: object
            .get("outputRateHz")
            .and_then(serde_json::Value::as_u64)
            .and_then(|rate| u32::try_from(rate).ok())
            .unwrap_or(defaults.output_rate_hz),
        dop: object
            .get("dop")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.dop),
        native_passthrough: object
            .get("nativePassthrough")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.native_passthrough),
        no_native_dsd256: object
            .get("noNativeDsd256")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.no_native_dsd256),
        native_byte_order: object
            .get("nativeByteOrder")
            .and_then(serde_json::Value::as_str)
            .map_or(defaults.native_byte_order, DsdNativeByteOrder::from_text),
    }
    .normalized()
}

/// Where one output channel of a device takes its sound from (Settings -> output -> device details).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelRouteEntry {
    /// 0-based source channel, or `None` for silence.
    pub source: Option<u8>,
    pub gain_percent: u8,
}

/// One chosen output device. `id` is `None` for "the system default". The first enabled entry is the main output; the
/// others play the same music at the same time. An empty list means the system default alone.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDeviceEntry {
    pub id: Option<String>,
    /// The device's name when it was last seen, so the list can name a device that is unplugged right now.
    #[serde(default)]
    pub name: String,
    pub enabled: bool,
    pub delay_ms: u32,
    /// One route per output channel of the device; `None` is automatic.
    pub channel_map: Option<Vec<ChannelRouteEntry>>,
}

impl OutputDeviceEntry {
    pub const MAX_DELAY_MS: u32 = 2000;
    pub const MAX_ENTRIES: usize = 16;
    pub const MAX_CHANNELS: usize = 32;

    pub fn normalized(mut self) -> Self {
        self.id = self.id.filter(|id| !id.trim().is_empty());
        self.name = self.name.trim().chars().take(200).collect();
        self.delay_ms = self.delay_ms.min(Self::MAX_DELAY_MS);
        if let Some(routes) = self.channel_map.as_mut() {
            routes.truncate(Self::MAX_CHANNELS);
            for route in routes.iter_mut() {
                route.gain_percent = route.gain_percent.min(100);
            }
        }
        self
    }
}

/// Normalise, drop repeated devices (the first entry of a device wins) and cap the list.
pub fn normalize_output_devices(devices: Vec<OutputDeviceEntry>) -> Vec<OutputDeviceEntry> {
    let mut result: Vec<OutputDeviceEntry> = Vec::new();
    for device in devices {
        let device = device.normalized();
        if result.iter().all(|existing| existing.id != device.id)
            && result.len() < OutputDeviceEntry::MAX_ENTRIES
        {
            result.push(device);
        }
    }
    result
}

pub const REMOTE_CACHE_MIN_MB: u32 = 100;
pub const REMOTE_CACHE_MAX_MB: u32 = 5_000;

pub fn default_remote_cache_limit_mb() -> u32 {
    1_000
}

/// 100 to 5,000 MB, in steps of 100.
pub fn clamp_remote_cache_limit_mb(value: u32) -> u32 {
    (value.clamp(REMOTE_CACHE_MIN_MB, REMOTE_CACHE_MAX_MB) + 50) / 100 * 100
}

pub fn default_cover_cache_limit_mb() -> u32 {
    500
}

/// 100 to 5,000 MB, in steps of 100 (the same range as the remote cache).
pub fn clamp_cover_cache_limit_mb(value: u32) -> u32 {
    clamp_remote_cache_limit_mb(value)
}

/// A folder of a remote server that library scans skip (the remote counterpart of [`ExcludedFolderEntry`]).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteExcludedFolder {
    pub id: String,
    /// The account (`remoteAccounts[].id`) whose server holds the folder.
    pub account_id: String,
    /// The folder, relative to the account's root, `/`-separated.
    pub path: String,
}

/// Remote excluded folders from a possibly hand-edited file: invalid entries and repeated ids are skipped.
fn lenient_remote_excluded(value: Option<serde_json::Value>) -> Vec<RemoteExcludedFolder> {
    let Some(items) = value.as_ref().and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut folders: Vec<RemoteExcludedFolder> = Vec::new();
    for item in items {
        let Ok(folder) = serde_json::from_value::<RemoteExcludedFolder>(item.clone()) else {
            continue;
        };
        if folder.id.trim().is_empty()
            || folder.account_id.trim().is_empty()
            || folder.path.trim_matches('/').is_empty()
            || folders.iter().any(|existing| existing.id == folder.id)
        {
            continue;
        }
        folders.push(folder);
    }
    folders
}

/// Missing or malformed entries and fields fall back to the defaults one by one.
/// Remote accounts from a possibly hand-edited file: an invalid entry or a repeated id is skipped, and a stored password
/// that is not in sealed form is dropped (the account then asks for its password again; plaintext is never kept).
fn lenient_remote_accounts(
    value: Option<serde_json::Value>,
) -> Vec<player_remote::account::RemoteAccount> {
    let Some(items) = value.as_ref().and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut accounts: Vec<player_remote::account::RemoteAccount> = Vec::new();
    for item in items {
        let Ok(mut account) =
            serde_json::from_value::<player_remote::account::RemoteAccount>(item.clone())
        else {
            continue;
        };
        if account.id.trim().is_empty() || accounts.iter().any(|existing| existing.id == account.id)
        {
            continue;
        }
        if account
            .password
            .as_deref()
            .is_some_and(|password| !password.starts_with("v1."))
        {
            account.password = None;
        }
        accounts.push(account);
    }
    accounts
}

fn lenient_output_devices(value: Option<serde_json::Value>) -> Vec<OutputDeviceEntry> {
    let Some(items) = value.as_ref().and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let devices = items
        .iter()
        .filter_map(serde_json::Value::as_object)
        .map(|object| OutputDeviceEntry {
            id: object
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            name: object
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            enabled: object
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
            delay_ms: object
                .get("delayMs")
                .and_then(serde_json::Value::as_u64)
                .map_or(0, |value| {
                    value.min(u64::from(OutputDeviceEntry::MAX_DELAY_MS)) as u32
                }),
            channel_map: object
                .get("channelMap")
                .and_then(serde_json::Value::as_array)
                .map(|routes| {
                    routes
                        .iter()
                        .map(|route| ChannelRouteEntry {
                            source: route
                                .get("source")
                                .and_then(serde_json::Value::as_u64)
                                .and_then(|source| u8::try_from(source).ok()),
                            gain_percent: route
                                .get("gainPercent")
                                .and_then(serde_json::Value::as_u64)
                                .map_or(100, |gain| gain.min(100) as u8),
                        })
                        .collect()
                }),
        })
        .collect();
    normalize_output_devices(devices)
}

/// The output-device presets: always five slots, each empty or a saved set of devices.
pub const OUTPUT_PRESET_SLOTS: usize = 5;

pub fn normalize_output_presets(
    presets: Vec<Option<Vec<OutputDeviceEntry>>>,
) -> Vec<Option<Vec<OutputDeviceEntry>>> {
    let mut slots: Vec<Option<Vec<OutputDeviceEntry>>> = presets
        .into_iter()
        .take(OUTPUT_PRESET_SLOTS)
        .map(|slot| {
            slot.map(normalize_output_devices)
                .filter(|devices| !devices.is_empty())
        })
        .collect();
    slots.resize(OUTPUT_PRESET_SLOTS, None);
    slots
}

fn default_output_presets() -> Vec<Option<Vec<OutputDeviceEntry>>> {
    vec![None; OUTPUT_PRESET_SLOTS]
}

fn lenient_output_presets(value: Option<serde_json::Value>) -> Vec<Option<Vec<OutputDeviceEntry>>> {
    let slots = value
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.is_array()
                        .then(|| lenient_output_devices(Some(item.clone())))
                })
                .collect()
        })
        .unwrap_or_default();
    normalize_output_presets(slots)
}

fn lenient_resampling_mode(value: Option<serde_json::Value>) -> ResamplingMode {
    value
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "encoding", content = "value", rename_all = "camelCase")]
pub enum StoredPath {
    WindowsUtf16(Vec<u16>),
    Utf8(String),
    Uri(String),
}

impl StoredPath {
    pub fn from_path(path: &Path) -> Result<Self, SettingsError> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Ok(Self::WindowsUtf16(path.as_os_str().encode_wide().collect()))
        }
        #[cfg(not(windows))]
        {
            path.to_str()
                .map(|value| Self::Utf8(value.to_owned()))
                .ok_or_else(|| SettingsError::InvalidData("native path is not valid UTF-8".into()))
        }
    }

    pub fn from_locator(locator: &MediaLocator) -> Result<Self, SettingsError> {
        match locator {
            MediaLocator::FileSystem(path) => Self::from_path(path),
            MediaLocator::ContentUri(uri) => Ok(Self::Uri(uri.clone())),
            MediaLocator::Remote { source_id, path } => {
                Ok(Self::Uri(player_core::remote_locator_uri(*source_id, path)))
            }
        }
    }

    pub fn to_path_buf(&self) -> Result<PathBuf, SettingsError> {
        match self {
            Self::WindowsUtf16(units) => {
                #[cfg(windows)]
                {
                    use std::os::windows::ffi::OsStringExt;
                    Ok(PathBuf::from(OsString::from_wide(units)))
                }
                #[cfg(not(windows))]
                {
                    String::from_utf16(units).map(PathBuf::from).map_err(|_| {
                        SettingsError::InvalidData(
                            "Windows path cannot be represented on this platform".into(),
                        )
                    })
                }
            }
            Self::Utf8(value) => Ok(PathBuf::from(value)),
            Self::Uri(_) => Err(SettingsError::InvalidData(
                "content URI is not a filesystem path".into(),
            )),
        }
    }

    pub fn to_media_locator(&self) -> Result<MediaLocator, SettingsError> {
        match self {
            Self::Uri(uri) => Ok(player_core::parse_remote_locator_uri(uri)
                .unwrap_or_else(|| MediaLocator::ContentUri(uri.clone()))),
            _ => Ok(MediaLocator::FileSystem(self.to_path_buf()?)),
        }
    }

    pub fn display_lossy(&self) -> String {
        match self {
            Self::WindowsUtf16(units) => String::from_utf16_lossy(units),
            Self::Utf8(value) | Self::Uri(value) => value.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SourceEntryKind {
    Folder {
        media_kind: MediaSourceKind,
        path: StoredPath,
        /// A remote source (ADR 0026): the account (`remoteAccounts[].id`) whose server holds the folder. The
        /// folder is `path`, a `moeremote://` text form of the library root's remote locator.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_account: Option<String>,
    },
    PlaylistFile {
        playlist_id: PlaylistId,
        path: StoredPath,
        /// Android SAF tree grant used to authorize playlist and relative media URIs.
        /// `None` preserves compatibility with Windows filesystem playlist sources.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tree_uri: Option<String>,
        /// A playlist file on a remote server (ADR 0026): the account (`remoteAccounts[].id`) that holds it. The
        /// file is `path`, a `moeremote://` text form of its remote locator (relative to the account's root).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_account: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEntry {
    pub id: SourceId,
    pub display_name: String,
    pub enabled: bool,
    pub kind: SourceEntryKind,
}

/// A filesystem folder skipped during Windows library walks (and playlist media under it).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcludedFolderEntry {
    pub id: SourceId,
    pub display_name: String,
    pub path: StoredPath,
}

impl SourceEntry {
    pub fn from_library_root(root: &LibraryRoot) -> Result<Self, SettingsError> {
        Ok(Self {
            id: root.id,
            display_name: root.display_name.clone(),
            enabled: root.enabled,
            kind: SourceEntryKind::Folder {
                media_kind: root.kind,
                path: StoredPath::from_locator(&root.locator)?,
                remote_account: None,
            },
        })
    }

    pub fn library_root(&self) -> Result<Option<LibraryRoot>, SettingsError> {
        match &self.kind {
            SourceEntryKind::Folder {
                media_kind, path, ..
            } => Ok(Some(LibraryRoot {
                id: self.id,
                kind: *media_kind,
                display_name: self.display_name.clone(),
                locator: path.to_media_locator()?,
                enabled: self.enabled,
            })),
            SourceEntryKind::PlaylistFile { .. } => Ok(None),
        }
    }

    /// Build the SQLite synchronization projection for either a folder or a playlist file.
    pub fn database_projection(&self) -> Result<LibraryRoot, SettingsError> {
        let kind = match &self.kind {
            SourceEntryKind::Folder { media_kind, .. } => *media_kind,
            SourceEntryKind::PlaylistFile { .. } => MediaSourceKind::PlaylistFile,
        };
        Ok(LibraryRoot {
            id: self.id,
            kind,
            display_name: self.display_name.clone(),
            locator: self.path().to_media_locator()?,
            enabled: self.enabled,
        })
    }

    pub fn path(&self) -> &StoredPath {
        match &self.kind {
            SourceEntryKind::Folder { path, .. } | SourceEntryKind::PlaylistFile { path, .. } => {
                path
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

impl WindowGeometry {
    pub const MIN_WIDTH: u32 = 360;
    pub const MIN_HEIGHT: u32 = 540;

    /// Minimized Windows snapshots use a sentinel position and tiny dimensions.
    /// They must not be treated as the user's normal launch size.
    pub fn is_valid_restore_snapshot(&self) -> bool {
        self.width >= Self::MIN_WIDTH
            && self.height >= Self::MIN_HEIGHT
            && !(self.x <= -30_000 && self.y <= -30_000)
    }

    pub fn clamped_size(self) -> Self {
        Self {
            width: self.width.max(Self::MIN_WIDTH),
            height: self.height.max(Self::MIN_HEIGHT),
            ..self
        }
    }
}

/// Keep the window at least partially visible on one of the given monitor work areas.
/// `monitors` entries are `(x, y, width, height)` in physical pixels.
pub fn clamp_window_geometry_to_monitors(
    geometry: WindowGeometry,
    monitors: &[(i32, i32, u32, u32)],
) -> WindowGeometry {
    let geometry = geometry.clamped_size();
    const MIN_VISIBLE: i32 = 48;
    let width = i32::try_from(geometry.width).unwrap_or(i32::MAX);
    let height = i32::try_from(geometry.height).unwrap_or(i32::MAX);

    let visible = monitors.iter().any(|(mx, my, mw, mh)| {
        let mw = i32::try_from(*mw).unwrap_or(i32::MAX);
        let mh = i32::try_from(*mh).unwrap_or(i32::MAX);
        let left = geometry.x.max(*mx);
        let top = geometry.y.max(*my);
        let right = (geometry.x.saturating_add(width)).min(mx.saturating_add(mw));
        let bottom = (geometry.y.saturating_add(height)).min(my.saturating_add(mh));
        (right - left) >= MIN_VISIBLE && (bottom - top) >= MIN_VISIBLE
    });
    if visible || monitors.is_empty() {
        return geometry;
    }

    let (mx, my, mw, mh) = monitors[0];
    let mw = i32::try_from(mw).unwrap_or(width);
    let mh = i32::try_from(mh).unwrap_or(height);
    let x = mx + ((mw - width) / 2).max(0);
    let y = my + ((mh - height) / 2).max(0);
    WindowGeometry {
        x,
        y,
        width: geometry
            .width
            .min(u32::try_from(mw.max(1)).unwrap_or(geometry.width)),
        height: geometry
            .height
            .min(u32::try_from(mh.max(1)).unwrap_or(geometry.height)),
        maximized: geometry.maximized,
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ShortcutDevice {
    Keyboard,
    Mouse,
    Gamepad,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutBinding {
    pub device: ShortcutDevice,
    pub code: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutSettings {
    pub fullscreen: Vec<ShortcutBinding>,
    pub play_pause: Vec<ShortcutBinding>,
    pub seek_back: Vec<ShortcutBinding>,
    pub seek_forward: Vec<ShortcutBinding>,
    pub previous: Vec<ShortcutBinding>,
    pub next: Vec<ShortcutBinding>,
}

fn keyboard_binding(code: &str) -> ShortcutBinding {
    ShortcutBinding {
        device: ShortcutDevice::Keyboard,
        code: code.to_owned(),
    }
}

fn gamepad_binding(code: &str) -> ShortcutBinding {
    ShortcutBinding {
        device: ShortcutDevice::Gamepad,
        code: code.to_owned(),
    }
}

impl Default for ShortcutSettings {
    fn default() -> Self {
        Self {
            fullscreen: vec![keyboard_binding("F11"), gamepad_binding("button6")],
            play_pause: vec![keyboard_binding("Space"), gamepad_binding("button9")],
            seek_back: vec![
                keyboard_binding("ArrowLeft"),
                gamepad_binding("button14"),
                gamepad_binding("stickLeftXMinus"),
            ],
            seek_forward: vec![
                keyboard_binding("ArrowRight"),
                gamepad_binding("button15"),
                gamepad_binding("stickLeftXPlus"),
            ],
            previous: vec![
                gamepad_binding("button2"),
                gamepad_binding("stickRightXMinus"),
                keyboard_binding("PageUp"),
            ],
            next: vec![
                gamepad_binding("button1"),
                gamepad_binding("stickRightXPlus"),
                keyboard_binding("PageDown"),
            ],
        }
    }
}

impl ShortcutSettings {
    fn validate(&self) -> Result<(), SettingsError> {
        for bindings in [
            &self.fullscreen,
            &self.play_pause,
            &self.seek_back,
            &self.seek_forward,
            &self.previous,
            &self.next,
        ] {
            if bindings.len() > 4 {
                return Err(SettingsError::InvalidData(
                    "each shortcut action accepts at most 4 bindings".into(),
                ));
            }
            for binding in bindings {
                let ok = match binding.device {
                    ShortcutDevice::Keyboard => {
                        !binding.code.is_empty()
                            && binding.code.len() <= 32
                            && binding.code.chars().all(|ch| ch.is_ascii_alphanumeric())
                    }
                    ShortcutDevice::Mouse => {
                        matches!(
                            binding.code.as_str(),
                            "wheelUp" | "wheelDown" | "back" | "forward"
                        )
                    }
                    ShortcutDevice::Gamepad => {
                        binding
                            .code
                            .strip_prefix("button")
                            .and_then(|index| index.parse::<u8>().ok())
                            .is_some_and(|index| index <= 15)
                            || matches!(
                                binding.code.as_str(),
                                "stickLeftXMinus"
                                    | "stickLeftXPlus"
                                    | "stickLeftYMinus"
                                    | "stickLeftYPlus"
                                    | "stickRightXMinus"
                                    | "stickRightXPlus"
                                    | "stickRightYMinus"
                                    | "stickRightYPlus"
                            )
                    }
                };
                if !ok {
                    return Err(SettingsError::InvalidData(
                        "shortcut binding is not a supported key or mouse control".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn lenient_shortcuts(value: Option<serde_json::Value>) -> ShortcutSettings {
    value
        .and_then(|value| serde_json::from_value::<ShortcutSettings>(value).ok())
        .filter(|shortcuts| shortcuts.validate().is_ok())
        .map(correct_legacy_wheel_direction)
        .unwrap_or_default()
}

/// The first release bound wheel-up to seek backward. Flip that saved pair once.
fn correct_legacy_wheel_direction(mut shortcuts: ShortcutSettings) -> ShortcutSettings {
    let back_up = shortcuts
        .seek_back
        .iter()
        .any(|binding| binding.device == ShortcutDevice::Mouse && binding.code == "wheelUp");
    let forward_down = shortcuts
        .seek_forward
        .iter()
        .any(|binding| binding.device == ShortcutDevice::Mouse && binding.code == "wheelDown");
    if !(back_up && forward_down) {
        return shortcuts;
    }
    for binding in shortcuts
        .seek_back
        .iter_mut()
        .chain(shortcuts.seek_forward.iter_mut())
    {
        if binding.device != ShortcutDevice::Mouse {
            continue;
        }
        if binding.code == "wheelUp" {
            binding.code = "wheelDown".to_owned();
        } else if binding.code == "wheelDown" {
            binding.code = "wheelUp".to_owned();
        }
    }
    shortcuts
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub schema_version: u32,
    pub theme: ThemeSettings,
    pub lyrics_preferences: LyricsPreferences,
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
    pub track_list_columns: TrackListColumnSettings,
    /// Sort field and direction for the artist index page.
    #[serde(default)]
    pub artist_list_sort: ArtistListSort,
    /// Sort field and direction for the album index page.
    #[serde(default)]
    pub album_index_sort: AlbumIndexSort,
    /// Sort field and direction for tracks inside an album detail page.
    #[serde(default)]
    pub album_detail_sort: AlbumDetailSort,
    pub now_playing_layout: NowPlayingLayout,
    pub now_playing_appearance_preferences: NowPlayingAppearancePreferences,
    /// Shuffle preference (`less`, `more`, `newest`, `oldest`, `latest_added`, `earliest_added`) and
    /// randomness percent (1-100); read when a shuffle traversal is generated (ADR 0005).
    #[serde(default)]
    pub shuffle_mode: ShuffleMode,
    /// Windows playback sample-rate conversion (schema 7).
    #[serde(default)]
    pub resampling_mode: ResamplingMode,
    /// Windows-only Sony DSEE HX streaming switch (schema 8). Default off.
    #[serde(default)]
    pub dsee_hx: bool,
    /// False means the source registry came from defaults after both JSON copies failed.
    /// Sync must remain paused until the user rebuilds and confirms the registry.
    pub source_registry_authoritative: bool,
    pub sources: Vec<SourceEntry>,
    /// Windows folders omitted from source walks. Missing values mean none excluded.
    #[serde(default)]
    pub excluded_folders: Vec<ExcludedFolderEntry>,
    /// Remote accounts (SMB, WebDAV; ADR 0026). Passwords are stored only in sealed form, never as plaintext.
    #[serde(default)]
    pub remote_accounts: Vec<player_remote::account::RemoteAccount>,
    /// Folders of remote servers that scans skip.
    #[serde(default)]
    pub remote_excluded_folders: Vec<RemoteExcludedFolder>,
    /// How much of the remote files that were played the disk cache keeps, in MB (decimal; the page shows GB). First in,
    /// first out. 100 to 5,000, in steps of 100; the default is 1 GB.
    #[serde(default = "default_remote_cache_limit_mb")]
    pub remote_cache_limit_mb: u32,
    /// How much the disk cache of album cover thumbnails keeps, in MB (decimal). Oldest first. 100 to 5,000, in steps of 100;
    /// the default is 0.5 GB.
    #[serde(default = "default_cover_cache_limit_mb")]
    pub cover_cache_limit_mb: u32,
    /// Last main-window outer position / inner size / maximized flag (desktop).
    #[serde(default)]
    pub window_geometry: Option<WindowGeometry>,
    /// Keyboard and mouse bindings. Missing values keep the player defaults.
    #[serde(default)]
    pub shortcuts: ShortcutSettings,
    /// True when the last run ended (normal close or update restart) while audio was playing. Set at
    /// shutdown, consumed (reset to false) on the next launch to resume playback. Windows only.
    #[serde(default)]
    pub resume_playback: bool,
    /// The update version the user chose Ignore for: the same version is not offered again on startup, only when the
    /// user checks for updates by hand.
    #[serde(default)]
    pub ignored_update_version: Option<String>,
    /// DSD→PCM gain and output rate (Settings → output).
    #[serde(default)]
    pub dsd: DsdPlaybackSettings,
    /// The chosen output devices (Settings -> output); empty is the system default alone.
    #[serde(default)]
    pub output_devices: Vec<OutputDeviceEntry>,
    /// Three saved sets of output devices the settings page switches between (`None`: an empty slot).
    #[serde(default = "default_output_presets")]
    pub output_presets: Vec<Option<Vec<OutputDeviceEntry>>>,
    /// WASAPI exclusive output (Windows): one device, bit-perfect, no mixing with other programs; the multi-device
    /// output is off while it is on (ADR 0020).
    #[serde(default)]
    pub output_exclusive: bool,
    /// "音量同步": the chosen playback devices' real volumes move together in proportion (works all the time, in the
    /// backend, whether or not a settings UI is open).
    pub output_volume_sync: bool,
    /// 播放音量: the app's own playback volume (linear, `0.0..=1.0`; the dock slider and the settings slider), kept
    /// across restarts and applied to the audio engine at startup (Windows and Android alike).
    pub playback_volume: f64,
    /// The top-bar switch that narrows the library lists to local songs, remote songs or both (kept across restarts;
    /// the page shows the switch only while there are both kinds of source).
    #[serde(default)]
    pub library_source_scope: player_db::LibrarySourceScope,
    /// Now Playing cover size remembered across restarts (shrunk only; see `CoverZoomSettings`).
    #[serde(default)]
    pub cover_zoom: CoverZoomSettings,
    /// The real-time visual effect of the Now Playing page (ADR 0056).
    #[serde(default, deserialize_with = "deserialize_visualizer")]
    pub visualizer: VisualizerSettings,
    /// OpenRGB music lighting (ADR 0061).
    #[serde(default, deserialize_with = "deserialize_openrgb")]
    pub openrgb: OpenRgbSettings,
    /// The page the app was on when it closed (restored at the next start; see `LastPageSettings`).
    #[serde(default)]
    pub last_page: LastPageSettings,
    /// Which online lyric sources the search asks (Settings → lyrics → search); all on by default.
    #[serde(default)]
    pub lyrics_search: LyricsSearchSettings,
    /// Which kinds of local lyrics a lookup reads (Settings → lyrics → search → local); all on by default.
    #[serde(default)]
    pub lyrics_local_search: LyricsLocalSearchSettings,
    /// Lyrics on the Windows taskbar (Settings → lyrics).
    #[serde(default)]
    pub taskbar_lyrics: TaskbarLyricsSettings,
    /// Floating lyrics window / overlay (Settings → lyrics → floating lyrics; ADR 0032).
    #[serde(default)]
    pub floating_lyrics: FloatingLyricsSettings,
    /// Interface language (Settings → main).
    #[serde(default)]
    pub language: UiLanguage,
    /// Font family of the main interface (Settings → main, ADR 0042); `None`: the default font.
    #[serde(default)]
    pub interface_font_family: Option<String>,
    /// The output device chosen on Android (Settings → playback, ADR 0044); `None`: the system default.
    #[serde(default, deserialize_with = "deserialize_android_output_device")]
    pub android_output_device: Option<AndroidOutputDevice>,
    /// Android USB exclusive output (Settings → playback, the USB device's card; ADR 0047): the app drives the chosen
    /// USB audio device itself, bypassing the Android audio system. Off by default.
    #[serde(default)]
    pub android_usb_exclusive: bool,
    /// Hidden switch (no page): read the real mixer rate of the AudioTrack's thread through root or Shizuku (ADR 0048).
    /// On by default; nothing runs unless the user granted a privileged source. Off skips to the platform value.
    #[serde(default = "default_android_real_mixer_rate")]
    pub android_real_mixer_rate: bool,
    /// Android Bluetooth sample-rate follow (Settings -> playback; ADR 0051): at every track change the A2DP codec's
    /// sample rate is moved to the track's (nearest offered) rate through root or Shizuku. Off by default.
    #[serde(default)]
    pub android_bluetooth_rate_follow: bool,
    /// Android Bluetooth codec priority list (Settings -> playback -> Bluetooth; ADR 0052): on, the first codec of the
    /// stored order that the connected headset supports is applied through root or Shizuku; off, the list is inert.
    #[serde(default)]
    pub android_bluetooth_codec_custom: bool,
    /// The one codec order for every headset (codec keys `t<type>` / `x<id>`, best first); empty: never set.
    #[serde(default, deserialize_with = "deserialize_bluetooth_codec_order")]
    pub android_bluetooth_codec_order: Vec<String>,
    /// Android: the user asked to use root (the root check of the explanation panel; ADR 0048). `None`: never asked, so
    /// `su` is never run; the value an older build kept in SharedPreferences (`moe_mixer_rate`) is carried over once.
    #[serde(default)]
    pub android_root_opt_in: Option<bool>,
    /// Panel and dialog choices (see `UiPreferences`).
    #[serde(default)]
    pub ui_preferences: UiPreferences,
}

const BLUETOOTH_CODEC_ORDER_MAX_KEYS: usize = 32;

/// A codec key: `t` + a source codec type, or `x` + an extended codec id (digits only, at most 18).
pub fn valid_bluetooth_codec_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some('t' | 'x'))
        && key.len() >= 2
        && key.len() <= 19
        && chars.all(|c| c.is_ascii_digit())
}

/// The order as it is kept: valid keys only, first occurrence wins, at most a few dozen.
pub fn normalize_bluetooth_codec_keys(keys: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in keys {
        let key = key.trim();
        if valid_bluetooth_codec_key(key)
            && !out.iter().any(|seen| seen == key)
            && out.len() < BLUETOOTH_CODEC_ORDER_MAX_KEYS
        {
            out.push(key.to_owned());
        }
    }
    out
}

/// Reads a stored order leniently; anything that is not a list of strings is empty.
pub fn normalize_bluetooth_codec_order(value: Option<serde_json::Value>) -> Vec<String> {
    let Some(serde_json::Value::Array(items)) = value else {
        return Vec::new();
    };
    let keys: Vec<String> = items
        .into_iter()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect();
    normalize_bluetooth_codec_keys(&keys)
}

fn deserialize_bluetooth_codec_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(normalize_bluetooth_codec_order(value))
}

fn default_android_real_mixer_rate() -> bool {
    true
}

/// An Android output device as the user chose it (ADR 0044). `AudioDeviceInfo` ids change every time a device is
/// plugged in, so a device is known by its kind (a group of `AudioDeviceInfo` types, e.g. `usb`, `wired`, `bluetooth`)
/// and product name, plus the address for Bluetooth devices (two headsets of the same model).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidOutputDevice {
    pub kind: String,
    pub product_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

const ANDROID_OUTPUT_KIND_MAX_CHARS: usize = 32;
const ANDROID_OUTPUT_NAME_MAX_CHARS: usize = 256;
const ANDROID_OUTPUT_ADDRESS_MAX_CHARS: usize = 64;

/// The chosen device as it is stored: a kind of plain ASCII letters, a trimmed product name and an address only when
/// there is one. A device must be told apart by its name or its address: with neither (or a kind or name that is too
/// long) it is no choice at all, i.e. the system default.
pub fn normalize_android_output_device(
    device: Option<AndroidOutputDevice>,
) -> Option<AndroidOutputDevice> {
    let device = device?;
    let kind = device.kind.trim();
    if kind.is_empty()
        || kind.chars().count() > ANDROID_OUTPUT_KIND_MAX_CHARS
        || !kind.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    let product_name = device.product_name.trim();
    if product_name.chars().count() > ANDROID_OUTPUT_NAME_MAX_CHARS {
        return None;
    }
    let address = device
        .address
        .map(|address| address.trim().to_owned())
        .filter(|address| {
            !address.is_empty() && address.chars().count() <= ANDROID_OUTPUT_ADDRESS_MAX_CHARS
        });
    if product_name.is_empty() && address.is_none() {
        return None;
    }
    Some(AndroidOutputDevice {
        kind: kind.to_owned(),
        product_name: product_name.to_owned(),
        address,
    })
}

/// A stored choice that cannot be read is the system default, never a settings error.
fn lenient_android_output_device(value: Option<serde_json::Value>) -> Option<AndroidOutputDevice> {
    normalize_android_output_device(value.and_then(|value| serde_json::from_value(value).ok()))
}

fn deserialize_android_output_device<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AndroidOutputDevice>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(lenient_android_output_device(value))
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            theme: ThemeSettings::default(),
            lyrics_preferences: LyricsPreferences::default(),
            shuffle: false,
            repeat_mode: RepeatMode::Off,
            track_list_columns: TrackListColumnSettings::default(),
            artist_list_sort: ArtistListSort::default(),
            album_index_sort: AlbumIndexSort::default(),
            album_detail_sort: AlbumDetailSort::default(),
            now_playing_layout: NowPlayingLayout::A,
            now_playing_appearance_preferences: NowPlayingAppearancePreferences::default(),
            shuffle_mode: ShuffleMode::default(),
            resampling_mode: ResamplingMode::default(),
            dsee_hx: false,
            source_registry_authoritative: true,
            sources: Vec::new(),
            excluded_folders: Vec::new(),
            remote_accounts: Vec::new(),
            remote_excluded_folders: Vec::new(),
            remote_cache_limit_mb: default_remote_cache_limit_mb(),
            cover_cache_limit_mb: default_cover_cache_limit_mb(),
            window_geometry: None,
            shortcuts: ShortcutSettings::default(),
            resume_playback: false,
            ignored_update_version: None,
            dsd: DsdPlaybackSettings::default(),
            output_devices: Vec::new(),
            output_presets: default_output_presets(),
            output_exclusive: false,
            output_volume_sync: true,
            playback_volume: DEFAULT_PLAYBACK_VOLUME,
            library_source_scope: player_db::LibrarySourceScope::All,
            cover_zoom: CoverZoomSettings::default(),
            visualizer: VisualizerSettings::default(),
            openrgb: OpenRgbSettings::default(),
            last_page: LastPageSettings::default(),
            lyrics_search: LyricsSearchSettings::default(),
            lyrics_local_search: LyricsLocalSearchSettings::default(),
            taskbar_lyrics: TaskbarLyricsSettings::default(),
            floating_lyrics: FloatingLyricsSettings::default(),
            language: UiLanguage::default(),
            interface_font_family: None,
            android_output_device: None,
            android_usb_exclusive: false,
            android_real_mixer_rate: true,
            android_bluetooth_rate_follow: false,
            android_bluetooth_codec_custom: false,
            android_bluetooth_codec_order: Vec::new(),
            android_root_opt_in: None,
            ui_preferences: UiPreferences::default(),
        }
    }
}

impl AppSettings {
    /// Settings rebuilt from the SQLite rows of an older version (or after `settings.json` was lost). `playlist_ids`
    /// maps a playlist-file source to the playlist it feeds (SQLite keeps that in `playlist_file_sync_state`); a
    /// playlist source without one cannot be rebuilt and is left out, a folder source is kept as it is.
    pub fn from_legacy(
        theme: player_db::ThemePreferences,
        roots: Vec<LibraryRoot>,
        playlist_ids: &[(SourceId, PlaylistId)],
    ) -> Result<Self, SettingsError> {
        // The old row holds the old defaults until someone changes them: a look nobody chose gives way to the current
        // defaults instead of carrying the old ones over.
        let untouched = theme.background_hex.eq_ignore_ascii_case("#000000")
            && theme.accent_hex.eq_ignore_ascii_case("#55D9FF");
        let mut settings = Self {
            theme: if untouched {
                ThemeSettings::default()
            } else {
                ThemeSettings {
                    background_hex: theme.background_hex,
                    accent_hex: theme.accent_hex,
                    ..ThemeSettings::default()
                }
            },
            ..Self::default()
        };
        for root in &roots {
            if root.kind == MediaSourceKind::PlaylistFile {
                let Some((_, playlist_id)) = playlist_ids.iter().find(|(id, _)| *id == root.id)
                else {
                    eprintln!(
                        "舊版播放清單來源 {} 沒有對應的播放清單，未還原。",
                        root.display_name
                    );
                    continue;
                };
                settings.sources.push(SourceEntry {
                    id: root.id,
                    display_name: root.display_name.clone(),
                    enabled: root.enabled,
                    kind: SourceEntryKind::PlaylistFile {
                        playlist_id: *playlist_id,
                        path: StoredPath::from_locator(&root.locator)?,
                        tree_uri: None,
                        remote_account: None,
                    },
                });
            } else {
                settings.sources.push(SourceEntry::from_library_root(root)?);
            }
        }
        settings.validate()?;
        Ok(settings)
    }

    fn validate(&self) -> Result<(), SettingsError> {
        if self.schema_version != SETTINGS_SCHEMA_VERSION {
            return Err(SettingsError::UnsupportedVersion(self.schema_version));
        }
        validate_color(&self.theme.background_hex, "backgroundHex")?;
        validate_color(&self.theme.accent_hex, "accentHex")?;
        if self.theme.quick_settings_opacity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "quickSettingsOpacityPercent must be between 0 and 100".into(),
            ));
        }
        if self.theme.quick_settings_blur_px > 50 {
            return Err(SettingsError::InvalidData(
                "quickSettingsBlurPx must be between 0 and 50".into(),
            ));
        }
        if self.theme.main_background_blur_px > 50 {
            return Err(SettingsError::InvalidData(
                "mainBackgroundBlurPx must be between 0 and 50".into(),
            ));
        }
        if self.theme.main_background_opacity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "mainBackgroundOpacityPercent must be between 0 and 100".into(),
            ));
        }
        if !(1..=120).contains(&self.theme.slideshow_interval_minutes) {
            return Err(SettingsError::InvalidData(
                "slideshowIntervalMinutes must be between 1 and 120".into(),
            ));
        }
        if self.theme.auto_text_color_threshold_percent > 100 {
            return Err(SettingsError::InvalidData(
                "autoTextColorThresholdPercent must be between 0 and 100".into(),
            ));
        }
        if self.theme.border_opacity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "borderOpacityPercent must be between 0 and 100".into(),
            ));
        }
        if self.theme.divider_opacity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "dividerOpacityPercent must be between 0 and 100".into(),
            ));
        }
        if self.theme.main_background_clarity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "mainBackgroundClarityPercent must be between 0 and 100".into(),
            ));
        }
        if self.theme.cover_background_clarity_percent > 100 {
            return Err(SettingsError::InvalidData(
                "coverBackgroundClarityPercent must be between 0 and 100".into(),
            ));
        }
        self.lyrics_preferences.validate()?;
        self.now_playing_appearance_preferences.validate()?;
        self.track_list_columns.validate()?;
        self.shortcuts.validate()?;
        let mut ids = std::collections::HashSet::new();
        for source in &self.sources {
            if !ids.insert(source.id) {
                return Err(SettingsError::InvalidData(format!(
                    "duplicate source id {}",
                    source.id
                )));
            }
            if source.display_name.trim().is_empty() {
                return Err(SettingsError::InvalidData(
                    "source display name cannot be empty".into(),
                ));
            }
            if source.path().display_lossy().is_empty() {
                return Err(SettingsError::InvalidData(
                    "source path cannot be empty".into(),
                ));
            }
        }
        for excluded in &self.excluded_folders {
            if !ids.insert(excluded.id) {
                return Err(SettingsError::InvalidData(format!(
                    "duplicate excluded folder id {}",
                    excluded.id
                )));
            }
            if excluded.display_name.trim().is_empty() {
                return Err(SettingsError::InvalidData(
                    "excluded folder display name cannot be empty".into(),
                ));
            }
            if excluded.path.display_lossy().is_empty() {
                return Err(SettingsError::InvalidData(
                    "excluded folder path cannot be empty".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum SettingsError {
    Io(std::io::Error),
    Json(serde_json::Error),
    UnsupportedVersion(u32),
    InvalidData(String),
    Poisoned,
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "settings file I/O failed: {error}"),
            Self::Json(error) => write!(f, "settings JSON is invalid: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "settings schema version {version} is unsupported")
            }
            Self::InvalidData(message) => write!(f, "settings data is invalid: {message}"),
            Self::Poisoned => f.write_str("settings lock is poisoned"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<std::io::Error> for SettingsError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SettingsError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// 播放音量 when nothing was saved: full volume.
pub const DEFAULT_PLAYBACK_VOLUME: f64 = 1.0;

/// A saved 播放音量 made safe: missing or not a number gives the default, anything else is clamped to `0.0..=1.0`.
pub fn sanitize_playback_volume(value: Option<f64>) -> f64 {
    match value {
        Some(volume) if volume.is_finite() => volume.clamp(0.0, 1.0),
        _ => DEFAULT_PLAYBACK_VOLUME,
    }
}

pub struct SettingsStore {
    path: PathBuf,
    settings: Mutex<AppSettings>,
    recovery_warning: Option<String>,
}

impl SettingsStore {
    pub fn needs_legacy_import(path: &Path) -> bool {
        !path.exists() && !path.with_extension("migration-v1-done").exists()
    }

    pub fn open(path: impl Into<PathBuf>, legacy: AppSettings) -> Result<Self, SettingsError> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let migration_marker = path.with_extension("migration-v1-done");
        let backup_path = backup_path(&path);
        let (mut settings, mut recovery_warning, mut must_persist) = if path.exists() {
            match read_settings(&path) {
                Ok((settings, migrated)) => (settings, None, migrated),
                Err(SettingsError::UnsupportedVersion(version)) => {
                    return Err(SettingsError::UnsupportedVersion(version));
                }
                Err(primary_error) => {
                    archive_corrupt(&path)?;
                    match read_settings(&backup_path) {
                        Ok((settings, _)) => (
                            settings,
                            Some("設定檔無法讀取，已從上次有效備份還原。".to_owned()),
                            true,
                        ),
                        Err(_) => {
                            let settings = AppSettings {
                                source_registry_authoritative: false,
                                ..AppSettings::default()
                            };
                            (
                                settings,
                                Some(format!(
                                    "設定檔損毀且沒有可用備份，已載入預設值；來源同步暫停，請重新登記並確認來源。原檔已保留。詳情：{primary_error}"
                                )),
                                true,
                            )
                        }
                    }
                }
            }
        } else if backup_path.exists() {
            match read_settings(&backup_path) {
                Ok((settings, _)) => (
                    settings,
                    Some("設定檔遺失，已從上次有效備份還原。".to_owned()),
                    true,
                ),
                Err(SettingsError::UnsupportedVersion(version)) => {
                    return Err(SettingsError::UnsupportedVersion(version));
                }
                Err(backup_error) => {
                    let settings = AppSettings {
                        source_registry_authoritative: false,
                        ..AppSettings::default()
                    };
                    (
                        settings,
                        Some(format!(
                            "設定檔遺失且備份無效，已載入預設值；來源同步暫停，請重新登記並確認來源。未從 SQLite 還原可能已移除的來源。詳情：{backup_error}"
                        )),
                        true,
                    )
                }
            }
        } else if migration_marker.exists() {
            let settings = AppSettings {
                source_registry_authoritative: false,
                ..AppSettings::default()
            };
            (
                settings,
                Some(
                    "設定檔遺失且沒有可用備份，已載入預設值；來源同步暫停，請重新登記並確認來源。未從 SQLite 還原可能已移除的來源。"
                        .to_owned(),
                ),
                true,
            )
        } else {
            (legacy, None, true)
        };
        if must_persist
            && settings.theme.main_background_mode == MainBackgroundMode::SingleImage
            && !path
                .parent()
                .is_some_and(|directory| directory.join("background").is_file())
        {
            settings.theme.main_background_mode = MainBackgroundMode::Solid;
            must_persist = true;
        }
        if !settings.source_registry_authoritative && recovery_warning.is_none() {
            recovery_warning = Some(
                "來源清單尚未確認，來源同步暫停以保留既有曲庫。請重新登記所有來源並確認來源清單。"
                    .to_owned(),
            );
        }
        settings.validate()?;
        if must_persist {
            persist_settings(&path, &settings)?;
        }
        write_migration_marker(&migration_marker)?;
        Ok(Self {
            path,
            settings: Mutex::new(settings),
            recovery_warning,
        })
    }

    pub fn snapshot(&self) -> Result<AppSettings, SettingsError> {
        self.settings
            .lock()
            .map(|settings| settings.clone())
            .map_err(|_| SettingsError::Poisoned)
    }

    /// The source scope the library lists show now (all, local or remote songs), read from the settings themselves: the
    /// one place it is kept. Every list query and every queue built from a list passes it explicitly (ADR 0037).
    pub fn library_source_scope(&self) -> Result<player_db::LibrarySourceScope, SettingsError> {
        self.settings
            .lock()
            .map(|settings| settings.library_source_scope)
            .map_err(|_| SettingsError::Poisoned)
    }

    pub fn recovery_warning(&self) -> Option<String> {
        self.recovery_warning.clone()
    }

    pub fn source_registry_authoritative(&self) -> Result<bool, SettingsError> {
        self.settings
            .lock()
            .map(|settings| settings.source_registry_authoritative)
            .map_err(|_| SettingsError::Poisoned)
    }

    pub fn confirm_source_registry(&self) -> Result<AppSettings, SettingsError> {
        self.update(|settings| {
            settings.source_registry_authoritative = true;
            Ok(())
        })
    }

    pub(crate) fn data_directory(&self) -> Option<&Path> {
        self.path.parent()
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn update<F>(&self, change: F) -> Result<AppSettings, SettingsError>
    where
        F: FnOnce(&mut AppSettings) -> Result<(), SettingsError>,
    {
        let mut current = self.settings.lock().map_err(|_| SettingsError::Poisoned)?;
        let mut next = current.clone();
        change(&mut next)?;
        next.schema_version = SETTINGS_SCHEMA_VERSION;
        next.shuffle_mode = next.shuffle_mode.clamped();
        next.validate()?;
        persist_settings(&self.path, &next)?;
        *current = next.clone();
        Ok(next)
    }

    pub fn set_source_enabled(
        &self,
        id: SourceId,
        enabled: bool,
    ) -> Result<AppSettings, SettingsError> {
        self.update(|settings| {
            let source = settings
                .sources
                .iter_mut()
                .find(|source| source.id == id)
                .ok_or_else(|| SettingsError::InvalidData("source not found".into()))?;
            source.enabled = enabled;
            Ok(())
        })
    }

    pub fn upsert_source(&self, source: SourceEntry) -> Result<AppSettings, SettingsError> {
        self.update(|settings| {
            if let Some(existing) = settings
                .sources
                .iter_mut()
                .find(|item| item.id == source.id)
            {
                *existing = source;
            } else {
                settings.sources.push(source);
            }
            Ok(())
        })
    }

    pub fn remove_source(&self, id: SourceId) -> Result<(AppSettings, SourceEntry), SettingsError> {
        let mut removed = None;
        let settings = self.update(|settings| {
            let index = settings
                .sources
                .iter()
                .position(|source| source.id == id)
                .ok_or_else(|| SettingsError::InvalidData("source not found".into()))?;
            removed = Some(settings.sources.remove(index));
            Ok(())
        })?;
        Ok((settings, removed.expect("source removed in update")))
    }

    pub fn upsert_excluded_folder(
        &self,
        excluded: ExcludedFolderEntry,
    ) -> Result<AppSettings, SettingsError> {
        self.update(|settings| {
            if let Some(existing) = settings
                .excluded_folders
                .iter_mut()
                .find(|item| item.id == excluded.id)
            {
                *existing = excluded;
            } else {
                settings.excluded_folders.push(excluded);
            }
            Ok(())
        })
    }

    pub fn remove_excluded_folder(
        &self,
        id: SourceId,
    ) -> Result<(AppSettings, ExcludedFolderEntry), SettingsError> {
        let mut removed = None;
        let settings = self.update(|settings| {
            let index = settings
                .excluded_folders
                .iter()
                .position(|entry| entry.id == id)
                .ok_or_else(|| SettingsError::InvalidData("excluded folder not found".into()))?;
            removed = Some(settings.excluded_folders.remove(index));
            Ok(())
        })?;
        Ok((
            settings,
            removed.expect("excluded folder removed in update"),
        ))
    }

    #[cfg(test)]
    pub fn migration_marker(&self) -> PathBuf {
        self.path.with_extension("migration-v1-done")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSettings {
    schema_version: Option<u32>,
    theme: Option<ThemeSettings>,
    lyrics_preferences: Option<LyricsPreferences>,
    shuffle: Option<bool>,
    repeat_mode: Option<RepeatMode>,
    track_list_columns: Option<TrackListColumnSettings>,
    artist_list_sort: Option<ArtistListSort>,
    album_index_sort: Option<AlbumIndexSort>,
    album_detail_sort: Option<AlbumDetailSort>,
    now_playing_layout: Option<NowPlayingLayout>,
    now_playing_appearance_preferences: Option<NowPlayingAppearancePreferences>,
    shuffle_mode: Option<serde_json::Value>,
    resampling_mode: Option<serde_json::Value>,
    dsee_hx: Option<serde_json::Value>,
    source_registry_authoritative: Option<bool>,
    sources: Option<Vec<SourceEntry>>,
    excluded_folders: Option<Vec<ExcludedFolderEntry>>,
    remote_accounts: Option<serde_json::Value>,
    remote_excluded_folders: Option<serde_json::Value>,
    remote_cache_limit_mb: Option<u32>,
    cover_cache_limit_mb: Option<u32>,
    window_geometry: Option<WindowGeometry>,
    shortcuts: Option<serde_json::Value>,
    resume_playback: Option<bool>,
    ignored_update_version: Option<String>,
    dsd: Option<serde_json::Value>,
    output_devices: Option<serde_json::Value>,
    output_presets: Option<serde_json::Value>,
    output_exclusive: Option<bool>,
    output_volume_sync: Option<bool>,
    playback_volume: Option<f64>,
    library_source_scope: Option<serde_json::Value>,
    cover_zoom: Option<serde_json::Value>,
    visualizer: Option<serde_json::Value>,
    openrgb: Option<serde_json::Value>,
    last_page: Option<serde_json::Value>,
    lyrics_search: Option<serde_json::Value>,
    lyrics_local_search: Option<serde_json::Value>,
    taskbar_lyrics: Option<serde_json::Value>,
    floating_lyrics: Option<serde_json::Value>,
    language: Option<serde_json::Value>,
    interface_font_family: Option<serde_json::Value>,
    android_output_device: Option<serde_json::Value>,
    android_usb_exclusive: Option<bool>,
    android_real_mixer_rate: Option<bool>,
    android_bluetooth_rate_follow: Option<bool>,
    android_bluetooth_codec_custom: Option<bool>,
    android_bluetooth_codec_order: Option<serde_json::Value>,
    android_root_opt_in: Option<serde_json::Value>,
    ui_preferences: Option<serde_json::Value>,
}

/// Whether a settings file can be read as it is (the backup import checks a file before it is ever used).
pub fn check_settings_file(path: &Path) -> Result<(), SettingsError> {
    read_settings(path).map(|_| ())
}

fn read_settings(path: &Path) -> Result<(AppSettings, bool), SettingsError> {
    let mut input = String::new();
    File::open(path)?.read_to_string(&mut input)?;
    let mut value: serde_json::Value = serde_json::from_str(&input)?;
    let legacy_clarity_migrated = value
        .get_mut("theme")
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|theme| {
            let legacy = theme.remove("backgroundClarityPercent")?;
            theme
                .entry("mainBackgroundClarityPercent")
                .or_insert_with(|| legacy.clone());
            theme
                .entry("coverBackgroundClarityPercent")
                .or_insert(legacy);
            Some(())
        })
        .is_some();
    let raw: RawSettings = serde_json::from_value(value)?;
    let legacy_floating_position =
        floating_lyrics_has_legacy_position(raw.floating_lyrics.as_ref());
    let version = raw.schema_version.unwrap_or(0);
    if version > SETTINGS_SCHEMA_VERSION {
        return Err(SettingsError::UnsupportedVersion(version));
    }
    let mut settings = AppSettings {
        schema_version: SETTINGS_SCHEMA_VERSION,
        theme: raw.theme.unwrap_or_default(),
        lyrics_preferences: raw.lyrics_preferences.unwrap_or_default(),
        shuffle: raw.shuffle.unwrap_or(false),
        repeat_mode: raw.repeat_mode.unwrap_or(RepeatMode::Off),
        track_list_columns: repair_track_list_columns(raw.track_list_columns.unwrap_or_default()),
        artist_list_sort: raw.artist_list_sort.unwrap_or_default(),
        album_index_sort: raw.album_index_sort.unwrap_or_default(),
        album_detail_sort: raw.album_detail_sort.unwrap_or_default(),
        now_playing_layout: raw.now_playing_layout.unwrap_or(NowPlayingLayout::A),
        now_playing_appearance_preferences: raw
            .now_playing_appearance_preferences
            .unwrap_or_default(),
        shuffle_mode: lenient_shuffle_mode(raw.shuffle_mode),
        resampling_mode: lenient_resampling_mode(raw.resampling_mode),
        dsee_hx: matches!(raw.dsee_hx, Some(serde_json::Value::Bool(true))),
        source_registry_authoritative: raw.source_registry_authoritative.unwrap_or(true),
        sources: raw.sources.unwrap_or_default(),
        excluded_folders: raw.excluded_folders.unwrap_or_default(),
        remote_accounts: lenient_remote_accounts(raw.remote_accounts),
        remote_excluded_folders: lenient_remote_excluded(raw.remote_excluded_folders),
        remote_cache_limit_mb: clamp_remote_cache_limit_mb(
            raw.remote_cache_limit_mb
                .unwrap_or_else(default_remote_cache_limit_mb),
        ),
        cover_cache_limit_mb: clamp_cover_cache_limit_mb(
            raw.cover_cache_limit_mb
                .unwrap_or_else(default_cover_cache_limit_mb),
        ),
        window_geometry: raw.window_geometry,
        shortcuts: lenient_shortcuts(raw.shortcuts),
        resume_playback: raw.resume_playback.unwrap_or(false),
        ignored_update_version: raw
            .ignored_update_version
            .filter(|version| !version.is_empty()),
        dsd: lenient_dsd_settings(raw.dsd),
        output_devices: lenient_output_devices(raw.output_devices),
        output_presets: lenient_output_presets(raw.output_presets),
        output_exclusive: raw.output_exclusive.unwrap_or(false),
        output_volume_sync: raw.output_volume_sync.unwrap_or(true),
        playback_volume: sanitize_playback_volume(raw.playback_volume),
        library_source_scope: raw
            .library_source_scope
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default(),
        cover_zoom: lenient_cover_zoom(raw.cover_zoom),
        visualizer: lenient_visualizer(raw.visualizer.as_ref()),
        openrgb: lenient_openrgb(raw.openrgb.as_ref()),
        last_page: lenient_last_page(raw.last_page),
        lyrics_search: lenient_lyrics_search(raw.lyrics_search),
        lyrics_local_search: lenient_lyrics_local_search(raw.lyrics_local_search),
        taskbar_lyrics: lenient_taskbar_lyrics(raw.taskbar_lyrics),
        floating_lyrics: lenient_floating_lyrics(raw.floating_lyrics),
        language: lenient_language(raw.language),
        interface_font_family: lenient_font_family(raw.interface_font_family.as_ref()),
        android_output_device: lenient_android_output_device(raw.android_output_device),
        android_usb_exclusive: raw.android_usb_exclusive.unwrap_or(false),
        android_real_mixer_rate: raw.android_real_mixer_rate.unwrap_or(true),
        android_bluetooth_rate_follow: raw.android_bluetooth_rate_follow.unwrap_or(false),
        android_bluetooth_codec_custom: raw.android_bluetooth_codec_custom.unwrap_or(false),
        android_bluetooth_codec_order: normalize_bluetooth_codec_order(
            raw.android_bluetooth_codec_order,
        ),
        android_root_opt_in: raw
            .android_root_opt_in
            .as_ref()
            .and_then(serde_json::Value::as_bool),
        ui_preferences: lenient_ui_preferences(raw.ui_preferences),
    };
    // Former max was 64; clamp so older saved values still load.
    if settings.lyrics_preferences.line_gap_px > 50 {
        settings.lyrics_preferences.line_gap_px = 50;
    }
    // The font sizes used to start at 0; they now start at 1.
    settings.lyrics_preferences.primary_font_size_px =
        settings.lyrics_preferences.primary_font_size_px.max(1);
    settings.lyrics_preferences.auxiliary_scale_percent = settings
        .lyrics_preferences
        .auxiliary_scale_percent
        .clamp(1, 100);
    settings.validate()?;
    Ok((
        settings,
        version != SETTINGS_SCHEMA_VERSION || legacy_clarity_migrated || legacy_floating_position,
    ))
}

fn persist_settings(path: &Path, settings: &AppSettings) -> Result<(), SettingsError> {
    let serialized = serde_json::to_vec_pretty(settings)?;
    let mut contents = serialized;
    contents.push(b'\n');
    if path.exists() {
        let backup_temp = temporary_path(&backup_path(path));
        write_synced(&backup_temp, &fs::read(path)?)?;
        fs::rename(&backup_temp, backup_path(path))?;
    }
    let temp = temporary_path(path);
    write_synced(&temp, &contents)?;
    fs::rename(&temp, path)?;
    sync_parent(path);
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), SettingsError> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(SettingsError::Io(error));
    }
    Ok(())
}

fn temporary_path(target: &Path) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut name = target
        .file_name()
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from("settings"));
    name.push(format!(".tmp.{}.{}", std::process::id(), sequence));
    target.with_file_name(name)
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn archive_corrupt(path: &Path) -> Result<(), SettingsError> {
    let mut archive = path.as_os_str().to_os_string();
    archive.push(format!(
        ".corrupt.{}",
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::rename(path, PathBuf::from(archive))?;
    Ok(())
}

fn write_migration_marker(path: &Path) -> Result<(), SettingsError> {
    if path.exists() {
        return Ok(());
    }
    let temp = temporary_path(path);
    write_synced(&temp, format!("{SETTINGS_SCHEMA_VERSION}\n").as_bytes())?;
    fs::rename(temp, path)?;
    Ok(())
}

#[cfg(unix)]
fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) {}

fn validate_color(value: &str, field: &'static str) -> Result<(), SettingsError> {
    let bytes = value.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(SettingsError::InvalidData(format!(
            "{field} must be a six-digit hexadecimal color"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "moemusicplayer-settings-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test directory");
        path
    }

    fn source(path: StoredPath) -> SourceEntry {
        SourceEntry {
            id: SourceId::new(),
            display_name: "source".into(),
            enabled: true,
            kind: SourceEntryKind::PlaylistFile {
                playlist_id: PlaylistId::new(),
                path,
                tree_uri: None,
                remote_account: None,
            },
        }
    }

    #[test]
    fn legacy_main_background_zoom_is_ignored_and_not_serialized() {
        let settings: ThemeSettings = serde_json::from_value(serde_json::json!({
            "backgroundHex": "#000000",
            "accentHex": "#55D9FF",
            "mainBackgroundZoomPercent": 8
        }))
        .expect("load settings written by the version with background zoom");
        let saved = serde_json::to_value(settings).expect("serialize current theme settings");
        assert!(saved.get("mainBackgroundZoomPercent").is_none());
    }

    #[test]
    #[ignore = "isolated replay against an explicitly supplied settings copy"]
    fn preserved_settings_copy_loads_through_store_open() {
        let path = std::env::var_os("MOE_SETTINGS_STORE_FIXTURE")
            .expect("set MOE_SETTINGS_STORE_FIXTURE to an isolated settings copy");
        let path = PathBuf::from(path);
        let original_bytes = fs::read(&path).expect("read isolated settings copy");
        let (settings, migrated) = read_settings(&path).expect("parse preserved settings copy");
        assert!(
            !migrated,
            "the settings copy already uses the current schema"
        );
        assert!(settings.source_registry_authoritative);
        assert_eq!(settings.sources.len(), 2);
        assert!(matches!(
            &settings.sources[0].kind,
            SourceEntryKind::Folder { .. }
        ));
        assert!(matches!(
            &settings.sources[1].kind,
            SourceEntryKind::PlaylistFile { .. }
        ));

        let store = SettingsStore::open(&path, AppSettings::default())
            .expect("open isolated settings copy through the production store");
        assert_eq!(store.path(), path);
        assert_eq!(
            store.snapshot().expect("snapshot settings").sources.len(),
            2
        );
        assert!(store.source_registry_authoritative().unwrap());
        assert!(store.recovery_warning().is_none());
        assert_eq!(
            fs::read(&path).expect("settings remain unchanged"),
            original_bytes
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "read-only probe of logical and package-cache settings paths"]
    fn probe_live_settings_paths_without_opening_the_store() {
        fn final_handle_path(handle: std::os::windows::io::RawHandle) -> Option<String> {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetFinalPathNameByHandleW(
                    file: *mut std::ffi::c_void,
                    file_path: *mut u16,
                    file_path_size: u32,
                    flags: u32,
                ) -> u32;
            }

            let mut buffer = vec![0_u16; 32_768];
            let written = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    buffer.as_mut_ptr(),
                    u32::try_from(buffer.len()).ok()?,
                    0,
                )
            } as usize;
            if written == 0 || written >= buffer.len() {
                return None;
            }
            Some(String::from_utf16_lossy(&buffer[..written]))
        }

        fn probe(label: &str, path: &Path) {
            let path_metadata = match fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    eprintln!("settings_probe label={label} path={path:?} metadata_error={error}");
                    return;
                }
            };
            let canonical = fs::canonicalize(path).ok();
            let mut file = match File::open(path) {
                Ok(file) => file,
                Err(error) => {
                    eprintln!("settings_probe label={label} path={path:?} open_error={error}");
                    return;
                }
            };
            let handle_path = final_handle_path(file.as_raw_handle());
            let handle_metadata = file.metadata().ok();
            let mut bytes = Vec::new();
            if let Err(error) = file.read_to_end(&mut bytes) {
                eprintln!("settings_probe label={label} path={path:?} read_error={error}");
                return;
            }
            let settings_result = read_settings(path).map(|(settings, migrated)| {
                (
                    settings.sources.len(),
                    settings.source_registry_authoritative,
                    migrated,
                )
            });
            eprintln!(
                "settings_probe label={label} requested={path:?} canonical={canonical:?} handle_final={handle_path:?} path_len={} handle_len={:?} read_len={} loader={settings_result:?}",
                path_metadata.len(),
                handle_metadata.map(|metadata| metadata.len()),
                bytes.len(),
            );
        }

        use std::os::windows::io::AsRawHandle;

        let logical = PathBuf::from(
            std::env::var_os("MOE_SETTINGS_LOGICAL_PATH")
                .expect("set MOE_SETTINGS_LOGICAL_PATH to the Roaming settings path"),
        );
        let extended = PathBuf::from(
            std::env::var_os("MOE_SETTINGS_EXTENDED_PATH")
                .expect("set MOE_SETTINGS_EXTENDED_PATH to the extended Roaming path"),
        );
        let local_cache = PathBuf::from(
            std::env::var_os("MOE_SETTINGS_LOCALCACHE_PATH")
                .expect("set MOE_SETTINGS_LOCALCACHE_PATH to the LocalCache settings path"),
        );
        probe("logical-roaming", &logical);
        probe("extended-roaming", &extended);
        probe("direct-local-cache", &local_cache);
    }

    #[test]
    fn migration_from_legacy_sqlite_values_writes_a_versioned_json_file() {
        let directory = test_directory("legacy");
        let path = directory.join("settings.json");
        let root = LibraryRoot {
            id: SourceId::new(),
            kind: MediaSourceKind::WindowsFilesystem,
            display_name: "Music".into(),
            locator: MediaLocator::FileSystem(PathBuf::from(r"C:\音樂")),
            enabled: true,
        };
        let legacy = AppSettings::from_legacy(
            player_db::ThemePreferences {
                background_hex: "#102030".into(),
                accent_hex: "#ABCDEF".into(),
            },
            vec![root.clone()],
            &[],
        )
        .expect("convert legacy data");
        let store = SettingsStore::open(&path, legacy).expect("migrate settings");
        let settings = store.snapshot().expect("read migrated settings");
        assert_eq!(settings.theme.background_hex, "#102030");
        assert_eq!(settings.sources[0].id, root.id);
        assert!(store.migration_marker().exists());
        let reopened = SettingsStore::open(&path, AppSettings::default())
            .expect("open migrated JSON without importing legacy values again");
        assert_eq!(reopened.snapshot().unwrap(), settings);
    }

    #[test]
    fn actual_sqlite_theme_and_roots_migrate_once_to_json() {
        let directory = test_directory("sqlite-migration");
        let database = player_db::Database::open(directory.join("music.sqlite3"))
            .expect("open isolated SQLite database");
        database
            .set_theme_preferences(&player_db::ThemePreferences {
                background_hex: "#314159".into(),
                accent_hex: "#26A69A".into(),
            })
            .expect("set legacy theme");
        let root = database
            .add_library_root(
                MediaSourceKind::WindowsFilesystem,
                "日本語 音樂",
                MediaLocator::FileSystem(PathBuf::from(r"C:\音樂🎧")),
            )
            .expect("add legacy folder source");
        let legacy = AppSettings::from_legacy(
            database.get_theme_preferences().expect("read legacy theme"),
            database.library_roots().expect("read legacy roots"),
            &[],
        )
        .expect("convert SQLite settings");
        let settings_path = directory.join("settings.json");
        let store = SettingsStore::open(&settings_path, legacy).expect("persist migration");
        let migrated = store.snapshot().unwrap();
        assert_eq!(migrated.theme.background_hex, "#314159");
        assert_eq!(migrated.theme.accent_hex, "#26A69A");
        assert_eq!(migrated.sources.len(), 1);
        assert_eq!(migrated.sources[0].id, root.id);
        assert_eq!(migrated.sources[0].path().display_lossy(), r"C:\音樂🎧");

        let later_legacy = AppSettings::from_legacy(
            player_db::ThemePreferences {
                background_hex: "#000000".into(),
                accent_hex: "#55D9FF".into(),
            },
            vec![root],
            &[],
        )
        .expect("legacy still contains source");
        let reopened = SettingsStore::open(&settings_path, later_legacy).expect("reopen JSON");
        assert_eq!(reopened.snapshot().unwrap(), migrated);
    }

    #[test]
    fn legacy_playlist_sources_come_back_as_playlist_sources_and_an_untouched_look_takes_the_current_defaults(
    ) {
        let root = |kind, name: &str, path: &str| LibraryRoot {
            id: SourceId::new(),
            kind,
            display_name: name.to_owned(),
            locator: MediaLocator::FileSystem(PathBuf::from(path)),
            enabled: true,
        };
        let playlist = root(
            MediaSourceKind::PlaylistFile,
            "我的最愛",
            r"C:\UserData\MyLove.m3u8",
        );
        let orphan = root(
            MediaSourceKind::PlaylistFile,
            "沒有播放清單",
            r"C:\UserData\Orphan.m3u8",
        );
        let folder = root(MediaSourceKind::WindowsFilesystem, "Music", r"D:\Music");
        let playlist_id = PlaylistId::new();
        let rebuilt = AppSettings::from_legacy(
            player_db::ThemePreferences {
                background_hex: "#000000".into(),
                accent_hex: "#55D9FF".into(),
            },
            vec![playlist.clone(), orphan, folder.clone()],
            &[(playlist.id, playlist_id)],
        )
        .expect("convert SQLite settings");
        assert_eq!(
            rebuilt.sources.len(),
            2,
            "a playlist source with no playlist cannot be rebuilt"
        );
        assert!(matches!(
            &rebuilt.sources[0].kind,
            SourceEntryKind::PlaylistFile { playlist_id: id, .. } if *id == playlist_id
        ));
        assert_eq!(rebuilt.sources[0].id, playlist.id);
        assert!(matches!(
            rebuilt.sources[1].kind,
            SourceEntryKind::Folder { .. }
        ));
        assert_eq!(
            rebuilt.theme.accent_hex,
            ThemeSettings::default().accent_hex,
            "the old default look is not carried over"
        );
        let chosen = AppSettings::from_legacy(
            player_db::ThemePreferences {
                background_hex: "#314159".into(),
                accent_hex: "#26A69A".into(),
            },
            vec![folder],
            &[],
        )
        .expect("convert SQLite settings");
        assert_eq!(
            chosen.theme.accent_hex, "#26A69A",
            "a look somebody chose is kept"
        );
    }

    #[test]
    fn shuffle_and_repeat_modes_survive_restart() {
        let directory = test_directory("modes-restart");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.shuffle = true;
                settings.repeat_mode = RepeatMode::All;
                Ok(())
            })
            .expect("persist modes");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        let settings = reopened.snapshot().unwrap();
        assert!(settings.shuffle);
        assert_eq!(settings.repeat_mode, RepeatMode::All);
    }

    #[test]
    fn dsd_settings_default_normalise_and_roundtrip() {
        let defaults = DsdPlaybackSettings::default();
        assert_eq!((defaults.gain_db, defaults.output_rate_hz), (3.0, 176_400));
        let odd = DsdPlaybackSettings {
            gain_db: 40.0,
            output_rate_hz: 192_000,
            ..DsdPlaybackSettings::default()
        }
        .normalized();
        assert_eq!((odd.gain_db, odd.output_rate_hz), (6.0, 176_400));
        assert_eq!(
            DsdPlaybackSettings {
                gain_db: -0.2,
                output_rate_hz: 352_800,
                ..DsdPlaybackSettings::default()
            }
            .normalized()
            .gain_db,
            0.0
        );
        assert_eq!(
            DsdPlaybackSettings {
                gain_db: f32::NAN,
                output_rate_hz: 352_800,
                ..DsdPlaybackSettings::default()
            }
            .normalized()
            .gain_db,
            3.0
        );

        let directory = test_directory("dsd-settings");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(store.snapshot().unwrap().dsd, defaults);
        store
            .update(|settings| {
                settings.dsd = DsdPlaybackSettings {
                    gain_db: 5.0,
                    output_rate_hz: 352_800,
                    ..DsdPlaybackSettings::default()
                };
                Ok(())
            })
            .expect("persist DSD settings");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(
            reopened.snapshot().unwrap().dsd,
            DsdPlaybackSettings {
                gain_db: 5.0,
                output_rate_hz: 352_800,
                ..DsdPlaybackSettings::default()
            }
        );
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["dsd"]["gainDb"], 5.0);
        assert_eq!(persisted["dsd"]["outputRateHz"], 352_800);
        assert_eq!(persisted["dsd"]["dop"], false);
    }

    #[test]
    fn shuffle_mode_defaults_round_trips_and_falls_back() {
        assert_eq!(
            AppSettings::default().shuffle_mode,
            ShuffleMode::new(ShufflePreference::Less, 20)
        );
        let directory = test_directory("shuffle-mode");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        for preference in [
            ShufflePreference::Less,
            ShufflePreference::More,
            ShufflePreference::Newest,
            ShufflePreference::Oldest,
            ShufflePreference::LatestAdded,
            ShufflePreference::EarliestAdded,
            ShufflePreference::Random,
        ] {
            store
                .update(|settings| {
                    settings.shuffle_mode = ShuffleMode::new(preference, 63);
                    Ok(())
                })
                .expect("persist");
            let reopened =
                SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
            assert_eq!(
                reopened.snapshot().unwrap().shuffle_mode,
                ShuffleMode::new(preference, 63)
            );
        }
        // Out-of-range values are clamped when saved.
        let saved = store
            .update(|settings| {
                settings.shuffle_mode = ShuffleMode {
                    preference: ShufflePreference::LatestAdded,
                    randomness_percent: 0,
                };
                Ok(())
            })
            .expect("persist");
        assert_eq!(saved.shuffle_mode.randomness_percent, 1);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["shuffleMode"]["preference"], "latest_added");
        assert_eq!(persisted["shuffleMode"]["randomnessPercent"], 1);
    }

    #[test]
    fn shuffle_mode_loads_leniently() {
        let default = ShuffleMode::default();
        assert_eq!(lenient_shuffle_mode(None), default);
        assert_eq!(lenient_shuffle_mode(Some(serde_json::json!(7))), default);
        // Unknown preference -> less; the valid percent is kept.
        assert_eq!(
            lenient_shuffle_mode(Some(
                serde_json::json!({"preference": "sideways", "randomnessPercent": 55})
            )),
            ShuffleMode::new(ShufflePreference::Less, 55)
        );
        // Out-of-range or malformed percent -> clamped or default.
        assert_eq!(
            lenient_shuffle_mode(Some(
                serde_json::json!({"preference": "more", "randomnessPercent": 900})
            )),
            ShuffleMode::new(ShufflePreference::More, 100)
        );
        assert_eq!(
            lenient_shuffle_mode(Some(
                serde_json::json!({"preference": "newest", "randomnessPercent": -3})
            )),
            ShuffleMode::new(ShufflePreference::Newest, 1)
        );
        assert_eq!(
            lenient_shuffle_mode(Some(
                serde_json::json!({"preference": "oldest", "randomnessPercent": "x"})
            )),
            ShuffleMode::new(ShufflePreference::Oldest, 20)
        );
    }

    #[test]
    fn now_playing_settings_tab_is_a_remembered_ui_preference() {
        let read = lenient_ui_preferences(Some(
            serde_json::json!({"nowPlayingSettingsTab": "shuffle"}),
        ));
        assert_eq!(read.now_playing_settings_tab.as_deref(), Some("shuffle"));
        let bad =
            lenient_ui_preferences(Some(serde_json::json!({"nowPlayingSettingsTab": "other"})));
        assert_eq!(bad.now_playing_settings_tab, None);
        let rgb = lenient_ui_preferences(Some(serde_json::json!({"nowPlayingSettingsTab": "rgb"})));
        assert_eq!(rgb.now_playing_settings_tab.as_deref(), Some("rgb"));
    }

    #[test]
    fn output_settings_tab_is_a_remembered_ui_preference() {
        for tab in OUTPUT_SETTINGS_TABS {
            let read = lenient_ui_preferences(Some(serde_json::json!({"outputSettingsTab": tab})));
            assert_eq!(read.output_settings_tab.as_deref(), Some(tab));
        }
        let bad = lenient_ui_preferences(Some(serde_json::json!({"outputSettingsTab": "other"})));
        assert_eq!(bad.output_settings_tab, None);
        assert_eq!(
            lenient_ui_preferences(Some(serde_json::json!({"outputSettingsTab": 3})))
                .output_settings_tab,
            None
        );
    }

    #[test]
    fn the_volume_link_is_on_by_default_and_survives_restart() {
        let directory = test_directory("volume-sync");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert!(store.snapshot().unwrap().output_volume_sync);
        store
            .update(|settings| {
                settings.output_volume_sync = false;
                Ok(())
            })
            .expect("persist");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(!reopened.snapshot().unwrap().output_volume_sync);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["outputVolumeSync"], false);
    }

    #[test]
    fn the_playback_volume_defaults_to_full_survives_restart_and_is_sanitized() {
        let directory = test_directory("playback-volume");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(store.snapshot().unwrap().playback_volume, 1.0);
        store
            .update(|settings| {
                settings.playback_volume = 0.35;
                Ok(())
            })
            .expect("persist");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(reopened.snapshot().unwrap().playback_volume, 0.35);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["playbackVolume"], 0.35);

        assert_eq!(sanitize_playback_volume(None), 1.0);
        assert_eq!(sanitize_playback_volume(Some(f64::NAN)), 1.0);
        assert_eq!(sanitize_playback_volume(Some(f64::INFINITY)), 1.0);
        assert_eq!(sanitize_playback_volume(Some(-0.5)), 0.0);
        assert_eq!(sanitize_playback_volume(Some(3.0)), 1.0);
        assert_eq!(sanitize_playback_volume(Some(0.0)), 0.0);

        // An old file without the key, and one with an out-of-range value.
        std::fs::write(&path, br#"{"outputVolumeSync": true}"#).unwrap();
        let old = SettingsStore::open(&path, AppSettings::default()).expect("old file");
        assert_eq!(old.snapshot().unwrap().playback_volume, 1.0);
        std::fs::write(&path, br#"{"playbackVolume": 7}"#).unwrap();
        let wild = SettingsStore::open(&path, AppSettings::default()).expect("wild file");
        assert_eq!(wild.snapshot().unwrap().playback_volume, 1.0);
    }

    #[test]
    fn dop_is_off_by_default_and_survives_restart() {
        assert!(!DsdPlaybackSettings::default().dop);
        assert!(
            !lenient_dsd_settings(Some(serde_json::json!({"gainDb": 3}))).dop,
            "an old file has no dop key"
        );
        assert!(lenient_dsd_settings(Some(serde_json::json!({"dop": true}))).dop);
        assert!(
            !lenient_dsd_settings(Some(serde_json::json!({"dop": "yes"}))).dop,
            "junk is off"
        );
        let directory = test_directory("dsd-dop");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.dsd.dop = true;
                Ok(())
            })
            .expect("persist");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.snapshot().unwrap().dsd.dop);
    }

    #[test]
    fn no_native_dsd256_is_off_by_default_and_survives_restart() {
        assert!(!DsdPlaybackSettings::default().no_native_dsd256);
        assert!(!lenient_dsd_settings(Some(serde_json::json!({"gainDb": 3}))).no_native_dsd256);
        assert!(
            lenient_dsd_settings(Some(serde_json::json!({"noNativeDsd256": true})))
                .no_native_dsd256
        );
        assert!(
            !lenient_dsd_settings(Some(serde_json::json!({"noNativeDsd256": "yes"})))
                .no_native_dsd256
        );
        let directory = test_directory("dsd-no-native-256");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.dsd.no_native_dsd256 = true;
                Ok(())
            })
            .expect("persist");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.snapshot().unwrap().dsd.no_native_dsd256);
    }

    #[test]
    fn native_dsd_passthrough_is_off_by_default_with_byte_order_a_and_survives_restart() {
        let defaults = DsdPlaybackSettings::default();
        assert!(!defaults.native_passthrough);
        assert_eq!(defaults.native_byte_order, DsdNativeByteOrder::A);
        // A file written before the feature has neither key.
        let old = lenient_dsd_settings(Some(serde_json::json!({"gainDb": 4, "dop": true})));
        assert!(!old.native_passthrough && old.dop);
        assert_eq!(old.native_byte_order, DsdNativeByteOrder::A);
        let on = lenient_dsd_settings(Some(
            serde_json::json!({"nativePassthrough": true, "nativeByteOrder": "b"}),
        ));
        assert!(on.native_passthrough);
        assert_eq!(on.native_byte_order, DsdNativeByteOrder::B);
        // Junk falls back field by field.
        let junk = lenient_dsd_settings(Some(
            serde_json::json!({"nativePassthrough": "yes", "nativeByteOrder": 7}),
        ));
        assert!(!junk.native_passthrough);
        assert_eq!(junk.native_byte_order, DsdNativeByteOrder::A);
        assert_eq!(
            lenient_dsd_settings(Some(serde_json::json!({"nativeByteOrder": "x"})))
                .native_byte_order,
            DsdNativeByteOrder::A
        );
        assert_eq!(
            lenient_dsd_settings(Some(serde_json::json!({"nativeByteOrder": "B"})))
                .native_byte_order,
            DsdNativeByteOrder::B
        );
        // Normalising keeps both.
        let kept = DsdPlaybackSettings {
            native_passthrough: true,
            native_byte_order: DsdNativeByteOrder::B,
            ..DsdPlaybackSettings::default()
        }
        .normalized();
        assert!(kept.native_passthrough);
        assert_eq!(kept.native_byte_order, DsdNativeByteOrder::B);

        let directory = test_directory("dsd-native");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.dsd.native_passthrough = true;
                settings.dsd.native_byte_order = DsdNativeByteOrder::B;
                Ok(())
            })
            .expect("persist");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        let dsd = reopened.snapshot().unwrap().dsd;
        assert!(dsd.native_passthrough);
        assert_eq!(dsd.native_byte_order, DsdNativeByteOrder::B);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["dsd"]["nativePassthrough"], true);
        assert_eq!(persisted["dsd"]["nativeByteOrder"], "b");
    }

    #[test]
    fn openrgb_defaults_match_the_shared_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/openrgb-settings-defaults.json"
        ))
        .unwrap();
        assert_eq!(
            serde_json::to_value(OpenRgbSettings::default()).unwrap(),
            fixture["defaults"]
        );
        let range = |name: &str| {
            let pair = fixture["ranges"][name].as_array().unwrap();
            (pair[0].as_u64().unwrap(), pair[1].as_u64().unwrap())
        };
        let wide = |(a, b): (u8, u8)| (u64::from(a), u64::from(b));
        assert_eq!(
            range("brightnessPercent"),
            wide(OpenRgbEffect::BRIGHTNESS_PERCENT_RANGE)
        );
        assert!(
            fixture["ranges"].get("sensitivityPercent").is_none(),
            "the lighting has no sound sensitivity setting"
        );
        assert_eq!(
            range("smoothingPercent"),
            wide(OpenRgbEffect::SMOOTHING_PERCENT_RANGE)
        );
        assert!(
            fixture["ranges"].get("floorPercent").is_none()
                && fixture["defaults"]["effect"].get("floorPercent").is_none(),
            "the lighting has no floor glow setting"
        );
        assert_eq!(
            range("rhythmPercent"),
            wide(OpenRgbEffect::RHYTHM_PERCENT_RANGE)
        );
        assert_eq!(
            range("flowSpeedPercent"),
            wide(OpenRgbEffect::FLOW_SPEED_PERCENT_RANGE)
        );
        assert_eq!(range("port"), (1, 65535));
        let names = |name: &str, values: Vec<serde_json::Value>| {
            assert_eq!(fixture[name], serde_json::Value::Array(values), "{name}");
        };
        names(
            "effectKinds",
            [
                OpenRgbEffectKind::Performance,
                OpenRgbEffectKind::Flow,
                OpenRgbEffectKind::Pulse,
                OpenRgbEffectKind::Comet,
                OpenRgbEffectKind::Spectrum,
            ]
            .map(|kind| serde_json::to_value(kind).unwrap())
            .to_vec(),
        );
        names(
            "colorModes",
            [OpenRgbColorMode::Palette, OpenRgbColorMode::Rainbow]
                .map(|mode| serde_json::to_value(mode).unwrap())
                .to_vec(),
        );
        let visualizer = VisualizerSettings::default();
        assert_eq!(
            OpenRgbEffect::default().kind,
            OpenRgbEffectKind::Performance,
            "the performance is the default effect"
        );
        assert_eq!(
            OpenRgbEffect::default().smoothing_percent,
            visualizer.particles.smoothing_percent
        );
    }

    #[test]
    fn openrgb_settings_are_lenient_and_new_devices_are_checked() {
        assert_eq!(lenient_openrgb(None), OpenRgbSettings::default());
        assert_eq!(
            lenient_openrgb(Some(&serde_json::json!("x"))),
            OpenRgbSettings::default()
        );
        let read = lenient_openrgb(Some(&serde_json::json!({
            "enabled": true,
            "host": "  192.168.1.5 ",
            "port": 7000,
            "devices": [
                { "name": "Board", "location": "HID: 1", "enabled": false },
                { "name": "Board", "location": "HID: 1", "enabled": true },
                { "name": "Broken" },
                "nope"
            ],
            "effect": { "colorMode": "rainbow", "brightnessPercent": 0, "sensitivityPercent": 500,
                        "smoothingPercent": -4, "floorPercent": 33.4 }
        })));
        assert!(read.enabled);
        assert_eq!(read.host, "192.168.1.5");
        assert_eq!(read.port, 7000);
        assert_eq!(
            read.devices.len(),
            1,
            "malformed and repeated entries are dropped"
        );
        assert!(!read.device_enabled("Board", "HID: 1"));
        assert!(
            read.device_enabled("Board", "HID: 2"),
            "a new device is checked"
        );
        assert_eq!(read.effect.color_mode, OpenRgbColorMode::Rainbow);
        assert_eq!(read.effect.brightness_percent, 1);
        // The removed sound sensitivity is ignored when read and not written back.
        let saved = serde_json::to_value(&read).unwrap();
        assert!(saved["effect"].get("sensitivityPercent").is_none());
        assert_eq!(saved["effect"]["brightnessPercent"], 1);
        assert_eq!(read.effect.smoothing_percent, 0);
        // The removed floor glow setting is ignored too.
        assert!(saved["effect"].get("floorPercent").is_none());
        let bad = lenient_openrgb(Some(&serde_json::json!({
            "host": "has space", "port": 0, "effect": { "colorMode": "plaid" }
        })));
        assert_eq!(bad.host, OpenRgbSettings::DEFAULT_HOST);
        assert_eq!(bad.port, OpenRgbSettings::DEFAULT_PORT);
        assert_eq!(bad.effect.color_mode, OpenRgbEffect::DEFAULT_COLOR_MODE);
        // An old settings file without the key reads the defaults; a saved value comes back.
        let directory = test_directory("openrgb");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(
            store.snapshot().unwrap().openrgb,
            OpenRgbSettings::default()
        );
        store
            .update(|settings| {
                settings.openrgb = read.clone();
                Ok(())
            })
            .unwrap();
        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(reopened.snapshot().unwrap().openrgb, read);
    }

    #[test]
    fn openrgb_performance_parts_default_on_and_round_trip() {
        let defaults = OpenRgbEffect::default();
        assert!(
            defaults.performance_drums
                && defaults.performance_voice
                && defaults.performance_shimmer
        );
        // A file written before the parts existed reads every part as on.
        let old = lenient_openrgb(Some(&serde_json::json!({
            "effect": { "kind": "performance", "colorMode": "rainbow" }
        })));
        assert!(old.effect.performance_drums);
        assert!(old.effect.performance_voice);
        assert!(old.effect.performance_shimmer);
        let derived: OpenRgbEffect = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(derived, defaults, "the derived reader agrees");
        // Each part is kept on its own; a value that is not a boolean reads as on.
        let read = lenient_openrgb(Some(&serde_json::json!({
            "effect": { "performanceDrums": false, "performanceVoice": "no", "performanceShimmer": false }
        })));
        assert!(!read.effect.performance_drums);
        assert!(read.effect.performance_voice);
        assert!(!read.effect.performance_shimmer);
        let saved = serde_json::to_value(&read).unwrap();
        assert_eq!(saved["effect"]["performanceDrums"], false);
        assert_eq!(saved["effect"]["performanceVoice"], true);
        assert_eq!(saved["effect"]["performanceShimmer"], false);
        assert_eq!(
            read.effect.normalized(),
            read.effect,
            "normalizing keeps the parts"
        );
        // Through the settings file itself (the file the backup carries).
        let directory = test_directory("openrgb-performance-parts");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        store
            .update(|settings| {
                settings.openrgb = read.clone();
                Ok(())
            })
            .unwrap();
        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(reopened.snapshot().unwrap().openrgb, read);
    }

    #[test]
    fn openrgb_lighting_effect_settings_migrate_and_clamp() {
        let defaults = OpenRgbEffect::default();
        // A settings file written before the named effects: `gradient` is the palette, the new fields take their
        // defaults and a device entry without `reversed` is not reversed.
        let old = lenient_openrgb(Some(&serde_json::json!({
            "devices": [{ "name": "Strip", "location": "HID: 1", "enabled": true }],
            "effect": { "colorMode": "gradient", "brightnessPercent": 80, "sensitivityPercent": 100,
                        "smoothingPercent": 60, "floorPercent": 10 }
        })));
        assert_eq!(old.effect.color_mode, OpenRgbColorMode::Palette);
        assert_eq!(old.effect.kind, OpenRgbEffect::DEFAULT_KIND);
        assert_eq!(
            old.effect.rhythm_percent,
            OpenRgbEffect::DEFAULT_RHYTHM_PERCENT
        );
        assert_eq!(
            old.effect.flow_speed_percent,
            OpenRgbEffect::DEFAULT_FLOW_SPEED_PERCENT
        );
        assert_eq!(old.effect.brightness_percent, 80);
        assert_eq!(old.devices.len(), 1);
        assert!(!old.devices[0].reversed);
        assert!(!old.device_reversed("Strip", "HID: 1"));
        let saved = serde_json::to_value(&old).unwrap();
        assert_eq!(
            saved["effect"]["colorMode"], "palette",
            "saved as palette afterwards"
        );
        assert_eq!(saved["devices"][0]["reversed"], false);
        // The same through the settings file itself.
        let directory = test_directory("openrgb-effects");
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "openrgb": { "effect": { "colorMode": "gradient" } }
            }))
            .unwrap(),
        )
        .unwrap();
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(
            store.snapshot().unwrap().openrgb.effect,
            OpenRgbEffect {
                color_mode: OpenRgbColorMode::Palette,
                ..defaults
            }
        );
        // The removed accent choice (the owner's decision): a stored `accent` loads as the palette and is written
        // back as `palette`.
        let directory = test_directory("openrgb-accent-colour");
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "openrgb": { "effect": { "colorMode": "accent" } }
            }))
            .unwrap(),
        )
        .unwrap();
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        let loaded = store.snapshot().unwrap().openrgb;
        assert_eq!(loaded.effect.color_mode, OpenRgbColorMode::Palette);
        assert_eq!(
            serde_json::to_value(&loaded).unwrap()["effect"]["colorMode"],
            "palette"
        );
        // A file from before the sound sensitivity and the floor glow setting were removed, on an effect the settings
        // page no longer offers: it loads, the effect stays (no migration), every other value is kept and the next
        // save drops both keys.
        let directory = test_directory("openrgb-old-sensitivity");
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "openrgb": {
                    "enabled": true,
                    "host": "192.168.1.5",
                    "devices": [{ "name": "Strip", "location": "HID: 1", "enabled": false, "reversed": true }],
                    "effect": { "kind": "pulse", "colorMode": "rainbow", "rhythmPercent": 35,
                                "flowSpeedPercent": 80, "brightnessPercent": 60, "smoothingPercent": 20,
                                "sensitivityPercent": 40, "floorPercent": 25, "performanceVoice": false }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        let loaded = store.snapshot().unwrap().openrgb;
        assert_eq!(
            loaded.effect,
            OpenRgbEffect {
                kind: OpenRgbEffectKind::Pulse,
                color_mode: OpenRgbColorMode::Rainbow,
                rhythm_percent: 35,
                flow_speed_percent: 80,
                brightness_percent: 60,
                smoothing_percent: 20,
                performance_voice: false,
                ..defaults
            }
        );
        assert!(loaded.enabled);
        assert_eq!(loaded.host, "192.168.1.5");
        assert!(!loaded.device_enabled("Strip", "HID: 1"));
        assert!(loaded.device_reversed("Strip", "HID: 1"));
        // An old backup carries the same file: the import's check accepts it, and an `AppSettings` deserialized
        // directly reads the same values.
        check_settings_file(&path).expect("an old backup's settings file is still valid");
        let mut direct = serde_json::to_value(AppSettings::default()).unwrap();
        direct["openrgb"] =
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()
                ["openrgb"]
                .clone();
        let direct: AppSettings = serde_json::from_value(direct).unwrap();
        assert_eq!(direct.openrgb, loaded);
        store.update(|_| Ok(())).unwrap();
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["openrgb"]["effect"]["kind"], "pulse");
        assert_eq!(persisted["openrgb"]["effect"]["brightnessPercent"], 60);
        for removed in ["sensitivityPercent", "floorPercent"] {
            assert!(
                persisted["openrgb"]["effect"].get(removed).is_none(),
                "{removed} is dropped by the next save"
            );
        }
        assert_eq!(
            SettingsStore::open(&path, AppSettings::default())
                .unwrap()
                .snapshot()
                .unwrap()
                .openrgb,
            loaded
        );
        // Stored values come back; percentages are clamped; an unknown effect or a malformed number is the default.
        let read = lenient_openrgb(Some(&serde_json::json!({
            "devices": [
                { "name": "Strip", "location": "HID: 1", "enabled": false, "reversed": true },
                { "name": "Fan", "location": "HID: 2", "enabled": true, "reversed": "yes" }
            ],
            "effect": { "kind": "comet", "colorMode": "accent", "rhythmPercent": 500, "flowSpeedPercent": -3 }
        })));
        assert_eq!(read.effect.kind, OpenRgbEffectKind::Comet);
        assert_eq!(
            read.effect.color_mode,
            OpenRgbColorMode::Palette,
            "the removed accent choice reads as the palette"
        );
        assert_eq!(read.effect.rhythm_percent, 100);
        assert_eq!(read.effect.flow_speed_percent, 0);
        assert_eq!(read.devices.len(), 1, "a malformed entry is dropped");
        assert!(read.device_reversed("Strip", "HID: 1"));
        assert!(!read.device_enabled("Strip", "HID: 1"));
        assert!(
            !read.device_reversed("Fan", "HID: 2"),
            "a device that is not listed is not reversed"
        );
        // Every kind is a valid stored value, the ones the settings page does not offer included (no migration).
        for kind in ["performance", "flow", "pulse", "comet", "spectrum"] {
            let effect =
                lenient_openrgb(Some(&serde_json::json!({ "effect": { "kind": kind } }))).effect;
            assert_eq!(serde_json::to_value(effect.kind).unwrap(), kind);
        }
        let bad = lenient_openrgb(Some(&serde_json::json!({
            "effect": { "kind": "strobe", "rhythmPercent": "loud", "flowSpeedPercent": 49.6 }
        })));
        assert_eq!(bad.effect.kind, OpenRgbEffect::DEFAULT_KIND);
        assert_eq!(
            bad.effect.rhythm_percent,
            OpenRgbEffect::DEFAULT_RHYTHM_PERCENT
        );
        assert_eq!(bad.effect.flow_speed_percent, 50);
        assert_eq!(
            OpenRgbEffect {
                rhythm_percent: 255,
                flow_speed_percent: 255,
                ..defaults
            }
            .normalized(),
            OpenRgbEffect {
                rhythm_percent: 100,
                flow_speed_percent: 100,
                ..defaults
            }
        );
    }

    #[test]
    fn visualizer_defaults_match_the_shared_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/visualizer-settings-defaults.json"
        ))
        .unwrap();
        assert_eq!(
            serde_json::to_value(VisualizerSettings::default()).unwrap(),
            fixture["defaults"]
        );
        let range = |name: &str| {
            let pair = fixture["ranges"][name].as_array().unwrap();
            (
                pair[0].as_u64().unwrap() as u8,
                pair[1].as_u64().unwrap() as u8,
            )
        };
        assert_eq!(
            VisualizerSettings::OPACITY_PERCENT_RANGE,
            range("opacityPercent")
        );
        assert_eq!(
            VisualizerSettings::SMOOTHING_PERCENT_RANGE,
            range("smoothingPercent")
        );
        assert_eq!(
            VisualizerSettings::SPEED_PERCENT_RANGE,
            range("speedPercent")
        );
        assert_eq!(
            VisualizerSettings::HEIGHT_PERCENT_RANGE,
            range("heightPercent")
        );
        assert_eq!(
            VisualizerSettings::POSITION_PERCENT_RANGE,
            range("positionPercent")
        );
        assert_eq!(
            VisualizerSettings::POSITION_PERCENT_RANGE,
            range("pairPositionPercent")
        );
        assert_eq!(VisualizerSettings::LANE_COUNT_RANGE, range("laneCount"));
        assert_eq!(VisualizerSettings::GAP_PERCENT_RANGE, range("gapPercent"));
        assert_eq!(VisualizerSettings::GLOW_PERCENT_RANGE, range("glowPercent"));
        assert!(
            fixture["ranges"].get("lineWidthPercent").is_none(),
            "the thin line's thickness is fixed"
        );
        for value in fixture["shapes"].as_array().unwrap() {
            let parsed: VisualizerWaveShape = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), value);
        }
        assert!(
            fixture.get("colorModes").is_none(),
            "the waveform colour is always the gradient"
        );
        assert!(
            fixture.get("fillStyles").is_none(),
            "a fill is always dense at its far boundary"
        );
        assert!(
            fixture.get("fillDirections").is_none(),
            "the fill side follows the peak direction"
        );
        for value in fixture["singleDirections"].as_array().unwrap() {
            let parsed: VisualizerWaveSingleDirection =
                serde_json::from_value(value.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), value);
        }
        for value in fixture["pairDirections"].as_array().unwrap() {
            let parsed: VisualizerWavePairDirection =
                serde_json::from_value(value.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), value);
        }
        for value in fixture["orientations"].as_array().unwrap() {
            let parsed: VisualizerWaveOrientation = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), value);
        }
        let angle = fixture["ranges"]["angleDeg"].as_array().unwrap();
        assert_eq!(
            VisualizerSettings::ANGLE_DEG_RANGE,
            (
                angle[0].as_u64().unwrap() as u16,
                angle[1].as_u64().unwrap() as u16
            )
        );
        for style in fixture["styles"].as_array().unwrap() {
            let parsed: VisualizerStyle = serde_json::from_value(style.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), style);
        }
        for mode in fixture["spreadModes"].as_array().unwrap() {
            let parsed: VisualizerSpreadMode = serde_json::from_value(mode.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), mode);
        }
        for mode in fixture["presetModes"].as_array().unwrap() {
            let parsed: VisualizerPresetMode = serde_json::from_value(mode.clone()).unwrap();
            assert_eq!(&serde_json::to_value(parsed).unwrap(), mode);
        }
        let pair = |name: &str| {
            let pair = fixture["ranges"][name].as_array().unwrap();
            (pair[0].as_u64().unwrap(), pair[1].as_u64().unwrap())
        };
        assert_eq!(
            pair("cycleSeconds"),
            (
                u64::from(VisualizerSettings::CYCLE_SECONDS_RANGE.0),
                u64::from(VisualizerSettings::CYCLE_SECONDS_RANGE.1)
            )
        );
        assert_eq!(
            pair("blendSeconds"),
            (
                u64::from(VisualizerSettings::BLEND_SECONDS_RANGE.0),
                u64::from(VisualizerSettings::BLEND_SECONDS_RANGE.1)
            )
        );
        assert_eq!(
            fixture["ranges"]["fixedPresetMaxChars"],
            VisualizerSettings::FIXED_PRESET_MAX_CHARS
        );
        // The keys each style stores are the table of ADR 0056.
        let keys = |value: &serde_json::Value| {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let saved = serde_json::to_value(VisualizerSettings::default()).unwrap();
        for style in fixture["styles"].as_array().unwrap() {
            let style = style.as_str().unwrap();
            let mut expected: Vec<String> = fixture["styleKeys"][style]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap().to_owned())
                .collect();
            expected.sort();
            assert_eq!(keys(&saved[style]), expected, "{style}");
        }
    }

    #[test]
    fn visualizer_settings_are_clamped_and_lenient() {
        assert_eq!(lenient_visualizer(None), VisualizerSettings::default());
        assert_eq!(
            lenient_visualizer(Some(&serde_json::json!("x"))),
            VisualizerSettings::default()
        );
        let read = lenient_visualizer(Some(&serde_json::json!({
            "enabled": false,
            "style": "particles",
            "ribbons": { "speedPercent": 5, "sensitivityPercent": 0, "opacityPercent": 300, "smoothingPercent": -5 },
            "particles": {
                "spreadMode": "linear",
                "angleDeg": 400,
                "speedPercent": 150,
                "sensitivityPercent": 40,
                "opacityPercent": 30,
                "smoothingPercent": 10,
            },
            "ring": { "speedPercent": 999, "opacityPercent": 0, "smoothingPercent": 101, "sensitivityPercent": 5 },
        })));
        assert_eq!(
            read,
            VisualizerSettings {
                enabled: false,
                style: VisualizerStyle::Particles,
                ribbons: VisualizerRibbons {
                    speed_percent: 10,
                    opacity_percent: 100,
                    smoothing_percent: 0,
                },
                particles: VisualizerParticles {
                    speed_percent: 150,
                    opacity_percent: 30,
                    smoothing_percent: 10,
                    spread_mode: VisualizerSpreadMode::Linear,
                    angle_deg: 360,
                },
                ring: VisualizerRing {
                    speed_percent: 200,
                    opacity_percent: 1,
                    smoothing_percent: 100,
                },
                milkdrop: VisualizerMilkdrop::default(),
                waveform: VisualizerWaveform::default(),
            }
        );
        let partial = lenient_visualizer(Some(&serde_json::json!({
            "style": "stars",
            "ribbons": { "opacityPercent": "half", "sensitivityPercent": 20.4 },
            "particles": { "spreadMode": 3, "angleDeg": -20, "speedPercent": 999 },
        })));
        assert_eq!(partial.style, VisualizerStyle::Ring);
        assert_eq!(
            lenient_visualizer(Some(&serde_json::json!({ "style": "ring" }))).style,
            VisualizerStyle::Ring
        );
        // The ribbons entry is hidden while it is redesigned: a stored `ribbons` reads as `ring`, and its own values
        // are kept for when it comes back.
        let ribbons = lenient_visualizer(Some(&serde_json::json!({
            "style": "ribbons",
            "ribbons": { "opacityPercent": 30 },
        })));
        assert_eq!(ribbons.style, VisualizerStyle::Ring);
        assert_eq!(ribbons.ribbons.opacity_percent, 30);
        assert_eq!(VisualizerStyle::Ribbons.shown(), VisualizerStyle::Ring);
        assert_eq!(VisualizerStyle::Waveform.shown(), VisualizerStyle::Waveform);
        let normalized = VisualizerSettings {
            style: VisualizerStyle::Ribbons,
            ..VisualizerSettings::default()
        }
        .normalized();
        assert_eq!(normalized.style, VisualizerStyle::Ring);
        assert_eq!(partial.particles.spread_mode, VisualizerSpreadMode::Outward);
        assert_eq!(partial.particles.angle_deg, 0);
        assert_eq!(partial.particles.speed_percent, 200);
        assert_eq!(partial.ribbons.opacity_percent, 85);
        // Each style keeps its own values: changing one leaves the others as they were.
        let mut changed = read.clone();
        changed.ribbons.opacity_percent = 10;
        assert_eq!(changed.particles, read.particles);
        assert_eq!(changed.ring, read.ring);
        // A settings.json written before the side zones were removed still loads; the old fields are dropped.
        let old = lenient_visualizer(Some(&serde_json::json!({
            "enabled": false,
            "widthMode": "manual",
            "widthPercent": 30,
            "opacityPercent": 40,
        })));
        assert!(!old.enabled);
        assert_eq!(old.ribbons.opacity_percent, 40);
        assert_eq!(old.style, VisualizerStyle::Ring);
        assert_eq!(old.ribbons.speed_percent, 100);
        // The command argument (`set_visualizer_settings`) deserializes the struct directly: missing fields default.
        let direct: VisualizerSettings =
            serde_json::from_value(serde_json::json!({ "enabled": false })).unwrap();
        assert_eq!(
            direct,
            VisualizerSettings {
                enabled: false,
                ..VisualizerSettings::default()
            }
        );
        let old_json = serde_json::to_value(old).unwrap();
        assert!(old_json.get("widthMode").is_none() && old_json.get("widthPercent").is_none());

        let directory = test_directory("visualizer");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(
            store.snapshot().unwrap().visualizer,
            VisualizerSettings::default()
        );
        store
            .update(|settings| {
                settings.visualizer = read.clone();
                Ok(())
            })
            .expect("persist visualizer");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(reopened.snapshot().unwrap().visualizer, read);
        let json = fs::read_to_string(&path).unwrap();
        assert!(json.contains("\"visualizer\""), "{json}");
        // An `AppSettings` deserialized directly (e.g. a backup import) is clamped too.
        let mut value = serde_json::to_value(AppSettings::default()).unwrap();
        value["visualizer"] =
            serde_json::json!({ "ribbons": { "opacityPercent": 300 }, "widthPercent": 99 });
        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.visualizer.ribbons.opacity_percent, 100);
        assert!(settings.visualizer.enabled);
    }

    #[test]
    fn the_waveform_style_is_clamped_lenient_and_independent() {
        let defaults = VisualizerWaveform::default();
        assert_eq!(lenient_visualizer(None).waveform, defaults);
        assert_eq!(defaults.height_percent, 18);
        assert_eq!(defaults.lane_count, 1);
        assert!(defaults.fill);
        assert_eq!(defaults.single_direction, VisualizerWaveSingleDirection::Up);
        assert_eq!(
            defaults.pair_direction,
            VisualizerWavePairDirection::Outward
        );
        // Each line count keeps its own centre (owner's decision): one line rests on the base edge (0), two outward
        // lines are centred (50) with gap 50, so they rest at 25 and 75 like the old default lanes.
        assert_eq!(
            (
                defaults.position_percent,
                defaults.pair_position_percent,
                defaults.gap_percent
            ),
            (0, 50, 50)
        );
        assert!(!defaults.frequency_scale);
        assert_eq!(defaults.orientation, VisualizerWaveOrientation::Horizontal);
        assert!(!defaults.flip);
        assert_eq!(defaults.shape, VisualizerWaveShape::Curve);
        assert_eq!(defaults.glow_percent, 50);
        // A file from before the style existed has no waveform object; legacy top-level keys never seed it.
        let old = lenient_visualizer(Some(&serde_json::json!({
            "style": "ring",
            "opacityPercent": 40,
            "speedPercent": 150,
            "ring": { "opacityPercent": 20 }
        })));
        assert_eq!(old.waveform, defaults);
        let read = lenient_visualizer(Some(&serde_json::json!({
            "style": "waveform",
            "waveform": {
                "heightPercent": 12,
                "speedPercent": 50,
                "sensitivityPercent": 70,
                "opacityPercent": 40,
                "smoothingPercent": 10,
                "laneCount": 2,
                "fill": false,
                "fillStyle": "edge",
                "fillDirection": "up",
                "singleDirection": "down",
                "pairDirection": "inward",
                "positionPercent": 40,
                "pairPositionPercent": 65,
                "gapPercent": 30,
                "frequencyScale": true,
                "orientation": "vertical",
                "flip": true,
                "shape": "steps",
                "glowPercent": 70,
                "colorMode": "accent"
            }
        })));
        assert_eq!(read.style, VisualizerStyle::Waveform);
        assert_eq!(
            read.waveform,
            VisualizerWaveform {
                height_percent: 12,
                speed_percent: 50,
                opacity_percent: 40,
                smoothing_percent: 10,
                lane_count: 2,
                fill: false,
                single_direction: VisualizerWaveSingleDirection::Down,
                pair_direction: VisualizerWavePairDirection::Inward,
                position_percent: 40,
                pair_position_percent: 65,
                gap_percent: 30,
                frequency_scale: true,
                orientation: VisualizerWaveOrientation::Vertical,
                flip: true,
                shape: VisualizerWaveShape::Steps,
                glow_percent: 70,
            }
        );
        // A malformed value is the default.
        let malformed = lenient_visualizer(Some(&serde_json::json!({
            "waveform": {
                "frequencyScale": "yes",
                "orientation": "diagonal",
                "flip": 1,
                "shape": "dots",
                "glowPercent": null
            }
        })));
        assert_eq!(malformed.waveform.shape, VisualizerWaveShape::Curve);
        assert_eq!(malformed.waveform.glow_percent, 50);
        // Every listed value is read; the removed bars shape and any other value read as the curve.
        for (shape, expected) in [
            ("curve", VisualizerWaveShape::Curve),
            ("steps", VisualizerWaveShape::Steps),
            ("bars", VisualizerWaveShape::Curve),
            ("Steps", VisualizerWaveShape::Curve),
        ] {
            let read =
                lenient_visualizer(Some(&serde_json::json!({ "waveform": { "shape": shape } })));
            assert_eq!(read.waveform.shape, expected, "{shape}");
        }
        // An older file with the bars shape and a line width: the shape is the curve, the width is ignored, the
        // rest of the waveform is kept, and saving writes neither back.
        let old_look = lenient_visualizer(Some(&serde_json::json!({
            "style": "waveform",
            "waveform": {
                "laneCount": 2,
                "fill": false,
                "shape": "bars",
                "lineWidthPercent": 250,
                "glowPercent": 70
            }
        })));
        assert_eq!(
            old_look.waveform,
            VisualizerWaveform {
                lane_count: 2,
                fill: false,
                glow_percent: 70,
                ..defaults
            }
        );
        let old_saved = serde_json::to_value(&old_look).unwrap();
        assert_eq!(old_saved["waveform"]["shape"], "curve");
        assert!(
            old_saved["waveform"].get("lineWidthPercent").is_none(),
            "a stored lineWidthPercent is ignored and not written back"
        );
        // The glow is clamped to its range (0..=100, owner's decision): a stored value above it (the former 0..=200)
        // reads as 100, one within it is kept as it is (no rescaling).
        for (glow, expected) in [
            (-5.0, 0),
            (0.0, 0),
            (100.4, 100),
            (150.0, 100),
            (200.0, 100),
            (900.0, 100),
            (70.0, 70),
            (100.0, 100),
            (12.6, 13),
        ] {
            let read = lenient_visualizer(Some(&serde_json::json!({
                "waveform": { "glowPercent": glow }
            })));
            assert_eq!(read.waveform.glow_percent, expected, "{glow}");
        }
        assert!(!malformed.waveform.frequency_scale);
        assert_eq!(
            malformed.waveform.orientation,
            VisualizerWaveOrientation::Horizontal
        );
        assert!(!malformed.waveform.flip);
        // The per-lane keys of the first version (enabled / fill / fillStyle / fillDirection) are ignored.
        let legacy = lenient_visualizer(Some(&serde_json::json!({
            "waveform": {
                "lanes": [
                    { "enabled": false, "positionPercent": 10, "fill": false, "fillStyle": "edge", "fillDirection": "up" },
                    { "enabled": true, "fill": false, "fillStyle": "edge" }
                ]
            }
        })));
        assert_eq!(legacy.waveform.fill, defaults.fill);
        assert_eq!(legacy.waveform.single_direction, defaults.single_direction);
        assert_eq!(
            (
                legacy.waveform.position_percent,
                legacy.waveform.pair_position_percent
            ),
            (10, 50),
            "one lane: lane 1's line is the one-line centre; two lines keep their default"
        );
        assert_eq!(
            legacy.waveform.gap_percent, 15,
            "|10 - 25|, the second lane's old default"
        );
        // A file with a rest line per lane: the gap is their distance; the centre is lane 1's line with one lane and the
        // midpoint (rounded) with two lanes; a missing or malformed old lane is that lane's old default (75 / 25). The
        // old centre goes to the centre of the stored line count; the other centre is its default.
        let old_lanes = |lane_count: u8, lanes: serde_json::Value| {
            let read = lenient_visualizer(Some(&serde_json::json!({
                "waveform": { "laneCount": lane_count, "lanes": lanes }
            })))
            .waveform;
            let (centre, other, other_default) = if lane_count == 2 {
                (
                    read.pair_position_percent,
                    read.position_percent,
                    defaults.position_percent,
                )
            } else {
                (
                    read.position_percent,
                    read.pair_position_percent,
                    defaults.pair_position_percent,
                )
            };
            assert_eq!(other, other_default, "the other centre is its default");
            (centre, read.gap_percent)
        };
        let both = serde_json::json!([{ "positionPercent": 20 }, { "positionPercent": 85 }]);
        assert_eq!(old_lanes(1, both.clone()), (20, 65));
        assert_eq!(
            old_lanes(2, both),
            (53, 65),
            "(20 + 85) / 2 = 52.5 rounds up"
        );
        assert_eq!(
            old_lanes(
                2,
                serde_json::json!([{ "positionPercent": 75 }, { "positionPercent": 25 }])
            ),
            (50, 50),
            "the old default picture"
        );
        assert_eq!(old_lanes(2, serde_json::json!([{}, {}])), (50, 50));
        assert_eq!(
            old_lanes(2, serde_json::json!([7, { "positionPercent": 33 }])),
            (54, 42)
        );
        assert_eq!(
            old_lanes(
                2,
                serde_json::json!([{ "positionPercent": 400 }, { "positionPercent": -7 }])
            ),
            (50, 100),
            "each old lane clamped first"
        );
        // Present new keys win over the old lanes; a malformed one is the default.
        let both_keys = lenient_visualizer(Some(&serde_json::json!({
            "waveform": {
                "laneCount": 2,
                "positionPercent": 30,
                "pairPositionPercent": 70,
                "gapPercent": 0,
                "lanes": [{ "positionPercent": 0 }, { "positionPercent": 100 }]
            }
        })));
        assert_eq!(
            (
                both_keys.waveform.position_percent,
                both_keys.waveform.pair_position_percent,
                both_keys.waveform.gap_percent
            ),
            (30, 70, 0)
        );
        let malformed = lenient_visualizer(Some(&serde_json::json!({
            "waveform": {
                "positionPercent": "top",
                "pairPositionPercent": "low",
                "gapPercent": null,
                "lanes": [{ "positionPercent": 0 }]
            }
        })));
        assert_eq!(
            (
                malformed.waveform.position_percent,
                malformed.waveform.pair_position_percent,
                malformed.waveform.gap_percent
            ),
            (0, 50, 50)
        );
        // A file saved before the two centres were split: its `positionPercent` stays the one-line centre as it is
        // (whatever the line count), and two lines take the default centre.
        for lane_count in [1, 2] {
            let before_split = lenient_visualizer(Some(&serde_json::json!({
                "waveform": { "laneCount": lane_count, "positionPercent": 30 }
            })))
            .waveform;
            assert_eq!(
                (
                    before_split.position_percent,
                    before_split.pair_position_percent
                ),
                (30, 50),
                "{lane_count} line(s)"
            );
        }
        // The two centres are kept apart: each is read and written under its own key.
        let split = lenient_visualizer(Some(&serde_json::json!({
            "waveform": { "positionPercent": 30, "pairPositionPercent": 70 }
        })));
        assert_eq!(
            (
                split.waveform.position_percent,
                split.waveform.pair_position_percent
            ),
            (30, 70)
        );
        let split_saved = serde_json::to_value(&split).unwrap();
        assert_eq!(split_saved["waveform"]["positionPercent"], 30);
        assert_eq!(split_saved["waveform"]["pairPositionPercent"], 70);
        assert_eq!(lenient_visualizer(Some(&split_saved)), split);
        // Numbers are clamped to their ranges.
        let high = lenient_visualizer(Some(&serde_json::json!({
            "waveform": {
                "heightPercent": 500,
                "speedPercent": 1,
                "sensitivityPercent": 0,
                "opacityPercent": 900,
                "smoothingPercent": -4,
                "laneCount": 9,
                "positionPercent": 400,
                "pairPositionPercent": -3,
                "gapPercent": 101
            }
        })));
        assert_eq!(high.waveform.height_percent, 100);
        assert_eq!(high.waveform.speed_percent, 10);
        assert_eq!(high.waveform.opacity_percent, 100);
        assert_eq!(high.waveform.smoothing_percent, 0);
        assert_eq!(high.waveform.lane_count, 2);
        assert_eq!(high.waveform.position_percent, 100);
        assert_eq!(high.waveform.pair_position_percent, 0);
        assert_eq!(high.waveform.gap_percent, 100);
        let low = lenient_visualizer(Some(&serde_json::json!({
            "waveform": { "heightPercent": 0, "laneCount": 0 }
        })));
        assert_eq!(low.waveform.height_percent, 1);
        assert_eq!(low.waveform.lane_count, 1);
        // A lane count that is not a whole number takes the default 1.
        for lane_count in [
            serde_json::json!(1.5),
            serde_json::json!("2"),
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!([2]),
        ] {
            let bad = lenient_visualizer(Some(
                &serde_json::json!({ "waveform": { "laneCount": lane_count } }),
            ));
            assert_eq!(bad.waveform.lane_count, 1, "{lane_count}");
        }
        // A wrong-typed value takes the default, per field; old lanes without a usable line give the old defaults 75 and
        // 25, which read as the default centre 50 and gap 50 only with two lanes, so these use two lanes.
        for lanes in [
            serde_json::json!("x"),
            serde_json::json!({}),
            serde_json::json!([]),
            serde_json::json!([1, null]),
            serde_json::json!([{ "positionPercent": "top" }, "x"]),
        ] {
            let bad = lenient_visualizer(Some(&serde_json::json!({
                "waveform": {
                    "heightPercent": "tall",
                    "laneCount": 2,
                    "fill": 1,
                    "fillStyle": "x",
                    "fillDirection": 3,
                    "singleDirection": "left",
                    "pairDirection": true,
                    "lanes": lanes
                }
            })));
            assert_eq!(
                bad.waveform,
                VisualizerWaveform {
                    lane_count: 2,
                    ..defaults
                },
                "{lanes}"
            );
        }
        // Round trip, and independence from the other styles.
        let saved = serde_json::to_value(&read).unwrap();
        assert_eq!(saved["style"], "waveform");
        assert_eq!(saved["waveform"]["laneCount"], 2);
        assert_eq!(saved["waveform"]["fill"], false);
        assert!(
            saved["waveform"].get("fillStyle").is_none(),
            "a stored fillStyle (the removed shading choice) is ignored and not written back"
        );
        // Either removed shading reads as the one fill look: a stored fill stays filled.
        for fill_style in ["center", "edge"] {
            let old = lenient_visualizer(Some(&serde_json::json!({
                "waveform": { "fill": true, "fillStyle": fill_style }
            })));
            assert_eq!(old.waveform, defaults, "{fill_style}");
            assert!(serde_json::to_value(&old).unwrap()["waveform"]
                .get("fillStyle")
                .is_none());
        }
        assert!(
            saved["waveform"].get("fillDirection").is_none(),
            "a stored fillDirection (the removed fill side) is ignored and not written back"
        );
        assert_eq!(saved["waveform"]["singleDirection"], "down");
        assert_eq!(saved["waveform"]["pairDirection"], "inward");
        assert_eq!(saved["waveform"]["positionPercent"], 40);
        assert_eq!(saved["waveform"]["pairPositionPercent"], 65);
        assert_eq!(saved["waveform"]["gapPercent"], 30);
        assert_eq!(saved["waveform"]["orientation"], "vertical");
        assert_eq!(saved["waveform"]["flip"], true);
        assert_eq!(saved["waveform"]["shape"], "steps");
        assert!(saved["waveform"].get("lineWidthPercent").is_none());
        assert_eq!(saved["waveform"]["glowPercent"], 70);
        assert!(
            saved["waveform"].get("colorMode").is_none(),
            "a stored colorMode (the removed colour choice) is ignored and not written back"
        );
        assert!(
            saved["waveform"].get("lanes").is_none(),
            "the old lanes are not written"
        );
        assert_eq!(lenient_visualizer(Some(&saved)), read);
        let mut changed = read.clone();
        changed.waveform.lane_count = 1;
        assert_eq!(changed.ribbons, read.ribbons);
        // The direct normalization clamps too.
        let mut direct = VisualizerSettings::default();
        direct.waveform.height_percent = 0;
        direct.waveform.lane_count = 7;
        direct.waveform.position_percent = 200;
        direct.waveform.pair_position_percent = 101;
        direct.waveform.gap_percent = 255;
        direct.waveform.glow_percent = 255;
        let direct = direct.normalized();
        assert_eq!(direct.waveform.glow_percent, 100);
        assert_eq!(direct.waveform.height_percent, 1);
        assert_eq!(direct.waveform.lane_count, 2);
        assert_eq!(direct.waveform.position_percent, 100);
        assert_eq!(direct.waveform.pair_position_percent, 100);
        assert_eq!(direct.waveform.gap_percent, 100);
    }

    #[test]
    fn the_milkdrop_style_is_clamped_lenient_and_independent() {
        let defaults = VisualizerMilkdrop::default();
        assert_eq!(lenient_visualizer(None).milkdrop, defaults);
        // A file from before the style existed has no milkdrop object; legacy top-level keys never seed it.
        let old = lenient_visualizer(Some(&serde_json::json!({
            "style": "ring",
            "opacityPercent": 40,
            "speedPercent": 50,
            "ribbons": { "opacityPercent": 20 },
        })));
        assert_eq!(old.milkdrop, defaults);
        let read = lenient_visualizer(Some(&serde_json::json!({
            "style": "milkdrop",
            "milkdrop": {
                "opacityPercent": 0,
                "presetMode": "fixed",
                "fixedPreset": "Flexi - reality tunnel",
                "cycleSeconds": 2,
                "blendSeconds": 99,
                "speedPercent": 5,
            },
        })));
        assert_eq!(read.style, VisualizerStyle::Milkdrop);
        assert_eq!(
            read.milkdrop,
            VisualizerMilkdrop {
                opacity_percent: 1,
                preset_mode: VisualizerPresetMode::Fixed,
                fixed_preset: Some("Flexi - reality tunnel".to_owned()),
                cycle_seconds: 5,
                blend_seconds: 10,
            }
        );
        let high = lenient_visualizer(Some(&serde_json::json!({
            "milkdrop": { "opacityPercent": 500, "cycleSeconds": 100000, "blendSeconds": -3 },
        })));
        assert_eq!(
            (
                high.milkdrop.opacity_percent,
                high.milkdrop.cycle_seconds,
                high.milkdrop.blend_seconds
            ),
            (100, 600, 0)
        );
        // Bad values take their defaults field by field.
        let bad = lenient_visualizer(Some(&serde_json::json!({
            "milkdrop": {
                "opacityPercent": "full",
                "presetMode": "random",
                "fixedPreset": 7,
                "cycleSeconds": null,
                "blendSeconds": [],
            },
        })));
        assert_eq!(bad.milkdrop, defaults);
        // `fixedPreset`: null and empty mean none, 200 characters are kept, 201 are dropped.
        let preset = |value: serde_json::Value| {
            lenient_visualizer(Some(
                &serde_json::json!({ "milkdrop": { "fixedPreset": value } }),
            ))
            .milkdrop
            .fixed_preset
        };
        assert_eq!(preset(serde_json::Value::Null), None);
        assert_eq!(preset(serde_json::json!("")), None);
        assert_eq!(
            preset(serde_json::json!("測".repeat(200))),
            Some("測".repeat(200))
        );
        assert_eq!(preset(serde_json::json!("測".repeat(201))), None);
        // The struct deserialized directly (the command argument), then normalised.
        let direct: VisualizerSettings = serde_json::from_value(serde_json::json!({
            "milkdrop": { "cycleSeconds": 1, "fixedPreset": "x".repeat(300) },
        }))
        .unwrap();
        let direct = direct.normalized();
        assert_eq!(direct.milkdrop.cycle_seconds, 5);
        assert_eq!(direct.milkdrop.fixed_preset, None);
        // Independence: changing milkdrop leaves the other styles alone, and the saved JSON has only its keys.
        let mut changed = read.clone();
        changed.milkdrop.cycle_seconds = 120;
        assert_eq!(changed.ribbons, read.ribbons);
        assert_eq!(changed.particles, read.particles);
        assert_eq!(changed.ring, read.ring);
        let saved = serde_json::to_value(&changed).unwrap();
        assert_eq!(saved["style"], "milkdrop");
        assert_eq!(saved["milkdrop"]["presetMode"], "fixed");
        assert_eq!(saved["milkdrop"]["cycleSeconds"], 120);
        assert!(saved["milkdrop"].get("speedPercent").is_none());
        assert_eq!(
            serde_json::to_value(VisualizerSettings::default()).unwrap()["milkdrop"]["fixedPreset"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn a_flat_visualizer_file_seeds_every_style_once() {
        let flat = serde_json::json!({
            "enabled": true,
            "style": "ring",
            "particleDirection": "linear",
            "particleAngleDeg": 45,
            "speedPercent": 130,
            "intensityPercent": 70,
            "opacityPercent": 55,
            "smoothingPercent": 20,
        });
        let migrated = lenient_visualizer(Some(&flat));
        assert_eq!(migrated.style, VisualizerStyle::Ring);
        assert_eq!(
            migrated.ribbons,
            VisualizerRibbons {
                speed_percent: 130,
                opacity_percent: 55,
                smoothing_percent: 20,
            }
        );
        assert_eq!(
            migrated.particles,
            VisualizerParticles {
                speed_percent: 130,
                opacity_percent: 55,
                smoothing_percent: 20,
                spread_mode: VisualizerSpreadMode::Linear,
                angle_deg: 45,
            }
        );
        assert_eq!(
            migrated.ring,
            VisualizerRing {
                speed_percent: 130,
                opacity_percent: 55,
                smoothing_percent: 20,
            }
        );
        // The real round trip: an old file on disk is read, the next save writes only the new shape.
        let directory = test_directory("visualizer-flat");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let mut file: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        file["visualizer"] = flat;
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        drop(store);
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(reopened.snapshot().unwrap().visualizer, migrated);
        reopened
            .update(|settings| {
                settings.visualizer.ring.opacity_percent = 20;
                Ok(())
            })
            .expect("save");
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let visualizer = saved["visualizer"].as_object().unwrap();
        for old in [
            "particleDirection",
            "particleAngleDeg",
            "speedPercent",
            "intensityPercent",
            "opacityPercent",
            "smoothingPercent",
        ] {
            assert!(!visualizer.contains_key(old), "{old} is gone after a save");
        }
        // The removed sound sensitivity is not written into any style either (the effect is always at 100 %).
        for style in visualizer.values().filter_map(serde_json::Value::as_object) {
            assert!(!style.contains_key("sensitivityPercent"));
            assert!(!style.contains_key("intensityPercent"));
        }
        let again = SettingsStore::open(&path, AppSettings::default()).expect("reopen again");
        let visualizer = again.snapshot().unwrap().visualizer;
        assert_eq!(visualizer.ring.opacity_percent, 20);
        assert_eq!(visualizer.ribbons.opacity_percent, 55);
        assert_eq!(visualizer.particles.opacity_percent, 55);
    }

    #[test]
    fn only_a_shrunk_cover_is_remembered() {
        assert_eq!(CoverZoomSettings::default().scale, 1.0);
        assert_eq!(CoverZoomSettings { scale: 0.6 }.normalized().scale, 0.6);
        assert_eq!(
            CoverZoomSettings { scale: 0.1 }.normalized().scale,
            0.5,
            "the minimum is 0.5"
        );
        assert_eq!(
            CoverZoomSettings { scale: 2.5 }.normalized().scale,
            1.0,
            "an enlarged cover is not remembered"
        );
        assert_eq!(
            CoverZoomSettings { scale: f32::NAN }.normalized().scale,
            1.0
        );

        let directory = test_directory("cover-zoom");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(
            store.snapshot().unwrap().cover_zoom,
            CoverZoomSettings::default()
        );
        store
            .update(|settings| {
                settings.cover_zoom = CoverZoomSettings { scale: 0.55 };
                Ok(())
            })
            .expect("persist cover zoom");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(
            reopened.snapshot().unwrap().cover_zoom,
            CoverZoomSettings { scale: 0.55 }
        );
        // A value written by the earlier build (with a pan) is read as its scale, repaired.
        assert_eq!(
            lenient_cover_zoom(Some(
                serde_json::json!({"scale": 2.0, "offsetX": 0.3, "offsetY": 0.1})
            ))
            .scale,
            1.0
        );
        assert_eq!(
            lenient_cover_zoom(Some(serde_json::json!({"scale": 0.7, "offsetX": 0.3}))).scale,
            0.7
        );
        assert_eq!(
            lenient_cover_zoom(Some(serde_json::json!({"scale": "big"}))),
            CoverZoomSettings::default()
        );
        assert_eq!(lenient_cover_zoom(None), CoverZoomSettings::default());
    }

    #[test]
    fn panel_preferences_are_normalized_patched_and_persisted() {
        let empty = lenient_ui_preferences(None);
        assert_eq!(empty, UiPreferences::default());
        let read = lenient_ui_preferences(Some(serde_json::json!({
            "spectrogram": {"fftSize": 3000, "window": "blackman", "colormap": "nope",
                "channel": {"mode": "channel", "index": 1}, "dbFloor": -999},
            "spectrogramCompare": {"mode": "wipe", "opacityB": 7, "difference": true, "wipe": "x"},
            "coverEdit": {"jpegQuality": 0.2, "autoResize": true, "shortEdgePx": 99999},
            "artistIndexTitleWidthPx": 50.4,
            "lyricsSettingsTab": "taskbar"
        })));
        let spectrogram = read.spectrogram.clone().unwrap();
        assert_eq!(spectrogram.fft_size, 4096);
        assert_eq!(spectrogram.window, "blackman");
        assert_eq!(spectrogram.colormap, "spek");
        assert_eq!(
            spectrogram.channel,
            SpectrogramChannel {
                mode: "channel".into(),
                index: Some(1)
            }
        );
        assert_eq!(spectrogram.db_floor, -200.0);
        let compare = read.spectrogram_compare.clone().unwrap();
        assert_eq!(
            (
                compare.mode.as_str(),
                compare.opacity_b,
                compare.difference,
                compare.wipe
            ),
            ("wipe", 1.0, true, 0.5)
        );
        assert_eq!(
            read.cover_edit,
            Some(CoverEditPreferences {
                jpeg_quality: 1,
                auto_resize: true,
                short_edge_px: 10000
            })
        );
        assert_eq!(read.artist_index_title_width_px, Some(120));
        assert_eq!(read.lyrics_settings_tab.as_deref(), Some("taskbar"));
        // Malformed values are "never chosen".
        let bad = lenient_ui_preferences(Some(serde_json::json!({
            "spectrogram": 3, "coverEdit": "x", "artistIndexTitleWidthPx": -1, "lyricsSettingsTab": "other"
        })));
        assert_eq!(bad, UiPreferences::default());
        // A patch changes only its keys; null forgets one.
        let patched = apply_ui_preferences_patch(
            &read,
            &serde_json::json!({"artistIndexTitleWidthPx": 400, "lyricsSettingsTab": null}),
        );
        assert_eq!(patched.artist_index_title_width_px, Some(400));
        assert_eq!(patched.lyrics_settings_tab, None);
        assert_eq!(patched.spectrogram, read.spectrogram);
        assert_eq!(patched.cover_edit, read.cover_edit);

        let directory = test_directory("ui-preferences");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(
            store.snapshot().unwrap().ui_preferences,
            UiPreferences::default()
        );
        assert_eq!(store.snapshot().unwrap().android_root_opt_in, None);
        store
            .update(|settings| {
                settings.ui_preferences = patched.clone();
                settings.android_root_opt_in = Some(true);
                Ok(())
            })
            .expect("persist preferences");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"uiPreferences\"") && text.contains("\"androidRootOptIn\": true"));
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(reopened.snapshot().unwrap().ui_preferences, patched);
        assert_eq!(reopened.snapshot().unwrap().android_root_opt_in, Some(true));
    }

    #[test]
    fn lyrics_settings_tabs_are_search_general_taskbar_floating() {
        assert_eq!(
            LYRICS_SETTINGS_TABS,
            ["search", "general", "taskbar", "floating"]
        );
        for tab in LYRICS_SETTINGS_TABS {
            assert_eq!(
                normalize_lyrics_settings_tab(&serde_json::json!(tab)).as_deref(),
                Some(tab)
            );
        }
        assert_eq!(
            normalize_lyrics_settings_tab(&serde_json::json!("other")),
            None
        );
        assert_eq!(normalize_lyrics_settings_tab(&serde_json::json!(3)), None);
    }

    #[test]
    fn lyrics_search_defaults_to_all_sources_on() {
        let all = LyricsSearchSettings::default();
        assert!(all.netease && all.qqmusic && all.hanser_lyrics && all.amll_qrc);
        assert!(!all.none_enabled() && all.amll_enabled());
        // Missing key, non-object, empty object and non-bool values: everything stays on.
        assert_eq!(lenient_lyrics_search(None), all);
        assert_eq!(lenient_lyrics_search(Some(serde_json::json!(7))), all);
        assert_eq!(lenient_lyrics_search(Some(serde_json::json!({}))), all);
        assert_eq!(
            lenient_lyrics_search(Some(serde_json::json!({
                "enabled": "no", "netease": "no", "qqmusic": 0, "hanserLyrics": null, "amllQrc": [], "unknown": false
            }))),
            all
        );
        // Real booleans are kept flag by flag.
        let chosen = lenient_lyrics_search(Some(serde_json::json!({
            "netease": false, "hanserLyrics": false
        })));
        assert_eq!(
            chosen,
            LyricsSearchSettings {
                enabled: true,
                netease: false,
                qqmusic: true,
                hanser_lyrics: false,
                amll_qrc: true
            }
        );
        // The master switch is its own flag: off keeps the four source flags as saved.
        let master_off = lenient_lyrics_search(Some(serde_json::json!({
            "enabled": false, "netease": false
        })));
        assert!(!master_off.enabled && !master_off.netease && master_off.qqmusic);
        assert!(master_off.none_enabled() && !master_off.amll_enabled());
        assert!(LyricsSearchSettings {
            enabled: false,
            ..all
        }
        .none_enabled());
        assert!(!LyricsSearchSettings {
            enabled: false,
            ..all
        }
        .amll_enabled());
        // The AMLL upgrade needs QQ; no source at all is detected.
        assert!(!LyricsSearchSettings {
            qqmusic: false,
            ..all
        }
        .amll_enabled());
        assert!(!LyricsSearchSettings {
            amll_qrc: false,
            ..all
        }
        .amll_enabled());
        assert!(LyricsSearchSettings {
            enabled: true,
            netease: false,
            qqmusic: false,
            hanser_lyrics: false,
            amll_qrc: true
        }
        .none_enabled());
    }

    #[test]
    fn lyrics_local_search_defaults_to_sidecar_on_and_embedded_is_always_read() {
        let all = LyricsLocalSearchSettings::default();
        assert!(all.sidecar);
        assert_eq!(all.kinds(), player_core::LocalLyricsKinds::ALL);
        assert_eq!(lenient_lyrics_local_search(None), all);
        assert_eq!(
            lenient_lyrics_local_search(Some(serde_json::json!("x"))),
            all
        );
        assert_eq!(
            lenient_lyrics_local_search(Some(serde_json::json!({}))),
            all
        );
        assert_eq!(
            lenient_lyrics_local_search(Some(serde_json::json!({
                "sidecar": "no", "unknown": false
            }))),
            all
        );
        let off = lenient_lyrics_local_search(Some(serde_json::json!({"sidecar": false})));
        assert!(!off.sidecar);
        // Embedded lyrics are read whatever the switch says.
        assert_eq!(
            off.kinds(),
            player_core::LocalLyricsKinds {
                embedded: true,
                sidecar: false
            }
        );
        // The earlier shape (master and embedded switches) is ignored; only `sidecar` counts.
        let old = lenient_lyrics_local_search(Some(
            serde_json::json!({"enabled": false, "embedded": false, "sidecar": true}),
        ));
        assert_eq!(old, all);
        let old_off = lenient_lyrics_local_search(Some(
            serde_json::json!({"enabled": true, "embedded": true, "sidecar": false}),
        ));
        assert!(!old_off.sidecar);
    }

    #[test]
    fn lyrics_local_search_survives_restart_and_old_files_get_defaults() {
        let directory = test_directory("lyrics-local-search");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(
            store.snapshot().unwrap().lyrics_local_search,
            LyricsLocalSearchSettings::default()
        );
        let chosen = LyricsLocalSearchSettings { sidecar: false };
        store
            .update(|settings| {
                settings.lyrics_local_search = chosen;
                Ok(())
            })
            .expect("persist local lyrics search");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"lyricsLocalSearch\""));
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(reopened.snapshot().unwrap().lyrics_local_search, chosen);

        // A file written before the key existed (and one with junk in it) loads as on.
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value.as_object_mut().unwrap().remove("lyricsLocalSearch");
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let old = SettingsStore::open(&path, AppSettings::default()).expect("open old file");
        assert_eq!(
            old.snapshot().unwrap().lyrics_local_search,
            LyricsLocalSearchSettings::default()
        );
        value["lyricsLocalSearch"] = serde_json::json!({"sidecar": 3});
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let junk = SettingsStore::open(&path, AppSettings::default()).expect("open junk file");
        assert!(junk.snapshot().unwrap().lyrics_local_search.sidecar);

        // The shape of b36d19b7 (master, embedded, sidecar): `sidecar` is kept, the rest is dropped at the next save.
        value["lyricsLocalSearch"] =
            serde_json::json!({"enabled": false, "embedded": false, "sidecar": false});
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let shaped = SettingsStore::open(&path, AppSettings::default()).expect("open old shape");
        assert!(!shaped.snapshot().unwrap().lyrics_local_search.sidecar);
        shaped.update(|_| Ok(())).expect("save again");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["lyricsLocalSearch"],
            serde_json::json!({"sidecar": false})
        );
    }

    #[test]
    fn lyrics_search_survives_restart_and_old_files_get_defaults() {
        let directory = test_directory("lyrics-search");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(
            store.snapshot().unwrap().lyrics_search,
            LyricsSearchSettings::default()
        );
        let chosen = LyricsSearchSettings {
            enabled: false,
            netease: false,
            qqmusic: true,
            hanser_lyrics: false,
            amll_qrc: false,
        };
        store
            .update(|settings| {
                settings.lyrics_search = chosen;
                Ok(())
            })
            .expect("persist lyrics search");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"lyricsSearch\""));
        assert!(
            text.contains("\"enabled\": false")
                && text.contains("\"hanserLyrics\": false")
                && text.contains("\"amllQrc\": false")
        );
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(reopened.snapshot().unwrap().lyrics_search, chosen);

        // A file written before the key existed (and one with junk in it) loads as all on.
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value.as_object_mut().unwrap().remove("lyricsSearch");
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let old = SettingsStore::open(&path, AppSettings::default()).expect("open old file");
        assert_eq!(
            old.snapshot().unwrap().lyrics_search,
            LyricsSearchSettings::default()
        );
        value["lyricsSearch"] = serde_json::json!({"netease": "x", "qqmusic": false});
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let junk = SettingsStore::open(&path, AppSettings::default()).expect("open junk file");
        let junk = junk.snapshot().unwrap().lyrics_search;
        assert!(
            junk.enabled && junk.netease && !junk.qqmusic && junk.hanser_lyrics && junk.amll_qrc
        );
    }
    #[test]
    fn the_last_page_is_remembered_and_read_leniently() {
        let default = LastPageSettings::default();
        assert_eq!(default.view, "library");
        assert!(default.playlist_id.is_none() && !default.now_playing);

        let directory = test_directory("last-page");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(store.snapshot().unwrap().last_page, default);
        let album = LastPageSettings {
            view: "album-detail".to_owned(),
            album_key: Some("album:key".to_owned()),
            now_playing: true,
            ..LastPageSettings::default()
        };
        store
            .update(|settings| {
                settings.last_page = album.clone();
                Ok(())
            })
            .expect("persist last page");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(reopened.snapshot().unwrap().last_page, album);

        // Absent, damaged, unknown or half-filled values are the library, never an error.
        assert_eq!(lenient_last_page(None), default);
        assert_eq!(lenient_last_page(Some(serde_json::json!("x"))), default);
        assert_eq!(
            lenient_last_page(Some(
                serde_json::json!({"view": "from-the-future", "nowPlaying": true})
            )),
            default
        );
        assert_eq!(
            lenient_last_page(Some(serde_json::json!({"view": "playlists"}))),
            default,
            "a playlist page without a playlist is the library"
        );
        assert_eq!(
            lenient_last_page(Some(
                serde_json::json!({"view": "album-detail", "albumKey": 3})
            )),
            default
        );
        // Only what the view needs survives; the settings tab must be a known id.
        let settings = lenient_last_page(Some(serde_json::json!({
            "view": "settings", "settingsSection": "lyrics", "playlistId": "p1", "nowPlaying": "yes"
        })));
        assert_eq!(settings.settings_section.as_deref(), Some("lyrics"));
        assert!(settings.playlist_id.is_none() && !settings.now_playing);
        assert_eq!(
            lenient_last_page(Some(
                serde_json::json!({"view": "settings", "settingsSection": "nope"})
            ))
            .settings_section,
            None
        );
        let queue = lenient_last_page(Some(
            serde_json::json!({"view": "queue", "nowPlaying": true}),
        ));
        assert!(queue.now_playing);
    }

    #[test]
    fn output_devices_default_to_none_roundtrip_and_clamp() {
        let directory = test_directory("output-devices");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert!(store.snapshot().unwrap().output_devices.is_empty());
        let chosen = vec![
            OutputDeviceEntry {
                id: None,
                name: String::new(),
                enabled: true,
                delay_ms: 0,
                channel_map: None,
            },
            OutputDeviceEntry {
                id: Some("wasapi:{abc}".to_owned()),
                name: "Speakers".to_owned(),
                enabled: false,
                delay_ms: 250,
                channel_map: Some(vec![
                    ChannelRouteEntry {
                        source: Some(1),
                        gain_percent: 100,
                    },
                    ChannelRouteEntry {
                        source: None,
                        gain_percent: 40,
                    },
                ]),
            },
        ];
        store
            .update(|settings| {
                settings.output_devices = chosen.clone();
                Ok(())
            })
            .unwrap();
        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(reopened.snapshot().unwrap().output_devices, chosen);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["outputDevices"][1]["delayMs"], 250);
        assert_eq!(persisted["outputDevices"][1]["name"], "Speakers");
        assert_eq!(persisted["outputDevices"][1]["channelMap"][0]["source"], 1);
        assert!(persisted["outputDevices"][0]["id"].is_null());
    }

    #[test]
    fn the_exclusive_output_flag_defaults_off_and_survives_restart() {
        let directory = test_directory("output-exclusive");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert!(!store.snapshot().unwrap().output_exclusive);
        store
            .update(|settings| {
                settings.output_exclusive = true;
                Ok(())
            })
            .unwrap();
        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert!(reopened.snapshot().unwrap().output_exclusive);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["outputExclusive"], true);
    }

    #[test]
    fn output_presets_are_five_slots_that_survive_restart_and_repair_themselves() {
        let directory = test_directory("output-presets");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(store.snapshot().unwrap().output_presets, vec![None; 5]);
        let saved = vec![OutputDeviceEntry {
            id: Some("wasapi:{a}".to_owned()),
            name: "A".to_owned(),
            enabled: true,
            delay_ms: 120,
            channel_map: None,
        }];
        store
            .update(|settings| {
                settings.output_presets = vec![None, Some(saved.clone())];
                Ok(())
            })
            .unwrap();
        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(
            reopened.snapshot().unwrap().output_presets,
            vec![None, Some(saved.clone()), None, None, None]
        );
        let parsed = lenient_output_presets(Some(
            serde_json::json!([[], "x", [{"id": "b"}], [{"id": "c"}]]),
        ));
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[0], None, "an empty slot stays empty");
        assert_eq!(parsed[1], None, "junk is an empty slot");
        assert_eq!(
            parsed[2].as_ref().map(|slot| slot[0].id.clone()),
            Some(Some("b".to_owned()))
        );
        assert_eq!(lenient_output_presets(None), vec![None; 5]);
    }

    #[test]
    fn malformed_output_devices_fall_back_entry_by_entry() {
        let parsed = lenient_output_devices(Some(serde_json::json!([
            {"id": "a", "volumePercent": 500, "delayMs": 99999, "channelMap": [{"source": 300, "gainPercent": 250}]},
            "junk",
            {"id": "a", "enabled": false},
            {"enabled": "yes"},
        ])));
        assert_eq!(
            parsed.len(),
            2,
            "the repeated device and the junk entry are dropped: {parsed:?}"
        );
        assert_eq!(parsed[0].delay_ms, 2000);
        assert_eq!(
            parsed[0].channel_map,
            Some(vec![ChannelRouteEntry {
                source: None,
                gain_percent: 100
            }])
        );
        assert_eq!(
            parsed[1],
            OutputDeviceEntry {
                id: None,
                name: String::new(),
                enabled: true,
                delay_ms: 0,
                channel_map: None
            }
        );
        assert!(lenient_output_devices(Some(serde_json::json!(7))).is_empty());
        assert!(lenient_output_devices(None).is_empty());
    }

    #[test]
    fn malformed_dsd_settings_fall_back_field_by_field() {
        let parsed = lenient_dsd_settings(Some(
            serde_json::json!({"gainDb": "loud", "outputRateHz": 352_800}),
        ));
        assert_eq!((parsed.gain_db, parsed.output_rate_hz), (3.0, 352_800));
        let parsed = lenient_dsd_settings(Some(
            serde_json::json!({"gainDb": 99, "outputRateHz": 44_100}),
        ));
        assert_eq!((parsed.gain_db, parsed.output_rate_hz), (6.0, 176_400));
        assert_eq!(
            lenient_dsd_settings(Some(serde_json::json!(7))),
            DsdPlaybackSettings::default()
        );
        assert_eq!(lenient_dsd_settings(None), DsdPlaybackSettings::default());
    }

    #[test]
    fn the_interface_language_defaults_to_system_and_survives_restart() {
        assert_eq!(UiLanguage::default(), UiLanguage::System);
        assert_eq!(
            lenient_language(Some(serde_json::json!("zh-CN"))),
            UiLanguage::ZhCn
        );
        assert_eq!(
            lenient_language(Some(serde_json::json!("zh-TW"))),
            UiLanguage::ZhTw
        );
        assert_eq!(
            lenient_language(Some(serde_json::json!("ja"))),
            UiLanguage::Ja
        );
        assert_eq!(
            lenient_language(Some(serde_json::json!("en"))),
            UiLanguage::En
        );
        assert_eq!(
            lenient_language(Some(serde_json::json!("fr"))),
            UiLanguage::System
        );
        assert_eq!(
            lenient_language(Some(serde_json::json!(3))),
            UiLanguage::System
        );
        assert_eq!(lenient_language(None), UiLanguage::System);

        let directory = test_directory("language");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.language = UiLanguage::ZhCn;
                Ok(())
            })
            .expect("save");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(reopened.snapshot().unwrap().language, UiLanguage::ZhCn);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["language"], "zh-CN");
    }

    #[test]
    fn floating_lyrics_settings_are_separate_and_repair_field_by_field() {
        let defaults = FloatingLyricsSettings::default();
        assert!(!defaults.enabled);
        assert!(!defaults.locked);
        assert_eq!(defaults.position, None);
        assert_eq!(lenient_floating_lyrics(None), defaults);
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!("x"))),
            defaults
        );
        let parsed = lenient_floating_lyrics(Some(serde_json::json!({
            "enabled": true,
            "align": "right",
            "fontSizePx": 99,
            "translationScalePercent": 0,
            "customColor": "#ABCDEF",
            "useCustomColor": true,
            "textEffect": "stroke",
            "locked": true,
            "positionUnit": "screenRatio",
            "position": {"x": 0.25, "y": 0.5},
            "landscapePosition": {"x": 0.1, "y": 0.9},
            "showTranslation": "yes"
        })));
        assert!(parsed.enabled && parsed.locked && parsed.use_custom_color);
        assert_eq!(parsed.align, TaskbarLyricsAlign::Right);
        assert_eq!(
            parsed.font_size_px,
            TaskbarLyricsSettings::FONT_SIZE_RANGE_PX.1
        );
        assert_eq!(parsed.translation_scale_percent, 1);
        assert_eq!(parsed.custom_color, "#abcdef");
        assert_eq!(parsed.text_effect, LyricsTextEffect::Stroke);
        assert_eq!(
            parsed.position,
            Some(FloatingLyricsPosition { x: 0.25, y: 0.5 })
        );
        assert_eq!(
            parsed.landscape_position,
            Some(FloatingLyricsPosition { x: 0.1, y: 0.9 })
        );
        assert_eq!(parsed.show_translation, defaults.show_translation);
        let far = lenient_floating_lyrics(Some(serde_json::json!({
            "positionUnit": "screenRatio",
            "position": {"x": 5.0, "y": 0.0},
            "landscapePosition": {"x": 0.5, "y": -1.5}
        })));
        assert_eq!((far.position, far.landscape_position), (None, None));
        let broken = lenient_floating_lyrics(Some(serde_json::json!({
            "positionUnit": "screenRatio",
            "position": "here",
            "landscapePosition": {"x": "a", "y": 0},
            "customColor": "red"
        })));
        assert_eq!((broken.position, broken.landscape_position), (None, None));
        assert_eq!(
            broken.custom_color,
            TaskbarLyricsSettings::DEFAULT_CUSTOM_COLOR
        );
        let json = serde_json::to_value(&parsed).unwrap();
        assert_eq!(json["positionUnit"], "screenRatio");
        assert_eq!(lenient_floating_lyrics(Some(json)), parsed);
    }

    #[test]
    fn old_pixel_positions_are_told_by_the_missing_unit_and_converted_once() {
        let desktop = player_lyrics_rules::PxBounds {
            left: -1920,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // No `positionUnit`: an older file, integer pixels of the virtual desktop (the lyric area's top-left).
        let old = lenient_floating_lyrics_with(
            Some(serde_json::json!({"locked": true, "position": {"x": -1200, "y": 300}})),
            Some(desktop),
        );
        assert!(old.locked);
        assert_eq!(
            old.position,
            Some(FloatingLyricsPosition {
                x: 720.0 / 3840.0,
                y: 300.0 / 1080.0
            })
        );
        assert_eq!(old.landscape_position, None);
        // 0 and 1 are pixels without the marker and ratios with it: the unit is never guessed from the values.
        let pixels = lenient_floating_lyrics_with(
            Some(serde_json::json!({"position": {"x": 0, "y": 1}})),
            Some(desktop),
        );
        assert_eq!(
            pixels.position,
            Some(FloatingLyricsPosition {
                x: 0.5,
                y: 1.0 / 1080.0
            })
        );
        let ratio = lenient_floating_lyrics_with(
            Some(serde_json::json!({"positionUnit": "screenRatio", "position": {"x": 0, "y": 1}})),
            Some(desktop),
        );
        assert_eq!(
            ratio.position,
            Some(FloatingLyricsPosition { x: 0.0, y: 1.0 })
        );
        // No desktop to convert with (Android, or no monitor), far away or not integers: dropped (centred).
        for (value, bounds) in [
            (serde_json::json!({"position": {"x": 10, "y": 20}}), None),
            (
                serde_json::json!({"position": {"x": 5_000_000, "y": 0}}),
                Some(desktop),
            ),
            (
                serde_json::json!({"position": {"x": 0.5, "y": 0.5}}),
                Some(desktop),
            ),
        ] {
            assert_eq!(
                lenient_floating_lyrics_with(Some(value), bounds).position,
                None
            );
        }
        assert!(floating_lyrics_has_legacy_position(Some(
            &serde_json::json!({"position": {"x": 1, "y": 2}})
        )));
        assert!(!floating_lyrics_has_legacy_position(Some(
            &serde_json::json!({"position": null})
        )));
        assert!(!floating_lyrics_has_legacy_position(Some(
            &serde_json::json!({"positionUnit": "screenRatio", "position": {"x": 0.1, "y": 0.2}})
        )));
        // Written back with the marker: reading it again is the identity (no second conversion).
        let json = serde_json::to_value(&old).unwrap();
        assert!(!floating_lyrics_has_legacy_position(Some(&json)));
        assert_eq!(lenient_floating_lyrics_with(Some(json), None), old);
    }

    #[test]
    fn a_file_with_an_old_position_is_written_back_with_the_unit() {
        let directory = test_directory("floating-lyrics-legacy-position");
        let path = directory.join("settings.json");
        let mut value = serde_json::to_value(AppSettings::default()).unwrap();
        let floating = value["floatingLyrics"].as_object_mut().unwrap();
        floating.remove("positionUnit");
        floating.remove("landscapePosition");
        floating.insert("position".into(), serde_json::json!({"x": 100, "y": 200}));
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let first = SettingsStore::open(&path, AppSettings::default())
            .unwrap()
            .snapshot()
            .unwrap()
            .floating_lyrics;
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["floatingLyrics"]["positionUnit"], "screenRatio");
        // Converted with this machine's desktop (none: dropped); a ratio either way, never the pixels again.
        if let Some(position) = first.position {
            assert!(position.is_valid());
            assert_ne!((position.x, position.y), (100.0, 200.0));
        }
        let second = SettingsStore::open(&path, AppSettings::default())
            .unwrap()
            .snapshot()
            .unwrap()
            .floating_lyrics;
        // serde_json reads floats to within the last bit; any such difference is far below a pixel.
        let close =
            |a: Option<FloatingLyricsPosition>, b: Option<FloatingLyricsPosition>| match (a, b) {
                (Some(a), Some(b)) => (a.x - b.x).abs() < 1e-12 && (a.y - b.y).abs() < 1e-12,
                (a, b) => a.is_none() && b.is_none(),
            };
        assert!(
            close(second.position, first.position),
            "converted only once"
        );
    }

    #[test]
    fn the_page_never_overwrites_the_lock_state_or_the_positions() {
        let stored = FloatingLyricsSettings {
            locked: true,
            position: Some(FloatingLyricsPosition { x: 0.2, y: 0.3 }),
            landscape_position: Some(FloatingLyricsPosition { x: 0.4, y: 0.5 }),
            ..FloatingLyricsSettings::default()
        };
        let stale = FloatingLyricsSettings {
            enabled: true,
            font_size_px: 40,
            locked: false,
            position: None,
            landscape_position: Some(FloatingLyricsPosition { x: 0.9, y: 0.9 }),
            ..FloatingLyricsSettings::default()
        };
        let saved = page_floating_lyrics(&stored, stale);
        assert!(saved.enabled);
        assert_eq!(saved.font_size_px, 40);
        assert!(saved.locked);
        assert_eq!(saved.position, stored.position);
        assert_eq!(saved.landscape_position, stored.landscape_position);
        // The page may leave the three out entirely (older pages, or a page that does not know them).
        let partial: FloatingLyricsSettings = serde_json::from_value({
            let mut value = serde_json::to_value(FloatingLyricsSettings::default()).unwrap();
            let object = value.as_object_mut().unwrap();
            for key in ["locked", "position", "landscapePosition", "positionUnit"] {
                object.remove(key);
            }
            value
        })
        .unwrap();
        assert_eq!(partial, FloatingLyricsSettings::default());
    }

    #[test]
    fn hide_when_paused_is_on_by_default_and_saved_apart_per_window() {
        assert!(TaskbarLyricsSettings::default().hide_when_paused);
        assert!(FloatingLyricsSettings::default().hide_when_paused);
        // Older files without the field, and junk, have it on.
        assert!(lenient_taskbar_lyrics(Some(serde_json::json!({}))).hide_when_paused);
        assert!(lenient_floating_lyrics(Some(serde_json::json!({}))).hide_when_paused);
        assert!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"hideWhenPaused": "no"})))
                .hide_when_paused
        );
        assert!(
            !lenient_taskbar_lyrics(Some(serde_json::json!({"hideWhenPaused": false})))
                .hide_when_paused
        );
        assert!(
            !lenient_floating_lyrics(Some(serde_json::json!({"hideWhenPaused": false})))
                .hide_when_paused
        );
        // The typed commands (`settings_set_*`) accept a page that does not send it yet.
        let mut taskbar = serde_json::to_value(TaskbarLyricsSettings::default()).unwrap();
        taskbar.as_object_mut().unwrap().remove("hideWhenPaused");
        let taskbar: TaskbarLyricsSettings = serde_json::from_value(taskbar).unwrap();
        assert!(taskbar.hide_when_paused);
        let mut floating = serde_json::to_value(FloatingLyricsSettings::default()).unwrap();
        floating.as_object_mut().unwrap().remove("hideWhenPaused");
        let floating: FloatingLyricsSettings = serde_json::from_value(floating).unwrap();
        assert!(floating.hide_when_paused);
    }

    #[test]
    fn older_settings_files_get_floating_lyrics_off_without_touching_taskbar_lyrics() {
        let directory = test_directory("floating-lyrics-migration");
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            r#"{"taskbarLyrics":{"enabled":true,"fontSizePx":18}}"#,
        )
        .unwrap();
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.floating_lyrics, FloatingLyricsSettings::default());
        assert_eq!(snapshot.taskbar_lyrics.font_size_px, 18);
    }

    #[test]
    fn taskbar_lyrics_display_mode_defaults_to_every_taskbar_and_keeps_offline_monitors() {
        // An old file without the fields shows lyrics on every taskbar.
        let old =
            lenient_taskbar_lyrics(Some(serde_json::json!({"enabled": true, "fontSizePx": 18})));
        assert_eq!(old.display_mode, TaskbarLyricsDisplayMode::All);
        assert!(old.custom_monitors.is_empty());
        assert_eq!(
            TaskbarLyricsSettings::default().display_mode,
            TaskbarLyricsDisplayMode::All
        );
        let player =
            lenient_taskbar_lyrics(Some(serde_json::json!({"displayMode": "playerMonitor"})));
        assert_eq!(player.display_mode, TaskbarLyricsDisplayMode::PlayerMonitor);
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"displayMode": "everywhere"})))
                .display_mode,
            TaskbarLyricsDisplayMode::All
        );
        // Ids are trimmed, de-duplicated and kept whether or not the monitor is connected; junk is dropped.
        let custom = lenient_taskbar_lyrics(Some(serde_json::json!({
            "displayMode": "custom",
            "customMonitors": [" A ", "A", "", 3, "B"]
        })));
        assert_eq!(custom.display_mode, TaskbarLyricsDisplayMode::Custom);
        assert_eq!(custom.custom_monitors, vec!["A".to_owned(), "B".to_owned()]);
        assert!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"customMonitors": "A"})))
                .custom_monitors
                .is_empty()
        );
        // The struct itself (what the settings page sends) also accepts the old shape.
        let sent: TaskbarLyricsSettings = serde_json::from_value(serde_json::json!({
            "enabled": true, "align": "left", "fontSizePx": 20, "translationScalePercent": 100,
            "useCustomColor": false, "customColor": "#00e1ff", "showTranslation": false
        }))
        .unwrap();
        assert_eq!(sent.display_mode, TaskbarLyricsDisplayMode::All);
    }

    #[test]
    fn taskbar_lyrics_settings_repair_field_by_field_and_roundtrip() {
        let defaults = TaskbarLyricsSettings::default();
        assert!(defaults.enabled, "the taskbar lyrics are on by default");
        let parsed = lenient_taskbar_lyrics(Some(serde_json::json!({
            "enabled": true, "area": "right", "align": "sideways", "fontSizePx": 99,
            "useCustomColor": true, "customColor": "#ABCDEF", "showTranslation": "yes"
        })));
        assert!(parsed.enabled);
        assert_eq!(
            parsed.align,
            TaskbarLyricsAlign::Center,
            "an unknown alignment is the default, centred"
        );
        assert_eq!(parsed.font_size_px, 50);
        assert_eq!(
            parsed.translation_scale_percent, 100,
            "a missing scale is the default"
        );
        assert_eq!(parsed.custom_color, "#abcdef");
        assert!(!parsed.show_translation);
        let bad = lenient_taskbar_lyrics(Some(
            serde_json::json!({"fontSizePx": 2, "customColor": "red"}),
        ));
        assert_eq!(
            (bad.font_size_px, bad.custom_color.as_str()),
            (2, "#00e1ff")
        );
        let tiny = lenient_taskbar_lyrics(Some(
            serde_json::json!({"fontSizePx": 0, "translationScalePercent": 0}),
        ));
        assert_eq!((tiny.font_size_px, tiny.translation_scale_percent), (1, 1));
        let big = lenient_taskbar_lyrics(Some(serde_json::json!({"translationScalePercent": 250})));
        assert_eq!(big.translation_scale_percent, 100);
        assert_eq!(
            (
                defaults.main_opacity_percent,
                defaults.secondary_opacity_percent
            ),
            (100, 50),
            "new files and files without the keys use the defaults"
        );
        let faint = lenient_taskbar_lyrics(Some(
            serde_json::json!({"mainOpacityPercent": 0, "secondaryOpacityPercent": 0}),
        ));
        assert_eq!(
            (faint.main_opacity_percent, faint.secondary_opacity_percent),
            (1, 1),
            "never fully invisible"
        );
        let over = lenient_taskbar_lyrics(Some(
            serde_json::json!({"mainOpacityPercent": 300, "secondaryOpacityPercent": 300}),
        ));
        assert_eq!(
            (over.main_opacity_percent, over.secondary_opacity_percent),
            (100, 100)
        );
        // The former keys are ignored, not converted.
        let old = lenient_taskbar_lyrics(Some(serde_json::json!({"opacityPercent": 30})));
        assert_eq!(old, defaults);
        let floating = lenient_floating_lyrics(Some(
            serde_json::json!({"mainOpacityPercent": 55, "secondaryOpacityPercent": 80}),
        ));
        assert_eq!(
            (
                floating.main_opacity_percent,
                floating.secondary_opacity_percent
            ),
            (55, 80),
            "secondary may exceed main"
        );
        let floating_old = lenient_floating_lyrics(Some(serde_json::json!({"opacityPercent": 3})));
        assert_eq!(
            (
                floating_old.main_opacity_percent,
                floating_old.secondary_opacity_percent
            ),
            (100, 50)
        );
        assert_eq!(lenient_floating_lyrics(None).width_px, 800);
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"widthPx": 50}))).width_px,
            100
        );
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"widthPx": 99999}))).width_px,
            8192
        );
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"widthPx": 1234}))).width_px,
            1234
        );
        let both = lenient_floating_lyrics(Some(
            serde_json::json!({"widthPx": 600, "landscapeWidthPx": 50}),
        ));
        assert_eq!(
            (both.width_px, both.landscape_width_px),
            (600, 100),
            "saved apart"
        );
        assert_eq!(lenient_taskbar_lyrics(Some(serde_json::json!(7))), defaults);
        assert_eq!(lenient_taskbar_lyrics(None), defaults);

        let directory = test_directory("taskbar-lyrics");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let chosen = TaskbarLyricsSettings {
            enabled: true,
            align: TaskbarLyricsAlign::Center,
            font_size_px: 20,
            translation_scale_percent: 60,
            use_custom_color: true,
            custom_color: "#112233".into(),
            show_translation: true,
            text_effect: LyricsTextEffect::Stroke,
            display_mode: TaskbarLyricsDisplayMode::Custom,
            custom_monitors: vec![r"\\?\DISPLAY#AUS28A0#1".into()],
            main_opacity_percent: 70,
            secondary_opacity_percent: 85,
            font_weight: 700,
            font_family: Some("Noto Sans TC".into()),
            animation: LyricsAnimation::Continuous,
            hide_when_paused: false,
        };
        store
            .update(|settings| {
                settings.taskbar_lyrics = chosen.clone();
                Ok(())
            })
            .expect("save");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(reopened.snapshot().unwrap().taskbar_lyrics, chosen);
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(persisted["taskbarLyrics"].get("area").is_none());
        assert_eq!(persisted["taskbarLyrics"]["fontSizePx"], 20);
        assert_eq!(persisted["taskbarLyrics"]["textEffect"], "stroke");
        assert_eq!(persisted["taskbarLyrics"]["animation"], "continuous");
        assert_eq!(persisted["taskbarLyrics"]["hideWhenPaused"], false);
        // Animation: old files and junk keep the one-line look; taskbar and floating are saved apart.
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({}))).animation,
            LyricsAnimation::None
        );
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"animation": "bounce"}))).animation,
            LyricsAnimation::None
        );
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"animation": "continuous"}))).animation,
            LyricsAnimation::Continuous
        );
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"animation": 3}))).animation,
            LyricsAnimation::None
        );
        assert_eq!(persisted["taskbarLyrics"]["displayMode"], "custom");
        assert_eq!(
            persisted["taskbarLyrics"]["customMonitors"][0],
            r"\\?\DISPLAY#AUS28A0#1"
        );
        // An old file has no effect, and junk is no effect either: both fall back to the default, a shadow.
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"enabled": true}))).text_effect,
            LyricsTextEffect::Shadow
        );
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"textEffect": "glow"}))).text_effect,
            LyricsTextEffect::Shadow
        );
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({"textEffect": "shadow"}))).text_effect,
            LyricsTextEffect::Shadow
        );
    }

    #[test]
    fn ignored_update_version_defaults_to_none_and_survives_restart() {
        let directory = test_directory("ignored-update");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert_eq!(store.snapshot().unwrap().ignored_update_version, None);
        store
            .update(|settings| {
                settings.ignored_update_version = Some("26.10.20".into());
                Ok(())
            })
            .expect("persist version");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(
            reopened
                .snapshot()
                .unwrap()
                .ignored_update_version
                .as_deref(),
            Some("26.10.20")
        );
    }

    #[test]
    fn resume_playback_flag_defaults_off_and_survives_restart() {
        let directory = test_directory("resume-playback");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        assert!(!store.snapshot().unwrap().resume_playback);
        store
            .update(|settings| {
                settings.resume_playback = true;
                Ok(())
            })
            .expect("persist flag");
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.snapshot().unwrap().resume_playback);
    }

    #[test]
    fn source_registry_upsert_enable_and_remove_are_persisted() {
        let directory = test_directory("source-crud");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let source = source(StoredPath::Utf8("D:/Playlists/憨色.m3u8".into()));
        let id = source.id;
        store
            .upsert_source(source.clone())
            .expect("register playlist file");
        let mut updated = source;
        updated.display_name = "renamed".into();
        store
            .upsert_source(updated)
            .expect("update existing source");
        store.set_source_enabled(id, false).expect("disable source");
        assert_eq!(store.snapshot().unwrap().sources.len(), 1);
        assert!(!store.snapshot().unwrap().sources[0].enabled);
        assert_eq!(store.snapshot().unwrap().sources[0].display_name, "renamed");

        let (after_remove, removed) = store.remove_source(id).expect("remove source");
        assert_eq!(removed.id, id);
        assert!(after_remove.sources.is_empty());
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.snapshot().unwrap().sources.is_empty());
    }

    #[test]
    fn excluded_folders_upsert_and_remove_are_persisted() {
        let directory = test_directory("excluded-folders");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let excluded = ExcludedFolderEntry {
            id: SourceId::new(),
            display_name: "Podcasts".into(),
            path: StoredPath::Utf8(r"D:/Music/Podcasts".into()),
        };
        let id = excluded.id;
        store
            .upsert_excluded_folder(excluded.clone())
            .expect("register excluded folder");
        assert_eq!(store.snapshot().unwrap().excluded_folders, vec![excluded]);

        let (after_remove, removed) = store
            .remove_excluded_folder(id)
            .expect("remove excluded folder");
        assert_eq!(removed.id, id);
        assert!(after_remove.excluded_folders.is_empty());
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.snapshot().unwrap().excluded_folders.is_empty());
    }

    #[test]
    fn old_unversioned_json_is_upgraded_without_losing_theme() {
        let directory = test_directory("old-json");
        let path = directory.join("settings.json");
        fs::write(
            &path,
            r##"{"theme":{"backgroundHex":"#123456","accentHex":"#ABCDEF"}}"##,
        )
        .expect("write legacy JSON");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("upgrade JSON");
        let settings = store.snapshot().unwrap();
        assert_eq!(settings.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(settings.theme.background_hex, "#123456");
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
    }

    #[test]
    fn updates_replace_atomically_and_corruption_restores_the_last_valid_backup() {
        let directory = test_directory("atomic");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        store
            .update(|settings| {
                settings.theme.background_hex = "#102030".into();
                settings.shuffle = true;
                settings.repeat_mode = RepeatMode::All;
                settings
                    .sources
                    .push(source(StoredPath::Utf8("playlist.m3u8".into())));
                Ok(())
            })
            .expect("persist updated settings");
        store
            .update(|settings| {
                settings.theme.background_hex = "#405060".into();
                Ok(())
            })
            .expect("replace settings file");
        let before = store.snapshot().unwrap();
        store
            .update(|settings| {
                settings.shuffle = false;
                Ok(())
            })
            .expect("replace the existing backup atomically");
        fs::write(&path, b"{ broken json").expect("corrupt current file");
        let recovered =
            SettingsStore::open(&path, AppSettings::default()).expect("recover from valid backup");
        assert_eq!(recovered.snapshot().unwrap(), before);
        assert!(recovered.recovery_warning().is_some());
        assert!(fs::read_dir(&directory).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".corrupt.")));
        assert!(read_settings(&path).is_ok());
    }

    #[test]
    fn corruption_without_backup_does_not_revive_legacy_sources() {
        let directory = test_directory("corrupt-no-backup");
        let path = directory.join("settings.json");
        fs::write(&path, b"bad").expect("write corrupt file");
        let mut legacy = AppSettings::default();
        legacy
            .sources
            .push(source(StoredPath::Utf8("removed-folder".into())));
        let store = SettingsStore::open(&path, legacy).expect("recover with defaults");
        assert!(store.snapshot().unwrap().sources.is_empty());
        assert!(!store.snapshot().unwrap().source_registry_authoritative);
        assert!(store.recovery_warning().unwrap().contains("沒有可用備份"));
    }

    #[test]
    fn missing_primary_restores_valid_backup_before_considering_defaults() {
        let directory = test_directory("missing-primary-with-backup");
        let path = directory.join("settings.json");
        let expected = AppSettings {
            sources: vec![source(StoredPath::Utf8("D:/Music".into()))],
            shuffle: true,
            ..AppSettings::default()
        };
        fs::write(
            backup_path(&path),
            serde_json::to_vec_pretty(&expected).expect("serialize backup"),
        )
        .expect("write valid backup");
        let store = SettingsStore::open(&path, AppSettings::default())
            .expect("restore missing primary from backup");

        assert_eq!(store.snapshot().unwrap(), expected);
        assert!(store.source_registry_authoritative().unwrap());
        assert!(store.recovery_warning().unwrap().contains("備份"));
        assert!(read_settings(&path).is_ok());
    }

    #[test]
    fn missing_primary_and_invalid_backup_pause_registry_until_user_confirmation() {
        let directory = test_directory("missing-primary-no-backup");
        let path = directory.join("settings.json");
        fs::write(backup_path(&path), b"{invalid backup").expect("write invalid backup");
        fs::write(path.with_extension("migration-v1-done"), b"1\n")
            .expect("write completed migration marker");

        let store = SettingsStore::open(&path, AppSettings::default())
            .expect("recover missing primary with defaults");

        assert!(!store.source_registry_authoritative().unwrap());
        assert!(store.recovery_warning().unwrap().contains("來源同步暫停"));
        let confirmed = store
            .confirm_source_registry()
            .expect("persist explicit registry confirmation");
        assert!(confirmed.source_registry_authoritative);
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert!(reopened.source_registry_authoritative().unwrap());
    }

    #[test]
    fn future_schema_is_rejected_without_changing_the_file() {
        let directory = test_directory("future");
        let path = directory.join("settings.json");
        let contents = br#"{"schemaVersion":99}"#;
        fs::write(&path, contents).expect("write future settings");
        assert!(matches!(
            SettingsStore::open(&path, AppSettings::default()),
            Err(SettingsError::UnsupportedVersion(99))
        ));
        assert_eq!(fs::read(&path).unwrap(), contents);
    }

    #[test]
    fn invalid_update_does_not_replace_memory_or_json() {
        let directory = test_directory("invalid-update");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let original = fs::read(&path).expect("read original file");
        let result = store.update(|settings| {
            settings.theme.accent_hex = "not-a-color".into();
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(store.snapshot().unwrap(), AppSettings::default());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn source_registry_round_trips_playlist_identity_and_windows_utf16_units() {
        let directory = test_directory("utf16");
        let path = directory.join("settings.json");
        let mut settings = AppSettings::default();
        let expected = vec![
            0x0043, 0x003a, 0x005c, 0xd800, 0x002e, 0x006d, 0x0033, 0x0075,
        ];
        settings
            .sources
            .push(source(StoredPath::WindowsUtf16(expected.clone())));
        let store = SettingsStore::open(&path, settings.clone()).expect("write UTF-16 path");
        let reopened =
            SettingsStore::open(&path, AppSettings::default()).expect("read UTF-16 path");
        assert_eq!(reopened.snapshot().unwrap(), settings);
        assert!(matches!(
            &reopened.snapshot().unwrap().sources[0].kind,
            SourceEntryKind::PlaylistFile { path: StoredPath::WindowsUtf16(units), .. }
                if units == &expected
        ));
        assert!(store.path().exists());
    }

    #[test]
    fn settings_json_uses_stable_camel_case_ipc_and_source_registry_names() {
        let playlist_id = PlaylistId::new();
        let mut settings = AppSettings {
            shuffle: true,
            repeat_mode: RepeatMode::One,
            ..AppSettings::default()
        };
        settings.sources.push(SourceEntry {
            id: SourceId::new(),
            display_name: "playlist".into(),
            enabled: true,
            kind: SourceEntryKind::PlaylistFile {
                playlist_id,
                path: StoredPath::Utf8("C:/music.m3u8".into()),
                tree_uri: None,
                remote_account: None,
            },
        });
        let json = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(json["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(json["sourceRegistryAuthoritative"], true);
        assert_eq!(json["repeatMode"], "one");
        assert_eq!(json["sources"][0]["kind"]["type"], "playlistFile");
        assert_eq!(
            json["sources"][0]["kind"]["playlistId"],
            playlist_id.to_string()
        );
        assert_eq!(json["sources"][0]["kind"]["path"]["encoding"], "utf8");
        let decoded: AppSettings = serde_json::from_value(json).expect("deserialize settings");
        assert_eq!(decoded, settings);
    }

    #[test]
    fn artist_list_sort_is_persisted_and_legacy_settings_default_to_title_ascending() {
        let settings = AppSettings {
            artist_list_sort: ArtistListSort {
                field: ArtistListSortField::Duration,
                direction: ArtistListSortDirection::Desc,
            },
            ..AppSettings::default()
        };
        let mut json = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(json["artistListSort"]["field"], "duration");
        assert_eq!(json["artistListSort"]["direction"], "desc");
        let decoded: AppSettings = serde_json::from_value(json.clone()).expect("restore settings");
        assert_eq!(decoded.artist_list_sort, settings.artist_list_sort);

        json["artistListSort"]["field"] = serde_json::json!("trackDuration");
        let track_duration: AppSettings =
            serde_json::from_value(json.clone()).expect("restore track duration sort");
        assert_eq!(
            track_duration.artist_list_sort.field,
            ArtistListSortField::TrackDuration
        );

        json.as_object_mut()
            .expect("settings object")
            .remove("artistListSort");
        let legacy: AppSettings = serde_json::from_value(json).expect("load old settings");
        assert_eq!(legacy.artist_list_sort, ArtistListSort::default());
    }

    #[test]
    fn album_index_sort_is_persisted_and_legacy_settings_default_to_title_ascending() {
        let settings = AppSettings {
            album_index_sort: AlbumIndexSort {
                field: AlbumIndexSortField::Played,
                direction: ArtistListSortDirection::Desc,
            },
            ..AppSettings::default()
        };
        let mut json = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(json["albumIndexSort"]["field"], "played");
        assert_eq!(json["albumIndexSort"]["direction"], "desc");
        let restored: AppSettings = serde_json::from_value(json.clone()).expect("restore sort");
        assert_eq!(restored.album_index_sort, settings.album_index_sort);

        json.as_object_mut()
            .expect("settings object")
            .remove("albumIndexSort");
        let legacy: AppSettings = serde_json::from_value(json).expect("load previous settings");
        assert_eq!(legacy.album_index_sort, AlbumIndexSort::default());
    }

    #[test]
    fn album_detail_sort_defaults_to_track_number_and_persists_the_last_choice() {
        let defaults = AppSettings::default();
        assert_eq!(
            defaults.album_detail_sort,
            AlbumDetailSort {
                field: AlbumDetailSortField::Position,
                direction: LibrarySortDirection::Asc,
            }
        );

        let settings = AppSettings {
            album_detail_sort: AlbumDetailSort {
                field: AlbumDetailSortField::Duration,
                direction: LibrarySortDirection::Desc,
            },
            ..defaults
        };
        let mut json = serde_json::to_value(&settings).expect("serialize album detail sort");
        assert_eq!(json["albumDetailSort"]["field"], "duration");
        assert_eq!(json["albumDetailSort"]["direction"], "desc");
        let restored: AppSettings =
            serde_json::from_value(json.clone()).expect("restore album detail sort");
        assert_eq!(restored.album_detail_sort, settings.album_detail_sort);

        json.as_object_mut()
            .expect("settings object")
            .remove("albumDetailSort");
        let legacy: AppSettings = serde_json::from_value(json).expect("load previous settings");
        assert_eq!(legacy.album_detail_sort, AlbumDetailSort::default());
    }

    #[test]
    fn new_display_preferences_have_conventional_defaults_and_wire_names() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.now_playing_layout, NowPlayingLayout::A);
        assert_eq!(
            defaults
                .track_list_columns
                .columns
                .iter()
                .map(|column| (column.id, column.visible))
                .collect::<Vec<_>>(),
            [
                TrackListColumnId::Title,
                TrackListColumnId::Artist,
                TrackListColumnId::Album,
                TrackListColumnId::Year,
                TrackListColumnId::CreatedAt,
                TrackListColumnId::ModifiedAt,
                TrackListColumnId::Duration,
                TrackListColumnId::AudioFormat,
                TrackListColumnId::PlayCount,
            ]
            .map(|id| {
                (
                    id,
                    match id {
                        // Windows records a creation time and the modified time is off; Android is the other way round.
                        TrackListColumnId::CreatedAt => !cfg!(target_os = "android"),
                        TrackListColumnId::ModifiedAt => cfg!(target_os = "android"),
                        _ => true,
                    },
                )
            })
            .into_iter()
            // The source column exists but starts hidden, so the list looks the same until it is turned on.
            .chain([(TrackListColumnId::Source, false)])
            .collect::<Vec<_>>()
        );

        let value = serde_json::to_value(defaults).expect("serialize defaults");
        assert_eq!(value["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(value["nowPlayingLayout"], "a");
        assert_eq!(serde_json::to_value(NowPlayingLayout::B).unwrap(), "b");
        assert_eq!(value["trackListColumns"]["columns"][4]["id"], "createdAt");
        assert_eq!(value["trackListColumns"]["columns"][5]["id"], "modifiedAt");
        assert_eq!(value["trackListColumns"]["columns"][6]["id"], "duration");
        assert_eq!(value["trackListColumns"]["columns"][7]["id"], "audioFormat");
        assert_eq!(value["trackListColumns"]["columns"][6]["visible"], true);
        assert_eq!(value["trackListColumns"]["rowHeightPx"], 50);
        assert_eq!(value["trackListColumns"]["groupingEnabled"], true);
        assert!(serde_json::from_value::<AppSettings>(value).is_ok());
    }

    #[test]
    fn lyrics_preferences_defaults_and_json_use_the_ipc_contract_names() {
        let preferences = LyricsPreferences::default();
        assert_eq!(
            preferences,
            LyricsPreferences {
                show_translation: true,
                show_romanization: false,
                main_opacity_percent: 100,
                secondary_opacity_percent: 50,
                primary_font_size_px: 20,
                auxiliary_scale_percent: 90,
                font_weight: 500,
                font_family: None,
                line_gap_px: 10,
                text_effect: LyricsTextEffect::Shadow,
                simplified_to_traditional: true,
            }
        );

        let value = serde_json::to_value(&preferences).expect("serialize lyric preferences");
        assert_eq!(value["showTranslation"], true);
        assert_eq!(value["showRomanization"], false);
        assert_eq!(value["mainOpacityPercent"], 100);
        assert_eq!(value["secondaryOpacityPercent"], 50);
        assert!(value.get("inactiveOpacityPercent").is_none());
        assert_eq!(value["primaryFontSizePx"], 20);
        assert_eq!(value["auxiliaryScalePercent"], 90);
        assert_eq!(value["fontWeight"], 500);
        assert!(value["fontFamily"].is_null());
        assert!(value.get("auxiliaryFontSizePx").is_none());
        assert_eq!(value["lineGapPx"], 10);
        assert_eq!(value["textEffect"], "shadow");
        assert_eq!(value["simplifiedToTraditional"], true);
        assert!(value.get("show_translation").is_none());
        let mut without_conversion = value.clone();
        without_conversion
            .as_object_mut()
            .unwrap()
            .remove("simplifiedToTraditional");
        assert!(
            serde_json::from_value::<LyricsPreferences>(without_conversion)
                .unwrap()
                .simplified_to_traditional,
            "a file without the key gets the default, on"
        );
        assert_eq!(
            serde_json::from_value::<LyricsPreferences>(value).unwrap(),
            preferences
        );
    }

    #[test]
    fn lyrics_preference_numeric_ranges_are_inclusive_and_reject_out_of_range_values() {
        let mut minimum = LyricsPreferences {
            main_opacity_percent: 1,
            secondary_opacity_percent: 10,
            primary_font_size_px: 1,
            auxiliary_scale_percent: 1,
            ..LyricsPreferences::default()
        };
        minimum.validate().expect("accept lower bounds");
        minimum.primary_font_size_px = 0;
        assert!(minimum.validate().is_err(), "the font sizes start at 1");
        minimum.primary_font_size_px = 1;
        minimum.auxiliary_scale_percent = 0;
        assert!(minimum.validate().is_err(), "the scale starts at 1%");
        minimum.auxiliary_scale_percent = 1;

        let maximum = LyricsPreferences {
            main_opacity_percent: 100,
            secondary_opacity_percent: 100,
            primary_font_size_px: 50,
            auxiliary_scale_percent: 100,
            ..LyricsPreferences::default()
        };
        maximum.validate().expect("accept upper bounds");

        let mut line_gap = LyricsPreferences {
            line_gap_px: 0,
            ..LyricsPreferences::default()
        };
        line_gap.validate().expect("accept zero line gap");
        line_gap.line_gap_px = 50;
        line_gap.validate().expect("accept maximum line gap");
        line_gap.line_gap_px = 51;
        assert!(line_gap.validate().is_err());

        minimum.secondary_opacity_percent = 0;
        assert!(minimum.validate().is_err());
        minimum.secondary_opacity_percent = 101;
        assert!(minimum.validate().is_err());
        minimum.secondary_opacity_percent = 70;
        minimum.main_opacity_percent = 0;
        assert!(minimum.validate().is_err());
        minimum.main_opacity_percent = 101;
        assert!(minimum.validate().is_err());
        minimum.main_opacity_percent = 40;
        minimum.validate().expect("secondary may exceed main");
        minimum.secondary_opacity_percent = 90;
        minimum.primary_font_size_px = 51;
        assert!(minimum.validate().is_err());

        minimum.primary_font_size_px = 14;
        minimum.auxiliary_scale_percent = 101;
        assert!(minimum.validate().is_err());
    }

    #[test]
    fn old_absolute_auxiliary_font_size_migrates_to_a_percent_of_the_primary() {
        let load =
            |json: serde_json::Value| serde_json::from_value::<LyricsPreferences>(json).unwrap();
        let old = load(serde_json::json!({"primaryFontSizePx": 20, "auxiliaryFontSizePx": 18}));
        assert_eq!(old.auxiliary_scale_percent, 90, "18 / 20 -> 90%");
        assert_eq!(old.primary_font_size_px, 20);
        let small = load(serde_json::json!({"primaryFontSizePx": 14, "auxiliaryFontSizePx": 10}));
        assert_eq!(small.auxiliary_scale_percent, 71, "round(10 / 14 * 100)");
        let larger = load(serde_json::json!({"primaryFontSizePx": 20, "auxiliaryFontSizePx": 40}));
        assert_eq!(
            larger.auxiliary_scale_percent, 100,
            "clamped to the 100% maximum"
        );
        let new_wins = load(
            serde_json::json!({"primaryFontSizePx": 20, "auxiliaryFontSizePx": 18, "auxiliaryScalePercent": 55}),
        );
        assert_eq!(new_wins.auxiliary_scale_percent, 55);
        assert_eq!(load(serde_json::json!({})), LyricsPreferences::default());
        assert_eq!(migrate_auxiliary_scale_percent(0, 0), 1);
    }

    #[test]
    fn lyrics_font_sizes_saved_as_zero_load_as_one() {
        let directory = test_directory("lyrics-font-zero");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        drop(store);
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["lyricsPreferences"]["primaryFontSizePx"] = serde_json::json!(0);
        value["lyricsPreferences"]["auxiliaryScalePercent"] = serde_json::json!(0);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let reopened =
            SettingsStore::open(&path, AppSettings::default()).expect("old file still loads");
        let preferences = reopened.snapshot().unwrap().lyrics_preferences;
        assert_eq!(
            (
                preferences.primary_font_size_px,
                preferences.auxiliary_scale_percent
            ),
            (1, 1)
        );
    }

    #[test]
    fn invalid_lyrics_preference_update_does_not_change_memory_or_json() {
        let directory = test_directory("invalid-lyrics-preferences");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let original = fs::read(&path).expect("read original settings");

        let result = store.update(|settings| {
            settings.lyrics_preferences = LyricsPreferences {
                auxiliary_scale_percent: 101,
                ..LyricsPreferences::default()
            };
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(
            store.snapshot().unwrap().lyrics_preferences,
            LyricsPreferences::default()
        );
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn schema_four_without_line_gap_reads_default_and_persists_it_on_next_save() {
        let directory = test_directory("lyrics-line-gap-migration");
        let path = directory.join("settings.json");
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json["schemaVersion"] = serde_json::json!(4);
        json["lyricsPreferences"]
            .as_object_mut()
            .unwrap()
            .remove("lineGapPx");
        fs::write(&path, serde_json::to_vec(&json).unwrap()).expect("write old schema four JSON");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("read old settings");
        assert_eq!(store.snapshot().unwrap().lyrics_preferences.line_gap_px, 10);

        store
            .update(|settings| {
                settings.lyrics_preferences.line_gap_px = 36;
                Ok(())
            })
            .expect("persist line gap");
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(persisted["lyricsPreferences"]["lineGapPx"], 36);
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(
            reopened.snapshot().unwrap().lyrics_preferences.line_gap_px,
            36
        );
    }

    #[test]
    fn invalid_line_gap_does_not_change_memory_or_json() {
        let directory = test_directory("invalid-lyrics-line-gap");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let original = fs::read(&path).expect("read original settings");

        let result = store.update(|settings| {
            settings.lyrics_preferences.line_gap_px = 51;
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(store.snapshot().unwrap().lyrics_preferences.line_gap_px, 10);
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn legacy_line_gap_above_fifty_clamps_on_load() {
        let directory = test_directory("legacy-lyrics-line-gap-clamp");
        let path = directory.join("settings.json");
        let mut value = serde_json::to_value(AppSettings::default()).expect("serialize defaults");
        value["lyricsPreferences"]["lineGapPx"] = serde_json::json!(64);
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap())
            .expect("write legacy line gap");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("open clamped");
        assert_eq!(store.snapshot().unwrap().lyrics_preferences.line_gap_px, 50);
    }

    #[test]
    fn schema_two_json_migrates_additively_and_preserves_existing_settings() {
        let directory = test_directory("schema-two-upgrade");
        let path = directory.join("settings.json");
        let source = source(StoredPath::Utf8("D:/Music".into()));
        let mut previous = AppSettings {
            theme: ThemeSettings {
                background_hex: "#123456".into(),
                accent_hex: "#ABCDEF".into(),
                quick_settings_opacity_percent: 70,
                ..ThemeSettings::default()
            },
            sources: vec![source.clone()],
            shuffle: true,
            repeat_mode: RepeatMode::All,
            source_registry_authoritative: false,
            ..AppSettings::default()
        };
        previous.schema_version = 2;
        let mut value = serde_json::to_value(previous).expect("serialize schema-two settings");
        value.as_object_mut().unwrap().remove("lyricsPreferences");
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap())
            .expect("write schema-two settings");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("migrate schema two");
        let migrated = store.snapshot().unwrap();
        assert_eq!(migrated.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(migrated.lyrics_preferences, LyricsPreferences::default());
        assert_eq!(migrated.theme.background_hex, "#123456");
        assert_eq!(migrated.theme.accent_hex, "#ABCDEF");
        assert_eq!(migrated.sources, vec![source]);
        assert!(migrated.shuffle);
        assert_eq!(migrated.repeat_mode, RepeatMode::All);
        assert!(!migrated.source_registry_authoritative);

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(persisted["lyricsPreferences"]["showTranslation"], true);
        assert_eq!(persisted["lyricsPreferences"]["showRomanization"], false);
        assert_eq!(persisted["lyricsPreferences"]["mainOpacityPercent"], 100);
        assert_eq!(
            persisted["lyricsPreferences"]["secondaryOpacityPercent"],
            50
        );
        assert!(persisted["lyricsPreferences"]
            .get("inactiveOpacityPercent")
            .is_none());
        assert_eq!(persisted["lyricsPreferences"]["primaryFontSizePx"], 20);
        assert_eq!(persisted["lyricsPreferences"]["auxiliaryScalePercent"], 90);
        assert_eq!(persisted["sourceRegistryAuthoritative"], false);
    }

    #[test]
    fn schema_one_json_migrates_with_new_preferences_defaulted_and_registry_preserved() {
        let directory = test_directory("schema-one-upgrade");
        let path = directory.join("settings.json");
        let source = source(StoredPath::Utf8("D:/Music".into()));
        let mut previous = AppSettings {
            sources: vec![source.clone()],
            shuffle: true,
            repeat_mode: RepeatMode::All,
            source_registry_authoritative: false,
            ..AppSettings::default()
        };
        previous.schema_version = 1;
        let mut value = serde_json::to_value(previous).expect("serialize schema-one settings");
        value.as_object_mut().unwrap().remove("trackListColumns");
        value.as_object_mut().unwrap().remove("nowPlayingLayout");
        value.as_object_mut().unwrap().remove("lyricsPreferences");
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap())
            .expect("write schema-one settings");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("migrate schema one");
        let migrated = store.snapshot().unwrap();
        assert_eq!(migrated.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(
            migrated.track_list_columns,
            TrackListColumnSettings::default()
        );
        assert_eq!(migrated.now_playing_layout, NowPlayingLayout::A);
        assert_eq!(migrated.sources, vec![source]);
        assert!(migrated.shuffle);
        assert_eq!(migrated.repeat_mode, RepeatMode::All);
        assert!(!migrated.source_registry_authoritative);
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(persisted["sourceRegistryAuthoritative"], false);
    }

    #[test]
    fn font_families_default_to_none_everywhere_and_keep_only_a_usable_name() {
        // The default font everywhere: nothing changes until a font is chosen (ADR 0042).
        assert_eq!(LyricsPreferences::default().font_family, None);
        assert_eq!(TaskbarLyricsSettings::default().font_family, None);
        assert_eq!(FloatingLyricsSettings::default().font_family, None);
        assert_eq!(AppSettings::default().interface_font_family, None);
        assert_eq!(
            normalize_font_family(Some("  Yu Gothic ")),
            Some("Yu Gothic".into())
        );
        assert_eq!(normalize_font_family(Some("   ")), None);
        assert_eq!(normalize_font_family(None), None);
        let long = "x".repeat(FONT_FAMILY_MAX_CHARS + 1);
        assert_eq!(normalize_font_family(Some(&long)), None);
        // A family that is not installed is kept: the drawing side falls back.
        assert_eq!(
            normalize_font_family(Some("Not Installed Anywhere")),
            Some("Not Installed Anywhere".into())
        );
        let from_json = |text: &str| serde_json::from_str::<LyricsPreferences>(text).unwrap();
        assert_eq!(from_json("{}").font_family, None);
        assert_eq!(from_json(r#"{"fontFamily": 3}"#).font_family, None);
        assert_eq!(
            from_json(r#"{"fontFamily": " 微軟正黑體 "}"#).font_family,
            Some("微軟正黑體".into())
        );
        let taskbar = lenient_taskbar_lyrics(Some(serde_json::json!({"fontFamily": "Meiryo"})));
        assert_eq!(taskbar.font_family.as_deref(), Some("Meiryo"));
        assert_eq!(
            lenient_taskbar_lyrics(Some(serde_json::json!({}))).font_family,
            None
        );
        let floating = lenient_floating_lyrics(Some(serde_json::json!({"fontFamily": ""})));
        assert_eq!(floating.font_family, None);
        let floating = lenient_floating_lyrics(Some(serde_json::json!({"fontFamily": "Arial"})));
        assert_eq!(floating.font_family.as_deref(), Some("Arial"));
        let typed: TaskbarLyricsSettings =
            serde_json::from_value(serde_json::to_value(TaskbarLyricsSettings::default()).unwrap())
                .unwrap();
        assert_eq!(typed.font_family, None);
        let value = serde_json::to_value(&floating).unwrap();
        assert_eq!(value["fontFamily"], "Arial");
    }

    #[test]
    fn the_android_output_device_defaults_to_the_system_default_and_keeps_only_a_usable_choice() {
        assert_eq!(AppSettings::default().android_output_device, None);
        assert!(!AppSettings::default().android_usb_exclusive);
        let usb = AndroidOutputDevice {
            kind: "usb".into(),
            product_name: " FiiO KA3 ".into(),
            address: Some("  ".into()),
        };
        assert_eq!(
            normalize_android_output_device(Some(usb)),
            Some(AndroidOutputDevice {
                kind: "usb".into(),
                product_name: "FiiO KA3".into(),
                address: None,
            })
        );
        let blank_name = AndroidOutputDevice {
            kind: "usb".into(),
            product_name: "   ".into(),
            address: None,
        };
        assert_eq!(normalize_android_output_device(Some(blank_name)), None);
        // A Bluetooth device whose name is hidden is still told apart by its address.
        let unnamed = AndroidOutputDevice {
            kind: "bluetooth".into(),
            product_name: String::new(),
            address: Some("AA:BB:CC:DD:EE:FF".into()),
        };
        assert_eq!(
            normalize_android_output_device(Some(unnamed.clone())),
            Some(unnamed)
        );
        let odd_kind = AndroidOutputDevice {
            kind: "usb device".into(),
            product_name: "DAC".into(),
            address: None,
        };
        assert_eq!(normalize_android_output_device(Some(odd_kind)), None);
        assert_eq!(
            lenient_android_output_device(Some(serde_json::json!(3))),
            None
        );
        assert_eq!(lenient_android_output_device(None), None);
        let bluetooth = lenient_android_output_device(Some(serde_json::json!({
            "kind": "bluetooth",
            "productName": "WH-1000XM5",
            "address": "AA:BB:CC:DD:EE:FF"
        })))
        .unwrap();
        assert_eq!(bluetooth.address.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        let value = serde_json::to_value(AndroidOutputDevice {
            kind: "usb".into(),
            product_name: "DAC".into(),
            address: None,
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({"kind": "usb", "productName": "DAC"})
        );
    }

    #[test]
    fn the_android_output_device_survives_a_restart_and_an_unreadable_one_is_dropped() {
        let directory = test_directory("android-output-device");
        let path = directory.join("settings.json");
        {
            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("create settings");
            store
                .update(|settings| {
                    settings.android_output_device = Some(AndroidOutputDevice {
                        kind: "usb".into(),
                        product_name: "USB DAC".into(),
                        address: None,
                    });
                    Ok(())
                })
                .unwrap();
        }
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(
            reopened
                .snapshot()
                .unwrap()
                .android_output_device
                .map(|device| device.product_name),
            Some("USB DAC".into())
        );
        drop(reopened);
        let mut persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["androidOutputDevice"]["kind"], "usb");
        persisted["androidOutputDevice"] = serde_json::json!({"kind": 5});
        let typed: AppSettings = serde_json::from_value(persisted.clone()).unwrap();
        assert_eq!(typed.android_output_device, None);
        std::fs::write(&path, serde_json::to_vec(&persisted).unwrap()).unwrap();
        let broken = SettingsStore::open(&path, AppSettings::default()).expect("reopen broken");
        assert_eq!(broken.snapshot().unwrap().android_output_device, None);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_android_usb_exclusive_switch_survives_a_restart_and_defaults_off() {
        let directory = test_directory("android-usb-exclusive");
        let path = directory.join("settings.json");
        {
            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("create settings");
            assert!(!store.snapshot().unwrap().android_usb_exclusive);
            store
                .update(|settings| {
                    settings.android_usb_exclusive = true;
                    Ok(())
                })
                .unwrap();
        }
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert!(reopened.snapshot().unwrap().android_usb_exclusive);
        drop(reopened);
        let mut persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["androidUsbExclusive"], true);
        persisted
            .as_object_mut()
            .unwrap()
            .remove("androidUsbExclusive");
        let typed: AppSettings = serde_json::from_value(persisted).unwrap();
        assert!(!typed.android_usb_exclusive);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_android_bluetooth_rate_follow_switch_defaults_off_and_survives_a_restart() {
        assert!(!AppSettings::default().android_bluetooth_rate_follow);
        let directory = test_directory("android-bluetooth-rate-follow");
        let path = directory.join("settings.json");
        {
            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("create settings");
            assert!(!store.snapshot().unwrap().android_bluetooth_rate_follow);
            store
                .update(|settings| {
                    settings.android_bluetooth_rate_follow = true;
                    Ok(())
                })
                .unwrap();
        }
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert!(reopened.snapshot().unwrap().android_bluetooth_rate_follow);
        drop(reopened);
        let mut persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["androidBluetoothRateFollow"], true);
        persisted
            .as_object_mut()
            .unwrap()
            .remove("androidBluetoothRateFollow");
        let typed: AppSettings = serde_json::from_value(persisted).unwrap();
        assert!(!typed.android_bluetooth_rate_follow);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_android_bluetooth_codec_list_defaults_off_and_keeps_only_valid_keys() {
        let defaults = AppSettings::default();
        assert!(!defaults.android_bluetooth_codec_custom);
        assert!(defaults.android_bluetooth_codec_order.is_empty());
        let order = normalize_bluetooth_codec_order(Some(serde_json::json!([
            "t4", "x1234", "t4", "bad", "t", " t2 ", 7
        ])));
        assert_eq!(order, vec!["t4", "x1234", "t2"]);
        assert!(normalize_bluetooth_codec_order(Some(serde_json::json!({"t4": 1}))).is_empty());
        assert!(normalize_bluetooth_codec_order(None).is_empty());
    }

    #[test]
    fn the_android_bluetooth_codec_list_survives_a_restart_and_a_missing_field_is_default() {
        let directory = test_directory("android-bluetooth-codec");
        let path = directory.join("settings.json");
        {
            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("create settings");
            store
                .update(|settings| {
                    settings.android_bluetooth_codec_custom = true;
                    settings.android_bluetooth_codec_order = vec!["t4".to_owned(), "t1".to_owned()];
                    Ok(())
                })
                .unwrap();
        }
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        let snapshot = reopened.snapshot().unwrap();
        assert!(snapshot.android_bluetooth_codec_custom);
        assert_eq!(snapshot.android_bluetooth_codec_order, vec!["t4", "t1"]);
        drop(reopened);
        let mut persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["androidBluetoothCodecCustom"], true);
        let object = persisted.as_object_mut().unwrap();
        object.remove("androidBluetoothCodecCustom");
        object.remove("androidBluetoothCodecOrder");
        let typed: AppSettings = serde_json::from_value(persisted).unwrap();
        assert!(!typed.android_bluetooth_codec_custom);
        assert!(typed.android_bluetooth_codec_order.is_empty());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_hidden_real_mixer_rate_switch_defaults_on_and_a_hand_edit_turns_it_off() {
        assert!(AppSettings::default().android_real_mixer_rate);
        let mut value = serde_json::to_value(AppSettings::default()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("androidRealMixerRate");
        let missing: AppSettings = serde_json::from_value(value.clone()).unwrap();
        assert!(missing.android_real_mixer_rate);
        value["androidRealMixerRate"] = serde_json::json!(false);
        let off: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!off.android_real_mixer_rate);
    }

    #[test]
    fn the_interface_font_survives_a_restart() {
        let directory = test_directory("interface-font");
        let path = directory.join("settings.json");
        {
            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("create settings");
            store
                .update(|settings| {
                    settings.interface_font_family = Some("Noto Sans TC".into());
                    Ok(())
                })
                .unwrap();
        }
        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen");
        assert_eq!(
            reopened
                .snapshot()
                .unwrap()
                .interface_font_family
                .as_deref(),
            Some("Noto Sans TC")
        );
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["interfaceFontFamily"], "Noto Sans TC");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn font_weight_defaults_to_500_per_tab_and_is_clamped_on_load() {
        assert_eq!(default_lyrics_font_weight(), 500);
        let defaults = TaskbarLyricsSettings::default();
        assert_eq!(defaults.font_weight, 500);
        assert_eq!(FloatingLyricsSettings::default().font_weight, 500);
        // Files without the field load 500 on every tab.
        let old = lenient_taskbar_lyrics(Some(serde_json::json!({"enabled": true})));
        assert_eq!(old.font_weight, 500);
        assert_eq!(lenient_floating_lyrics(None).font_weight, 500);
        assert_eq!(
            lenient_floating_lyrics(Some(serde_json::json!({"widthPx": 900}))).font_weight,
            500
        );
        let from_json = |text: &str| serde_json::from_str::<LyricsPreferences>(text).unwrap();
        assert_eq!(from_json("{}").font_weight, 500);
        // Clamped to 100..=1000 on load, independently per tab.
        assert_eq!(from_json(r#"{"fontWeight": 0}"#).font_weight, 100);
        assert_eq!(from_json(r#"{"fontWeight": 5000}"#).font_weight, 1000);
        assert_eq!(from_json(r#"{"fontWeight": 300}"#).font_weight, 300);
        let taskbar = lenient_taskbar_lyrics(Some(serde_json::json!({"fontWeight": 50})));
        assert_eq!(taskbar.font_weight, 100);
        let floating = lenient_floating_lyrics(Some(serde_json::json!({"fontWeight": 99999})));
        assert_eq!(floating.font_weight, 1000);
        let mut preferences = LyricsPreferences {
            font_weight: 99,
            ..Default::default()
        };
        assert!(preferences.validate().is_err());
        preferences.font_weight = 1000;
        preferences.validate().expect("1000 is allowed");
        let value = serde_json::to_value(taskbar).unwrap();
        assert_eq!(value["fontWeight"], 100);
    }

    #[test]
    fn former_opacity_keys_are_ignored_and_the_new_ones_default() {
        let directory = test_directory("former-opacity-keys");
        let path = directory.join("settings.json");
        let legacy = serde_json::json!({
            "schemaVersion": SETTINGS_SCHEMA_VERSION,
            "lyricsPreferences": { "inactiveOpacityPercent": 70, "primaryFontSizePx": 14 },
            "taskbarLyrics": { "enabled": true, "opacityPercent": 30 },
            "floatingLyrics": { "opacityPercent": 40 },
            "sources": []
        });
        fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).expect("write legacy");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("open legacy");
        let loaded = store.snapshot().unwrap();
        assert_eq!(loaded.lyrics_preferences.primary_font_size_px, 14);
        assert_eq!(
            (
                loaded.lyrics_preferences.main_opacity_percent,
                loaded.lyrics_preferences.secondary_opacity_percent
            ),
            (100, 50)
        );
        assert_eq!(
            (
                loaded.taskbar_lyrics.main_opacity_percent,
                loaded.taskbar_lyrics.secondary_opacity_percent
            ),
            (100, 50)
        );
        assert_eq!(
            (
                loaded.floating_lyrics.main_opacity_percent,
                loaded.floating_lyrics.secondary_opacity_percent
            ),
            (100, 50)
        );
    }

    #[test]
    fn legacy_six_column_preferences_gain_play_count_on_load() {
        let directory = test_directory("legacy-play-count-columns");
        let path = directory.join("settings.json");
        let legacy = serde_json::json!({
            "schemaVersion": SETTINGS_SCHEMA_VERSION,
            "theme": {
                "backgroundHex": "#000000",
                "accentHex": "#55D9FF"
            },
            "lyricsPreferences": {
                "showTranslation": false,
                "showRomanization": false,
                "inactiveOpacityPercent": 70,
                "primaryFontSizePx": 14,
                "auxiliaryFontSizePx": 10,
                "lineGapPx": 24
            },
            "shuffle": false,
            "repeatMode": "off",
            "trackListColumns": {
                "columns": [
                    { "id": "title", "visible": true },
                    { "id": "artist", "visible": false },
                    { "id": "album", "visible": true },
                    { "id": "year", "visible": true },
                    { "id": "audioFormat", "visible": true },
                    { "id": "duration", "visible": true }
                ]
            },
            "nowPlayingLayout": "a",
            "nowPlayingAppearancePreferences": {
                "backgroundBlurPx": 20,
                "backgroundOpacityPercent": 40,
                "coverCornerStyle": "rounded"
            },
            "sourceRegistryAuthoritative": true,
            "sources": []
        });
        fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).expect("write legacy");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("open repaired");
        let columns = store.snapshot().unwrap().track_list_columns.columns;
        assert_eq!(
            store.snapshot().unwrap().track_list_columns.row_height_px,
            50
        );
        assert_eq!(columns.len(), 10);
        assert_eq!(columns[9].id, TrackListColumnId::Source);
        assert!(
            !columns[9].visible,
            "the source column is new and starts hidden"
        );
        assert_eq!(columns[1].id, TrackListColumnId::Artist);
        assert!(!columns[1].visible);
        assert_eq!(columns[4].id, TrackListColumnId::CreatedAt);
        assert!(columns[4].visible);
        // The modified column is new too: it goes after the created one, on by default on Android only.
        assert_eq!(columns[5].id, TrackListColumnId::ModifiedAt);
        assert_eq!(columns[5].visible, cfg!(target_os = "android"));
        assert_eq!(columns[8].id, TrackListColumnId::PlayCount);
        assert!(columns[8].visible);
        TrackListColumnSettings {
            columns: columns.clone(),
            ..TrackListColumnSettings::default()
        }
        .validate()
        .expect("repaired columns validate");
    }

    #[test]
    fn column_order_can_change_but_missing_or_duplicate_ids_are_rejected() {
        let mut reordered = TrackListColumnSettings::default();
        reordered.columns.swap(0, 3);
        reordered.columns[0].visible = false;
        reordered.validate().expect("valid permutation");
        let encoded = serde_json::to_string(&reordered).unwrap();
        let decoded: TrackListColumnSettings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, reordered);

        let mut duplicate = reordered.clone();
        duplicate.columns[0].id = duplicate.columns[1].id;
        assert!(duplicate.validate().is_err());

        let mut missing = reordered;
        missing.columns.pop();
        assert!(missing.validate().is_err());

        let unknown = serde_json::json!({
            "columns": [{ "id": "rowIndex", "visible": true }]
        });
        assert!(serde_json::from_value::<TrackListColumnSettings>(unknown).is_err());
    }

    #[test]
    fn track_row_height_defaults_for_old_settings_and_clamps_to_supported_limits() {
        let old: TrackListColumnSettings = serde_json::from_value(serde_json::json!({
            "columns": TrackListColumnSettings::default().columns,
        }))
        .expect("old track list settings remain readable");
        assert_eq!(old.row_height_px, 50);
        assert!(old.grouping_enabled);
        assert_eq!(old.text_overflow_mode, TrackTextOverflowMode::Marquee);

        let end_elision: TrackListColumnSettings = serde_json::from_value(serde_json::json!({
            "columns": TrackListColumnSettings::default().columns,
            "textOverflowMode": "end",
        }))
        .expect("tail elision preference should deserialize");
        assert_eq!(end_elision.text_overflow_mode, TrackTextOverflowMode::End);
        let encoded = serde_json::to_value(end_elision).unwrap();
        assert_eq!(encoded["textOverflowMode"], "end");

        let marquee: TrackListColumnSettings = serde_json::from_value(serde_json::json!({
            "columns": TrackListColumnSettings::default().columns,
            "textOverflowMode": "marquee",
        }))
        .expect("marquee preference should deserialize");
        assert_eq!(marquee.text_overflow_mode, TrackTextOverflowMode::Marquee);
        let encoded = serde_json::to_value(marquee).unwrap();
        assert_eq!(encoded["textOverflowMode"], "marquee");

        let grouping_disabled: TrackListColumnSettings =
            serde_json::from_value(serde_json::json!({
                "columns": TrackListColumnSettings::default().columns,
                "groupingEnabled": false,
            }))
            .expect("grouping preference should persist");
        assert!(!grouping_disabled.grouping_enabled);
        let encoded = serde_json::to_value(grouping_disabled).unwrap();
        assert_eq!(encoded["groupingEnabled"], false);

        let too_short = TrackListColumnSettings {
            row_height_px: 0,
            ..TrackListColumnSettings::default()
        };
        assert_eq!(repair_track_list_columns(too_short).row_height_px, 30);

        let too_tall = TrackListColumnSettings {
            row_height_px: u8::MAX,
            ..TrackListColumnSettings::default()
        };
        assert_eq!(repair_track_list_columns(too_tall).row_height_px, 60);
    }

    #[test]
    fn album_card_max_width_defaults_for_old_settings_and_clamps() {
        let old: TrackListColumnSettings = serde_json::from_value(serde_json::json!({
            "columns": TrackListColumnSettings::default().columns,
        }))
        .expect("old track list settings remain readable");
        assert_eq!(old.album_card_max_width_px, 200);
        let encoded = serde_json::to_value(&old).unwrap();
        assert_eq!(encoded["albumCardMaxWidthPx"], 200);

        let narrow = TrackListColumnSettings {
            album_card_max_width_px: 10,
            ..TrackListColumnSettings::default()
        };
        assert_eq!(
            repair_track_list_columns(narrow).album_card_max_width_px,
            100
        );
        let wide = TrackListColumnSettings {
            album_card_max_width_px: u16::MAX,
            ..TrackListColumnSettings::default()
        };
        assert_eq!(repair_track_list_columns(wide).album_card_max_width_px, 500);
    }

    #[test]
    fn display_preferences_persist_and_reopen_without_promoting_degraded_registry() {
        let directory = test_directory("display-preferences-restart");
        let path = directory.join("settings.json");
        let source = source(StoredPath::Utf8("D:/Music".into()));
        let initial = AppSettings {
            source_registry_authoritative: false,
            sources: vec![source.clone()],
            ..AppSettings::default()
        };
        let store = SettingsStore::open(&path, initial).expect("create degraded settings");
        let lyrics_preferences = LyricsPreferences {
            show_translation: true,
            show_romanization: true,
            main_opacity_percent: 88,
            secondary_opacity_percent: 43,
            primary_font_size_px: 26,
            auxiliary_scale_percent: 65,
            font_weight: 700,
            font_family: Some("Yu Gothic".into()),
            line_gap_px: 42,
            text_effect: LyricsTextEffect::Shadow,
            simplified_to_traditional: true,
        };
        let mut columns = TrackListColumnSettings::default();
        columns.columns.swap(0, 2);
        columns.columns[1].visible = false;
        columns.row_height_px = 57;
        store
            .update(|settings| {
                settings.track_list_columns = columns.clone();
                settings.now_playing_layout = NowPlayingLayout::B;
                settings.lyrics_preferences = lyrics_preferences.clone();
                Ok(())
            })
            .expect("persist display preferences");

        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        let settings = reopened.snapshot().unwrap();
        assert_eq!(settings.track_list_columns, columns);
        assert_eq!(settings.track_list_columns.row_height_px, 57);
        assert_eq!(settings.now_playing_layout, NowPlayingLayout::B);
        assert_eq!(settings.lyrics_preferences, lyrics_preferences);
        assert_eq!(settings.sources, vec![source]);
        assert!(!settings.source_registry_authoritative);
        assert!(!reopened.source_registry_authoritative().unwrap());
    }

    #[test]
    fn schema_six_migrates_to_high_quality_resampling_without_losing_other_settings() {
        let directory = test_directory("resampling-migration");
        let path = directory.join("settings.json");
        let mut previous = AppSettings {
            schema_version: 6,
            sources: vec![source(StoredPath::Utf8("D:/Music".into()))],
            shuffle: true,
            repeat_mode: RepeatMode::One,
            now_playing_layout: NowPlayingLayout::B,
            ..AppSettings::default()
        };
        previous.theme.accent_hex = "#ABCDEF".into();
        previous
            .now_playing_appearance_preferences
            .background_blur_px = 8;
        let mut json = serde_json::to_value(previous.clone()).unwrap();
        json.as_object_mut().unwrap().remove("resamplingMode");
        fs::write(&path, serde_json::to_vec(&json).unwrap()).expect("write schema six settings");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("migrate settings");
        let migrated = store.snapshot().unwrap();
        assert_eq!(migrated.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(migrated.resampling_mode, ResamplingMode::HighQuality);
        assert_eq!(migrated.theme, previous.theme);
        assert_eq!(
            migrated.now_playing_appearance_preferences,
            previous.now_playing_appearance_preferences
        );
        assert_eq!(migrated.sources, previous.sources);
        assert!(migrated.shuffle);
        assert_eq!(migrated.repeat_mode, RepeatMode::One);
        assert_eq!(migrated.now_playing_layout, NowPlayingLayout::B);

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
        assert_eq!(persisted["resamplingMode"], "highQuality");
        assert_eq!(persisted["dseeHx"], false);
    }

    #[test]
    fn unknown_resampling_mode_falls_back_to_high_quality() {
        for stored in [
            serde_json::json!("highestQuality"),
            serde_json::json!(3),
            serde_json::json!(null),
            serde_json::json!({ "mode": "sinc" }),
        ] {
            let directory = test_directory("resampling-unknown");
            let path = directory.join("settings.json");
            let mut json = serde_json::to_value(AppSettings {
                shuffle: true,
                ..AppSettings::default()
            })
            .unwrap();
            json["resamplingMode"] = stored.clone();
            fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

            let store = SettingsStore::open(&path, AppSettings::default())
                .unwrap_or_else(|error| panic!("{stored}: {error:?}"));
            let settings = store.snapshot().unwrap();
            assert_eq!(
                settings.resampling_mode,
                ResamplingMode::HighQuality,
                "{stored}"
            );
            assert!(settings.shuffle, "other settings survive {stored}");
        }
    }

    #[test]
    fn resampling_mode_roundtrips_through_the_store() {
        let directory = test_directory("resampling-roundtrip");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(
            store.snapshot().unwrap().resampling_mode,
            ResamplingMode::HighQuality
        );
        store
            .update(|settings| {
                settings.resampling_mode = ResamplingMode::WindowsBuiltin;
                Ok(())
            })
            .unwrap();
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["resamplingMode"], "windowsBuiltin");
        drop(store);

        let reopened = SettingsStore::open(&path, AppSettings::default()).unwrap();
        assert_eq!(
            reopened.snapshot().unwrap().resampling_mode,
            ResamplingMode::WindowsBuiltin
        );
    }

    #[test]
    fn schema_three_migrates_appearance_defaults_without_losing_other_settings() {
        let directory = test_directory("appearance-migration");
        let path = directory.join("settings.json");
        let mut previous = AppSettings {
            schema_version: 3,
            sources: vec![source(StoredPath::Utf8("D:/Music".into()))],
            shuffle: true,
            repeat_mode: RepeatMode::All,
            now_playing_layout: NowPlayingLayout::B,
            ..AppSettings::default()
        };
        previous.theme.background_hex = "#123456".into();
        previous.lyrics_preferences.show_translation = true;
        let mut json = serde_json::to_value(previous.clone()).unwrap();
        json.as_object_mut()
            .unwrap()
            .remove("nowPlayingAppearancePreferences");
        fs::write(&path, serde_json::to_vec(&json).unwrap()).expect("write schema three settings");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("migrate settings");
        let migrated = store.snapshot().unwrap();
        assert_eq!(migrated.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(
            migrated.now_playing_appearance_preferences,
            NowPlayingAppearancePreferences::default()
        );
        assert_eq!(migrated.theme, previous.theme);
        assert_eq!(migrated.lyrics_preferences, previous.lyrics_preferences);
        assert_eq!(migrated.sources, previous.sources);
        assert!(migrated.shuffle);
        assert_eq!(migrated.repeat_mode, RepeatMode::All);
        assert_eq!(migrated.now_playing_layout, NowPlayingLayout::B);

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["backgroundBlurPx"],
            10
        );
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["backgroundOpacityPercent"],
            80
        );
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["coverCornerStyle"],
            "rounded"
        );
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["timelineStyle"],
            "edge"
        );
        assert!(
            persisted["nowPlayingAppearancePreferences"]["surfaceTransparencyPercent"].is_null()
        );
    }

    #[test]
    fn appearance_preferences_roundtrip_reopen_and_enforce_ranges() {
        let directory = test_directory("appearance-restart");
        let path = directory.join("settings.json");
        let store = SettingsStore::open(&path, AppSettings::default()).expect("create settings");
        let preferences = NowPlayingAppearancePreferences {
            background_blur_px: 0,
            background_opacity_percent: 100,
            cover_corner_style: CoverCornerStyle::Square,
            timeline_style: TimelineStyle::Edge,
        };
        let saved = store
            .update(|settings| {
                settings.now_playing_appearance_preferences = preferences;
                Ok(())
            })
            .expect("save boundary values");
        assert_eq!(saved.now_playing_appearance_preferences, preferences);

        let reopened = SettingsStore::open(&path, AppSettings::default()).expect("reopen settings");
        assert_eq!(
            reopened
                .snapshot()
                .unwrap()
                .now_playing_appearance_preferences,
            preferences
        );

        for invalid in [
            NowPlayingAppearancePreferences {
                background_blur_px: 51,
                ..preferences
            },
            NowPlayingAppearancePreferences {
                background_opacity_percent: 101,
                ..preferences
            },
        ] {
            assert!(reopened
                .update(|settings| {
                    settings.now_playing_appearance_preferences = invalid;
                    Ok(())
                })
                .is_err());
            assert_eq!(
                reopened
                    .snapshot()
                    .unwrap()
                    .now_playing_appearance_preferences,
                preferences
            );
        }
    }

    #[test]
    fn appearance_preferences_dto_uses_camel_case_json_keys() {
        let preferences = NowPlayingAppearancePreferences {
            background_blur_px: 12,
            background_opacity_percent: 67,
            cover_corner_style: CoverCornerStyle::Square,
            timeline_style: TimelineStyle::Edge,
        };
        let value = serde_json::to_value(preferences).unwrap();
        assert_eq!(value["backgroundBlurPx"], 12);
        assert_eq!(value["backgroundOpacityPercent"], 67);
        assert_eq!(value["coverCornerStyle"], "square");
        assert_eq!(value["timelineStyle"], "edge");
        assert_eq!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(value).unwrap(),
            preferences
        );
        assert!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(serde_json::json!({
                "backgroundBlurPx": -1,
                "backgroundOpacityPercent": 50
            }))
            .is_err()
        );
    }

    #[test]
    fn missing_cover_corner_style_defaults_to_rounded_and_rejects_unknown_values() {
        let directory = test_directory("appearance-cover-corner");
        let path = directory.join("settings.json");
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json["schemaVersion"] = serde_json::json!(5);
        json["nowPlayingAppearancePreferences"] = serde_json::json!({
            "backgroundBlurPx": 15,
            "backgroundOpacityPercent": 55
        });
        fs::write(&path, serde_json::to_vec(&json).unwrap())
            .expect("write settings without cover corner");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("open settings");
        let snapshot = store.snapshot().unwrap();
        assert_eq!(
            snapshot
                .now_playing_appearance_preferences
                .cover_corner_style,
            CoverCornerStyle::Rounded
        );

        let saved = store
            .update(|settings| {
                settings
                    .now_playing_appearance_preferences
                    .cover_corner_style = CoverCornerStyle::Square;
                Ok(())
            })
            .expect("save square corners");
        assert_eq!(
            saved.now_playing_appearance_preferences.cover_corner_style,
            CoverCornerStyle::Square
        );

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["coverCornerStyle"],
            "square"
        );

        assert!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(serde_json::json!({
                "backgroundBlurPx": 12,
                "backgroundOpacityPercent": 50,
                "coverCornerStyle": "circle"
            }))
            .is_err()
        );
    }

    #[test]
    fn missing_timeline_style_defaults_to_edge_and_rejects_unknown_values() {
        let directory = test_directory("appearance-timeline-style");
        let path = directory.join("settings.json");
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json["schemaVersion"] = serde_json::json!(5);
        json["nowPlayingAppearancePreferences"] = serde_json::json!({
            "backgroundBlurPx": 15,
            "backgroundOpacityPercent": 55,
            "coverCornerStyle": "square"
        });
        fs::write(&path, serde_json::to_vec(&json).unwrap())
            .expect("write settings without timeline");

        let store = SettingsStore::open(&path, AppSettings::default()).expect("open settings");
        let snapshot = store.snapshot().unwrap();
        assert_eq!(
            snapshot.now_playing_appearance_preferences.timeline_style,
            TimelineStyle::Edge
        );

        let saved = store
            .update(|settings| {
                settings.now_playing_appearance_preferences.timeline_style = TimelineStyle::Edge;
                Ok(())
            })
            .expect("save edge timeline");
        assert_eq!(
            saved.now_playing_appearance_preferences.timeline_style,
            TimelineStyle::Edge
        );

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            persisted["nowPlayingAppearancePreferences"]["timelineStyle"],
            "edge"
        );

        assert_eq!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(serde_json::json!({
                "backgroundBlurPx": 12,
                "backgroundOpacityPercent": 50,
                "timelineStyle": "minimal"
            }))
            .unwrap()
            .timeline_style,
            TimelineStyle::Edge
        );
        assert_eq!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(serde_json::json!({
                "backgroundBlurPx": 12,
                "backgroundOpacityPercent": 50,
                "timelineStyle": "line"
            }))
            .unwrap()
            .timeline_style,
            TimelineStyle::Edge
        );

        assert!(
            serde_json::from_value::<NowPlayingAppearancePreferences>(serde_json::json!({
                "backgroundBlurPx": 12,
                "backgroundOpacityPercent": 50,
                "timelineStyle": "chunky"
            }))
            .is_err()
        );
    }

    #[test]
    fn schema_four_legacy_surface_values_migrate_to_transparent_surfaces_and_default_brightness() {
        for legacy_surface in [0, 100] {
            let directory = test_directory(&format!("appearance-v4-surface-{legacy_surface}"));
            let path = directory.join("settings.json");
            let mut json = serde_json::to_value(AppSettings::default()).unwrap();
            json["schemaVersion"] = serde_json::json!(4);
            json["nowPlayingAppearancePreferences"] = serde_json::json!({
                "backgroundBlurPx": 27,
                "surfaceTransparencyPercent": legacy_surface
            });
            json["sources"] = serde_json::json!([source(StoredPath::Utf8("D:/Music".into()))]);
            json["shuffle"] = serde_json::json!(true);
            json["theme"]["backgroundHex"] = serde_json::json!("#123456");
            json["lyricsPreferences"]["showTranslation"] = serde_json::json!(true);
            json["repeatMode"] = serde_json::json!("all");
            json["nowPlayingLayout"] = serde_json::json!("b");
            assert_eq!(
                serde_json::from_value::<NowPlayingAppearancePreferences>(
                    json["nowPlayingAppearancePreferences"].clone()
                )
                .unwrap()
                .background_blur_px,
                27
            );
            fs::write(&path, serde_json::to_vec(&json).unwrap()).expect("write legacy settings");

            let store = SettingsStore::open(&path, AppSettings::default())
                .expect("migrate legacy settings");
            let migrated = store.snapshot().unwrap();
            assert_eq!(
                migrated
                    .now_playing_appearance_preferences
                    .background_blur_px,
                27
            );
            assert_eq!(
                migrated
                    .now_playing_appearance_preferences
                    .background_opacity_percent,
                80
            );
            assert!(migrated.shuffle);
            assert_eq!(migrated.sources.len(), 1);
            assert_eq!(migrated.theme.background_hex, "#123456");
            assert!(migrated.lyrics_preferences.show_translation);
            assert_eq!(migrated.repeat_mode, RepeatMode::All);
            assert_eq!(migrated.now_playing_layout, NowPlayingLayout::B);

            let persisted: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                persisted["nowPlayingAppearancePreferences"]["backgroundOpacityPercent"],
                80
            );
            assert!(
                persisted["nowPlayingAppearancePreferences"]["surfaceTransparencyPercent"]
                    .is_null()
            );
        }
    }

    #[test]
    fn appearance_reads_legacy_background_brightness_as_opacity() {
        let preferences: NowPlayingAppearancePreferences =
            serde_json::from_value(serde_json::json!({
                "backgroundBlurPx": 18,
                "backgroundBrightnessPercent": 58
            }))
            .expect("deserialize legacy brightness key");
        assert_eq!(preferences.background_opacity_percent, 58);

        let written = serde_json::to_value(preferences).expect("serialize appearance");
        assert_eq!(written["backgroundOpacityPercent"], 58);
        assert!(written.get("backgroundBrightnessPercent").is_none());
    }

    #[test]
    fn theme_reads_legacy_main_background_brightness_as_opacity() {
        let theme: ThemeSettings = serde_json::from_value(serde_json::json!({
            "backgroundHex": "#000000",
            "accentHex": "#55D9FF",
            "mainBackgroundBrightnessPercent": 62
        }))
        .expect("deserialize legacy brightness key");
        assert_eq!(theme.main_background_opacity_percent, 62);

        let written = serde_json::to_value(&theme).expect("serialize theme");
        assert_eq!(written["mainBackgroundOpacityPercent"], 62);
        assert!(written.get("mainBackgroundBrightnessPercent").is_none());
    }

    #[test]
    fn theme_accent_mode_defaults_to_auto_and_loads_leniently() {
        assert_eq!(ThemeSettings::default().accent_mode, AccentMode::Auto);
        let base = serde_json::json!({ "backgroundHex": "#000000", "accentHex": "#A9C3FE" });
        let old: ThemeSettings = serde_json::from_value(base.clone()).expect("old theme");
        assert_eq!(old.accent_mode, AccentMode::Auto);
        for (stored, expected) in [
            (serde_json::json!("fixed"), AccentMode::Fixed),
            (serde_json::json!("auto"), AccentMode::Auto),
            (serde_json::json!("rainbow"), AccentMode::Auto),
            (serde_json::json!(3), AccentMode::Auto),
            (serde_json::Value::Null, AccentMode::Auto),
        ] {
            let mut value = base.clone();
            value["accentMode"] = stored.clone();
            let theme: ThemeSettings = serde_json::from_value(value).expect("theme");
            assert_eq!(theme.accent_mode, expected, "{stored}");
        }
        let fixed = ThemeSettings {
            accent_mode: AccentMode::Fixed,
            ..ThemeSettings::default()
        };
        let json = serde_json::to_value(&fixed).expect("serialize");
        assert_eq!(json["accentMode"], "fixed");
    }

    #[test]
    fn theme_color_mode_defaults_for_old_settings_and_round_trips_new_selection() {
        let old: ThemeSettings = serde_json::from_value(serde_json::json!({
            "backgroundHex": "#000000",
            "accentHex": "#55D9FF"
        }))
        .expect("deserialize old theme settings");
        assert_eq!(old.color_mode, ThemeColorMode::AutoBackgroundOpacity);
        assert_eq!(
            old.background_opacity_text_color,
            BackgroundOpacityTextColor::White
        );
        assert_eq!(old.main_background_clarity_percent, 65);
        assert_eq!(old.cover_background_clarity_percent, 50);
        assert_eq!(old.border_opacity_percent, 10);
        assert_eq!(old.divider_opacity_percent, 10);

        let selected = ThemeSettings {
            border_opacity_percent: 63,
            divider_opacity_percent: 42,
            color_mode: ThemeColorMode::AutoBackgroundOpacity,
            background_opacity_text_color: BackgroundOpacityTextColor::Black,
            main_background_clarity_percent: 35,
            cover_background_clarity_percent: 72,
            ..ThemeSettings::default()
        };
        let json = serde_json::to_value(&selected).expect("serialize selected theme");
        let restored: ThemeSettings = serde_json::from_value(json).expect("restore selected theme");
        assert_eq!(restored.color_mode, ThemeColorMode::AutoBackgroundOpacity);
        assert_eq!(
            restored.background_opacity_text_color,
            BackgroundOpacityTextColor::Black
        );
        assert_eq!(restored.main_background_clarity_percent, 35);
        assert_eq!(restored.cover_background_clarity_percent, 72);
        assert_eq!(restored.border_opacity_percent, 63);
        assert_eq!(restored.divider_opacity_percent, 42);
    }

    #[test]
    fn legacy_shared_background_clarity_migrates_to_both_independent_settings() {
        let directory = test_directory("legacy-shared-background-clarity");
        let path = directory.join("settings.json");
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": SETTINGS_SCHEMA_VERSION,
                "theme": {
                    "backgroundHex": "#000000",
                    "accentHex": "#55D9FF",
                    "backgroundClarityPercent": 64
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let (settings, migrated) = read_settings(&path).expect("read legacy clarity settings");
        assert!(migrated);
        assert_eq!(settings.theme.main_background_clarity_percent, 64);
        assert_eq!(settings.theme.cover_background_clarity_percent, 64);

        let _store = SettingsStore::open(&path, AppSettings::default())
            .expect("open and persist migrated clarity settings");
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).expect("read migrated settings"))
                .expect("parse migrated settings");
        assert_eq!(persisted["theme"]["mainBackgroundClarityPercent"], 64);
        assert_eq!(persisted["theme"]["coverBackgroundClarityPercent"], 64);
        assert!(persisted["theme"].get("backgroundClarityPercent").is_none());
    }

    #[test]
    fn schema_eight_background_migration_preserves_image_and_defaults_to_solid_without_one() {
        for (label, has_image, expected_mode) in [
            ("with-image", true, MainBackgroundMode::SingleImage),
            ("without-image", false, MainBackgroundMode::Solid),
        ] {
            let directory = test_directory(&format!("background-v8-{label}"));
            let path = directory.join("settings.json");
            let mut json =
                serde_json::to_value(AppSettings::default()).expect("serialize defaults");
            json["schemaVersion"] = serde_json::json!(8);
            let theme = json["theme"].as_object_mut().expect("theme object");
            theme.remove("mainBackgroundMode");
            theme.remove("slideshowFolder");
            theme.remove("slideshowIntervalMinutes");
            theme.remove("slideshowOrder");
            fs::write(
                &path,
                serde_json::to_vec(&json).expect("serialize legacy settings"),
            )
            .expect("write legacy settings");
            if has_image {
                fs::write(directory.join("background"), b"legacy background marker")
                    .expect("write legacy background marker");
            }

            let store =
                SettingsStore::open(&path, AppSettings::default()).expect("open v8 settings");
            let migrated = store.snapshot().expect("snapshot migrated settings");
            assert_eq!(migrated.theme.main_background_mode, expected_mode);
            assert_eq!(migrated.theme.slideshow_interval_minutes, 2);
            assert_eq!(migrated.theme.slideshow_order, SlideshowOrder::Sequential);
            let persisted: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).expect("read migrated settings"))
                    .expect("parse migrated settings");
            assert_eq!(persisted["schemaVersion"], SETTINGS_SCHEMA_VERSION);
            assert_eq!(
                persisted["theme"]["mainBackgroundMode"],
                match expected_mode {
                    MainBackgroundMode::SingleImage => "singleImage",
                    MainBackgroundMode::Solid => "solid",
                    _ => unreachable!(),
                }
            );
            fs::remove_dir_all(directory).expect("remove test directory");
        }
    }

    #[test]
    fn window_geometry_migrates_from_v5_and_clamps_offscreen() {
        let directory = test_directory("window-geometry");
        let path = directory.join("settings.json");
        fs::write(
            &path,
            r##"{"schemaVersion":5,"theme":{"backgroundHex":"#000000","accentHex":"#55D9FF"},"shuffle":false,"repeatMode":"off","sourceRegistryAuthoritative":true,"sources":[]}"##,
        )
        .expect("write v5 settings");
        let (settings, migrated) = read_settings(&path).expect("read v5");
        assert!(migrated);
        assert_eq!(settings.schema_version, SETTINGS_SCHEMA_VERSION);
        assert!(settings.window_geometry.is_none());

        let offscreen = WindowGeometry {
            x: -8000,
            y: -8000,
            width: 200,
            height: 200,
            maximized: false,
        };
        let clamped = clamp_window_geometry_to_monitors(offscreen, &[(0, 0, 1920, 1080)]);
        assert_eq!(clamped.width, WindowGeometry::MIN_WIDTH);
        assert_eq!(clamped.height, WindowGeometry::MIN_HEIGHT);
        assert!(clamped.x >= 0 && clamped.y >= 0);

        let store = SettingsStore::open(&path, AppSettings::default()).expect("open");
        store
            .update(|settings| {
                settings.window_geometry = Some(WindowGeometry {
                    x: 120,
                    y: 80,
                    width: 1100,
                    height: 700,
                    maximized: true,
                });
                Ok(())
            })
            .expect("persist geometry");
        let reopened = SettingsStore::open(&path, AppSettings::default())
            .expect("reopen")
            .snapshot()
            .expect("snapshot");
        let geo = reopened.window_geometry.expect("geometry saved");
        assert_eq!(geo.x, 120);
        assert_eq!(geo.width, 1100);
        assert!(geo.maximized);
    }

    #[test]
    fn minimized_window_geometry_is_not_a_valid_restore_snapshot() {
        let minimized = WindowGeometry {
            x: -32_000,
            y: -32_000,
            width: 359,
            height: 42,
            maximized: false,
        };
        assert!(!minimized.is_valid_restore_snapshot());

        let valid_negative_monitor_position = WindowGeometry {
            x: -1_920,
            y: 0,
            width: 1_360,
            height: 900,
            maximized: false,
        };
        assert!(valid_negative_monitor_position.is_valid_restore_snapshot());

        let too_small = WindowGeometry {
            width: WindowGeometry::MIN_WIDTH,
            height: WindowGeometry::MIN_HEIGHT - 1,
            ..valid_negative_monitor_position
        };
        assert!(!too_small.is_valid_restore_snapshot());
    }

    #[test]
    fn cover_cache_limit_has_the_same_range_and_a_half_gigabyte_default() {
        assert_eq!(AppSettings::default().cover_cache_limit_mb, 500);
        assert_eq!(clamp_cover_cache_limit_mb(0), 100);
        assert_eq!(clamp_cover_cache_limit_mb(60_000), 5_000);
        assert_eq!(clamp_cover_cache_limit_mb(1_049), 1_000);
    }

    #[test]
    fn remote_cache_limit_is_a_tenth_of_a_gigabyte_step_between_0_1_and_5_gb() {
        assert_eq!(AppSettings::default().remote_cache_limit_mb, 1_000);
        assert_eq!(clamp_remote_cache_limit_mb(0), 100);
        assert_eq!(clamp_remote_cache_limit_mb(60_000), 5_000);
        assert_eq!(clamp_remote_cache_limit_mb(1_000), 1_000);
        assert_eq!(clamp_remote_cache_limit_mb(1_049), 1_000);
        assert_eq!(clamp_remote_cache_limit_mb(1_050), 1_100);
        // A settings file without the field gets the default; one with a wild value is clamped.
        let loaded: serde_json::Value = serde_json::json!({ "remoteCacheLimitMb": 99_999 });
        let restored =
            clamp_remote_cache_limit_mb(loaded["remoteCacheLimitMb"].as_u64().unwrap() as u32);
        assert_eq!(restored, 5_000);
    }
}
