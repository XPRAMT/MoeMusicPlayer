//! The Android end of the now-playing visual effect's PCM tap (ADR 0056).
//!
//! The FFT runs in Rust and is shared with Windows; Android only forwards what Media3 is about to play. The Kotlin
//! `VisualizerPcmTap`, the last effect of `OutputEffectsAudioSink` (a `ForwardingAudioSink` around the app's
//! `DefaultAudioSink`, after the DSD gain), reads the PCM bytes the sink
//! consumed in `handleBuffer` (any encoding, any output route; Media3 skips the processor chain for 24/32-bit and float
//! PCM, so the tap is not there), never changes them and, while `VisualizerTap.active` is on, turns every frame into a stereo
//! pair and, every `sampleRate / 60` frames of audio (counted in samples, not by a timer), hands exactly those new
//! frames, interleaved L, R, L, R, ... (2 floats per frame), to `nativeOnVisualizerPcm` (consecutive hand-offs are
//! continuous and never overlap, so the analyzer's rings hold the signal itself). The pair: 1 channel gives (s, s), 2
//! give (L, R), more than 2 give L = the mean of the even-indexed channels and R = the mean of the odd-indexed ones (the
//! rule of `BandAnalyzer::push_interleaved`, which the consumer is told about by the channel count 2). Media3 hands the sink whole decoder buffers (a converted WAV track in 100 ms pieces), so the
//! hand-offs of one buffer arrive together, ahead of the output by the sink's buffer; the shared analyzer's playhead
//! spreads them over its ~60 frames per second (`player_visualizer::BandAnalyzer::advance`). Latency is not
//! compensated here.
//!
//! Native DSD (raw slots, ADR 0049) and encoded passthrough are not tapped. The USB exclusive output (ADR 0047) sits
//! behind the same sink, so its PCM is tapped like the AudioTrack's.
//!
//! [`set_android_pcm_tap`] installs the consumer; [`set_android_visualizer_active`] flips the Kotlin flag through the
//! plugin command `setVisualizerTapActive`.

use std::cell::RefCell;
use std::sync::{Arc, RwLock, TryLockError};

/// Receives `(interleaved stereo samples, sample rate, channel count = 2)`; called on Media3's playback thread, so it must not block.
pub type PcmTap = Arc<dyn Fn(&[f32], u32, u16) + Send + Sync>;

static TAP: RwLock<Option<PcmTap>> = RwLock::new(None);

/// Install (or with `None` remove) the consumer of the tapped PCM.
pub fn set_android_pcm_tap(tap: Option<PcmTap>) {
    *TAP.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = tap;
}

/// The installed consumer, or `None` when there is none or the setter holds the lock right now (that hand-off is
/// dropped rather than waiting).
fn current_tap() -> Option<PcmTap> {
    match TAP.try_read() {
        Ok(guard) => guard.clone(),
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
        Err(TryLockError::WouldBlock) => None,
    }
}

thread_local! {
    /// The samples of one hand-off, copied out of the Java array; grows once, then reused.
    static SAMPLES: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

/// Hand `len` interleaved stereo floats (2 per frame), filled into a reused buffer by `fill`, to the installed consumer. Nothing is copied when no
/// consumer is installed. Returns whether a consumer got them.
fn deliver(len: usize, sample_rate: u32, fill: impl FnOnce(&mut [f32]) -> bool) -> bool {
    let Some(tap) = current_tap() else {
        return false;
    };
    if len == 0 || sample_rate == 0 {
        return false;
    }
    SAMPLES.with(|cell| {
        let Ok(mut samples) = cell.try_borrow_mut() else {
            return false;
        };
        if samples.len() < len {
            samples.resize(len, 0.0);
        }
        let samples = &mut samples[..len];
        if !fill(samples) {
            return false;
        }
        tap(samples, sample_rate, 2);
        true
    })
}

#[cfg(target_os = "android")]
static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
static FORWARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Install `tap` and remember the app handle the activity forwarding needs.
#[cfg(target_os = "android")]
pub fn install(app: &tauri::AppHandle, tap: PcmTap) {
    let _ = APP.set(app.clone());
    set_android_pcm_tap(Some(tap));
}

/// The visualizer's platform hook: forward the page's activity to the Kotlin flag off the calling thread. The calls are
/// serialized and each reads the state current when it runs, so a quick on/off cannot leave the flag on.
#[cfg(target_os = "android")]
pub fn forward_active(_active: bool) {
    let Some(app) = APP.get().cloned() else {
        return;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = FORWARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err(error) = set_android_visualizer_active(&app, crate::visualizer::is_active()) {
            eprintln!("[visualizer] setVisualizerTapActive failed: {error}");
        }
    });
}

