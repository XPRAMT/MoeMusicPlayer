//! The real-time visual effect of the Now Playing page (ADR 0056): one process-wide pipeline for Windows and Android.
//!
//! - The output taps call [`pcm_tap`]'s closure from the audio thread with the PCM about to be played. While the effect
//!   is inactive it returns at once; while active it pushes into the shared [`BandAnalyzer`] if the lock is free (it
//!   never waits and never allocates; a chunk that meets the emitter holding the lock is skipped).
//! - One emitter thread, started at the first activation: while active it advances the analyzer's playhead by the wall
//!   time since the last frame, computes the bands of the window ending there about 60 times per second and emits
//!   [`BANDS_EVENT`] (`{ "bands": [u8; 48] }`); while inactive it is parked (no polling). Audio that arrives in bursts
//!   (Android's ~100 ms Media3 buffers) is thus still shown at 60 frames per second. It emits nothing before a full
//!   analysis window arrived, when the playhead did not move since the last frame (no new audio to show), and for the
//!   second and later all-zero frames in a row (one zero frame is sent so the page can settle).
//! - [`set_visualizer_active`] is called by the page while the effect is shown and playing. Deactivating also clears
//!   the analyzer, so a later activation never shows stale audio.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, TryLockError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use player_visualizer::{BandAnalyzer, BANDS};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};

use crate::settings::{lenient_visualizer, VisualizerSettings};
use crate::AppState;

/// Event with the band levels of one frame.
pub const BANDS_EVENT: &str = "visualizer-bands";
/// Time between two frames (about 60 per second).
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ANALYZER: LazyLock<Mutex<BandAnalyzer>> = LazyLock::new(|| Mutex::new(BandAnalyzer::new()));
static EMITTER: OnceLock<Thread> = OnceLock::new();
static PLATFORM_HOOK: Mutex<Option<fn(bool)>> = Mutex::new(None);

#[derive(Clone, Serialize)]
struct BandsPayload<'a> {
    bands: &'a [u8],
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
    fn admit(&mut self, cursor: u64, bands: Option<[u8; BANDS]>) -> Option<[u8; BANDS]> {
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

/// One frame: move the playhead by `elapsed`, then compute and gate the bands of the window ending there.
fn next_frame(
    analyzer: &mut BandAnalyzer,
    gate: &mut FrameGate,
    elapsed: Duration,
) -> Option<[u8; BANDS]> {
    analyzer.advance(elapsed);
    let bands = analyzer.bands();
    gate.admit(analyzer.cursor(), bands)
}

fn run_emitter<R: Runtime>(app: &AppHandle<R>) {
    let mut gate = FrameGate::default();
    let mut last_tick: Option<Instant> = None;
    loop {
        if !ACTIVE.load(Ordering::SeqCst) {
            gate = FrameGate::default();
            last_tick = None;
            // An unpark between the check and here makes this return at once.
            std::thread::park();
            continue;
        }
        let now = Instant::now();
        let elapsed = last_tick.map_or(Duration::ZERO, |last| now - last);
        last_tick = Some(now);
        let next = now + FRAME_INTERVAL;
        let frame = next_frame(&mut lock_analyzer(), &mut gate, elapsed);
        if let Some(bands) = frame {
            let _ = app.emit(BANDS_EVENT, BandsPayload { bands: &bands });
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
    set_active(&app, active);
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

    #[test]
    fn the_gate_needs_a_moved_playhead_and_sends_one_zero_frame() {
        let mut gate = FrameGate::default();
        let loud = [9u8; BANDS];
        let silent = [0u8; BANDS];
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
    fn the_tap_ignores_audio_while_inactive() {
        ACTIVE.store(false, Ordering::SeqCst);
        lock_analyzer().reset();
        let before = lock_analyzer().generation();
        let tap = pcm_tap();
        tap(&[0.5; 64], 48_000, 2);
        assert_eq!(lock_analyzer().generation(), before);
    }
}
