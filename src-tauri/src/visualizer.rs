//! The real-time visual effect of the Now Playing page (ADR 0056): one process-wide pipeline for Windows and Android.
//!
//! - The output taps call [`pcm_tap`]'s closure from the audio thread with the PCM about to be played. While the effect
//!   is inactive it returns at once; while active it pushes into the shared [`BandAnalyzer`] if the lock is free (it
//!   never waits and never allocates; a chunk that meets the emitter holding the lock is skipped).
//! - One emitter thread, started at the first activation: while active it computes the bands about 60 times per second
//!   and emits [`BANDS_EVENT`] (`{ "bands": [u8; 48] }`); while inactive it is parked (no polling). It emits nothing
//!   before a full analysis window arrived, when no new audio arrived since the last frame, and for the second and later
//!   all-zero frames in a row (one zero frame is sent so the page can settle).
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

/// Decides which frames are sent: nothing without new audio, and only the first of a run of all-zero frames.
#[derive(Default)]
struct FrameGate {
    last_generation: Option<u64>,
    sent_zero: bool,
}

impl FrameGate {
    fn admit(&mut self, generation: u64, bands: Option<[u8; BANDS]>) -> Option<[u8; BANDS]> {
        if self.last_generation == Some(generation) {
            return None;
        }
        let bands = bands?;
        self.last_generation = Some(generation);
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

fn run_emitter<R: Runtime>(app: &AppHandle<R>) {
    let mut gate = FrameGate::default();
    loop {
        if !ACTIVE.load(Ordering::SeqCst) {
            gate = FrameGate::default();
            // An unpark between the check and here makes this return at once.
            std::thread::park();
            continue;
        }
        let next = Instant::now() + FRAME_INTERVAL;
        let frame = {
            let mut analyzer = lock_analyzer();
            let generation = analyzer.generation();
            let bands = analyzer.bands();
            gate.admit(generation, bands)
        };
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
    fn the_gate_needs_new_audio_and_sends_one_zero_frame() {
        let mut gate = FrameGate::default();
        let loud = [9u8; BANDS];
        let silent = [0u8; BANDS];
        assert_eq!(gate.admit(0, None), None);
        assert_eq!(gate.admit(10, Some(loud)), Some(loud));
        assert_eq!(gate.admit(10, Some(loud)), None, "no new audio");
        assert_eq!(gate.admit(20, Some(silent)), Some(silent));
        assert_eq!(gate.admit(30, Some(silent)), None);
        assert_eq!(gate.admit(40, Some(silent)), None);
        assert_eq!(gate.admit(50, Some(loud)), Some(loud));
        assert_eq!(gate.admit(60, Some(silent)), Some(silent));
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
