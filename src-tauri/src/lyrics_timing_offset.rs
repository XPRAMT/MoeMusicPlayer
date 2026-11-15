//! The per-track lyric delay (歌詞同步) lives in the library database (`track_lyrics_timing_offsets`, tenths of a
//! second), the same on Windows and Android. The renderer reads and writes it only through these commands; the old
//! browser-storage values are handed over once by `lyrics_timing_offsets_import`.
//!
//! The native lyric windows (Windows taskbar and floating lyrics, the Android floating overlay) take the delay from
//! here only, one path on both platforms: when their lyrics arrive this module reads the track's delay from the
//! database and hands it over with them (`native_lyrics_shown`), and every store (`lyrics_timing_offset_set`, the
//! legacy import) pushes the new value to them at once (`native_delay_stored`). The page never sends the delay to
//! them. Only the last step is the platform's: the Windows renderer takes the delay itself
//! (`NativeLyrics::set_timing_delay`), the Android overlay takes the lyrics with the delay folded into their offset
//! (`overlay_data`, the same `display_offset_ms` rule).

use std::sync::Mutex;

use player_core::TrackId;
use serde::Deserialize;
use tauri::{AppHandle, Manager, State};

use super::AppState;

/// Seconds (any number) to stored tenths: the shared rule `clamp_timing_delay_sec` (±10 s in tenths, non-finite 0).
fn seconds_to_tenths(delay_sec: f64) -> i64 {
    (player_lyrics_rules::clamp_timing_delay_sec(delay_sec) * 10.0).round() as i64
}

fn tenths_to_seconds(tenths: i64) -> f64 {
    tenths as f64 / 10.0
}

fn database(state: &AppState) -> Result<&player_db::Database, String> {
    state.database.as_ref().ok_or_else(|| {
        state
            .database_error
            .clone()
            .unwrap_or_else(|| "曲庫資料庫無法使用".to_owned())
    })
}

fn parse_track(track_id: &str) -> Result<TrackId, String> {
    TrackId::parse(track_id).map_err(|_| "曲目識別碼無效。".to_owned())
}

/// The stored delay in seconds (0 when none).
#[tauri::command]
pub async fn lyrics_timing_offset_get(
    state: State<'_, AppState>,
    track_id: String,
) -> Result<f64, String> {
    let track_id = parse_track(&track_id)?;
    let tenths = database(&state)?
        .lyrics_timing_offset_tenths(track_id)
        .map_err(|error| error.to_string())?;
    Ok(tenths_to_seconds(tenths))
}

