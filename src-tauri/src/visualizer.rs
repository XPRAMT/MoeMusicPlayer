//! The real-time visual effect of the Now Playing page (ADR 0056): one process-wide pipeline for Windows and Android.
//!
//! - The output taps call [`pcm_tap`]'s closure from the audio thread with the PCM about to be played. While the effect
//!   is inactive it returns at once; while active it pushes into the shared [`BandAnalyzer`] if the lock is free (it
//!   never waits and never allocates; a chunk that meets the emitter holding the lock is skipped).
//! - One emitter thread, started at the first activation: while active it advances the analyzer's playhead by the wall
//!   time since the last frame, computes the bands of the window ending there about 60 times per second and emits
//!   [`BANDS_EVENT`] (`{ "bands": [u8; 96], "highHz": f32 }`: the 48 bands of the left channel, then the 48 of the right,
//!   and the upper edge of the highest band at the analysed sample rate); while inactive it is parked (no polling). Audio that arrives in bursts
//!   (Android's ~100 ms Media3 buffers) is thus still shown at 60 frames per second. It emits nothing before a full
//!   analysis window arrived, when the playhead did not move since the last frame (no new audio to show), and for the
//!   second and later all-zero frames in a row (one zero frame is sent so the page can settle).
//! - The MilkDrop style (ADR 0058) pulls instead of listening: [`visualizer_waveform`] returns the 3072 bytes of the
//!   44.1 kHz-equivalent mixed, left and right waveforms ending at the playhead as one binary response, once per page
//!   frame. It only reads the analyzer under the same lock the emitter uses (briefly); the audio tap still never waits.
//! - [`set_visualizer_active`] is called by the page while the effect is shown and playing; the OpenRGB lighting
//!   ([`set_lights_active`], ADR 0061) asks for the analysis too while it draws (lighting on, connected, playing),
//!   whether or not the page is open. The analysis runs while either wants it; the page gets [`BANDS_EVENT`] only
//!   while it asked, the lighting gets every frame whose playhead moved ([`crate::openrgb::offer_frame`], a one-slot
//!   mailbox that never waits for the network) together with that frame's beat events and drum hits (the shared
//!   `player_visualizer::onset` detector) and its voice estimate (the shared `player_visualizer::melody` tracker,
//!   fed by the voice spectrum that [`BandAnalyzer::stereo_bands_with_voice`] reads from the same FFTs while the
//!   lighting draws). Both are stepped on the emitter thread, outside the analyzer's lock, with the time since the
//!   lighting's previous frame and the numbers in use that frame ([`crate::openrgb_tuning::onset`],
//!   [`crate::openrgb_tuning::melody`]); the page's event does not carry them and the audio thread does nothing
//!   more. Deactivating both also clears the analyzer, so a later activation never shows stale audio.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, TryLockError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use player_visualizer::follower::mixed_targets;
use player_visualizer::melody::MelodyTracker;
use player_visualizer::onset::OnsetDetector;
use player_visualizer::{BandAnalyzer, VoiceSpectrum, STEREO_BANDS, WAVEFORM_BYTES};
use serde::Serialize;
use tauri::{ipc::Response, AppHandle, Emitter, Runtime, State};

use crate::settings::{lenient_visualizer, VisualizerSettings};
use crate::AppState;

/// Event with the band levels of one frame.
pub const BANDS_EVENT: &str = "visualizer-bands";
/// Time between two frames (about 60 per second).
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// The analysis runs (the page's or the lighting's wish).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The page shows the effect while playing.
static PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The OpenRGB lighting draws.
static LIGHTS_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Serialises the updates of the three flags.
static ACTIVITY: Mutex<()> = Mutex::new(());
static ANALYZER: LazyLock<Mutex<BandAnalyzer>> = LazyLock::new(|| Mutex::new(BandAnalyzer::new()));
static EMITTER: OnceLock<Thread> = OnceLock::new();
static PLATFORM_HOOK: Mutex<Option<fn(bool)>> = Mutex::new(None);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BandsPayload<'a> {
    bands: &'a [u8],
    /// Upper edge of the highest band in Hz (`min(20 kHz, Nyquist)` of the analysed audio,
    /// [`BandAnalyzer::high_hz`]); the waveform style's frequency scale places its labels with it.
    high_hz: f32,
}

/// What the output taps call: interleaved `f32` PCM, its sample rate and its channel count.
pub type PcmTap = Arc<dyn Fn(&[f32], u32, u16) + Send + Sync>;

