//! Real-time spectrum bands for the Now Playing visual effect (ADR 0056).
//!
//! The output taps (Windows output, Android Media3 chain) push the PCM they are about to play into a [`BandAnalyzer`];
//! about 60 times per second the app asks it for [`BANDS`] band levels and sends them to the page, which draws them.
//! One implementation for every platform.
//!
//! How a frame is made:
//! - The interleaved PCM is mixed down to mono (the mean of the channels) and kept in a [`RING`]-sample ring. A chunk
//!   may end in the middle of a frame; the rest of that frame is completed by the next chunk.
//! - A **playhead** (in mono samples) says which part of the ring the next frame shows. The caller advances it by the
//!   wall time between two frames ([`BandAnalyzer::advance`]); it never passes the newest received sample and never
//!   lags it by more than [`MAX_LEAD_SECONDS`] (then it jumps forward). Audio that arrives in bursts (Android's Media3
//!   processes ~100 ms decoder buffers at once) is thus spread over the frames at the pace it is played; with smooth
//!   input (Windows, 10 ms pieces) the playhead stays within the newest piece, so the frame shows the newest audio.
//! - A Hann window and a real FFT of the [`WINDOW`] samples ending at the playhead.
//! - [`BANDS`] log-spaced bands from [`LOW_HZ`] to `min(HIGH_HZ, Nyquist)`. A band's level is the **largest** bin
//!   magnitude whose centre frequency falls inside it (the maximum, not the RMS or the sum, so a pure tone reads the
//!   same height whether its band is narrow or wide). A band narrower than one bin (the low bands) takes the bin
//!   nearest to its geometric centre.
//! - The magnitude is turned into dBFS (a full-scale sine reads 0 dB at its bin) and [`FLOOR_DB`]..0 dB is mapped to
//!   0..255.
//!
//! The event the page receives carries [`STEREO_BANDS`] = 96 levels from [`BandAnalyzer::stereo_bands`]: the [`BANDS`]
//! of the left channel, then the [`BANDS`] of the right channel (a mono source gives two equal halves). The mixed
//! [`BandAnalyzer::bands`] remains for callers that want one spectrum.
//!
//! The same ring and playhead also feed the **waveform** that the MilkDrop style (Butterchurn, ADR 0058) draws from:
//! [`BandAnalyzer::waveform`] returns the [`WAVEFORM_BYTES`] bytes of three [`WAVEFORM_SAMPLES`]-sample time-domain
//! arrays (mixed, left, right) as the 44.1 kHz-equivalent window ending at the playhead.
//!
//! Everything is allocated in [`BandAnalyzer::new`]; pushing, advancing and computing allocate nothing, so the push may
//! run on an audio thread (a reset only rewinds counters, it does not clear the ring).

use std::sync::Arc;
use std::time::Duration;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Number of band levels per frame.
pub const BANDS: usize = 48;
/// Band levels of a stereo frame: the [`BANDS`] of the left channel, then the [`BANDS`] of the right channel.
pub const STEREO_BANDS: usize = BANDS * 2;
/// FFT length and the number of mono samples (ending at the playhead) a frame is computed from.
pub const WINDOW: usize = 2048;
/// Mono samples kept (a power of two): over 0.5 s at up to 384 kHz, so the playhead's window is always still in it.
pub const RING: usize = 1 << 18;
/// The playhead never lags the newest received sample by more than this (nor by more than [`RING`] - [`WINDOW`]
/// samples).
pub const MAX_LEAD_SECONDS: f64 = 0.25;
/// Lower edge of the lowest band.
pub const LOW_HZ: f32 = 30.0;
/// Upper edge of the highest band (lowered to the Nyquist frequency for low sample rates).
pub const HIGH_HZ: f32 = 16_000.0;
/// The level that maps to 0; 0 dBFS maps to 255.
pub const FLOOR_DB: f32 = -70.0;

/// Samples of one waveform array (Butterchurn reads 1024 time-domain bytes per array).
pub const WAVEFORM_SAMPLES: usize = 1024;
/// Arrays in a waveform: mixed, left, right (in this order).
pub const WAVEFORM_ARRAYS: usize = 3;
/// Size of a waveform: [`WAVEFORM_ARRAYS`] arrays of [`WAVEFORM_SAMPLES`] bytes, 128 = zero.
pub const WAVEFORM_BYTES: usize = WAVEFORM_SAMPLES * WAVEFORM_ARRAYS;
/// Butterchurn's band edges assume this sample rate; a waveform shows the span of time its 1024 samples cover at it.
pub const WAVEFORM_REFERENCE_RATE: u32 = 44_100;

const RING_MASK: u64 = RING as u64 - 1;