/// Turn the Kotlin tap on or off (`VisualizerTap.active`). Blocks until the plugin answers, so call it off the main
/// thread (`spawn_blocking`), like the other plugin commands.
#[cfg(target_os = "android")]
pub fn set_android_visualizer_active<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    active: bool,
) -> Result<(), String> {
    use tauri_plugin_media_index::MediaIndexExt as _;
    app.media_index()
        .audio_output(
            "setVisualizerTapActive",
            serde_json::json!({ "active": active }),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "android")]
mod jni_exports {
    use jni::objects::{JClass, JFloatArray};
    use jni::sys::jint;
    use jni::JNIEnv;

    /// `VisualizerTap.nativeOnVisualizerPcm(samples, sampleRate)`: the interleaved stereo samples (L, R, L, R, ...)
    /// played since the previous hand-off (the whole array, 2 floats per frame), oldest first.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_VisualizerTap_nativeOnVisualizerPcm(
        env: JNIEnv,
        _class: JClass,
        samples: JFloatArray,
        sample_rate: jint,
    ) {
        let Ok(sample_rate) = u32::try_from(sample_rate) else {
            return;
        };
        let Ok(len) = env.get_array_length(&samples) else {
            return;
        };
        let len = usize::try_from(len).unwrap_or(0);
        super::deliver(len, sample_rate, |buffer| {
            env.get_float_array_region(&samples, 0, buffer).is_ok()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn samples_reach_the_installed_tap_as_stereo_and_nothing_without_one() {
        let _guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        type Seen = Arc<Mutex<Vec<(Vec<f32>, u32, u16)>>>;
        let seen: Seen = Arc::default();
        set_android_pcm_tap(None);
        let mut filled = false;
        assert!(!deliver(4, 48_000, |_| {
            filled = true;
            true
        }));
        assert!(!filled, "nothing is copied without a tap");

        let sink = Arc::clone(&seen);
        set_android_pcm_tap(Some(Arc::new(move |samples, rate, channels| {
            sink.lock()
                .unwrap()
                .push((samples.to_vec(), rate, channels));
        })));
        assert!(deliver(4, 44_100, |buffer| {
            buffer.copy_from_slice(&[0.5, -0.25, 1.0, 0.0]);
            true
        }));
        // A shorter window after a longer one gets exactly its own length.
        assert!(deliver(2, 48_000, |buffer| {
            buffer.copy_from_slice(&[0.1, 0.2]);
            true
        }));
        // A failed copy out of Java is dropped.
        assert!(!deliver(2, 48_000, |_| false));
        assert!(!deliver(0, 48_000, |_| true));
        assert!(!deliver(2, 0, |_| true));
        set_android_pcm_tap(None);
        assert!(!deliver(2, 48_000, |_| true));

        let seen = seen.lock().unwrap();
        assert_eq!(
            *seen,
            vec![
                (vec![0.5, -0.25, 1.0, 0.0], 44_100, 2),
                (vec![0.1, 0.2], 48_000, 2)
            ]
        );
    }

    #[test]
    fn a_hand_off_is_dropped_rather_than_waiting_for_the_setter() {
        let _guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set_android_pcm_tap(Some(Arc::new(|_, _, _| {})));
        let writer = TAP.write().unwrap();
        assert!(!deliver(2, 48_000, |_| true));
        drop(writer);
        assert!(deliver(2, 48_000, |_| true));
        set_android_pcm_tap(None);
    }
}
