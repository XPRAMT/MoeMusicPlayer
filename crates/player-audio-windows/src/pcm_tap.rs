//! A process-wide hook that sees the PCM being played, for the now-playing visualizer (ADR 0056).
//!
//! The samples are always taken before the volume, so what the hook sees does not depend on it. Shared mode taps the
//! one track source after decoding and resampling, in front of the tee that feeds every device, so no device's delay
//! or channel map changes it and several devices never duplicate it; the channel count is the source's. WASAPI
//! exclusive taps each buffer its render loop writes. DoP / native DSD output is never tapped, because those samples
//! are DSD bits, not PCM. Nothing is tapped while paused.
//!
//! The render threads pay one relaxed atomic load per buffer while no tap is set. With a tap set they call it under a
//! `try_read` of the slot (a writer replacing the tap makes them skip that buffer rather than wait); they never
//! allocate for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// Receives interleaved `f32` samples, the sample rate and the channel count of one buffer. It runs on a real-time
/// audio thread: it must return quickly and must not block.
pub type PcmTap = Arc<dyn Fn(&[f32], u32, u16) + Send + Sync>;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static TAP: RwLock<Option<PcmTap>> = RwLock::new(None);

/// Set (or with `None`, remove) the process-wide PCM tap.
pub fn set_pcm_tap(tap: Option<PcmTap>) {
    let mut slot = TAP
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ACTIVE.store(tap.is_some(), Ordering::Relaxed);
    *slot = tap;
}

/// Whether a tap is set (one relaxed load).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Hand one buffer to the tap, if one is set. Never blocks: a tap being replaced right now skips this buffer.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn emit(samples: &[f32], rate: u32, channels: u16) {
    if !active() || samples.is_empty() {
        return;
    }
    if let Ok(slot) = TAP.try_read() {
        if let Some(tap) = slot.as_ref() {
            tap(samples, rate, channels);
        }
    }
}

/// Frames per tapped block in shared mode (rodio pulls samples one by one, so the tap is fed in fixed blocks).
#[cfg(windows)]
const BLOCK_FRAMES: usize = 512;

/// Passes a source through unchanged and hands its samples to the tap in blocks of [`BLOCK_FRAMES`] frames. Wraps the
/// track source in front of the `Tee` (which is pulled once, by the chain that ends in the `Player` applying the volume).
#[cfg(windows)]
pub(crate) struct TapSource<S: rodio::Source<Item = rodio::Sample>> {
    inner: S,
    /// Preallocated once; a block never grows past its capacity.
    block: Vec<f32>,
    /// Samples left in the current block (0: the next sample starts a block).
    remaining: usize,
    /// Whether the current block is being recorded (a tap was set when it started).
    recording: bool,
    rate: u32,
    channels: u16,
}

#[cfg(windows)]
impl<S: rodio::Source<Item = rodio::Sample>> TapSource<S> {
    pub(crate) fn new(inner: S) -> Self {
        let channels = usize::from(inner.channels().get()).max(crate::mirror::MAX_CHANNELS);
        Self {
            inner,
            block: Vec::with_capacity(BLOCK_FRAMES * channels),
            remaining: 0,
            recording: false,
            rate: 0,
            channels: 0,
        }
    }

    fn flush_partial(&mut self) {
        if self.recording && self.channels > 0 {
            let whole = self.block.len() - self.block.len() % usize::from(self.channels);
            emit(&self.block[..whole], self.rate, self.channels);
        }
        self.block.clear();
        self.remaining = 0;
        self.recording = false;
    }
}