/// Mono downmix ring, the paced playhead, and the FFT that turns the [`WINDOW`] samples ending at the playhead into
/// [`BANDS`] levels.
pub struct BandAnalyzer {
    ring: Box<[f32]>,
    /// The first channel (left) and the second channel (right; a mono source repeats the first) per ring index; only
    /// the waveform reads them.
    ring_left: Box<[f32]>,
    ring_right: Box<[f32]>,
    /// Mono samples pushed since the last reset; the next one goes to `ring[received % RING]`.
    received: u64,
    /// End of the next frame's window in mono samples since the last reset (fractional: it moves by wall time).
    playhead: f64,
    /// Whole samples the playhead moved forward since creation (never reset); a new value means a new frame.
    cursor: u64,
    /// Mono samples pushed since creation (never reset); lets a caller see whether new audio arrived.
    generation: u64,
    sample_rate: u32,
    channels: u16,
    /// Sum and count of the samples of a frame that a chunk ended in the middle of.
    partial_sum: f32,
    partial_left: f32,
    partial_right: f32,
    partial_count: u16,
    window: Box<[f32]>,
    /// Bin magnitude of a full-scale sine at the centre of its bin (sum of the window / 2).
    reference: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// Per band the half-open bin range `[start, end)`, for `table_rate`.
    table: [(u16, u16); BANDS],
    table_rate: u32,
}