/// The closure the output taps call from the audio thread. It never blocks and never allocates.
pub fn pcm_tap() -> PcmTap {
    // Build the analyzer now, off the audio thread.
    LazyLock::force(&ANALYZER);
    Arc::new(|samples: &[f32], sample_rate: u32, channels: u16| {
        if !ACTIVE.load(Ordering::Relaxed) {
            return;
        }
        let mut analyzer = match ANALYZER.try_lock() {
            Ok(analyzer) => analyzer,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        analyzer.push_interleaved(samples, sample_rate, channels);
    })
}

/// Whether the page currently shows the effect while playing.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// A platform callback told about every activity change (Android forwards it to its tap so the tap costs nothing
/// while the effect is off). Called at once with the current state.
pub fn set_platform_active_hook(hook: fn(bool)) {
    *PLATFORM_HOOK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
    hook(is_active());
}

fn lock_analyzer() -> std::sync::MutexGuard<'static, BandAnalyzer> {
    ANALYZER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_wish<R: Runtime>(app: &AppHandle<R>, wish: &AtomicBool, value: bool) {
    let _serial = ACTIVITY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    wish.store(value, Ordering::SeqCst);
    let active = PAGE_ACTIVE.load(Ordering::SeqCst) || LIGHTS_ACTIVE.load(Ordering::SeqCst);
    set_active(app, active);
}

/// The OpenRGB lighting draws (`true`) or stopped (ADR 0061).
pub fn set_lights_active<R: Runtime>(app: &AppHandle<R>, active: bool) {
    set_wish(app, &LIGHTS_ACTIVE, active);
}

fn set_active<R: Runtime>(app: &AppHandle<R>, active: bool) {
    let was_active = ACTIVE.swap(active, Ordering::SeqCst);
    if !active {
        lock_analyzer().reset();
    }
    if was_active != active {
        if let Some(hook) = *PLATFORM_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            hook(active);
        }
    }
    if active {
        let thread = EMITTER.get_or_init(|| spawn_emitter(app.clone()));
        thread.unpark();
    }
}

fn spawn_emitter<R: Runtime>(app: AppHandle<R>) -> Thread {
    std::thread::Builder::new()
        .name("moe-visualizer".into())
        .spawn(move || run_emitter(&app))
        .expect("start the visualizer thread")
        .thread()
        .clone()
}

/// Decides which frames are sent: nothing while the playhead stands still (no new audio to show), and only the first
/// of a run of all-zero frames.
#[derive(Default)]
struct FrameGate {
    last_cursor: Option<u64>,
    sent_zero: bool,
}

impl FrameGate {
    /// `cursor` is [`BandAnalyzer::cursor`]: it changes exactly when the playhead moved.
    fn admit(
        &mut self,
        cursor: u64,
        bands: Option<[u8; STEREO_BANDS]>,
    ) -> Option<[u8; STEREO_BANDS]> {
        if self.last_cursor == Some(cursor) {
            return None;
        }
        let bands = bands?;
        self.last_cursor = Some(cursor);
        if bands.iter().all(|&level| level == 0) {
            if self.sent_zero {
                return None;
            }
            self.sent_zero = true;
        } else {
            self.sent_zero = false;
        }
        Some(bands)
    }
}

/// One page frame: move the playhead by `elapsed`, then compute and gate the bands of the window ending there (the
/// emitter does the same inline, sharing the computed bands with the lighting).
#[cfg(test)]
fn next_frame(
    analyzer: &mut BandAnalyzer,
    gate: &mut FrameGate,
    elapsed: Duration,
) -> Option<[u8; STEREO_BANDS]> {
    analyzer.advance(elapsed);
    let bands = analyzer.stereo_bands();
    gate.admit(analyzer.cursor(), bands)
}