#[cfg(windows)]
impl<S: rodio::Source<Item = rodio::Sample>> Iterator for TapSource<S> {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        let Some(sample) = self.inner.next() else {
            self.flush_partial();
            return None;
        };
        if self.remaining == 0 {
            let channels = self.inner.channels().get();
            let per_frame = usize::from(channels).max(1);
            self.channels = channels;
            self.rate = self.inner.sample_rate().get();
            let frames = BLOCK_FRAMES.min(self.block.capacity() / per_frame).max(1);
            self.remaining = frames * per_frame;
            self.recording = active();
            self.block.clear();
        }
        if self.recording && self.block.len() < self.block.capacity() {
            self.block.push(sample);
        }
        self.remaining -= 1;
        if self.remaining == 0 && self.recording {
            emit(&self.block, self.rate, self.channels);
            self.block.clear();
        }
        Some(sample)
    }
}

#[cfg(windows)]
impl<S: rodio::Source<Item = rodio::Sample>> rodio::Source for TapSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, position: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        // What was gathered before the jump is dropped, not handed on with audio from after it.
        self.block.clear();
        self.remaining = 0;
        self.recording = false;
        self.inner.try_seek(position)
    }
}

/// Tests that set the process-wide tap hold this, so they do not replace each other's tap. Other tests may still play
/// audio while a tap is set, so taps in tests only count buffers at a rate no other test uses.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::Mutex;

    /// One tapped buffer as seen by a test tap.
    #[derive(Clone, Debug)]
    pub(crate) struct Tapped {
        pub(crate) samples: Vec<f32>,
        pub(crate) rate: u32,
        pub(crate) channels: u16,
    }

    /// Set a tap that records every buffer at `rate` (and only those) and return what it records.
    pub(crate) fn record_at(rate: u32) -> Arc<Mutex<Vec<Tapped>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        set_pcm_tap(Some(Arc::new(
            move |samples: &[f32], at: u32, channels: u16| {
                if at == rate {
                    sink.lock().unwrap().push(Tapped {
                        samples: samples.to_vec(),
                        rate: at,
                        channels,
                    });
                }
            },
        )));
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::testing::record_at;
    use super::*;

    #[test]
    fn emit_reaches_the_tap_only_while_one_is_set() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let seen = record_at(11_111);
        emit(&[0.5, -0.5], 11_111, 2);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(seen.lock().unwrap()[0].samples, vec![0.5, -0.5]);
        assert_eq!(seen.lock().unwrap()[0].channels, 2);
        set_pcm_tap(None);
        assert!(!active());
        emit(&[0.5, -0.5], 11_111, 2);
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "nothing after the tap is removed"
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_tap_source_passes_samples_through_and_taps_them_once_in_whole_blocks() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let rate = 11_025;
        let frames = BLOCK_FRAMES * 2 + 100;
        let input: Vec<f32> = (0..frames * 2).map(|i| i as f32 / 10_000.0).collect();
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(2).unwrap(),
            rodio::SampleRate::new(rate).unwrap(),
            input.clone(),
        );
        let seen = record_at(rate);
        let output: Vec<f32> = TapSource::new(source).collect();
        set_pcm_tap(None);
        assert_eq!(output, input, "the samples pass through unchanged");
        let seen = seen.lock().unwrap();
        let tapped: Vec<f32> = seen
            .iter()
            .flat_map(|b| b.samples.iter().copied())
            .collect();
        assert_eq!(tapped, input, "every sample tapped exactly once, in order");
        assert!(seen.iter().all(|b| b.rate == rate && b.channels == 2));
        // Two whole blocks of BLOCK_FRAMES frames, then the 100-frame remainder when the source ends.
        let lengths: Vec<usize> = seen.iter().map(|b| b.samples.len()).collect();
        assert_eq!(lengths, vec![BLOCK_FRAMES * 2, BLOCK_FRAMES * 2, 200]);
    }

    #[cfg(windows)]
    #[test]
    fn the_tap_source_taps_nothing_while_no_tap_is_set() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_pcm_tap(None);
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(11_000).unwrap(),
            vec![0.25; 5_000],
        );
        let output: Vec<f32> = TapSource::new(source).collect();
        assert_eq!(output.len(), 5_000);
        assert!(!active());
    }
}
