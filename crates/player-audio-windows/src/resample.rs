//! In-app sample-rate conversion of a Rodio source to the output's rate.
//!
//! [`Resampled`] wraps a decoded Rodio source and converts it to the output stream's rate with the shared converter
//! (`player-resample`, the one Android runs at its output stage too; ADR 0063: rubato FFT, 2048-frame chunks, one
//! sub-chunk, Blackman-Harris², delay trimmed, tail flushed to the exact length), so Rodio's mixer sees matching rates
//! and never applies its own linear/drop converter.
//!
//! - The converter's delay is trimmed after construction, after a seek and after a mid-stream rate change, so track
//!   positions and lyrics stay aligned with the file.
//! - The output channel count is fixed for the lifetime of the wrapper; a mid-stream channel change is remapped (extra
//!   channels dropped, missing ones copied from the last channel). A mid-stream rate change flushes the old segment and
//!   rebuilds the converter; that rebuild is the only allocation that can happen while the audio callback pulls
//!   samples.

use std::sync::Arc;
use std::time::Duration;

use player_resample::Converter;
use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};

pub(crate) use player_resample::ConstructionError as ResamplerConstructionError;

/// Frames wider than this are truncated (Rodio decoders never produce them).
const MAX_FRAME_CHANNELS: usize = 32;

/// True when a source at `source_rate` needs conversion for `output_rate`.
pub(crate) fn needs_resampling(source_rate: SampleRate, output_rate: SampleRate) -> bool {
    player_resample::needs_conversion(source_rate.get(), output_rate.get())
}

/// A source the resampler could not be built for, returned unchanged.
pub(crate) struct Rejected<S> {
    pub(crate) source: S,
    pub(crate) error: ResamplerConstructionError,
}

impl<S> std::fmt::Debug for Rejected<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Rejected")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// A Rodio source resampled to a fixed output rate. See the module docs.
pub(crate) struct Resampled<S> {
    inner: S,
    target_rate: u32,
    /// Output channel count; constant for the lifetime of the wrapper.
    channels: usize,
    segment_channels: usize,
    /// Samples left in the inner source's current span, if it reports spans.
    span_left: Option<usize>,
    /// The converter of the current segment (a bypass while it already matches `target_rate`).
    converter: Converter,
    /// The inner source ended or changed its rate: the converter is draining its tail.
    flushing: bool,
    finished: bool,
    pending_rate: Option<u32>,
}

impl<S: Source> Resampled<S> {
    /// Wrap `inner` so it plays at `target_rate`. Construction allocates the FFT plans and buffers; call it off the
    /// audio callback. On failure the untouched source is handed back so the caller can still play it.
    pub(crate) fn new(inner: S, target_rate: SampleRate) -> Result<Self, Box<Rejected<S>>> {
        let channels = usize::from(inner.channels().get()).clamp(1, MAX_FRAME_CHANNELS);
        let segment_rate = inner.sample_rate().get();
        let converter = match Converter::new(segment_rate, target_rate.get(), channels) {
            Ok(converter) => converter,
            Err(error) => {
                return Err(Box::new(Rejected {
                    source: inner,
                    error,
                }))
            }
        };
        let span_left = inner.current_span_len();
        Ok(Self {
            inner,
            target_rate: target_rate.get(),
            channels,
            segment_channels: channels,
            span_left,
            converter,
            flushing: false,
            finished: false,
            pending_rate: None,
        })
    }

    /// The wrapped source, for owners that need to look at it between samples.
    #[cfg(test)]
    pub(crate) fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    /// Algorithmic delay of the current segment in output frames (trimmed).
    #[cfg(test)]
    pub(crate) fn output_delay_frames(&self) -> usize {
        self.converter.output_delay()
    }

    fn configure_segment(&mut self, rate: u32) -> Result<(), ResamplerConstructionError> {
        self.converter = Converter::new(rate, self.target_rate, self.channels)?;
        self.flushing = false;
        self.finished = false;
        Ok(())
    }