fn run_emitter<R: Runtime>(app: &AppHandle<R>) {
    let mut gate = FrameGate::default();
    let mut last_tick: Option<Instant> = None;
    let mut lights_cursor: Option<u64> = None;
    // The beat events, drum hits and voice for the lighting: stepped once per frame it gets, with the time since its
    // previous frame.
    let mut onsets = OnsetDetector::new();
    let mut melody = MelodyTracker::new();
    let mut voice = VoiceSpectrum::ZERO;
    let mut lights_tick: Option<Instant> = None;
    loop {
        if !ACTIVE.load(Ordering::SeqCst) {
            gate = FrameGate::default();
            last_tick = None;
            lights_cursor = None;
            lights_tick = None;
            onsets.reset();
            melody.reset();
            // An unpark between the check and here makes this return at once.
            std::thread::park();
            continue;
        }
        let now = Instant::now();
        let elapsed = last_tick.map_or(Duration::ZERO, |last| now - last);
        last_tick = Some(now);
        let next = now + FRAME_INTERVAL;
        let page = PAGE_ACTIVE.load(Ordering::Relaxed);
        let lights = LIGHTS_ACTIVE.load(Ordering::Relaxed);
        let (frame, light_frame, high_hz) = {
            let mut analyzer = lock_analyzer();
            analyzer.advance(elapsed);
            let cursor = analyzer.cursor();
            // The voice spectrum comes from the same FFTs; only the lighting reads it.
            let bands = if lights {
                analyzer.stereo_bands_with_voice(&mut voice)
            } else {
                analyzer.stereo_bands()
            };
            // The lighting smooths by time, so it gets every moved frame, silent ones included.
            let light_frame = bands.filter(|_| lights && lights_cursor != Some(cursor));
            if light_frame.is_some() {
                lights_cursor = Some(cursor);
            }
            let frame = if page {
                gate.admit(cursor, bands)
            } else {
                None
            };
            (frame, light_frame, analyzer.high_hz())
        };
        if !lights {
            lights_tick = None;
            onsets.reset();
            melody.reset();
        }
        if let Some(bands) = light_frame {
            // Outside the analyzer's lock (the audio thread pushes under it). The detection reads the levels as
            // analysed, not scaled by the effect's sensitivity.
            let dt = lights_tick.map_or(0.0, |last| (now - last).as_secs_f32());
            lights_tick = Some(now);
            let levels = mixed_targets(&bands, 100.0);
            // The live tuning (ADR 0066 D6) may change the detection's and the estimator's numbers on any frame.
            let onset_params = crate::openrgb_tuning::onset();
            let beat = onsets.step(&levels, dt, &onset_params);
            let drums = onsets.drums();
            let melody_params = crate::openrgb_tuning::melody();
            let sung = melody.step(&voice, dt, &melody_params);
            crate::openrgb::offer_frame(&bands, beat, drums, sung);
        }
        if let Some(bands) = frame {
            let _ = app.emit(
                BANDS_EVENT,
                BandsPayload {
                    bands: &bands,
                    high_hz,
                },
            );
        }
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
    }
}

/// Called by the page: `true` while the effect is shown and audio is playing, `false` otherwise.
#[tauri::command]
pub fn set_visualizer_active<R: Runtime>(app: AppHandle<R>, active: bool) {
    set_wish(&app, &PAGE_ACTIVE, active);
}

/// The waveform bytes for the page: [`WAVEFORM_BYTES`] bytes = mixed, left, right (1024 each, 128 = zero). When no
/// audio is available (the effect is inactive, or a full window has not arrived yet) all bytes are 128.
///
/// While paused (or between tracks) no audio arrives, the playhead stops and the analyzer would keep returning the
/// last window; a playhead that has not moved for [`WAVEFORM_STALE_AFTER`] reads as silence instead, like the bands
/// falling to zero, so the page can keep rendering a paused effect as if the music were silent.
fn waveform_response_bytes() -> [u8; WAVEFORM_BYTES] {
    static STALENESS: Mutex<Staleness> = Mutex::new(Staleness {
        cursor: None,
        since: None,
    });
    let mut analyzer = lock_analyzer();
    let cursor = analyzer.cursor();
    let stale = STALENESS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_stale(cursor, Instant::now());
    if stale {
        return [128; WAVEFORM_BYTES];
    }
    analyzer.waveform().unwrap_or([128; WAVEFORM_BYTES])
}

/// How long the playhead may stand still before the waveform reads as silence.
const WAVEFORM_STALE_AFTER: Duration = Duration::from_millis(150);

/// Tracks when [`BandAnalyzer::cursor`] last changed.
struct Staleness {
    cursor: Option<u64>,
    since: Option<Instant>,
}

impl Staleness {
    /// `true` when `cursor` has been the same for [`WAVEFORM_STALE_AFTER`] (or more) as of `now`.
    fn is_stale(&mut self, cursor: u64, now: Instant) -> bool {
        if self.cursor != Some(cursor) || self.since.is_none() {
            self.cursor = Some(cursor);
            self.since = Some(now);
            return false;
        }
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) >= WAVEFORM_STALE_AFTER)
    }
}

/// Called by the page once per frame while the MilkDrop style is shown: one binary `ArrayBuffer` of 3072 bytes
/// (mixed 0..1024, left 1024..2048, right 2048..3072, 128-centred, 44.1 kHz-equivalent).
#[tauri::command]
pub async fn visualizer_waveform() -> Response {
    Response::new(waveform_response_bytes().to_vec())
}

#[tauri::command]
pub(crate) fn get_visualizer_settings(
    state: State<'_, AppState>,
) -> Result<VisualizerSettings, String> {
    state
        .settings
        .snapshot()
        .map(|settings| settings.visualizer)
        .map_err(|error| error.to_string())
}

