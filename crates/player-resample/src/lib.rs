//! The one sample-rate converter of both platforms (user decision: always rubato FFT, no option; ADR 0065).
//!
//! [`Converter`] turns interleaved `f32` frames at one rate into the same channels at another with rubato's
//! synchronous FFT resampler, with the parameters Windows has always used:
//!
//! - a 2048-frame fixed input chunk with one FFT sub-chunk and a Blackman-Harris² window (flat to ~21 kHz, aliasing
//!   below -130 dB);
//! - the algorithmic delay is trimmed (after construction and after [`Converter::reset`]), so positions and lyrics stay
//!   aligned with the file;
//! - at the end ([`Converter::finish`]) the last partial chunk is padded with silence (`partial_len`) and the resampler
//!   is drained until exactly `round(frames_in × target / source)` frames came out;
//! - equal rates are a bypass: the frames come out unchanged, in blocks of [`BYPASS_CHUNK_FRAMES`].
//!
//! Windows wraps it around Rodio sources (`player-audio-windows` `resample.rs`); Android runs it at the Media3 output
//! stage through [`pcm::PcmConverter`] (byte buffers of Android PCM in, native-order `f32` out). Construction allocates;
//! [`Converter::write`], [`Converter::pending`] and [`Converter::drain`] never do.

pub mod pcm;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler, WindowFunction};

pub use rubato::ResamplerConstructionError as ConstructionError;

/// Fixed input chunk of the FFT resampler in frames.
pub const FFT_CHUNK_FRAMES: usize = 2048;
/// One FFT per chunk; more sub-chunks shorten the filter and roll off the top octave (rubato's `Fft::new` default
/// loses ~15 dB at 20 kHz for 192→48 kHz).
pub const FFT_SUB_CHUNKS: usize = 1;
/// Frames copied per block while the rates are equal.
pub const BYPASS_CHUNK_FRAMES: usize = 1024;

/// True when a source at `source_rate` needs conversion for `target_rate`.
pub fn needs_conversion(source_rate: u32, target_rate: u32) -> bool {
    source_rate != target_rate
}

/// `None` when `source_rate` already equals `target_rate`.
fn build_resampler(
    source_rate: u32,
    target_rate: u32,
    channels: usize,
) -> Result<Option<Fft<f32>>, ConstructionError> {
    if source_rate == target_rate {
        return Ok(None);
    }
    Fft::<f32>::new_custom(
        source_rate as usize,
        target_rate as usize,
        FFT_CHUNK_FRAMES,
        FFT_SUB_CHUNKS,
        channels,
        WindowFunction::BlackmanHarris2,
        FixedSync::Input,
    )
    .map(Some)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Running,
    /// The input ended; `fed_partial` is set once the final partial chunk has been processed and only silence is fed
    /// to drain the delay.
    Flushing {
        fed_partial: bool,
    },
    Finished,
}

/// A streaming converter from `source_rate` to `target_rate` for a fixed channel count. See the crate docs.
///
/// Use: [`write`](Self::write) frames while [`pending`](Self::pending) is empty and consume what comes out; at the end
/// call [`finish`](Self::finish), then [`drain`](Self::drain) whenever `pending` is empty until it returns `false`.
pub struct Converter {
    source_rate: u32,
    target_rate: u32,
    channels: usize,
    /// `None` while the rates are equal (bypass).
    resampler: Option<Fft<f32>>,
    input: Vec<f32>,
    input_frames: usize,
    output: Vec<f32>,
    out_pos: usize,
    out_end: usize,
    /// Output frames still to discard for the resampler delay.
    skip_frames: usize,
    /// Input frames written since construction or [`reset`](Self::reset).
    frames_in: u64,
    /// Output frames kept (after delay trimming) since construction or [`reset`](Self::reset).
    frames_out: u64,
    stage: Stage,
}