/// Store the delay (clamped, one decimal; 0 removes it) and return what was stored. The native lyric windows get the
/// stored value at once.
#[tauri::command]
pub async fn lyrics_timing_offset_set(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    delay_sec: f64,
) -> Result<f64, String> {
    let id = parse_track(&track_id)?;
    let _work = super::enter_database_work(&state)?;
    let tenths = database(&state)?
        .set_lyrics_timing_offset_tenths(id, seconds_to_tenths(delay_sec))
        .map_err(|error| error.to_string())?;
    let stored = tenths_to_seconds(tenths);
    native_delay_stored(&app, track_id, stored);
    Ok(stored)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyLyricsTimingOffset {
    track_id: String,
    delay_sec: f64,
}

/// Entries whose key is not a Track ID cannot belong to any track and are dropped.
fn legacy_entries(entries: &[LegacyLyricsTimingOffset]) -> Vec<(TrackId, i64)> {
    entries
        .iter()
        .filter_map(|entry| {
            let track_id = TrackId::parse(&entry.track_id).ok()?;
            Some((track_id, seconds_to_tenths(entry.delay_sec)))
        })
        .collect()
}

/// One-time hand-over of the old browser-storage delays. A track that already has a delay keeps it. Returns the
/// number of rows added; on success the caller removes the old keys.
#[tauri::command]
pub async fn lyrics_timing_offsets_import(
    app: AppHandle,
    state: State<'_, AppState>,
    entries: Vec<LegacyLyricsTimingOffset>,
) -> Result<usize, String> {
    let _work = super::enter_database_work(&state)?;
    let added = database(&state)?
        .import_lyrics_timing_offsets(&legacy_entries(&entries))
        .map_err(|error| error.to_string())?;
    if added > 0 {
        // The shown track may be one of them.
        let shown = SHOWN.lock().ok().and_then(|shown| shown.track_id.clone());
        if let Some(track_id) = shown {
            let delay = stored_delay_sec(&app, &track_id);
            native_delay_stored(&app, track_id, delay);
        }
    }
    Ok(added)
}

/// What the native lyric windows show: the track whose delay they need and the delay they were given.
#[derive(Debug, Default)]
struct Shown {
    /// Bumped by every new lyrics hand-over, so a slower database read for an older one is dropped.
    generation: u64,
    track_id: Option<String>,
    /// The delay the windows have (`None`: the lyrics still wait for their first read).
    delivered: Option<f64>,
    /// A delay stored while the first read was still running: it wins over what that read returns.
    stored_meanwhile: Option<f64>,
}

impl Shown {
    const NONE: Self = Self {
        generation: 0,
        track_id: None,
        delivered: None,
        stored_meanwhile: None,
    };

    /// New lyrics for `track_id` (`None`: no track); returns their generation.
    fn begin(&mut self, track_id: Option<String>) -> u64 {
        self.generation += 1;
        self.track_id = track_id;
        self.delivered = None;
        self.stored_meanwhile = None;
        self.generation
    }

    /// The database read for `generation` returned `read_sec`: the delay to hand over with the lyrics, or `None` when
    /// newer lyrics have arrived since.
    fn settle(&mut self, generation: u64, read_sec: f64) -> Option<f64> {
        if generation != self.generation {
            return None;
        }
        let delay = self.stored_meanwhile.take().unwrap_or(read_sec);
        self.delivered = Some(delay);
        Some(delay)
    }

    /// `delay_sec` was stored for `track_id`: the delay to push to the windows now, if they show that track with a
    /// different one.
    fn stored(&mut self, track_id: &str, delay_sec: f64) -> Option<f64> {
        if self.track_id.as_deref() != Some(track_id) {
            return None;
        }
        match self.delivered {
            None => {
                self.stored_meanwhile = Some(delay_sec);
                None
            }
            Some(current) if current == delay_sec => None,
            Some(_) => {
                self.delivered = Some(delay_sec);
                Some(delay_sec)
            }
        }
    }
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown::NONE);

/// The stored delay of `track_id` in seconds (0 when none or unreadable).
fn stored_delay_sec(app: &AppHandle, track_id: &str) -> f64 {
    let Some(state) = app.try_state::<AppState>() else {
        return 0.0;
    };
    let Ok(id) = TrackId::parse(track_id) else {
        return 0.0;
    };
    database(&state)
        .ok()
        .and_then(|db| db.lyrics_timing_offset_tenths(id).ok())
        .map_or(0.0, tenths_to_seconds)
}

/// The native lyric windows got new lyrics for `track_id`: read its delay (off the caller's thread) and call
/// `deliver` with it, unless newer lyrics arrived meanwhile. `deliver` runs under the lock, so a store cannot slip
/// between the read and the hand-over.
#[cfg_attr(
    not(any(target_os = "windows", target_os = "android")),
    allow(dead_code)
)]
pub fn native_lyrics_shown(
    app: &AppHandle,
    track_id: Option<String>,
    deliver: impl FnOnce(f64) + Send + 'static,
) {
    let generation = match SHOWN.lock() {
        Ok(mut shown) => shown.begin(track_id.clone()),
        Err(_) => return,
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let read = track_id
            .as_deref()
            .map_or(0.0, |id| stored_delay_sec(&app, id));
        if let Ok(mut shown) = SHOWN.lock() {
            if let Some(delay) = shown.settle(generation, read) {
                deliver(delay);
            }
        }
    });
}

