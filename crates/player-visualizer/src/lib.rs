//! Real-time spectrum bands for the Now Playing visual effect (ADR 0056).
//!
//! The output taps (Windows output, Android Media3 chain) push the PCM they are about to play into a [`BandAnalyzer`];
//! about 60 times per second the app asks it for [`BANDS`] band levels and sends them to the page, which draws them.
//! One implementation for every platform; every visual style reads the same band levels.
//!
//! How a frame is made:
//! - The interleaved PCM is mixed down to mono (the mean of the channels) and kept in a [`RING`]-sample ring. A chunk
//!   may end in the middle of a frame; the rest of that frame is completed by the next chunk.
//! - A **playhead** (in mono samples) says which part of the ring the next frame shows. The caller advances it by the
//!   wall time between two frames ([`BandAnalyzer::advance`]); it never passes the newest received sample and never
//!   lags it by more than [`MAX_LEAD_SECONDS`] (then it jumps forward). Audio that arrives in bursts (Android's Media3
//!   processes ~100 ms decoder buffers at once) is thus spread over the frames at the pace it is played; with smooth
//!   input (Windows, 10 ms pieces) the playhead stays within the newest piece, so the frame shows the newest audio.
//! - [`BANDS`] log-spaced bands from [`LOW_HZ`] to `min(HIGH_HZ, Nyquist)`.
//! - Two Hann-windowed real FFTs of the samples ending at the playhead: a short one of [`WINDOW`] samples and a long
//!   one of [`LONG_WINDOW`] samples. A band narrower than two short-FFT bins (the low bands) reads the long FFT, whose
//!   bins are four times narrower, so the low bands no longer share a few wide bins; every other band reads the short
//!   FFT. The long FFT only runs when some band reads it. Right after a reset the long window is not full yet: the
//!   samples before the reset count as silence (0.0), so the first frame still comes after one short [`WINDOW`].
//! - A band's level is the **largest** bin magnitude (of its FFT) whose centre frequency falls inside it (the maximum,
//!   not the RMS or the sum, so a pure tone reads the same height whether its band is narrow or wide). A band
//!   narrower than one bin of its FFT takes the bin nearest to its geometric centre.
//! - The magnitude is turned into dBFS (a full-scale sine reads 0 dB at its bin, for either FFT) and [`FLOOR_DB`]..0 dB
//!   is mapped to 0..255.
//!
//! The event the page receives carries [`STEREO_BANDS`] = 96 levels from [`BandAnalyzer::stereo_bands`]: the [`BANDS`]
//! of the left channel, then the [`BANDS`] of the right channel (a mono source gives two equal halves). The mixed
//! [`BandAnalyzer::bands`] remains for callers that want one spectrum.
//!
//! The same ring and playhead also feed the **waveform** that the MilkDrop style (Butterchurn, ADR 0058) draws from:
//! [`BandAnalyzer::waveform`] returns the [`WAVEFORM_BYTES`] bytes of three [`WAVEFORM_SAMPLES`]-sample time-domain
//! arrays (mixed, left, right) as the 44.1 kHz-equivalent window ending at the playhead.
//!
//! Beat events (onsets of the low, mid and high bands) are derived from the band levels in [`onset`].
//!
//! [`BandAnalyzer::stereo_bands_with_voice`] also fills a [`VoiceSpectrum`]: the FFTs of the left and the right
//! channel (which a stereo frame computes anyway) read on a log-frequency grid, keeping only what is the same in both
//! channels (the centre of the stereo image, where a lead voice sits), once from the long FFT (fine in frequency, for
//! the pitch) and once from the short FFT (quick in time, for the level). [`melody`] estimates the singing strength
//! and the pitch height from it. It costs no further FFT and nothing on the audio thread.
//!
//! Everything is allocated in [`BandAnalyzer::new`]; pushing, advancing and computing allocate nothing, so the push may
//! run on an audio thread (a reset only rewinds counters, it does not clear the ring).

pub mod follower;
pub mod melody;
pub mod onset;

use std::sync::Arc;
use std::time::Duration;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Number of band levels per frame.
pub const BANDS: usize = 48;
/// Band levels of a stereo frame: the [`BANDS`] of the left channel, then the [`BANDS`] of the right channel.
pub const STEREO_BANDS: usize = BANDS * 2;
/// Length of the short FFT, which the bands at least two of its bins wide read; also the number of mono samples
/// (ending at the playhead) that must have arrived since the last reset before a frame is available.
pub const WINDOW: usize = 2048;
/// Length of the long FFT, which the bands narrower than two short-FFT bins read (bins a quarter as wide). It ends at
/// the same sample as the short window; samples from before the last reset count as 0.0.
pub const LONG_WINDOW: usize = 8192;
/// Mono samples kept (a power of two): over 0.5 s at up to 384 kHz, so the playhead's long window is always still in
/// it.
pub const RING: usize = 1 << 18;
/// The playhead never lags the newest received sample by more than this (nor by more than [`RING`] -
/// [`LONG_WINDOW`] samples).
pub const MAX_LEAD_SECONDS: f64 = 0.25;
/// Lower edge of the lowest band.
pub const LOW_HZ: f32 = 60.0;
/// Upper edge of the highest band (lowered to the Nyquist frequency for low sample rates).
pub const HIGH_HZ: f32 = 20_000.0;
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

