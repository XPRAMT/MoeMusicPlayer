//! The few libopus calls this crate makes (the library is compiled from `vendor/` by `build.rs`), behind safe types.

use std::ffi::{c_char, c_int, CStr};
use std::ptr::NonNull;

#[repr(C)]
struct RawDecoder {
    _private: [u8; 0],
}

#[cfg(any(test, feature = "testing"))]
#[repr(C)]
struct RawEncoder {
    _private: [u8; 0],
}

const OPUS_OK: c_int = 0;
const OPUS_RESET_STATE: c_int = 4028;
#[cfg(any(test, feature = "testing"))]
const OPUS_APPLICATION_AUDIO: c_int = 2049;
#[cfg(any(test, feature = "testing"))]
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
#[cfg(any(test, feature = "testing"))]
const OPUS_GET_LOOKAHEAD_REQUEST: c_int = 4027;

extern "C" {
    fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut RawDecoder;
    fn opus_decoder_destroy(st: *mut RawDecoder);
    fn opus_decode_float(
        st: *mut RawDecoder,
        data: *const u8,
        len: i32,
        pcm: *mut f32,
        frame_size: c_int,
        decode_fec: c_int,
    ) -> c_int;
    fn opus_decoder_ctl(st: *mut RawDecoder, request: c_int, ...) -> c_int;
    fn opus_strerror(error: c_int) -> *const c_char;

    #[cfg(any(test, feature = "testing"))]
    fn opus_encoder_create(
        fs: i32,
        channels: c_int,
        application: c_int,
        error: *mut c_int,
    ) -> *mut RawEncoder;
    #[cfg(any(test, feature = "testing"))]
    fn opus_encoder_destroy(st: *mut RawEncoder);
    #[cfg(any(test, feature = "testing"))]
    fn opus_encode_float(
        st: *mut RawEncoder,
        pcm: *const f32,
        frame_size: c_int,
        data: *mut u8,
        max_data_bytes: i32,
    ) -> i32;
    #[cfg(any(test, feature = "testing"))]
    fn opus_encoder_ctl(st: *mut RawEncoder, request: c_int, ...) -> c_int;
}

/// libopus's message for an error code.
fn message(code: c_int) -> String {
    // SAFETY: opus_strerror returns a pointer to a static NUL-terminated string for every code.
    let text = unsafe { CStr::from_ptr(opus_strerror(code)) };
    format!("libopus: {}", text.to_string_lossy())
}

/// An Opus decoder (48 kHz, mono or stereo).
pub struct Decoder {
    raw: NonNull<RawDecoder>,
    channels: usize,
}

// SAFETY: the decoder state is plain memory owned by this value; libopus keeps no thread-local or global state for it.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new(rate: u32, channels: u8) -> Result<Self, String> {
        let mut error = OPUS_OK;
        // SAFETY: valid arguments and a valid out pointer; a null return is handled.
        let raw = unsafe { opus_decoder_create(rate as i32, c_int::from(channels), &mut error) };
        match NonNull::new(raw) {
            Some(raw) if error == OPUS_OK => Ok(Self {
                raw,
                channels: usize::from(channels),
            }),
            _ => Err(message(error)),
        }
    }

    /// Decode one packet into `out` (interleaved); returns the frames per channel written.
    pub fn decode_float(&mut self, packet: &[u8], out: &mut [f32]) -> Result<usize, String> {
        let frame_size = out.len() / self.channels.max(1);
        // SAFETY: `out` holds `frame_size` frames of `channels` samples; `packet` is valid for its length.
        let frames = unsafe {
            opus_decode_float(
                self.raw.as_ptr(),
                packet.as_ptr(),
                packet.len() as i32,
                out.as_mut_ptr(),
                frame_size as c_int,
                0,
            )
        };
        if frames < 0 {
            Err(message(frames))
        } else {
            Ok(frames as usize)
        }
    }

    pub fn reset_state(&mut self) -> Result<(), String> {
        // SAFETY: OPUS_RESET_STATE takes no argument.
        let code = unsafe { opus_decoder_ctl(self.raw.as_ptr(), OPUS_RESET_STATE) };
        if code == OPUS_OK {
            Ok(())
        } else {
            Err(message(code))
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: created by opus_decoder_create and destroyed once.
        unsafe { opus_decoder_destroy(self.raw.as_ptr()) }
    }
}

/// An Opus encoder for synthetic test files (application "audio").
#[cfg(any(test, feature = "testing"))]
pub struct Encoder {
    raw: NonNull<RawEncoder>,
    channels: usize,
}

#[cfg(any(test, feature = "testing"))]
impl Encoder {
    pub fn new(rate: u32, channels: u8) -> Result<Self, String> {
        let mut error = OPUS_OK;
        // SAFETY: valid arguments and a valid out pointer; a null return is handled.
        let raw = unsafe {
            opus_encoder_create(
                rate as i32,
                c_int::from(channels),
                OPUS_APPLICATION_AUDIO,
                &mut error,
            )
        };
        match NonNull::new(raw) {
            Some(raw) if error == OPUS_OK => Ok(Self {
                raw,
                channels: usize::from(channels),
            }),
            _ => Err(message(error)),
        }
    }

    pub fn set_bitrate(&mut self, bits_per_second: i32) -> Result<(), String> {
        // SAFETY: OPUS_SET_BITRATE takes one opus_int32.
        let code = unsafe {
            opus_encoder_ctl(self.raw.as_ptr(), OPUS_SET_BITRATE_REQUEST, bits_per_second)
        };
        if code == OPUS_OK {
            Ok(())
        } else {
            Err(message(code))
        }
    }

    pub fn lookahead(&mut self) -> Result<i32, String> {
        let mut value: i32 = 0;
        // SAFETY: OPUS_GET_LOOKAHEAD takes one opus_int32 pointer.
        let code = unsafe {
            opus_encoder_ctl(
                self.raw.as_ptr(),
                OPUS_GET_LOOKAHEAD_REQUEST,
                &mut value as *mut i32,
            )
        };
        if code == OPUS_OK {
            Ok(value)
        } else {
            Err(message(code))
        }
    }

    /// Encode one frame (interleaved, `pcm.len() / channels` frames) into `out`; returns the packet length.
    pub fn encode_float(&mut self, pcm: &[f32], out: &mut [u8]) -> Result<usize, String> {
        let frame_size = pcm.len() / self.channels.max(1);
        // SAFETY: `pcm` holds `frame_size` frames; `out` is valid for its length.
        let size = unsafe {
            opus_encode_float(
                self.raw.as_ptr(),
                pcm.as_ptr(),
                frame_size as c_int,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if size < 0 {
            Err(message(size))
        } else {
            Ok(size as usize)
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: created by opus_encoder_create and destroyed once.
        unsafe { opus_encoder_destroy(self.raw.as_ptr()) }
    }
}