/// A delay was stored: the windows showing that track get it now.
fn native_delay_stored(app: &AppHandle, track_id: String, delay_sec: f64) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(mut shown) = SHOWN.lock() {
            if let Some(delay) = shown.stored(&track_id, delay_sec) {
                redeliver(&app, &track_id, delay);
            }
        }
    });
}

/// The platform's hand-over of a changed delay for the lyrics already shown.
fn redeliver(app: &AppHandle, track_id: &str, delay_sec: f64) {
    #[cfg(target_os = "windows")]
    if let Some(renderer) = crate::native_lyrics::renderer(app) {
        renderer.set_timing_delay(track_id, delay_sec);
    }
    #[cfg(target_os = "android")]
    android::redeliver(app, track_id, delay_sec);
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    let _ = (app, track_id, delay_sec);
}

/// The Android overlay's lyrics (`floatingLyricsUpdate { data }`, built by `buildFloatingLyricsNativeData` with the
/// lyrics' own offset) with the per-track delay folded into `offsetMs`, the overlay's one offset.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn overlay_data(data: &serde_json::Value, delay_sec: f64) -> serde_json::Value {
    let mut data = data.clone();
    if let Some(object) = data.as_object_mut() {
        let own = object.get("offsetMs").and_then(serde_json::Value::as_f64);
        let offset = player_lyrics_rules::display_offset_ms(own, delay_sec).round() as i64;
        object.insert("offsetMs".to_owned(), serde_json::Value::from(offset));
    }
    data
}

/// The Android connector: the overlay draws the lines itself, so it gets them again with the new offset.
#[cfg(target_os = "android")]
pub mod android {
    use std::sync::Mutex;

    use tauri::AppHandle;
    use tauri_plugin_media_index::MediaIndexExt;

    /// The last lyrics from the page (own offset), for a resend when the delay changes.
    static DATA: Mutex<Option<(String, serde_json::Value)>> = Mutex::new(None);

    fn send(app: &AppHandle, data: &serde_json::Value, delay_sec: f64) {
        let payload = serde_json::json!({ "data": super::overlay_data(data, delay_sec) });
        if let Err(error) = app
            .media_index()
            .floating_lyrics("floatingLyricsUpdate", payload)
        {
            eprintln!("floating lyrics data: {error}");
        }
    }