    /// Feed the converter frame by frame until it has output. Returns `false` when the segment ended first (end of
    /// stream or a sample-rate change at a span boundary).
    fn read_input(&mut self) -> bool {
        let channels = self.channels;
        let mut frame = [0.0 as Sample; MAX_FRAME_CHANNELS];
        let mut mapped = [0.0 as Sample; MAX_FRAME_CHANNELS];
        while self.converter.pending().is_empty() {
            if self.span_left == Some(0) {
                self.span_left = self.inner.current_span_len();
                self.segment_channels = usize::from(self.inner.channels().get()).max(1);
                let rate = self.inner.sample_rate().get();
                if rate != self.converter.source_rate() {
                    self.pending_rate = Some(rate);
                    return false;
                }
            }
            let source_channels = self.segment_channels;
            for channel in 0..source_channels {
                // A trailing partial frame is dropped.
                let Some(sample) = self.inner.next() else {
                    return false;
                };
                if let Some(slot) = frame.get_mut(channel) {
                    *slot = sample;
                }
            }
            if let Some(left) = self.span_left.as_mut() {
                *left = left.saturating_sub(source_channels);
            }
            let last = source_channels.min(MAX_FRAME_CHANNELS) - 1;
            for (channel, slot) in mapped[..channels].iter_mut().enumerate() {
                *slot = frame[channel.min(last)];
            }
            self.converter.write(&mapped[..channels]);
        }
        true
    }

    /// Produce the next block of output. Returns `false` at the end.
    fn refill(&mut self) -> bool {
        loop {
            if self.finished {
                return false;
            }
            if !self.flushing {
                if self.read_input() {
                    return true;
                }
                self.converter.finish();
                self.flushing = true;
            }
            if self.converter.drain() {
                return true;
            }
            match self.pending_rate.take() {
                Some(rate) => {
                    if self.configure_segment(rate).is_err() {
                        self.finished = true;
                        return false;
                    }
                }
                None => {
                    self.finished = true;
                    return false;
                }
            }
        }
    }
}

impl<S: Source> Iterator for Resampled<S> {
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Sample> {
        if let Some(sample) = self.converter.next_sample() {
            return Some(sample);
        }
        if !self.refill() {
            return None;
        }
        self.converter.next_sample()
    }
}

impl<S: Source> Source for Resampled<S> {
    fn current_span_len(&self) -> Option<usize> {
        // Channels and rate never change on the output side.
        None
    }

