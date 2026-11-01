//! DSD support without any audio-output dependency (ADR 0016).
//!
//! - [`stream`]: the container-neutral DSD bitstream contract ([`stream::DsdStream`]).
//! - [`dsf`]: the DSF reader.
//! - [`convert`]: the DSD→PCM conversion core (table-lookup decimation plus halfband stages).
//! - [`raw`]: a DSF as the raw 32-bit slots of native DSD over USB (ADR 0049).
//! - [`native_policy`]: when a track must not go out natively (DSD256 setting, both platforms).
//! - [`gain`]: the gain curve both platforms share (dB→linear, per-frame easing).
//! - [`reader`]: the seekable, delay-compensated PCM reader on top of it; [`wav`] serves it as a float WAV file.
//!
//! The rodio source built on top lives in `player-audio-windows`; [`dop`] packs the same stream into DoP words for
//! exclusive-mode output.

pub mod convert;
pub mod dop;
pub mod dsf;
pub(crate) mod filters;
pub mod gain;
#[cfg(feature = "id3")]
pub mod id3;
pub mod native_policy;
pub mod raw;
pub mod reader;
pub mod stream;
pub mod wav;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