    /// The page's `floatingLyricsUpdate { data }`: hand it to the overlay with the track's delay.
    pub fn lyrics(app: &AppHandle, data: serde_json::Value) {
        let track_id = data
            .get("trackId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let deliver_app = app.clone();
        super::native_lyrics_shown(app, track_id.clone(), move |delay_sec| {
            send(&deliver_app, &data, delay_sec);
            if let Ok(mut last) = DATA.lock() {
                *last = track_id.map(|id| (id, data));
            }
        });
    }

    pub(super) fn redeliver(app: &AppHandle, track_id: &str, delay_sec: f64) {
        let data = DATA
            .lock()
            .ok()
            .and_then(|last| last.clone())
            .filter(|(id, _)| id == track_id)
            .map(|(_, data)| data);
        if let Some(data) = data {
            send(app, &data, delay_sec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored value follows the one clamp rule (`player-lyrics-rules`), the same vectors the page's
    /// `clampLyricsTimingOffsetSec` is checked against.
    #[test]
    fn the_stored_tenths_follow_the_shared_clamp_vectors() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/fixtures/lyrics-rules-vectors.json"
        );
        let vectors: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("vectors")).unwrap();
        let cases = vectors["timingDelay"].as_array().expect("timingDelay");
        assert!(!cases.is_empty());
        for case in cases {
            let expected = case["expected"].as_f64().unwrap();
            let tenths = seconds_to_tenths(case["delaySec"].as_f64().unwrap());
            assert_eq!(tenths_to_seconds(tenths), expected, "{case}");
        }
    }

    #[test]
    fn new_lyrics_get_the_read_delay_and_older_reads_are_dropped() {
        let mut shown = Shown::default();
        let a = shown.begin(Some("a".into()));
        let b = shown.begin(Some("b".into()));
        // The read for A comes back after B arrived: dropped (it would otherwise give B the delay of A).
        assert_eq!(shown.settle(a, 1.5), None);
        assert_eq!(shown.settle(b, -0.3), Some(-0.3));
        // No track: delay 0; a store for the previous track no longer reaches the windows.
        let none = shown.begin(None);
        assert_eq!(shown.settle(none, 0.0), Some(0.0));
        assert_eq!(shown.stored("b", 2.0), None);
    }

    #[test]
    fn a_stored_delay_reaches_the_shown_track_at_once() {
        let mut shown = Shown::default();
        let g = shown.begin(Some("a".into()));
        assert_eq!(shown.settle(g, 0.0), Some(0.0));
        assert_eq!(shown.stored("a", 1.2), Some(1.2));
        assert_eq!(shown.stored("a", 1.2), None, "same value: nothing to push");
        assert_eq!(shown.stored("other", 3.0), None);
        assert_eq!(shown.stored("a", 0.0), Some(0.0));
    }

    #[test]
    fn a_delay_stored_during_the_first_read_wins_over_that_read() {
        let mut shown = Shown::default();
        let g = shown.begin(Some("a".into()));
        assert_eq!(shown.stored("a", 2.5), None, "waits for the hand-over");
        assert_eq!(shown.settle(g, 0.0), Some(2.5));
        assert_eq!(shown.stored("a", 2.5), None);
    }

    #[test]
    fn the_overlay_offset_is_the_shared_display_offset() {
        let data =
            serde_json::json!({ "trackId": "t", "offsetMs": 250, "durationMs": 1000, "lines": [] });
        let out = overlay_data(&data, 1.5);
        assert_eq!(out["offsetMs"], serde_json::json!(-1250));
        assert_eq!(out["trackId"], "t");
        assert_eq!(out["durationMs"], 1000);
        for (own, delay) in [(Some(0.0), 0.15), (Some(100.0), -1.25), (None, 25.0)] {
            let data = serde_json::json!({ "trackId": "t", "offsetMs": own, "lines": [] });
            let expected = player_lyrics_rules::display_offset_ms(own, delay);
            assert_eq!(
                overlay_data(&data, delay)["offsetMs"].as_f64(),
                Some(expected)
            );
        }
    }

    #[test]
    fn seconds_round_to_tenths_and_clamp() {
        assert_eq!(seconds_to_tenths(1.25), 13);
        assert_eq!(seconds_to_tenths(-0.04), 0);
        assert_eq!(seconds_to_tenths(-12.0), -100);
        assert_eq!(seconds_to_tenths(10.2), 100);
        assert_eq!(seconds_to_tenths(f64::NAN), 0);
        assert_eq!(tenths_to_seconds(-13), -1.3);
    }

    #[test]
    fn legacy_entries_drop_keys_that_are_not_track_ids() {
        let id = TrackId::new();
        let entries = vec![
            LegacyLyricsTimingOffset {
                track_id: id.to_string(),
                delay_sec: 2.0,
            },
            LegacyLyricsTimingOffset {
                track_id: "C:/music/a.flac".to_owned(),
                delay_sec: 1.0,
            },
        ];
        assert_eq!(legacy_entries(&entries), vec![(id, 20)]);
    }

    #[test]
    fn legacy_import_moves_values_into_a_temporary_database() {
        let db = player_db::Database::open_in_memory().expect("database");
        let id = TrackId::new();
        let entries = vec![LegacyLyricsTimingOffset {
            track_id: id.to_string(),
            delay_sec: -1.5,
        }];
        assert_eq!(
            db.import_lyrics_timing_offsets(&legacy_entries(&entries))
                .unwrap(),
            1
        );
        assert_eq!(db.lyrics_timing_offset_tenths(id).unwrap(), -15);
    }
}