    fn channels(&self) -> ChannelCount {
        ChannelCount::new(self.channels as u16).expect("at least one channel")
    }

    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(self.target_rate).expect("non-zero output rate")
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(position)?;
        self.pending_rate = None;
        self.span_left = self.inner.current_span_len();
        self.segment_channels = usize::from(self.inner.channels().get()).max(1);
        let rate = self.inner.sample_rate().get();
        if rate == self.converter.source_rate() {
            self.converter.reset();
            self.flushing = false;
            self.finished = false;
            Ok(())
        } else {
            self.configure_segment(rate).map_err(|error| {
                self.finished = true;
                SeekError::Other(Arc::new(error))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::f64::consts::PI;

    fn rate(value: u32) -> SampleRate {
        SampleRate::new(value).unwrap()
    }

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

    fn buffer(sample_rate: u32, samples: Vec<f32>) -> SamplesBuffer {
        SamplesBuffer::new(ChannelCount::new(2).unwrap(), rate(sample_rate), samples)
    }

    fn left(samples: &[f32]) -> Vec<f64> {
        samples
            .iter()
            .step_by(2)
            .map(|sample| f64::from(*sample))
            .collect()
    }

    /// RMS of the middle half, which excludes start/end filter transients.
    fn middle_rms(signal: &[f64]) -> f64 {
        let middle = &signal[signal.len() / 4..signal.len() * 3 / 4];
        (middle.iter().map(|value| value * value).sum::<f64>() / middle.len() as f64).sqrt()
    }

    fn db(ratio: f64) -> f64 {
        20.0 * ratio.max(1e-20).log10()
    }

    #[test]
    fn output_length_matches_the_rate_ratio() {
        for (from, to) in [
            (44_100, 96_000),
            (48_000, 96_000),
            (192_000, 96_000),
            (44_100, 48_000),
            (96_000, 44_100),
        ] {
            let input = stereo_tone(from, 1_000.0, 1.25, 0.5);
            let input_frames = input.len() / 2;
            let resampled = Resampled::new(buffer(from, input), rate(to)).unwrap();
            assert_eq!(resampled.sample_rate().get(), to);
            assert_eq!(resampled.channels().get(), 2);
            let output: Vec<f32> = resampled.collect();
            let expected =
                (input_frames as u64 * u64::from(to) + u64::from(from) / 2) / u64::from(from);
            assert_eq!(output.len() % 2, 0);
            assert_eq!(output.len() as u64 / 2, expected, "{from} -> {to}");
        }
    }

    #[test]
    fn algorithmic_delay_is_trimmed() {
        let (from, to) = (44_100, 96_000);
        let mut input = vec![0.0f32; from as usize * 2];
        let impulse_frame = 22_050;
        input[impulse_frame * 2] = 1.0;
        input[impulse_frame * 2 + 1] = 1.0;
        let resampled = Resampled::new(buffer(from, input), rate(to)).unwrap();
        assert!(resampled.output_delay_frames() > 0);
        let output = left(&resampled.collect::<Vec<_>>());
        let peak = output
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0;
        let expected = impulse_frame * to as usize / from as usize;
        assert!(
            peak.abs_diff(expected) <= 1,
            "peak at {peak}, expected {expected}"
        );
    }

    #[test]
    fn passband_is_flat_through_20_khz() {
        for (from, to) in [(44_100, 96_000), (44_100, 48_000), (192_000, 96_000)] {
            for frequency in [1_000.0, 10_000.0, 20_000.0] {
                let resampled = Resampled::new(
                    buffer(from, stereo_tone(from, frequency, 1.0, 0.5)),
                    rate(to),
                )
                .unwrap();
                let rms = middle_rms(&left(&resampled.collect::<Vec<_>>()));
                let gain = db(rms / (0.5 / 2f64.sqrt()));
                assert!(
                    gain.abs() < 0.05,
                    "{from}->{to} {frequency} Hz gain {gain:.3} dB"
                );
            }
        }
    }

    #[test]
    fn tones_above_the_new_nyquist_are_rejected() {
        // 30 kHz would alias to 18 kHz at 48 kHz; 90 kHz to 6 kHz at 96 kHz.
        for (from, to, frequency) in [
            (192_000, 48_000, 30_000.0),
            (192_000, 96_000, 90_000.0),
            (96_000, 44_100, 30_000.0),
        ] {
            let resampled = Resampled::new(
                buffer(from, stereo_tone(from, frequency, 1.0, 0.5)),
                rate(to),
            )
            .unwrap();
            let rms = middle_rms(&left(&resampled.collect::<Vec<_>>()));
            let rejection = db(rms / (0.5 / 2f64.sqrt()));
            assert!(
                rejection < -100.0,
                "{from}->{to} {frequency} Hz: {rejection:.1} dB"
            );
        }
    }

    #[test]
    fn equal_rates_are_bypassed_sample_for_sample() {
        assert!(!needs_resampling(rate(96_000), rate(96_000)));
        assert!(needs_resampling(rate(44_100), rate(96_000)));
        let input = stereo_tone(96_000, 1_000.0, 0.3, 0.5);
        let resampled = Resampled::new(buffer(96_000, input.clone()), rate(96_000)).unwrap();
        assert_eq!(resampled.output_delay_frames(), 0);
        assert_eq!(resampled.collect::<Vec<_>>(), input);
    }

    #[test]
    fn seek_resets_the_resampler_and_lands_on_the_target() {
        let (from, to) = (44_100, 96_000);
        let input = stereo_tone(from, 1_000.0, 1.0, 0.5);
        let mut resampled = Resampled::new(buffer(from, input), rate(to)).unwrap();
        // Consume part of the stream so the resampler holds history.
        for _ in 0..30_000 {
            resampled.next().unwrap();
        }
        resampled.try_seek(Duration::from_millis(500)).unwrap();
        let output = left(&resampled.collect::<Vec<_>>());
        assert!(
            output.len().abs_diff(48_000) <= 1,
            "remaining {} frames",
            output.len()
        );
        // After the filter has settled the phase continues from 0.5 s.
        for (index, value) in output.iter().enumerate().skip(4_096).take(2_000) {
            let expected = 0.5 * (2.0 * PI * 1_000.0 * (0.5 + index as f64 / f64::from(to))).sin();
            assert!(
                (value - expected).abs() < 1e-3,
                "frame {index}: {value} vs {expected}"
            );
        }
    }

    #[test]
    fn tail_is_flushed_to_the_last_frame() {
        let (from, to) = (48_000, 96_000);
        let frames = 10_000;
        let mut input = vec![0.0f32; frames * 2];
        // Impulse 20 frames before the end must survive the final partial chunk.
        input[(frames - 20) * 2] = 1.0;
        let output = left(
            &Resampled::new(buffer(from, input), rate(to))
                .unwrap()
                .collect::<Vec<_>>(),
        );
        assert_eq!(output.len(), frames * 2);
        let peak = output
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap();
        assert!(
            peak.0.abs_diff((frames - 20) * 2) <= 1,
            "peak at {}",
            peak.0
        );
        assert!(*peak.1 > 0.5);
    }

    /// A source made of spans with their own channel count and rate, like a
    /// chained stream.
    struct Spans {
        spans: Vec<(u16, u32, Vec<f32>)>,
        index: usize,
        position: usize,
    }

    impl Iterator for Spans {
        type Item = Sample;

        fn next(&mut self) -> Option<Sample> {
            let span = self.spans.get(self.index)?;
            let sample = span.2[self.position];
            self.position += 1;
            if self.position == span.2.len() {
                self.index += 1;
                self.position = 0;
            }
            Some(sample)
        }
    }

    impl Source for Spans {
        fn current_span_len(&self) -> Option<usize> {
            Some(
                self.spans
                    .get(self.index)
                    .map_or(0, |span| span.2.len() - self.position),
            )
        }
        fn channels(&self) -> ChannelCount {
            let span = self.spans.get(self.index).or(self.spans.last()).unwrap();
            ChannelCount::new(span.0).unwrap()
        }
        fn sample_rate(&self) -> SampleRate {
            let span = self.spans.get(self.index).or(self.spans.last()).unwrap();
            rate(span.1)
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    #[test]
    fn mid_stream_rate_and_channel_changes_rebuild_the_resampler() {
        let first = stereo_tone(44_100, 1_000.0, 0.5, 0.5);
        let mono: Vec<f32> = stereo_tone(48_000, 1_000.0, 0.5, 0.5)
            .into_iter()
            .step_by(2)
            .collect();
        let source = Spans {
            spans: vec![(2, 44_100, first), (1, 48_000, mono)],
            index: 0,
            position: 0,
        };
        let output = Resampled::new(source, rate(96_000))
            .unwrap()
            .collect::<Vec<_>>();
        assert!(
            (output.len() / 2).abs_diff(96_000) <= 2,
            "{} frames",
            output.len() / 2
        );
        let (head, tail) = output.split_at(48_000 * 2);
        let expected = 0.5 / 2f64.sqrt();
        assert!(db(middle_rms(&left(head)) / expected).abs() < 0.05);
        assert!(db(middle_rms(&left(tail)) / expected).abs() < 0.05);
        // The mono segment is copied to both output channels.
        assert!(tail.chunks(2).all(|frame| frame[0] == frame[1]));
    }

    /// Deterministic test signal: two tones and LCG noise, interleaved over `channels`.
    fn reference_signal(sample_rate: u32, channels: usize, frames: usize) -> Vec<f32> {
        let mut state: u32 = 0x1234_5678;
        let mut out = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            let t = frame as f64 / f64::from(sample_rate);
            for channel in 0..channels {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (f64::from(state >> 8) / f64::from(1u32 << 24) - 0.5) * 0.2;
                let tone = 0.3 * (2.0 * PI * (440.0 + 110.0 * channel as f64) * t).sin()
                    + 0.2 * (2.0 * PI * 15_000.0 * t).sin();
                out.push((tone + noise) as f32);
            }
        }
        out
    }

    /// FNV-1a over the output's bit patterns: a sample-for-sample fingerprint.
    fn fingerprint(samples: &[f32]) -> u64 {
        samples.iter().fold(0xcbf2_9ce4_8422_2325, |hash, sample| {
            sample
                .to_bits()
                .to_le_bytes()
                .iter()
                .fold(hash, |hash, &byte| {
                    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
                })
        })
    }

    /// The output of the Windows resampler as it was before the shared crate (`player-resample`) took over the
    /// conversion: every case must stay identical sample for sample.
    #[test]
    fn output_is_identical_to_the_recorded_reference() {
        let mut actual = Vec::new();
        for (from, to, channels, frames) in [
            (44_100u32, 96_000u32, 2usize, 55_125usize),
            (48_000, 96_000, 2, 30_001),
            (192_000, 96_000, 2, 100_003),
            (44_100, 48_000, 2, 44_100),
            (96_000, 44_100, 2, 70_000),
            (176_400, 96_000, 6, 40_000),
            (32_000, 48_000, 1, 9_999),
            (96_000, 96_000, 2, 5_000),
        ] {
            let input = reference_signal(from, channels, frames);
            let source = SamplesBuffer::new(
                ChannelCount::new(channels as u16).unwrap(),
                rate(from),
                input,
            );
            let output: Vec<f32> = Resampled::new(source, rate(to)).unwrap().collect();
            actual.push((from, to, channels, output.len(), fingerprint(&output)));
        }
        // Seek after part of the stream was read.
        let input = reference_signal(44_100, 2, 44_100);
        let mut seeking = Resampled::new(buffer(44_100, input), rate(96_000)).unwrap();
        for _ in 0..30_001 {
            seeking.next().unwrap();
        }
        seeking.try_seek(Duration::from_millis(400)).unwrap();
        let output: Vec<f32> = seeking.collect();
        actual.push((44_100, 96_000, 2, output.len(), fingerprint(&output)));
        // A mid-stream rate and channel change.
        let first = reference_signal(44_100, 2, 22_050);
        let second = reference_signal(48_000, 1, 24_000);
        let source = Spans {
            spans: vec![(2, 44_100, first), (1, 48_000, second)],
            index: 0,
            position: 0,
        };
        let output: Vec<f32> = Resampled::new(source, rate(96_000)).unwrap().collect();
        actual.push((44_100, 96_000, 2, output.len(), fingerprint(&output)));
        assert_eq!(actual, REFERENCE);
    }

    const REFERENCE: &[(u32, u32, usize, usize, u64)] = &[
        (44_100, 96_000, 2, 240_000, 3_236_040_647_780_890_058),
        (48_000, 96_000, 2, 120_004, 2_679_165_446_700_796_036),
        (192_000, 96_000, 2, 100_004, 8_639_285_112_088_727_942),
        (44_100, 48_000, 2, 96_000, 11_050_400_904_385_958_585),
        (96_000, 44_100, 2, 64_312, 5_486_062_055_741_241_704),
        (176_400, 96_000, 6, 130_614, 12_772_498_337_892_472_160),
        (32_000, 48_000, 1, 14_999, 5_562_889_968_650_160_104),
        (96_000, 96_000, 2, 10_000, 15_775_629_238_582_705_645),
        (44_100, 96_000, 2, 115_200, 5_345_925_521_178_811_975),
        (44_100, 96_000, 2, 192_000, 15_284_889_064_898_933_663),
    ];
}