impl std::fmt::Debug for Converter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Converter")
            .field("source_rate", &self.source_rate)
            .field("target_rate", &self.target_rate)
            .field("channels", &self.channels)
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl Converter {
    /// A converter for `channels` (at least 1) from `source_rate` to `target_rate`. Allocates the FFT plans and the
    /// buffers: call it off any real-time thread.
    pub fn new(
        source_rate: u32,
        target_rate: u32,
        channels: usize,
    ) -> Result<Self, ConstructionError> {
        let channels = channels.max(1);
        let resampler = build_resampler(source_rate, target_rate, channels)?;
        let (input_frames, output_frames) = match resampler.as_ref() {
            Some(resampler) => (resampler.input_frames_max(), resampler.output_frames_max()),
            None => (BYPASS_CHUNK_FRAMES, BYPASS_CHUNK_FRAMES),
        };
        let mut converter = Self {
            source_rate,
            target_rate,
            channels,
            resampler,
            input: vec![0.0; input_frames * channels],
            input_frames: 0,
            output: vec![0.0; output_frames * channels],
            out_pos: 0,
            out_end: 0,
            skip_frames: 0,
            frames_in: 0,
            frames_out: 0,
            stage: Stage::Running,
        };
        converter.reset();
        Ok(converter)
    }

    pub fn source_rate(&self) -> u32 {
        self.source_rate
    }

    pub fn target_rate(&self) -> u32 {
        self.target_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The rates are equal: frames pass unchanged.
    pub fn is_bypass(&self) -> bool {
        self.resampler.is_none()
    }

    /// Algorithmic delay in output frames (trimmed from the output; 0 for a bypass).
    pub fn output_delay(&self) -> usize {
        self.resampler
            .as_ref()
            .map_or(0, |resampler| resampler.output_delay())
    }

    /// Input frames buffered in the current chunk, not yet converted.
    pub fn buffered_frames(&self) -> usize {
        self.input_frames
    }

    /// Forget the history and start a new stream (a seek, a flush): the delay is trimmed again.
    pub fn reset(&mut self) {
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        self.skip_frames = self.output_delay();
        self.input_frames = 0;
        self.out_pos = 0;
        self.out_end = 0;
        self.frames_in = 0;
        self.frames_out = 0;
        self.stage = Stage::Running;
    }

    fn chunk_frames(&self) -> usize {
        self.resampler
            .as_ref()
            .map_or(BYPASS_CHUNK_FRAMES, |resampler| {
                resampler.input_frames_next()
            })
    }

    /// The output frames the input written so far must give, rounded to nearest.
    pub fn expected_output_frames(&self) -> u64 {
        if self.resampler.is_none() {
            return self.frames_in;
        }
        let target = u64::from(self.target_rate);
        let source = u64::from(self.source_rate);
        (self.frames_in * target + source / 2) / source
    }

    /// The converted samples not consumed yet (interleaved).
    pub fn pending(&self) -> &[f32] {
        &self.output[self.out_pos..self.out_end]
    }

    /// Mark `samples` of [`pending`](Self::pending) as consumed.
    pub fn consume(&mut self, samples: usize) {
        self.out_pos = (self.out_pos + samples).min(self.out_end);
    }

    /// The next pending sample, if any.
    #[inline]
    pub fn next_sample(&mut self) -> Option<f32> {
        if self.out_pos < self.out_end {
            let sample = self.output[self.out_pos];
            self.out_pos += 1;
            Some(sample)
        } else {
            None
        }
    }

    /// Frames [`write`](Self::write) takes now before the chunk converts (0 while output is pending or after
    /// [`finish`](Self::finish)).
    pub fn room(&self) -> usize {
        if self.stage != Stage::Running || self.out_pos < self.out_end {
            return 0;
        }
        self.chunk_frames() - self.input_frames
    }

    /// Copy whole interleaved frames of `input` in; returns the frames taken. A chunk that fills is converted at once;
    /// writing stops as soon as there is output to consume ([`pending`](Self::pending)), and nothing is taken while
    /// output is pending or after [`finish`](Self::finish).
    pub fn write(&mut self, input: &[f32]) -> usize {
        let channels = self.channels;
        let frames = input.len() / channels;
        let mut taken = 0;
        while taken < frames && self.stage == Stage::Running && self.out_pos >= self.out_end {
            let need = self.chunk_frames();
            let count = (need - self.input_frames).min(frames - taken);
            let base = self.input_frames * channels;
            self.input[base..base + count * channels]
                .copy_from_slice(&input[taken * channels..(taken + count) * channels]);
            self.input_frames += count;
            self.frames_in += count as u64;
            taken += count;
            if self.input_frames == need {
                self.process(None);
            }
        }
        taken
    }

    /// No more input: the buffered partial chunk and the delay tail come out through [`drain`](Self::drain).
    pub fn finish(&mut self) {
        if self.stage == Stage::Running {
            self.stage = Stage::Flushing { fed_partial: false };
        }
    }

    /// The input ended ([`finish`](Self::finish)) and every output frame was produced.
    pub fn is_finished(&self) -> bool {
        self.stage == Stage::Finished
    }

    /// After [`finish`](Self::finish), with nothing pending: produce the next block of the tail. Returns `false` once
    /// every frame is out (and before `finish`, when there is nothing to produce).
    pub fn drain(&mut self) -> bool {
        loop {
            if self.out_pos < self.out_end {
                return true;
            }
            match self.stage {
                Stage::Finished | Stage::Running => return false,
                Stage::Flushing { fed_partial } => {
                    if fed_partial && self.frames_out >= self.expected_output_frames() {
                        self.stage = Stage::Finished;
                        return false;
                    }
                    let partial = if fed_partial { 0 } else { self.input_frames };
                    self.stage = Stage::Flushing { fed_partial: true };
                    if self.process(Some(partial)) == 0 && fed_partial {
                        // The resampler made no progress; never spin forever.
                        self.frames_out = self.expected_output_frames();
                    }
                }
            }
        }
    }

    /// Convert the buffered chunk. `partial` is the number of valid frames when the chunk is the (silence-padded) end
    /// of the stream. Returns the raw number of frames the resampler produced.
    fn process(&mut self, partial: Option<usize>) -> usize {
        let channels = self.channels;
        let flushing = matches!(self.stage, Stage::Flushing { .. });
        let expected = self.expected_output_frames();
        let produced = match self.resampler.as_mut() {
            Some(resampler) => {
                let need = resampler.input_frames_next();
                if let Some(valid) = partial {
                    self.input[valid * channels..need * channels].fill(0.0);
                }
                let capacity = resampler.output_frames_max();
                let indexing = partial.map(|valid| Indexing {
                    input_offset: 0,
                    output_offset: 0,
                    partial_len: Some(valid),
                    active_channels_mask: None,
                });
                let input = InterleavedSlice::new(&self.input[..need * channels], channels, need);
                let output = InterleavedSlice::new_mut(
                    &mut self.output[..capacity * channels],
                    channels,
                    capacity,
                );
                match (input, output) {
                    (Ok(input), Ok(mut output)) => resampler
                        .process_into_buffer(&input, &mut output, indexing.as_ref())
                        .map_or(0, |(_, frames)| frames),
                    _ => 0,
                }
            }
            None => {
                let frames = partial.unwrap_or(self.input_frames);
                self.output[..frames * channels].copy_from_slice(&self.input[..frames * channels]);
                frames
            }
        };
        self.input_frames = 0;
        let skipped = produced.min(self.skip_frames);
        self.skip_frames -= skipped;
        let mut kept = produced - skipped;
        if flushing {
            let remaining =
                usize::try_from(expected.saturating_sub(self.frames_out)).unwrap_or(usize::MAX);
            kept = kept.min(remaining);
        }
        self.frames_out += kept as u64;
        self.out_pos = skipped * channels;
        self.out_end = (skipped + kept) * channels;
        produced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn stereo_tone(sample_rate: u32, frequency: f64, seconds: f64, amplitude: f64) -> Vec<f32> {
        let frames = (f64::from(sample_rate) * seconds).round() as usize;
        (0..frames)
            .flat_map(|frame| {
                let value = (amplitude
                    * (2.0 * PI * frequency * frame as f64 / f64::from(sample_rate)).sin())
                    as f32;
                [value, value]
            })
            .collect()
    }

    /// Feed `input` in pieces of `piece` frames and collect everything, the way a sink would.
    fn convert(converter: &mut Converter, input: &[f32], piece: usize) -> Vec<f32> {
        let channels = converter.channels();
        let mut out = Vec::new();
        let mut at = 0;
        while at < input.len() {
            let end = (at + piece * channels).min(input.len());
            let mut slice = &input[at..end];
            while !slice.is_empty() {
                let taken = converter.write(slice);
                slice = &slice[taken * channels..];
                out.extend_from_slice(converter.pending());
                let pending = converter.pending().len();
                converter.consume(pending);
            }
            at = end;
        }
        converter.finish();
        while converter.drain() {
            out.extend_from_slice(converter.pending());
            let pending = converter.pending().len();
            converter.consume(pending);
        }
        out
    }

    #[test]
    fn the_output_length_is_the_rounded_rate_ratio_whatever_the_piece_size() {
        for (from, to) in [(44_100, 96_000), (192_000, 96_000), (96_000, 44_100)] {
            let input = stereo_tone(from, 1_000.0, 0.7, 0.5);
            let frames = input.len() as u64 / 2;
            let expected = (frames * u64::from(to) + u64::from(from) / 2) / u64::from(from);
            let reference = convert(&mut Converter::new(from, to, 2).unwrap(), &input, 4_096);
            assert_eq!(reference.len() as u64 / 2, expected, "{from}->{to}");
            for piece in [1, 7, 480, 2_048, 10_000] {
                let output = convert(&mut Converter::new(from, to, 2).unwrap(), &input, piece);
                assert_eq!(output, reference, "{from}->{to} in pieces of {piece}");
            }
        }
    }

    #[test]
    fn equal_rates_pass_unchanged() {
        let input = stereo_tone(48_000, 1_000.0, 0.1, 0.5);
        let mut converter = Converter::new(48_000, 48_000, 2).unwrap();
        assert!(converter.is_bypass());
        assert_eq!(converter.output_delay(), 0);
        assert_eq!(convert(&mut converter, &input, 333), input);
    }

    #[test]
    fn reset_starts_a_new_stream() {
        let input = stereo_tone(44_100, 1_000.0, 0.3, 0.5);
        let mut converter = Converter::new(44_100, 48_000, 2).unwrap();
        let first = convert(&mut converter, &input, 1_000);
        converter.reset();
        assert!(!converter.is_finished());
        assert_eq!(convert(&mut converter, &input, 1_000), first);
    }

    #[test]
    fn nothing_is_taken_while_output_is_pending_or_after_finish() {
        let input = stereo_tone(44_100, 1_000.0, 0.2, 0.5);
        let mut converter = Converter::new(44_100, 96_000, 2).unwrap();
        let mut taken = 0;
        while converter.pending().is_empty() {
            taken += converter.write(&input[taken * 2..]);
        }
        assert_eq!(converter.write(&input[taken * 2..]), 0);
        let pending = converter.pending().len();
        converter.consume(pending);
        converter.finish();
        assert_eq!(converter.write(&input[taken * 2..]), 0);
    }
}