/// Save the visual effect settings; out-of-range numbers are clamped and malformed fields take their defaults. Returns
/// what was saved.
#[tauri::command]
pub(crate) fn set_visualizer_settings(
    state: State<'_, AppState>,
    settings: serde_json::Value,
) -> Result<VisualizerSettings, String> {
    let requested = lenient_visualizer(Some(&settings));
    state
        .settings
        .update(|stored| {
            stored.visualizer = requested;
            Ok(())
        })
        .map(|stored| stored.visualizer)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that use the process-wide analyzer must not run at the same time.
    static TAP_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn the_gate_needs_a_moved_playhead_and_sends_one_zero_frame() {
        let mut gate = FrameGate::default();
        let loud = [9u8; STEREO_BANDS];
        let silent = [0u8; STEREO_BANDS];
        assert_eq!(gate.admit(0, None), None);
        assert_eq!(gate.admit(10, Some(loud)), Some(loud));
        assert_eq!(
            gate.admit(10, Some(loud)),
            None,
            "the playhead did not move"
        );
        assert_eq!(gate.admit(20, Some(silent)), Some(silent));
        assert_eq!(gate.admit(30, Some(silent)), None);
        assert_eq!(gate.admit(40, Some(silent)), None);
        assert_eq!(gate.admit(50, Some(loud)), Some(loud));
        assert_eq!(gate.admit(60, Some(silent)), Some(silent));
    }

    /// Pushes `chunk` mono samples of a 1 kHz tone at 48 kHz.
    fn push_tone(analyzer: &mut BandAnalyzer, pushed: &mut u64, chunk: usize) {
        let samples: Vec<f32> = (*pushed..*pushed + chunk as u64)
            .map(|n| (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / 48_000.0).sin() * 0.5)
            .collect();
        analyzer.push_interleaved(&samples, 48_000, 1);
        *pushed += chunk as u64;
    }

    #[test]
    fn bursts_of_100_ms_still_give_about_60_frames_a_second_then_silence_stops_them() {
        let mut analyzer = BandAnalyzer::new();
        let mut gate = FrameGate::default();
        let mut pushed = 0;
        let mut sent = 0;
        // Two seconds: the Android tap delivers a 100 ms decoder buffer (six 800-sample hand-offs) every 100 ms.
        for tick in 0..120 {
            if tick % 6 == 0 {
                for _ in 0..6 {
                    push_tone(&mut analyzer, &mut pushed, 800);
                }
            }
            if next_frame(&mut analyzer, &mut gate, FRAME_INTERVAL).is_some() && tick >= 60 {
                sent += 1;
            }
        }
        assert!(sent >= 58, "{sent} frames in the second second");
        // The audio stops: the playhead reaches the last sample within one buffer, then nothing more is sent.
        let mut after = 0;
        for _ in 0..60 {
            if next_frame(&mut analyzer, &mut gate, FRAME_INTERVAL).is_some() {
                after += 1;
            }
        }
        assert!(after <= 6, "{after}");
        assert_eq!(analyzer.playhead(), pushed);
        assert_eq!(next_frame(&mut analyzer, &mut gate, FRAME_INTERVAL), None);
    }

    #[test]
    fn a_standing_playhead_reads_as_silence_after_150_ms() {
        let mut staleness = Staleness {
            cursor: None,
            since: None,
        };
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert!(!staleness.is_stale(10, at(0)));
        assert!(!staleness.is_stale(10, at(100)));
        assert!(staleness.is_stale(10, at(150)));
        assert!(staleness.is_stale(10, at(5_000)));
        // Playback resumes: the cursor moves, the audio is live again.
        assert!(!staleness.is_stale(11, at(5_010)));
        assert!(!staleness.is_stale(12, at(5_030)));
    }

    #[test]
    fn the_waveform_response_is_three_centred_arrays() {
        let _guard = TAP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        lock_analyzer().reset();
        assert_eq!(waveform_response_bytes(), [128; WAVEFORM_BYTES]);
        let mut pushed = 0;
        let mut analyzer = lock_analyzer();
        push_tone(&mut analyzer, &mut pushed, 4_800);
        analyzer.advance(Duration::from_secs(1));
        drop(analyzer);
        let bytes = waveform_response_bytes();
        assert_eq!(bytes.len(), 3072);
        assert!(bytes[..1024].iter().any(|&byte| byte != 128));
        assert_eq!(bytes[..1024], bytes[1024..2048], "mono: left = mixed");
        assert_eq!(bytes[1024..2048], bytes[2048..]);
        lock_analyzer().reset();
    }

    #[test]
    fn the_tap_ignores_audio_while_inactive() {
        let _guard = TAP_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ACTIVE.store(false, Ordering::SeqCst);
        lock_analyzer().reset();
        let before = lock_analyzer().generation();
        let tap = pcm_tap();
        tap(&[0.5; 64], 48_000, 2);
        assert_eq!(lock_analyzer().generation(), before);
    }
}