/// Lowest frequency of the [`VoiceSpectrum`] grid.
pub const VOICE_LOW_HZ: f32 = 80.0;
/// Grid points per octave of the [`VoiceSpectrum`] (three per semitone).
pub const VOICE_BINS_PER_OCTAVE: usize = 36;
/// Octaves the [`VoiceSpectrum`] grid spans: [`VOICE_LOW_HZ`] to 64 times that (5120 Hz).
pub const VOICE_OCTAVES: usize = 6;
/// Number of grid points of a [`VoiceSpectrum`].
pub const VOICE_BINS: usize = VOICE_BINS_PER_OCTAVE * VOICE_OCTAVES;

/// The centre of the stereo image of a frame on a log-frequency grid, for the voice / melody estimate ([`melody`]).
///
/// Per FFT bin the centre magnitude is `|L + R| / 2` times the square of how alike the two channels are in that bin
/// (`2 Re(L conj(R)) / (|L|^2 + |R|^2)`, negative values count as 0): a source in the middle of the stereo image
/// keeps its magnitude; one that is only left or right, or out of phase, vanishes. A mono source keeps everything.
///
/// Grid point `k` covers the frequencies within half a step around `VOICE_LOW_HZ * 2^(k / VOICE_BINS_PER_OCTAVE)`.
/// Its value is the largest centre magnitude of the FFT bins whose centre frequency lies in that range, or, where the
/// range holds no bin (the grid is finer than the FFT at its low end), the magnitude interpolated at the point's
/// frequency. A magnitude is relative to full scale (a full-scale sine in both channels reads 1.0 at its bin). Points
/// above the Nyquist frequency are 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceSpectrum {
    /// From the long FFT ([`LONG_WINDOW`]): fine in frequency, slow in time.
    pub centre: [f32; VOICE_BINS],
    /// From the short FFT ([`WINDOW`]): coarse in frequency, quick in time.
    pub fast: [f32; VOICE_BINS],
}

impl VoiceSpectrum {
    /// Silence.
    pub const ZERO: Self = Self {
        centre: [0.0; VOICE_BINS],
        fast: [0.0; VOICE_BINS],
    };
}

impl Default for VoiceSpectrum {
    fn default() -> Self {
        Self::ZERO
    }
}

/// The frequency of grid point `k` of a [`VoiceSpectrum`].
pub fn voice_bin_hz(k: usize) -> f32 {
    VOICE_LOW_HZ * 2f32.powf(k as f32 / VOICE_BINS_PER_OCTAVE as f32)
}

const RING_MASK: u64 = RING as u64 - 1;

/// Mono downmix ring, the paced playhead, and the short and long FFTs that turn the samples ending at the playhead
/// into [`BANDS`] levels.
pub struct BandAnalyzer {
    ring: Box<[f32]>,
    /// The first channel (left) and the second channel (right; a mono source repeats the first) per ring index.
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
    /// The [`WINDOW`]-point FFT.
    short: Transform,
    /// The [`LONG_WINDOW`]-point FFT.
    long: Transform,
    /// Per band which FFT it reads and its bin range, for `table_rate`.
    table: [BandBins; BANDS],
    /// Whether any band of `table` reads the short / the long FFT.
    uses_short: bool,
    uses_long: bool,
    table_rate: u32,
    /// The [`VoiceSpectrum`] grid on the long and on the short FFT, for `table_rate`.
    voice_long: VoiceGrid,
    voice_short: VoiceGrid,
}

/// How a [`VoiceSpectrum`] array is read from one FFT, with its preallocated buffers.
struct VoiceGrid {
    /// Per grid point where it reads the FFT.
    table: [VoiceBins; VOICE_BINS],
    /// FFT bins the grid reads: `[0, top)`.
    top: usize,
    /// The left channel's spectrum (its first `top` bins), kept while the right channel is transformed.
    left: Box<[Complex<f32>]>,
    /// Per FFT bin the centre magnitude (not yet relative to full scale).
    centre: Box<[f32]>,
}

impl VoiceGrid {
    fn new(fft_len: usize) -> Self {
        Self {
            table: [VoiceBins::default(); VOICE_BINS],
            top: 0,
            left: vec![Complex::new(0.0, 0.0); fft_len / 2 + 1].into_boxed_slice(),
            centre: vec![0.0; fft_len / 2 + 1].into_boxed_slice(),
        }
    }

