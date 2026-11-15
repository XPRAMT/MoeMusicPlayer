//! [`Converter`] over byte buffers of Android PCM (ADR 0065): the Media3 output stage hands the sink's input bytes in
//! and gets native-order `f32` bytes at the target rate back. Pure, so it runs on every host.

use crate::{ConstructionError, Converter};

/// The PCM encodings the output stage converts (`AudioFormat.ENCODING_PCM_*`). Integers are little-endian (Android's
/// order), float is native order (Media3's float PCM).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding {
    S16,
    S24Packed,
    S32,
    F32,
}

impl Encoding {
    /// From `AudioFormat.ENCODING_PCM_16BIT` (2), `ENCODING_PCM_FLOAT` (4), `ENCODING_PCM_24BIT_PACKED` (21),
    /// `ENCODING_PCM_32BIT` (22).
    pub fn from_android(code: i32) -> Option<Self> {
        match code {
            2 => Some(Self::S16),
            4 => Some(Self::F32),
            21 => Some(Self::S24Packed),
            22 => Some(Self::S32),
            _ => None,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24Packed => 3,
            Self::S32 | Self::F32 => 4,
        }
    }

    /// One sample as `f32`, the integers divided by 2^(bits-1) like the decoders do.
    fn decode(self, bytes: &[u8]) -> f32 {
        match self {
            Self::S16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
            Self::S24Packed => {
                let value = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
                value as f32 / 8_388_608.0
            }
            Self::S32 => {
                (f64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    / 2_147_483_648.0) as f32
            }
            Self::F32 => f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        }
    }
}

/// Bytes of one output sample (native-order `f32`).
pub const OUTPUT_SAMPLE_BYTES: usize = 4;

/// A [`Converter`] fed with PCM bytes. See the module docs.
#[derive(Debug)]
pub struct PcmConverter {
    converter: Converter,
    encoding: Encoding,
    frame_bytes: usize,
    /// Decoded input frames for one [`Converter::write`].
    decoded: Vec<f32>,
}

impl PcmConverter {
    pub fn new(
        encoding: Encoding,
        source_rate: u32,
        target_rate: u32,
        channels: usize,
    ) -> Result<Self, ConstructionError> {
        let converter = Converter::new(source_rate, target_rate, channels)?;
        let channels = converter.channels();
        Ok(Self {
            decoded: vec![0.0; crate::FFT_CHUNK_FRAMES.max(crate::BYPASS_CHUNK_FRAMES) * channels],
            frame_bytes: encoding.bytes() * channels,
            converter,
            encoding,
        })
    }

    pub fn converter(&self) -> &Converter {
        &self.converter
    }

    pub fn frame_bytes(&self) -> usize {
        self.frame_bytes
    }

    /// Copy pending output into `output` from `*produced` on; returns whether everything pending fit.
    fn emit(&mut self, output: &mut [u8], produced: &mut usize) -> bool {
        let room = (output.len() - *produced) / OUTPUT_SAMPLE_BYTES;
        let pending = self.converter.pending();
        let count = pending.len().min(room);
        for (slot, sample) in output[*produced..*produced + count * OUTPUT_SAMPLE_BYTES]
            .chunks_exact_mut(OUTPUT_SAMPLE_BYTES)
            .zip(pending)
        {
            slot.copy_from_slice(&sample.to_ne_bytes());
        }
        self.converter.consume(count);
        *produced += count * OUTPUT_SAMPLE_BYTES;
        self.converter.pending().is_empty()
    }

    /// Convert as much of `input` (whole frames) as `output` has room for. Returns (input bytes consumed, output bytes
    /// produced). Output still pending when `output` is full is kept for the next call, which hands it out first.
    pub fn process(&mut self, input: &[u8], output: &mut [u8]) -> (usize, usize) {
        let channels = self.converter.channels();
        let sample_bytes = self.encoding.bytes();
        let mut consumed = 0;
        let mut produced = 0;
        loop {
            if !self.emit(output, &mut produced) {
                break;
            }
            let available = (input.len() - consumed) / self.frame_bytes;
            let frames = available.min(self.converter.room());
            if frames == 0 {
                break;
            }
            for (slot, bytes) in self.decoded[..frames * channels].iter_mut().zip(
                input[consumed..consumed + frames * self.frame_bytes].chunks_exact(sample_bytes),
            ) {
                *slot = self.encoding.decode(bytes);
            }
            let taken = self.converter.write(&self.decoded[..frames * channels]);
            consumed += taken * self.frame_bytes;
            if taken == 0 {
                break;
            }
        }
        (consumed, produced)
    }

    /// No more input: [`drain`](Self::drain) hands out the rest.
    pub fn end(&mut self) {
        self.converter.finish();
    }

