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
//! Everything is allocated in [`BandAnalyzer::new`]; pushing, advancing and computing allocate nothing, so the push may
//! run on an audio thread (a reset only rewinds counters, it does not clear the ring).

use std::sync::Arc;
use std::time::Duration;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Number of band levels per frame.
pub const BANDS: usize = 48;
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

const RING_MASK: u64 = RING as u64 - 1;

/// Mono downmix ring, the paced playhead, and the FFT that turns the [`WINDOW`] samples ending at the playhead into
/// [`BANDS`] levels.
pub struct BandAnalyzer {
    ring: Box<[f32]>,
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
            received: 0,
            playhead: 0.0,
            cursor: 0,
            generation: 0,
            sample_rate: 0,
            channels: 0,
            partial_sum: 0.0,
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
            self.partial_sum += if sample.is_finite() { sample } else { 0.0 };
            self.partial_count += 1;
            if self.partial_count == channels {
                self.ring[(self.received & RING_MASK) as usize] = self.partial_sum * scale;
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
        self.clamp_playhead(self.playhead as u64);
        let end = self.playhead as u64;
        if end < WINDOW as u64 {
            return None;
        }
        if self.table_rate != self.sample_rate {
            self.table = band_table(self.sample_rate);
            self.table_rate = self.sample_rate;
        }
        // Oldest sample first; the window may wrap around the end of the ring.
        let start = ((end - WINDOW as u64) & RING_MASK) as usize;
        let first = &self.ring[start..(start + WINDOW).min(RING)];
        let second = &self.ring[..WINDOW - first.len()];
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
            return None;
        }
        let mut out = [0u8; BANDS];
        for (level, &(start, end)) in out.iter_mut().zip(self.table.iter()) {
            let peak_sq = self.spectrum[usize::from(start)..usize::from(end)]
                .iter()
                .map(Complex::norm_sqr)
                .fold(0.0f32, f32::max);
            *level = level_from_magnitude(peak_sq.sqrt() / self.reference);
        }
        Some(out)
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