    fn prepare(&mut self, sample_rate: u32, fft_len: usize) {
        self.table = voice_table(sample_rate, fft_len);
        self.top = self
            .table
            .iter()
            .filter(|bins| bins.valid)
            .map(|bins| usize::from(bins.end.max(bins.below + 2)))
            .max()
            .unwrap_or(0);
    }

    /// Keep the left channel's spectrum.
    fn keep_left(&mut self, transform: &Transform) {
        self.left[..self.top].copy_from_slice(&transform.spectrum[..self.top]);
    }

    /// `transform` holds the right channel's spectrum: fill `out` with the centre magnitudes on the grid.
    fn read(&mut self, transform: &Transform, out: &mut [f32; VOICE_BINS]) {
        let top = self.top;
        for ((centre, l), r) in self.centre[..top]
            .iter_mut()
            .zip(self.left[..top].iter())
            .zip(transform.spectrum[..top].iter())
        {
            let power = l.norm_sqr() + r.norm_sqr();
            let alike = if power > 0.0 {
                (2.0 * (l.re * r.re + l.im * r.im) / power).clamp(0.0, 1.0)
            } else {
                0.0
            };
            *centre = (l + r).norm() * 0.5 * alike * alike;
        }
        let scale = 1.0 / transform.reference;
        let magnitudes = &self.centre[..top];
        for (bins, value) in self.table.iter().zip(out.iter_mut()) {
            *value = scale
                * if !bins.valid {
                    0.0
                } else if bins.end > bins.start {
                    magnitudes[usize::from(bins.start)..usize::from(bins.end)]
                        .iter()
                        .fold(0.0f32, |a, &b| a.max(b))
                } else {
                    let below = usize::from(bins.below);
                    magnitudes[below] * (1.0 - bins.weight) + magnitudes[below + 1] * bins.weight
                };
        }
    }
}

/// Where one [`VoiceSpectrum`] grid point reads an FFT.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct VoiceBins {
    /// The half-open bin range whose largest magnitude is taken; empty when the range holds no bin centre.
    start: u16,
    end: u16,
    /// For an empty range: the bin below the point's frequency and the weight of the bin above it.
    below: u16,
    weight: f32,
    /// Below the Nyquist frequency.
    valid: bool,
}

/// One band's bins: the FFT it reads and the half-open bin range `[start, end)` in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct BandBins {
    long: bool,
    start: u16,
    end: u16,
}

/// A Hann-windowed real FFT of a fixed length with its preallocated buffers.
struct Transform {
    window: Box<[f32]>,
    /// Bin magnitude of a full-scale sine at the centre of its bin (sum of the window / 2).
    reference: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Transform {
    fn new(planner: &mut RealFftPlanner<f32>, len: usize) -> Self {
        let fft = planner.plan_fft_forward(len);
        let window: Box<[f32]> = (0..len)
            .map(|n| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / len as f32).cos())
            .collect();
        let reference = window.iter().sum::<f32>() / 2.0;
        Self {
            input: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            window,
            reference,
            fft,
        }
    }

    /// Window and transform the samples of `ring` ending at `end` (in samples since the last reset). Samples before
    /// the reset (when `end` is less than the length) are 0.0, never stale ring data. Allocates nothing.
    fn run(&mut self, ring: &[f32], end: u64) -> bool {
        let len = self.window.len();
        let count = end.min(len as u64) as usize;
        let missing = len - count;
        let (zeros, rest) = self.input.split_at_mut(missing);
        zeros.fill(0.0);
        // Oldest sample first; the window may wrap around the end of the ring.
        let start = ((end - count as u64) & RING_MASK) as usize;
        let first = &ring[start..(start + count).min(RING)];
        let second = &ring[..count - first.len()];
        for ((slot, &sample), &weight) in rest
            .iter_mut()
            .zip(first.iter().chain(second))
            .zip(self.window[missing..].iter())
        {
            *slot = sample * weight;
        }
        self.fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
            .is_ok()
    }

    /// The level of the largest bin magnitude in `[start, end)` of the last transform.
    fn level(&self, start: u16, end: u16) -> u8 {
        let peak_sq = self.spectrum[usize::from(start)..usize::from(end)]
            .iter()
            .map(Complex::norm_sqr)
            .fold(0.0f32, f32::max);
        level_from_magnitude(peak_sq.sqrt() / self.reference)
    }
}