    /// After [`end`](Self::end): the pending output and the tail into `output`; returns the bytes produced (0 with
    /// [`is_finished`](Self::is_finished) once everything is out).
    pub fn drain(&mut self, output: &mut [u8]) -> usize {
        let mut produced = 0;
        while self.emit(output, &mut produced) && self.converter.drain() {}
        produced
    }

    /// Everything after [`end`](Self::end) was handed out.
    pub fn is_finished(&self) -> bool {
        self.converter.is_finished() && self.converter.pending().is_empty()
    }

    /// Output not handed out yet, or input buffered in the current chunk.
    pub fn has_pending(&self) -> bool {
        !self.converter.pending().is_empty() || self.converter.buffered_frames() > 0
    }

    /// A new stream (flush, seek).
    pub fn reset(&mut self) {
        self.converter.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn tone_i16(rate: u32, frames: usize) -> Vec<i16> {
        (0..frames)
            .flat_map(|frame| {
                let value =
                    (0.5 * (2.0 * PI * 1_000.0 * frame as f64 / f64::from(rate)).sin() * 32_767.0)
                        .round() as i16;
                [value, -value]
            })
            .collect()
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    }

    /// Run `input` through a [`PcmConverter`] with small buffers on both sides, like Media3 would.
    fn run(
        converter: &mut PcmConverter,
        input: &[u8],
        in_piece: usize,
        out_room: usize,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buffer = vec![0u8; out_room];
        let mut at = 0;
        while at < input.len() {
            let end = (at + in_piece).min(input.len());
            let (consumed, produced) = converter.process(&input[at..end], &mut buffer);
            out.extend_from_slice(&buffer[..produced]);
            at += consumed;
            if consumed == 0 && produced == 0 {
                break;
            }
        }
        converter.end();
        loop {
            let produced = converter.drain(&mut buffer);
            out.extend_from_slice(&buffer[..produced]);
            if converter.is_finished() {
                break;
            }
        }
        out
    }

    #[test]
    fn bytes_in_give_exactly_what_the_float_converter_gives() {
        let samples = tone_i16(44_100, 30_000);
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let floats_in: Vec<f32> = samples.iter().map(|&s| f32::from(s) / 32_768.0).collect();
        let mut reference = Converter::new(44_100, 96_000, 2).unwrap();
        let mut expected = Vec::new();
        let mut at = 0;
        while at < floats_in.len() {
            at += reference.write(&floats_in[at..]) * 2;
            expected.extend_from_slice(reference.pending());
            let n = reference.pending().len();
            reference.consume(n);
        }
        reference.finish();
        while reference.drain() {
            expected.extend_from_slice(reference.pending());
            let n = reference.pending().len();
            reference.consume(n);
        }
        for (in_piece, out_room) in [(4, 8), (4_000, 1_000), (100_000, 64_000), (6, 1_000_000)] {
            let mut converter = PcmConverter::new(Encoding::S16, 44_100, 96_000, 2).unwrap();
            let out = floats(&run(&mut converter, &bytes, in_piece, out_room));
            assert_eq!(out, expected, "pieces {in_piece}/{out_room}");
        }
    }

    #[test]
    fn every_encoding_decodes_to_the_decoder_scale() {
        assert_eq!(Encoding::S16.decode(&(-16_384i16).to_le_bytes()), -0.5);
        let s24 = 4_194_304i32.to_le_bytes();
        assert_eq!(Encoding::S24Packed.decode(&s24[..3]), 0.5);
        let neg24 = (-8_388_608i32).to_le_bytes();
        assert_eq!(Encoding::S24Packed.decode(&neg24[..3]), -1.0);
        assert_eq!(Encoding::S32.decode(&(i32::MIN).to_le_bytes()), -1.0);
        assert_eq!(Encoding::F32.decode(&0.25f32.to_ne_bytes()), 0.25);
        assert_eq!(Encoding::from_android(21), Some(Encoding::S24Packed));
        assert_eq!(Encoding::from_android(3), None);
    }

    #[test]
    fn a_partial_trailing_frame_is_left_for_the_next_call() {
        let mut converter = PcmConverter::new(Encoding::S16, 48_000, 48_000, 2).unwrap();
        let mut out = vec![0u8; 64];
        // 1.5 frames: one frame taken, the half frame stays with the caller.
        let (consumed, _) = converter.process(&[1, 0, 2, 0, 3, 0], &mut out);
        assert_eq!(consumed, 4);
    }

    #[test]
    fn equal_rates_pass_the_samples_through_as_floats() {
        let samples = tone_i16(48_000, 5_000);
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut converter = PcmConverter::new(Encoding::S16, 48_000, 48_000, 2).unwrap();
        let out = floats(&run(&mut converter, &bytes, 777, 333 * 4));
        let expected: Vec<f32> = samples.iter().map(|&s| f32::from(s) / 32_768.0).collect();
        assert_eq!(out, expected);
    }
}