impl Default for BandAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BandAnalyzer {
    pub fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW);
        let input = fft.make_input_vec();
        let spectrum = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let window: Box<[f32]> = (0..WINDOW)
            .map(|n| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / WINDOW as f32).cos())
            .collect();
        let reference = window.iter().sum::<f32>() / 2.0;
        Self {
            ring: vec![0.0; RING].into_boxed_slice(),
            ring_left: vec![0.0; RING].into_boxed_slice(),
            ring_right: vec![0.0; RING].into_boxed_slice(),
            received: 0,
            playhead: 0.0,
            cursor: 0,
            generation: 0,
            sample_rate: 0,
            channels: 0,
            partial_sum: 0.0,
            partial_left: 0.0,
            partial_right: 0.0,
            partial_count: 0,
            window,
            reference,
            fft,
            input,
            spectrum,
            scratch,
            table: [(0, 0); BANDS],
            table_rate: 0,
        }
    }

    /// Forget all pushed audio and rewind the playhead (the next frame needs [`WINDOW`] new samples). The sample rate
    /// is kept. Only counters are rewound, so it is cheap enough for the audio thread.
    pub fn reset(&mut self) {
        self.received = 0;
        self.playhead = 0.0;
        self.partial_sum = 0.0;
        self.partial_left = 0.0;
        self.partial_right = 0.0;
        self.partial_count = 0;
    }

    /// Mono samples pushed since creation. It only grows (a reset does not lower it), so a caller can tell whether any
    /// audio arrived since it last looked.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whole samples the playhead moved forward since creation. It only grows (a reset does not lower it); an
    /// unchanged value means the next frame would show the same audio as the last one.
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    /// Mono samples pushed since the last reset.
    pub fn received(&self) -> u64 {
        self.received
    }

    /// The playhead in whole mono samples since the last reset: a frame shows the [`WINDOW`] samples before it.
    pub fn playhead(&self) -> u64 {
        self.playhead as u64
    }

    /// Push interleaved PCM (`channels` samples per frame). A different sample rate or channel count than the last
    /// push resets the analyzer first. A zero rate or channel count is ignored.
    pub fn push_interleaved(&mut self, samples: &[f32], sample_rate: u32, channels: u16) {
        if sample_rate == 0 || channels == 0 {
            return;
        }
        if sample_rate != self.sample_rate || channels != self.channels {
            self.reset();
            self.sample_rate = sample_rate;
            self.channels = channels;
        }
        let scale = 1.0 / f32::from(channels);
        for &sample in samples {
            let sample = if sample.is_finite() { sample } else { 0.0 };
            // Channel 0 is left and channel 1 right; further channels only count in the mono mix.
            match self.partial_count {
                0 => self.partial_left = sample,
                1 => self.partial_right = sample,
                _ => {}
            }
            self.partial_sum += sample;
            self.partial_count += 1;
            if self.partial_count == channels {
                let index = (self.received & RING_MASK) as usize;
                self.ring[index] = self.partial_sum * scale;
                self.ring_left[index] = self.partial_left;
                self.ring_right[index] = if channels >= 2 {
                    self.partial_right
                } else {
                    self.partial_left
                };
                self.received += 1;
                self.generation += 1;
                self.partial_sum = 0.0;
                self.partial_count = 0;
            }
        }
    }

    /// Move the playhead by `elapsed` wall time at the current sample rate, then keep it within
    /// `[received - max lead, received]`: it stops at the newest sample and jumps forward when it fell too far behind.
    pub fn advance(&mut self, elapsed: Duration) {
        let before = self.playhead as u64;
        self.playhead += elapsed.as_secs_f64() * f64::from(self.sample_rate);
        self.clamp_playhead(before);
    }

    /// Samples the playhead may lag the newest one: [`MAX_LEAD_SECONDS`] at the current rate, at most what the ring
    /// holds besides one window.
    fn max_lead(&self) -> u64 {
        let lead = (MAX_LEAD_SECONDS * f64::from(self.sample_rate)) as u64;
        lead.min((RING - WINDOW) as u64)
    }

    fn clamp_playhead(&mut self, before: u64) {
        let newest = self.received as f64;
        let oldest = self.received.saturating_sub(self.max_lead()) as f64;
        self.playhead = self.playhead.clamp(oldest, newest);
        self.cursor += (self.playhead as u64).saturating_sub(before);
    }

    /// Band levels (0..=255) of the [`WINDOW`] mono samples ending at the playhead; `None` while the playhead is less
    /// than one window past the last reset. A playhead that fell more than the maximum lead behind jumps forward first.
    pub fn bands(&mut self) -> Option<[u8; BANDS]> {
        let end = self.frame_end()?;
        let mut out = [0u8; BANDS];
        self.levels_into(Channel::Mixed, end, &mut out)
            .then_some(out)
    }

    /// The same bands for the left and the right channel: indices `0..BANDS` are the left channel, `BANDS..` the
    /// right one (a mono source repeats its channel, so both halves are equal). Available exactly when
    /// [`BandAnalyzer::bands`] is; two FFTs of the same window.
    pub fn stereo_bands(&mut self) -> Option<[u8; STEREO_BANDS]> {
        let end = self.frame_end()?;
        let mut out = [0u8; STEREO_BANDS];
        let (left, right) = out.split_at_mut(BANDS);
        (self.levels_into(Channel::Left, end, left) && self.levels_into(Channel::Right, end, right))
            .then_some(out)
    }

    /// The end of the next frame's window (the playhead, after the maximum-lead rule), or `None` while less than one
    /// window of audio is behind it. Also prepares the band table for the current sample rate.
    fn frame_end(&mut self) -> Option<u64> {
        self.clamp_playhead(self.playhead as u64);
        let end = self.playhead as u64;
        if end < WINDOW as u64 {
            return None;
        }
        if self.table_rate != self.sample_rate {
            self.table = band_table(self.sample_rate);
            self.table_rate = self.sample_rate;
        }
        Some(end)
    }

    /// Fill `out` (BANDS levels) from the [`WINDOW`] samples of `channel` ending at `end`.
    fn levels_into(&mut self, channel: Channel, end: u64, out: &mut [u8]) -> bool {
        let ring = match channel {
            Channel::Mixed => &self.ring,
            Channel::Left => &self.ring_left,
            Channel::Right => &self.ring_right,
        };
        // Oldest sample first; the window may wrap around the end of the ring.
        let start = ((end - WINDOW as u64) & RING_MASK) as usize;
        let first = &ring[start..(start + WINDOW).min(RING)];
        let second = &ring[..WINDOW - first.len()];
        for ((slot, &sample), &weight) in self
            .input
            .iter_mut()
            .zip(first.iter().chain(second))
            .zip(self.window.iter())
        {
            *slot = sample * weight;
        }
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
            .is_err()
        {
            return false;
        }
        for (level, &(start, end)) in out.iter_mut().zip(self.table.iter()) {
            let peak_sq = self.spectrum[usize::from(start)..usize::from(end)]
                .iter()
                .map(Complex::norm_sqr)
                .fold(0.0f32, f32::max);
            *level = level_from_magnitude(peak_sq.sqrt() / self.reference);
        }
        true
    }

    /// The waveform of the audio ending at the playhead (see [`BandAnalyzer::waveform_into`]); `None` while it is not
    /// available yet. Allocation-free callers use `waveform_into`.
    pub fn waveform(&mut self) -> Option<[u8; WAVEFORM_BYTES]> {
        let mut out = [128u8; WAVEFORM_BYTES];
        self.waveform_into(&mut out).then_some(out)
    }

    /// Fill `out` with the waveform Butterchurn draws from: three arrays of [`WAVEFORM_SAMPLES`] bytes, in this order:
    /// mixed (the mean of all channels), left, right (a mono source repeats its channel). A byte is
    /// `clamp(round(128 + 128 * sample), 0, 255)`, like `AnalyserNode.getByteTimeDomainData` (128 = zero).
    ///
    /// Butterchurn computes its own FFT and bass/mid/treble from these bytes with band edges that assume 44.1 kHz
    /// (bin width 44100 / 1024 Hz). So the arrays hold the last `1024 * sample_rate / 44100` frames ending at the
    /// playhead, resampled to exactly 1024 samples: the mean of each output sample's source span when the rate is
    /// higher (48k, 96k, 176.4k, 352.8k, ...), linear interpolation when it is lower. Every array goes through the
    /// same path (`out` is split in equal parts), so a further array is one more ring and one more part.
    ///
    /// Returns `false` and leaves `out` untouched while the playhead is less than [`WINDOW`] (and one waveform span)
    /// past the last reset, the same availability rule as [`BandAnalyzer::bands`]. Allocates nothing.
    pub fn waveform_into(&mut self, out: &mut [u8; WAVEFORM_BYTES]) -> bool {
        self.clamp_playhead(self.playhead as u64);
        if self.sample_rate == 0 {
            return false;
        }
        let rate = u64::from(self.sample_rate);
        let reference = u64::from(WAVEFORM_REFERENCE_RATE);
        let span = WAVEFORM_SAMPLES as u64 * rate / reference;
        let end = self.playhead as u64;
        if span == 0 || end < (WINDOW as u64).max(span) {
            return false;
        }
        let start = end - span;
        let rings: [&[f32]; WAVEFORM_ARRAYS] = [&self.ring, &self.ring_left, &self.ring_right];
        for (ring, part) in rings
            .into_iter()
            .zip(out.chunks_exact_mut(WAVEFORM_SAMPLES))
        {
            let at = |offset: u64| ring[((start + offset) & RING_MASK) as usize];
            for (i, byte) in part.iter_mut().enumerate() {
                let i = i as u64;
                let value = if rate >= reference {
                    // The source frames [i * rate / 44100, (i + 1) * rate / 44100): at least one.
                    let high = ((i + 1) * rate / reference).min(span);
                    let low = (i * rate / reference).min(high - 1);
                    (low..high).map(at).sum::<f32>() / (high - low) as f32
                } else {
                    let position = i as f64 * rate as f64 / reference as f64;
                    let first = (position.floor() as u64).min(span - 1);
                    let fraction = (position - first as f64) as f32;
                    let next = (first + 1).min(span - 1);
                    at(first) * (1.0 - fraction) + at(next) * fraction
                };
                *byte = (128.0 + 128.0 * value).round().clamp(0.0, 255.0) as u8;
            }
        }
        true
    }

    /// The samples the next frame is computed from (oldest first), for tests.
    #[cfg(test)]
    fn window_samples(&self) -> Vec<f32> {
        let end = self.playhead as u64;
        (end.saturating_sub(WINDOW as u64)..end)
            .map(|index| self.ring[(index & RING_MASK) as usize])
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Channel {
    Mixed,
    Left,
    Right,
}

// Magnitude relative to full scale -> 0..=255 over [`FLOOR_DB`]..0 dB.
fn level_from_magnitude(relative: f32) -> u8 {
    if relative.is_nan() || relative <= 0.0 {
        return 0;
    }
    let db = 20.0 * relative.log10();
    let unit = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
    (unit * 255.0).round() as u8
}

/// Half-open bin range of every band at `sample_rate`.
fn band_table(sample_rate: u32) -> [(u16, u16); BANDS] {
    let bin_hz = sample_rate as f32 / WINDOW as f32;
    let last_bin = WINDOW / 2;
    let high = HIGH_HZ.min(sample_rate as f32 / 2.0).max(LOW_HZ * 2.0);
    let ratio = high / LOW_HZ;
    let edge = |k: usize| LOW_HZ * ratio.powf(k as f32 / BANDS as f32);
    let mut table = [(0u16, 0u16); BANDS];
    for (k, entry) in table.iter_mut().enumerate() {
        let (low_hz, high_hz) = (edge(k), edge(k + 1));
        let start = ((low_hz / bin_hz).ceil() as usize).clamp(1, last_bin);
        let end = ((high_hz / bin_hz).ceil() as usize).clamp(1, last_bin + 1);
        *entry = if end > start {
            (start as u16, end as u16)
        } else {
            let centre = ((low_hz * high_hz).sqrt() / bin_hz).round() as usize;
            let centre = centre.clamp(1, last_bin);
            (centre as u16, centre as u16 + 1)
        };
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, sample_rate: u32, frames: usize, amplitude: f32) -> Vec<f32> {
        (0..frames)
            .map(|n| {
                amplitude
                    * (2.0 * std::f32::consts::PI * frequency * n as f32 / sample_rate as f32).sin()
            })
            .collect()
    }

    fn stereo(mono: &[f32]) -> Vec<f32> {
        mono.iter().flat_map(|&sample| [sample, sample]).collect()
    }

    fn peak_band(levels: &[u8; BANDS]) -> usize {
        levels
            .iter()
            .enumerate()
            .max_by_key(|(_, &level)| level)
            .map(|(band, _)| band)
            .unwrap()
    }

    /// The band whose frequency range holds `frequency`.
    fn band_of(frequency: f32, sample_rate: u32) -> usize {
        let high = HIGH_HZ.min(sample_rate as f32 / 2.0);
        ((frequency / LOW_HZ).ln() / (high / LOW_HZ).ln() * BANDS as f32).floor() as usize
    }

    fn analyze(samples: &[f32], sample_rate: u32, channels: u16) -> [u8; BANDS] {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(samples, sample_rate, channels);
        catch_up(&mut analyzer).expect("enough samples")
    }

    /// Advance the playhead far enough to reach the newest sample, then compute the frame.
    fn catch_up(analyzer: &mut BandAnalyzer) -> Option<[u8; BANDS]> {
        analyzer.advance(Duration::from_secs(10));
        analyzer.bands()
    }

    /// One emitter frame (1/60 s of wall time).
    const TICK: Duration = Duration::from_nanos(1_000_000_000 / 60);

    /// Mono samples whose value is their index, so a window shows exactly which samples it holds.
    fn ramp(from: u64, count: usize) -> Vec<f32> {
        (from..from + count as u64).map(|n| n as f32).collect()
    }

    fn assert_window_ends_at_playhead(analyzer: &BandAnalyzer) {
        let end = analyzer.playhead();
        let window = analyzer.window_samples();
        assert_eq!(window.len(), WINDOW);
        for (offset, &sample) in window.iter().enumerate() {
            assert_eq!(
                sample,
                (end - WINDOW as u64 + offset as u64) as f32,
                "end {end}"
            );
        }
    }

    #[test]
    fn bursty_input_is_spread_over_about_60_frames_a_second() {
        // Android: Media3 processes 100 ms decoder buffers, and the tap hands off their six 800-sample pieces at once.
        let mut analyzer = BandAnalyzer::new();
        let mut pushed = 0u64;
        let mut last_cursor = analyzer.cursor();
        let mut last_playhead = 0;
        let mut frames_in_second_second = 0;
        for tick in 0..120 {
            if tick % 6 == 0 {
                for _ in 0..6 {
                    analyzer.push_interleaved(&ramp(pushed, 800), 48_000, 1);
                    pushed += 800;
                }
            }
            analyzer.advance(TICK);
            assert!(analyzer.playhead() >= last_playhead, "monotonic");
            assert!(analyzer.playhead() <= analyzer.received());
            last_playhead = analyzer.playhead();
            let cursor = analyzer.cursor();
            let new_frame = cursor != last_cursor && analyzer.bands().is_some();
            last_cursor = cursor;
            if analyzer.playhead() >= WINDOW as u64 {
                assert_window_ends_at_playhead(&analyzer);
            }
            if tick >= 60 && new_frame {
                frames_in_second_second += 1;
            }
        }
        assert_eq!(
            analyzer.received(),
            pushed,
            "every sample once, none duplicated"
        );
        assert!(frames_in_second_second >= 58, "{frames_in_second_second}");
    }

    #[test]
    fn with_smooth_input_the_playhead_stays_within_the_newest_piece() {
        // Windows: the output hands 10 ms pieces; the emitter wakes about every 17 ms (a sleep never ends early).
        let mut analyzer = BandAnalyzer::new();
        let mut pushed = 0u64;
        for ms in 1..=2_000u64 {
            if ms % 10 == 0 {
                analyzer.push_interleaved(&stereo(&ramp(pushed, 480)), 48_000, 2);
                pushed += 480;
            }
            if ms % 17 == 0 {
                analyzer.advance(Duration::from_millis(17));
                let behind = analyzer.received() - analyzer.playhead();
                assert!(behind < 480, "less than the latest piece behind: {behind}");
            }
        }
        assert!(analyzer.bands().is_some());
        assert_window_ends_at_playhead(&analyzer);
    }

    #[test]
    fn after_a_burst_and_silence_the_playhead_stops_at_the_last_sample() {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&ramp(0, 4_800), 48_000, 1);
        for _ in 0..20 {
            analyzer.advance(TICK);
        }
        assert_eq!(analyzer.playhead(), 4_800);
        let cursor = analyzer.cursor();
        analyzer.advance(TICK);
        assert_eq!(analyzer.cursor(), cursor, "no new audio, no new frame");
        assert!(analyzer.bands().is_some());
    }

    #[test]
    fn a_playhead_too_far_behind_jumps_forward() {
        let mut analyzer = BandAnalyzer::new();
        // One second at once: more than the maximum lead ahead of the playhead.
        analyzer.push_interleaved(&ramp(0, 48_000), 48_000, 1);
        analyzer.advance(TICK);
        let lead = (MAX_LEAD_SECONDS * 48_000.0) as u64;
        assert_eq!(analyzer.playhead(), 48_000 - lead);
        assert!(analyzer.bands().is_some());
        assert_window_ends_at_playhead(&analyzer);
        // At 384 kHz the window still fits in the ring behind the maximum lead; the ring wraps.
        let mut analyzer = BandAnalyzer::new();
        let mut pushed = 0u64;
        for _ in 0..4 {
            analyzer.push_interleaved(&ramp(pushed, RING / 2), 384_000, 1);
            pushed += (RING / 2) as u64;
        }
        analyzer.advance(TICK);
        assert_eq!(
            analyzer.playhead(),
            pushed - (MAX_LEAD_SECONDS * 384_000.0) as u64
        );
        let window = analyzer.window_samples();
        let end = analyzer.playhead();
        assert_eq!(*window.last().unwrap(), (end - 1) as f32);
        assert_eq!(window[0], (end - WINDOW as u64) as f32);
    }

    #[test]
    fn a_rate_change_rewinds_the_playhead() {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&ramp(0, 4_800), 44_100, 1);
        assert!(catch_up(&mut analyzer).is_some());
        let cursor = analyzer.cursor();
        analyzer.push_interleaved(&ramp(0, 100), 48_000, 1);
        assert_eq!((analyzer.received(), analyzer.playhead()), (100, 0));
        assert_eq!(analyzer.bands(), None);
        assert_eq!(analyzer.cursor(), cursor, "the cursor never goes back");
        analyzer.advance(TICK);
        assert!(analyzer.cursor() > cursor);
    }

    #[test]
    fn needs_a_full_window_after_reset() {
        let mut analyzer = BandAnalyzer::new();
        assert_eq!(catch_up(&mut analyzer), None);
        analyzer.push_interleaved(&vec![0.0; WINDOW - 1], 48_000, 1);
        assert_eq!(catch_up(&mut analyzer), None);
        analyzer.push_interleaved(&[0.0], 48_000, 1);
        assert!(catch_up(&mut analyzer).is_some());
        analyzer.reset();
        assert_eq!(catch_up(&mut analyzer), None);
        assert_eq!(analyzer.generation(), WINDOW as u64);
    }

    #[test]
    fn silence_is_all_zero() {
        assert_eq!(analyze(&vec![0.0; WINDOW * 2], 48_000, 2), [0; BANDS]);
    }

    #[test]
    fn full_scale_1khz_peaks_in_its_band_and_is_low_elsewhere() {
        let levels = analyze(&sine(1_000.0, 48_000, WINDOW, 1.0), 48_000, 1);
        let band = band_of(1_000.0, 48_000);
        assert_eq!(peak_band(&levels), band, "{levels:?}");
        assert!(levels[band] >= 245, "{levels:?}");
        for (other, &level) in levels.iter().enumerate() {
            if other.abs_diff(band) > 4 {
                assert!(level < 64, "band {other} = {level}: {levels:?}");
            }
        }
    }

    #[test]
    fn a_60hz_tone_is_a_low_band() {
        let levels = analyze(&sine(60.0, 48_000, WINDOW, 0.8), 48_000, 1);
        // Below ~200 Hz a bin (23.4 Hz at 48 kHz) is wider than a band, so neighbouring low bands share bins.
        assert!(
            peak_band(&levels) <= band_of(60.0, 48_000) + 3,
            "{levels:?}"
        );
        assert!(levels[..8].iter().any(|&level| level > 200), "{levels:?}");
        assert!(levels[20..].iter().all(|&level| level < 64), "{levels:?}");
    }

    #[test]
    fn the_same_tone_lands_in_the_same_band_at_44k1_and_48k() {
        for frequency in [100.0, 440.0, 1_000.0, 3_000.0, 8_000.0] {
            let at_44 = analyze(&sine(frequency, 44_100, WINDOW, 0.5), 44_100, 1);
            let at_48 = analyze(&sine(frequency, 48_000, WINDOW, 0.5), 48_000, 1);
            assert_eq!(peak_band(&at_44), peak_band(&at_48), "{frequency} Hz");
        }
    }

    #[test]
    fn stereo_is_mixed_down_to_the_mean() {
        let mono = sine(1_000.0, 48_000, WINDOW, 0.5);
        assert_eq!(
            analyze(&stereo(&mono), 48_000, 2),
            analyze(&mono, 48_000, 1)
        );
        // Opposite channels cancel.
        let opposite: Vec<f32> = mono.iter().flat_map(|&sample| [sample, -sample]).collect();
        assert_eq!(analyze(&opposite, 48_000, 2), [0; BANDS]);
    }

    #[test]
    fn odd_chunk_sizes_give_the_same_frame() {
        let interleaved = stereo(&sine(2_500.0, 48_000, WINDOW + 37, 0.7));
        let whole = analyze(&interleaved, 48_000, 2);
        let mut analyzer = BandAnalyzer::new();
        let mut rest = interleaved.as_slice();
        for size in [1usize, 3, 7, 513, 2, 999].iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (chunk, tail) = rest.split_at((*size).min(rest.len()));
            analyzer.push_interleaved(chunk, 48_000, 2);
            rest = tail;
        }
        assert_eq!(catch_up(&mut analyzer), Some(whole));
    }

    #[test]
    fn a_sample_rate_or_channel_change_resets() {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&vec![0.1; WINDOW], 44_100, 1);
        assert!(catch_up(&mut analyzer).is_some());
        analyzer.push_interleaved(&[0.1; 10], 48_000, 1);
        assert_eq!(catch_up(&mut analyzer), None);
        analyzer.push_interleaved(&vec![0.1; WINDOW], 48_000, 1);
        assert!(catch_up(&mut analyzer).is_some());
        analyzer.push_interleaved(&[0.1, 0.1], 48_000, 2);
        assert_eq!(catch_up(&mut analyzer), None);
    }

    #[test]
    fn zero_rate_or_channels_and_non_finite_samples_are_harmless() {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&[1.0; 16], 0, 2);
        analyzer.push_interleaved(&[1.0; 16], 48_000, 0);
        assert_eq!(analyzer.generation(), 0);
        let mut samples = vec![0.0; WINDOW];
        samples[5] = f32::NAN;
        samples[6] = f32::INFINITY;
        analyzer.push_interleaved(&samples, 48_000, 1);
        assert_eq!(catch_up(&mut analyzer), Some([0; BANDS]));
    }

    #[test]
    fn every_band_has_bins_and_they_rise() {
        for rate in [8_000, 22_050, 44_100, 48_000, 96_000, 192_000, 384_000] {
            let table = band_table(rate);
            let mut previous = 0;
            for &(start, end) in &table {
                assert!(end > start && start >= 1 && usize::from(end) <= WINDOW / 2 + 1);
                assert!(start >= previous, "{rate}: {table:?}");
                previous = start;
            }
        }
    }

    /// Zero crossings of a waveform part through the 128 line.
    fn crossings(part: &[u8]) -> usize {
        part.windows(2)
            .filter(|pair| (pair[0] >= 128) != (pair[1] >= 128))
            .count()
    }

    fn waveform_of(samples: &[f32], rate: u32, channels: u16) -> [u8; WAVEFORM_BYTES] {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(samples, rate, channels);
        analyzer.advance(Duration::from_secs(10));
        analyzer.waveform().expect("enough samples")
    }

    #[test]
    fn a_1khz_sine_has_the_same_shape_at_every_sample_rate() {
        for rate in [44_100u32, 48_000, 96_000, 176_400, 352_800, 22_050] {
            let wave = waveform_of(&sine(1_000.0, rate, 20_000, 0.5), rate, 1);
            // 1000 Hz over 1024 / 44100 s: 23.2 periods, 46.4 zero crossings.
            for (name, part) in wave.chunks(WAVEFORM_SAMPLES).enumerate() {
                assert!((45..=47).contains(&crossings(part)), "{rate} part {name}");
                let (low, high) = (*part.iter().min().unwrap(), *part.iter().max().unwrap());
                assert!((189..=194).contains(&high), "{rate}: max {high}");
                assert!((62..=67).contains(&low), "{rate}: min {low}");
            }
        }
    }

    #[test]
    fn waveform_channels_are_mixed_left_right() {
        let left = sine(1_000.0, 48_000, 4_000, 0.5);
        // Left sine, right silent: mixed is half the left amplitude.
        let interleaved: Vec<f32> = left.iter().flat_map(|&sample| [sample, 0.0]).collect();
        let wave = waveform_of(&interleaved, 48_000, 2);
        let (mixed, rest) = wave.split_at(WAVEFORM_SAMPLES);
        let (left_part, right_part) = rest.split_at(WAVEFORM_SAMPLES);
        assert!(*left_part.iter().max().unwrap() >= 189);
        assert!(right_part.iter().all(|&byte| byte == 128));
        let mixed_peak = *mixed.iter().max().unwrap();
        assert!((158..=162).contains(&mixed_peak), "{mixed_peak}");
        // A mono source repeats its channel in left and right.
        let mono = waveform_of(&left, 48_000, 1);
        assert_eq!(mono[..1024], mono[1024..2048]);
        assert_eq!(mono[1024..2048], mono[2048..]);
        // Channels beyond the second only count in the mix.
        let surround: Vec<f32> = left
            .iter()
            .flat_map(|&sample| [sample, 0.0, 0.5, 0.0])
            .collect();
        let wave = waveform_of(&surround, 48_000, 4);
        assert_eq!(
            wave[1024..2048],
            waveform_of(&interleaved, 48_000, 2)[1024..2048]
        );
        assert!(wave[2048..].iter().all(|&byte| byte == 128));
    }

    #[test]
    fn waveform_of_silence_is_128_and_full_scale_clips() {
        assert!(waveform_of(&vec![0.0; WINDOW * 2], 48_000, 2)
            .iter()
            .all(|&byte| byte == 128));
        let wave = waveform_of(&vec![1.0; WINDOW * 2], 44_100, 1);
        assert!(wave.iter().all(|&byte| byte == 255));
        let wave = waveform_of(&vec![-3.0; WINDOW * 2], 44_100, 1);
        assert!(wave.iter().all(|&byte| byte == 0));
        // 44.1 kHz is the identity (up to the byte conversion).
        let ramp: Vec<f32> = (0..WINDOW).map(|n| (n % 100) as f32 / 200.0).collect();
        let wave = waveform_of(&ramp, 44_100, 1);
        for (i, &byte) in wave[..WAVEFORM_SAMPLES].iter().enumerate() {
            let sample = ramp[WINDOW - WAVEFORM_SAMPLES + i];
            assert_eq!(byte, (128.0 + 128.0 * sample).round() as u8);
        }
    }

    #[test]
    fn the_waveform_follows_the_playhead_and_the_availability_rule() {
        let mut analyzer = BandAnalyzer::new();
        let mut out = [7u8; WAVEFORM_BYTES];
        assert!(!analyzer.waveform_into(&mut out));
        assert_eq!(out, [7; WAVEFORM_BYTES], "untouched");
        // 352.8 kHz needs 8192 frames, more than one analysis window.
        analyzer.push_interleaved(&vec![0.0; 8_000], 352_800, 1);
        analyzer.advance(Duration::from_secs(1));
        assert_eq!(analyzer.waveform(), None);
        analyzer.push_interleaved(&vec![0.0; 192], 352_800, 1);
        analyzer.advance(Duration::from_secs(1));
        assert!(analyzer.waveform().is_some());
        // Bursty input (Android): the window ends where the playhead is, not at the newest sample.
        let mut analyzer = BandAnalyzer::new();
        let slow: Vec<f32> = ramp(0, 4_800).iter().map(|n| n / 20_000.0).collect();
        analyzer.push_interleaved(&slow, 48_000, 1);
        analyzer.advance(Duration::from_millis(50)); // 2400 samples
        let early = analyzer.waveform().unwrap();
        analyzer.advance(Duration::from_millis(50));
        let late = analyzer.waveform().unwrap();
        assert_ne!(early[..1024], late[..1024]);
        // A rate change rewinds: not available until enough new audio arrived.
        analyzer.push_interleaved(&[0.2; 10], 44_100, 1);
        assert_eq!(analyzer.waveform(), None);
        // Without new audio the playhead stops and the waveform stays the same.
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&sine(500.0, 48_000, 4_800, 0.4), 48_000, 1);
        analyzer.advance(Duration::from_secs(1));
        let first = analyzer.waveform().unwrap();
        analyzer.advance(TICK);
        assert_eq!(analyzer.waveform().unwrap(), first);
    }

    #[test]
    fn stereo_bands_are_left_then_right() {
        let tone = sine(1_000.0, 48_000, WINDOW, 0.8);
        let band = band_of(1_000.0, 48_000);
        let stereo_of = |frames: Vec<f32>, channels: u16| {
            let mut analyzer = BandAnalyzer::new();
            analyzer.push_interleaved(&frames, 48_000, channels);
            analyzer.advance(Duration::from_secs(10));
            analyzer.stereo_bands().expect("enough samples")
        };
        // Left only: the left half carries the tone, the right half is silent.
        let left_only: Vec<f32> = tone.iter().flat_map(|&sample| [sample, 0.0]).collect();
        let levels = stereo_of(left_only, 2);
        assert_eq!(peak_band(levels[..BANDS].try_into().unwrap()), band);
        assert!(levels[band] >= 240, "{levels:?}");
        assert!(
            levels[BANDS..].iter().all(|&level| level == 0),
            "{levels:?}"
        );
        // Right only: the other way round.
        let right_only: Vec<f32> = tone.iter().flat_map(|&sample| [0.0, sample]).collect();
        let levels = stereo_of(right_only, 2);
        assert!(levels[..BANDS].iter().all(|&level| level == 0));
        assert!(levels[BANDS + band] >= 240);
        // Mono and identical channels give two equal halves, each the same as the mixed bands.
        let mono = stereo_of(tone.clone(), 1);
        assert_eq!(mono[..BANDS], mono[BANDS..]);
        assert_eq!(mono[..BANDS], analyze(&tone, 48_000, 1));
        let both = stereo_of(stereo(&tone), 2);
        assert_eq!(both, mono);
        // Availability is the rule of `bands()`.
        let mut analyzer = BandAnalyzer::new();
        assert_eq!(analyzer.stereo_bands(), None);
        analyzer.push_interleaved(&vec![0.0; WINDOW], 48_000, 1);
        assert_eq!(analyzer.stereo_bands(), None, "the playhead has not moved");
        analyzer.advance(Duration::from_secs(1));
        assert_eq!(analyzer.stereo_bands(), Some([0; STEREO_BANDS]));
    }

    #[test]
    fn shared_vectors() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/visualizer-vectors.json"
        ))
        .unwrap();
        assert_eq!(vectors["bands"], BANDS);
        assert_eq!(vectors["window"], WINDOW);
        for case in vectors["tones"].as_array().unwrap() {
            let rate = case["sampleRate"].as_u64().unwrap() as u32;
            let frequency = case["frequencyHz"].as_f64().unwrap() as f32;
            let levels = analyze(&sine(frequency, rate, WINDOW, 1.0), rate, 1);
            assert_eq!(
                peak_band(&levels) as u64,
                case["peakBand"].as_u64().unwrap(),
                "{case}"
            );
        }
    }
}