impl Default for BandAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BandAnalyzer {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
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
            short: Transform::new(&mut planner, WINDOW),
            long: Transform::new(&mut planner, LONG_WINDOW),
            table: [BandBins::default(); BANDS],
            uses_short: false,
            uses_long: false,
            table_rate: 0,
            voice_long: VoiceGrid::new(LONG_WINDOW),
            voice_short: VoiceGrid::new(WINDOW),
        }
    }

    /// Forget all pushed audio and rewind the playhead (the next frame needs [`WINDOW`] new samples; the long window
    /// treats the samples before the reset as silence). The sample rate is kept. Only counters are rewound, so it is
    /// cheap enough for the audio thread.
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

    /// Upper edge of the highest band at the sample rate of the audio pushed last ([`band_high_hz`]); [`HIGH_HZ`]
    /// before any audio arrived.
    pub fn high_hz(&self) -> f32 {
        if self.sample_rate == 0 {
            HIGH_HZ
        } else {
            band_high_hz(self.sample_rate)
        }
    }

    /// The playhead in whole mono samples since the last reset: a frame shows the samples before it.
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
    /// holds besides one long window.
    fn max_lead(&self) -> u64 {
        let lead = (MAX_LEAD_SECONDS * f64::from(self.sample_rate)) as u64;
        lead.min((RING - LONG_WINDOW) as u64)
    }

    fn clamp_playhead(&mut self, before: u64) {
        let newest = self.received as f64;
        let oldest = self.received.saturating_sub(self.max_lead()) as f64;
        self.playhead = self.playhead.clamp(oldest, newest);
        self.cursor += (self.playhead as u64).saturating_sub(before);
    }

    /// Band levels (0..=255) of the mono samples ending at the playhead; `None` while the playhead is less than one
    /// [`WINDOW`] past the last reset. A playhead that fell more than the maximum lead behind jumps forward first.
    pub fn bands(&mut self) -> Option<[u8; BANDS]> {
        let end = self.frame_end()?;
        let mut out = [0u8; BANDS];
        self.levels_into(Channel::Mixed, end, false, &mut out)
            .then_some(out)
    }

    /// The same bands for the left and the right channel: indices `0..BANDS` are the left channel, `BANDS..` the
    /// right one (a mono source repeats its channel, so both halves are equal). Available exactly when
    /// [`BandAnalyzer::bands`] is; each channel runs the short FFT and, when some band reads it, the long FFT.
    pub fn stereo_bands(&mut self) -> Option<[u8; STEREO_BANDS]> {
        let end = self.frame_end()?;
        let mut out = [0u8; STEREO_BANDS];
        let (left, right) = out.split_at_mut(BANDS);
        (self.levels_into(Channel::Left, end, false, left)
            && self.levels_into(Channel::Right, end, false, right))
        .then_some(out)
    }

    /// [`BandAnalyzer::stereo_bands`] and, from the same FFTs, the [`VoiceSpectrum`] of the frame (see there).
    /// `voice` is only meaningful when the bands are returned. Allocates nothing; besides the FFTs of `stereo_bands`
    /// (both always run here) it reads the spectra's bins under about 5.2 kHz once.
    pub fn stereo_bands_with_voice(
        &mut self,
        voice: &mut VoiceSpectrum,
    ) -> Option<[u8; STEREO_BANDS]> {
        let end = self.frame_end()?;
        let mut out = [0u8; STEREO_BANDS];
        let (left, right) = out.split_at_mut(BANDS);
        if !self.levels_into(Channel::Left, end, true, left) {
            return None;
        }
        self.voice_long.keep_left(&self.long);
        self.voice_short.keep_left(&self.short);
        if !self.levels_into(Channel::Right, end, true, right) {
            return None;
        }
        self.voice_long.read(&self.long, &mut voice.centre);
        self.voice_short.read(&self.short, &mut voice.fast);
        Some(out)
    }

    /// The end of the next frame's window (the playhead, after the maximum-lead rule), or `None` while less than one
    /// [`WINDOW`] of audio is behind it. Also prepares the band table for the current sample rate.
    fn frame_end(&mut self) -> Option<u64> {
        self.clamp_playhead(self.playhead as u64);
        let end = self.playhead as u64;
        if end < WINDOW as u64 {
            return None;
        }
        if self.table_rate != self.sample_rate {
            self.table = band_table(self.sample_rate);
            self.uses_short = self.table.iter().any(|bins| !bins.long);
            self.uses_long = self.table.iter().any(|bins| bins.long);
            self.voice_long.prepare(self.sample_rate, LONG_WINDOW);
            self.voice_short.prepare(self.sample_rate, WINDOW);
            self.table_rate = self.sample_rate;
        }
        Some(end)
    }

    /// Fill `out` (BANDS levels) from the samples of `channel` ending at `end`. `both` runs the short and the long FFT
    /// even when no band reads one of them (the voice grid reads both).
    fn levels_into(&mut self, channel: Channel, end: u64, both: bool, out: &mut [u8]) -> bool {
        let ring: &[f32] = match channel {
            Channel::Mixed => &self.ring,
            Channel::Left => &self.ring_left,
            Channel::Right => &self.ring_right,
        };
        if (both || self.uses_short) && !self.short.run(ring, end) {
            return false;
        }
        if (both || self.uses_long) && !self.long.run(ring, end) {
            return false;
        }
        for (level, bins) in out.iter_mut().zip(self.table.iter()) {
            let transform = if bins.long { &self.long } else { &self.short };
            *level = transform.level(bins.start, bins.end);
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

/// Upper edge of the highest band at `sample_rate`: [`HIGH_HZ`], lowered to the Nyquist frequency (never below twice
/// [`LOW_HZ`]). Band `k` covers `[LOW_HZ * r^(k / BANDS), LOW_HZ * r^((k + 1) / BANDS))` with `r = band_high_hz / LOW_HZ`;
/// the waveform style's frequency scale places its labels with the same edges (`tests/fixtures/visualizer-vectors.json`).
pub fn band_high_hz(sample_rate: u32) -> f32 {
    HIGH_HZ.min(sample_rate as f32 / 2.0).max(LOW_HZ * 2.0)
}

/// Which FFT every band reads and its half-open bin range at `sample_rate`: a band narrower than two short-FFT bins
/// reads the long FFT, every other band the short FFT.
fn band_table(sample_rate: u32) -> [BandBins; BANDS] {
    let rate = sample_rate as f32;
    let high = band_high_hz(sample_rate);
    let ratio = high / LOW_HZ;
    let edge = |k: usize| LOW_HZ * ratio.powf(k as f32 / BANDS as f32);
    let short_bin_hz = rate / WINDOW as f32;
    let mut table = [BandBins::default(); BANDS];
    for (k, entry) in table.iter_mut().enumerate() {
        let (low_hz, high_hz) = (edge(k), edge(k + 1));
        let long = high_hz - low_hz < 2.0 * short_bin_hz;
        let size = if long { LONG_WINDOW } else { WINDOW };
        let (start, end) = bin_range(low_hz, high_hz, rate / size as f32, size / 2);
        *entry = BandBins { long, start, end };
    }
    table
}

/// Where every [`VoiceSpectrum`] grid point reads an FFT of `fft_len` points at `sample_rate`.
fn voice_table(sample_rate: u32, fft_len: usize) -> [VoiceBins; VOICE_BINS] {
    let bin_hz = sample_rate as f32 / fft_len as f32;
    let last_bin = fft_len / 2;
    let half_step = 2f32.powf(0.5 / VOICE_BINS_PER_OCTAVE as f32);
    let mut table = [VoiceBins::default(); VOICE_BINS];
    for (k, entry) in table.iter_mut().enumerate() {
        let centre_hz = voice_bin_hz(k);
        let (low_hz, high_hz) = (centre_hz / half_step, centre_hz * half_step);
        let position = centre_hz / bin_hz;
        // The point and the bin above it must exist.
        if bin_hz <= 0.0 || high_hz / bin_hz >= (last_bin - 1) as f32 {
            continue;
        }
        let start = (low_hz / bin_hz).ceil() as usize;
        let end = (high_hz / bin_hz).ceil() as usize;
        let below = position.floor() as usize;
        *entry = VoiceBins {
            start: start as u16,
            end: end.max(start) as u16,
            below: below as u16,
            weight: position - below as f32,
            valid: true,
        };
    }
    table
}

/// The bins (of width `bin_hz`, the last one `last_bin`) whose centre lies in `[low_hz, high_hz)`; a band narrower
/// than one bin takes the bin nearest its geometric centre.
fn bin_range(low_hz: f32, high_hz: f32, bin_hz: f32, last_bin: usize) -> (u16, u16) {
    let start = ((low_hz / bin_hz).ceil() as usize).clamp(1, last_bin);
    let end = ((high_hz / bin_hz).ceil() as usize).clamp(1, last_bin + 1);
    if end > start {
        (start as u16, end as u16)
    } else {
        let centre = ((low_hz * high_hz).sqrt() / bin_hz).round() as usize;
        let centre = centre.clamp(1, last_bin);
        (centre as u16, centre as u16 + 1)
    }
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
    fn a_70hz_tone_is_a_low_band() {
        // With a full long window of the tone, the long FFT puts it in its own band.
        let levels = analyze(&sine(70.0, 48_000, LONG_WINDOW, 0.8), 48_000, 1);
        let band = band_of(70.0, 48_000);
        assert_eq!(peak_band(&levels), band, "{levels:?}");
        assert!(levels[band] > 200, "{levels:?}");
        assert!(levels[20..].iter().all(|&level| level < 64), "{levels:?}");
    }

    #[test]
    fn full_scale_70hz_and_150hz_peak_in_their_bands_at_44k1() {
        let edges = band_edges(44_100);
        for frequency in [70.0, 150.0] {
            let levels = analyze(&sine(frequency, 44_100, LONG_WINDOW, 1.0), 44_100, 1);
            let band = peak_band(&levels);
            assert!(
                edges[band] <= frequency && frequency < edges[band + 1],
                "{frequency} Hz peaks in band {band} ({}..{} Hz): {levels:?}",
                edges[band],
                edges[band + 1]
            );
            assert!(levels[band] >= 240, "{frequency} Hz: {levels:?}");
        }
    }

    #[test]
    fn two_low_tones_a_few_bands_apart_peak_in_different_bands() {
        let (low, high) = (70.0, 100.0);
        let edges = band_edges(44_100);
        let low_band = analyze(&sine(low, 44_100, LONG_WINDOW, 1.0), 44_100, 1);
        let high_band = analyze(&sine(high, 44_100, LONG_WINDOW, 1.0), 44_100, 1);
        let (low_band, high_band) = (peak_band(&low_band), peak_band(&high_band));
        assert!(edges[low_band] <= low && low < edges[low_band + 1]);
        assert!(edges[high_band] <= high && high < edges[high_band + 1]);
        assert!(high_band >= low_band + 2, "{low_band} {high_band}");
        // Played together, both bands stand out above the band between them.
        let mix: Vec<f32> = sine(low, 44_100, LONG_WINDOW, 0.5)
            .iter()
            .zip(sine(high, 44_100, LONG_WINDOW, 0.5))
            .map(|(a, b)| a + b)
            .collect();
        let levels = analyze(&mix, 44_100, 1);
        let between = levels[low_band + 1..high_band]
            .iter()
            .copied()
            .min()
            .unwrap();
        assert!(
            levels[low_band] > between && levels[high_band] > between,
            "{levels:?}"
        );
    }

    #[test]
    fn after_a_reset_the_long_window_sees_silence_before_it() {
        let rate = 44_100;
        let tone: Vec<f32> = sine(60.0, rate, WINDOW, 0.8)
            .iter()
            .zip(sine(1_000.0, rate, WINDOW, 0.5))
            .map(|(a, b)| a + b)
            .collect();
        // Loud audio before the reset stays in the ring but must not count.
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&sine(50.0, rate, LONG_WINDOW * 2, 1.0), rate, 1);
        assert!(catch_up(&mut analyzer).is_some());
        analyzer.reset();
        analyzer.push_interleaved(&tone, rate, 1);
        let after_reset = catch_up(&mut analyzer).expect("one short window is enough");
        // The same samples with explicit zeros before them.
        let mut padded = vec![0.0; LONG_WINDOW - WINDOW];
        padded.extend_from_slice(&tone);
        assert_eq!(after_reset, analyze(&padded, rate, 1));
        assert_ne!(after_reset, [0; BANDS]);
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
            let edges = band_edges(rate);
            let mut previous = [0u16; 2];
            for (k, bins) in table.iter().enumerate() {
                let size = if bins.long { LONG_WINDOW } else { WINDOW };
                assert!(bins.end > bins.start && bins.start >= 1, "{rate}: {bins:?}");
                assert!(usize::from(bins.end) <= size / 2 + 1, "{rate}: {bins:?}");
                // Bins rise within each FFT, and the long-FFT bands are the lowest ones.
                let fft = usize::from(bins.long);
                assert!(bins.start >= previous[fft], "{rate}: {table:?}");
                previous[fft] = bins.start;
                if k > 0 {
                    assert!(bins.long <= table[k - 1].long, "{rate}: {table:?}");
                }
                // A band reads the long FFT exactly when it is narrower than two short-FFT bins.
                let width = edges[k + 1] - edges[k];
                assert_eq!(
                    bins.long,
                    width < 2.0 * rate as f32 / WINDOW as f32,
                    "{rate} band {k}"
                );
            }
            // Two bands read the same bins only when both are narrower than one bin of that FFT (unavoidable).
            for k in 1..BANDS {
                if table[k] == table[k - 1] {
                    let size = if table[k].long { LONG_WINDOW } else { WINDOW };
                    let bin_hz = rate as f32 / size as f32;
                    assert!(
                        edges[k + 1] - edges[k] < bin_hz,
                        "{rate} band {k}: {table:?}"
                    );
                    assert!(
                        edges[k] - edges[k - 1] < bin_hz,
                        "{rate} band {k}: {table:?}"
                    );
                }
            }
        }
        // Distinct (FFT, bin range) pairs among the 48 bands: the short FFT alone would give 45 at 44.1 kHz and 44 at
        // 48 kHz for this band range (the lowest bands sharing wide bins); with the long FFT for the low bands (bands
        // 0-14 at both rates) all 48 are distinct.
        let distinct = |rate| {
            band_table(rate)
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
        };
        assert_eq!(distinct(44_100), DISTINCT_44K1);
        assert_eq!(distinct(48_000), DISTINCT_48K);
    }

    /// Measured distinct (FFT, bin range) pairs of the band table.
    const DISTINCT_44K1: usize = 48;
    const DISTINCT_48K: usize = 48;

    /// The [`BANDS`] + 1 band edges at `sample_rate` (the formula of `band_table`).
    fn band_edges(sample_rate: u32) -> Vec<f32> {
        let high = band_high_hz(sample_rate);
        (0..=BANDS)
            .map(|k| LOW_HZ * (high / LOW_HZ).powf(k as f32 / BANDS as f32))
            .collect()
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
        assert_eq!(vectors["longWindow"], LONG_WINDOW);
        assert_eq!(vectors["lowHz"].as_f64().unwrap() as f32, LOW_HZ);
        assert_eq!(vectors["highHz"].as_f64().unwrap() as f32, HIGH_HZ);
        for case in vectors["tones"].as_array().unwrap() {
            let rate = case["sampleRate"].as_u64().unwrap() as u32;
            let frequency = case["frequencyHz"].as_f64().unwrap() as f32;
            let levels = analyze(&sine(frequency, rate, LONG_WINDOW, 1.0), rate, 1);
            assert_eq!(
                peak_band(&levels) as u64,
                case["peakBand"].as_u64().unwrap(),
                "{case}"
            );
        }
        // The waveform style's frequency scale: a label's x (band index k = x * (BANDS - 1)) is the geometric centre
        // of the band that holds its frequency, with this crate's band edges.
        let labels = vectors["frequencyScaleLabels"].as_array().unwrap();
        for case in vectors["frequencyScale"].as_array().unwrap() {
            let rate = case["sampleRate"].as_u64().unwrap() as u32;
            let high = band_high_hz(rate);
            assert_eq!(case["high"].as_f64().unwrap() as f32, high, "{case}");
            let mut analyzer = BandAnalyzer::new();
            analyzer.push_interleaved(&[0.0; 2], rate, 1);
            assert_eq!(analyzer.high_hz(), high);
            let edges = band_edges(rate);
            for (label, left) in labels.iter().zip(case["leftPercent"].as_array().unwrap()) {
                let frequency = label.as_f64().unwrap();
                let Some(left) = left.as_f64() else {
                    // Not shown: the centre of its band lies outside the drawn band indices 0..=BANDS - 1.
                    let k = BANDS as f64 * (frequency / f64::from(LOW_HZ)).ln()
                        / (f64::from(high) / f64::from(LOW_HZ)).ln()
                        - 0.5;
                    assert!(
                        !(0.0..=(BANDS - 1) as f64).contains(&k),
                        "{frequency} Hz at {rate} Hz"
                    );
                    continue;
                };
                let k = left / 100.0 * (BANDS - 1) as f64;
                let band = (k + 0.5).floor() as usize;
                assert!(
                    f64::from(edges[band]) <= frequency && frequency < f64::from(edges[band + 1]),
                    "{frequency} Hz at {rate} Hz is not in band {band}"
                );
                let centre = f64::from(LOW_HZ)
                    * (f64::from(high) / f64::from(LOW_HZ)).powf((k + 0.5) / BANDS as f64);
                assert!(
                    (centre / frequency - 1.0).abs() < 1e-4,
                    "{frequency} Hz at {rate} Hz: {centre}"
                );
            }
        }
    }

    /// The grid point whose range holds `frequency`.
    fn voice_point(frequency: f32) -> usize {
        (VOICE_BINS_PER_OCTAVE as f32 * (frequency / VOICE_LOW_HZ).log2()).round() as usize
    }

    /// Interleaved stereo from a left and a right signal.
    fn interleave(left: &[f32], right: &[f32]) -> Vec<f32> {
        left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect()
    }

    fn voice_of(
        samples: &[f32],
        sample_rate: u32,
        channels: u16,
    ) -> ([u8; STEREO_BANDS], VoiceSpectrum) {
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(samples, sample_rate, channels);
        analyzer.advance(Duration::from_secs(10));
        let mut voice = VoiceSpectrum::ZERO;
        let bands = analyzer
            .stereo_bands_with_voice(&mut voice)
            .expect("enough samples");
        (bands, voice)
    }

    /// The largest value of `values` and its index.
    fn peak_point(values: &[f32; VOICE_BINS]) -> (usize, f32) {
        values
            .iter()
            .copied()
            .enumerate()
            .fold(
                (0, 0.0),
                |best, (k, value)| if value > best.1 { (k, value) } else { best },
            )
    }

    #[test]
    fn the_voice_grid_spans_six_octaves_in_thirds_of_a_semitone() {
        assert_eq!(VOICE_BINS, 216);
        assert_eq!(voice_bin_hz(0), VOICE_LOW_HZ);
        assert!((voice_bin_hz(VOICE_BINS_PER_OCTAVE) / VOICE_LOW_HZ - 2.0).abs() < 1e-5);
        assert!((voice_bin_hz(3) / voice_bin_hz(0) - 2f32.powf(1.0 / 12.0)).abs() < 1e-5);
    }

    #[test]
    fn a_centre_tone_keeps_its_magnitude_in_both_voice_spectra() {
        for sample_rate in [44_100u32, 48_000, 96_000, 192_000] {
            for frequency in [220.0f32, 440.0, 1000.0, 3000.0] {
                let mono = sine(frequency, sample_rate, 2 * LONG_WINDOW, 0.5);
                let (_, voice) = voice_of(&stereo(&mono), sample_rate, 2);
                let what = format!("{frequency} Hz at {sample_rate}");
                for (name, values, tolerance) in
                    [("centre", &voice.centre, 3usize), ("fast", &voice.fast, 20)]
                {
                    let (point, value) = peak_point(values);
                    // A tone between two bins reads up to 1.42 dB low (Hann); the short FFT's bins are wide.
                    assert!(
                        point.abs_diff(voice_point(frequency)) <= tolerance,
                        "{what} {name}: point {point}"
                    );
                    assert!(
                        value > 0.5 * 0.84 && value < 0.5 * 1.01,
                        "{what} {name}: {value}"
                    );
                }
                // Far from the tone the long spectrum is empty.
                let far = voice_point(frequency * 2.5).min(VOICE_BINS - 1);
                assert!(voice.centre[far] < 1e-3, "{what}: {}", voice.centre[far]);
            }
        }
    }

    #[test]
    fn a_tone_in_one_channel_or_out_of_phase_is_not_in_the_centre() {
        let rate = 48_000;
        let tone = sine(440.0, rate, 2 * LONG_WINDOW, 0.5);
        let silence = vec![0.0; tone.len()];
        let inverted: Vec<f32> = tone.iter().map(|sample| -sample).collect();
        for (what, pcm) in [
            ("left only", interleave(&tone, &silence)),
            ("right only", interleave(&silence, &tone)),
            ("out of phase", interleave(&tone, &inverted)),
        ] {
            let (_, voice) = voice_of(&pcm, rate, 2);
            assert!(peak_point(&voice.centre).1 < 1e-3, "{what}");
            assert!(peak_point(&voice.fast).1 < 1e-3, "{what}");
        }
        // A centre tone under a louder left-only tone: the centre keeps the first and drops the second.
        let side = sine(1500.0, rate, 2 * LONG_WINDOW, 0.8);
        let left: Vec<f32> = tone.iter().zip(&side).map(|(a, b)| a + b).collect();
        let (_, voice) = voice_of(&interleave(&left, &tone), rate, 2);
        let around = |hz: f32| {
            let point = voice_point(hz);
            voice.centre[point - 1..=point + 1]
                .iter()
                .fold(0.0f32, |a, &b| a.max(b))
        };
        assert!(around(440.0) > 0.4, "{}", around(440.0));
        assert!(around(1500.0) < 0.01, "{}", around(1500.0));
        // A mono source is all centre.
        let (_, voice) = voice_of(&tone, rate, 1);
        assert!(peak_point(&voice.centre).1 > 0.42);
        // Silence.
        let (_, voice) = voice_of(&vec![0.0; 4 * LONG_WINDOW], rate, 2);
        assert_eq!(voice, VoiceSpectrum::ZERO);
    }

    #[test]
    fn the_voice_spectrum_does_not_change_the_bands_and_stops_at_the_nyquist_frequency() {
        for sample_rate in [8_000u32, 22_050, 44_100, 96_000, 384_000] {
            let left = sine(300.0, sample_rate, 3 * LONG_WINDOW, 0.4);
            let right = sine(700.0, sample_rate, 3 * LONG_WINDOW, 0.3);
            let pcm = interleave(&left, &right);
            let mut plain = BandAnalyzer::new();
            plain.push_interleaved(&pcm, sample_rate, 2);
            plain.advance(Duration::from_secs(10));
            let (bands, voice) = voice_of(&pcm, sample_rate, 2);
            assert_eq!(Some(bands), plain.stereo_bands(), "{sample_rate}");
            let nyquist = sample_rate as f32 / 2.0;
            for (k, (&centre, &fast)) in voice.centre.iter().zip(&voice.fast).enumerate() {
                assert!(centre.is_finite() && fast.is_finite());
                if voice_bin_hz(k) > nyquist {
                    assert_eq!((centre, fast), (0.0, 0.0), "{sample_rate}: point {k}");
                }
            }
        }
        // Not available before a full short window, like the bands.
        let mut analyzer = BandAnalyzer::new();
        analyzer.push_interleaved(&vec![0.1; 2 * (WINDOW - 1)], 48_000, 2);
        analyzer.advance(Duration::from_secs(1));
        let mut voice = VoiceSpectrum::ZERO;
        assert!(analyzer.stereo_bands_with_voice(&mut voice).is_none());
    }
}
