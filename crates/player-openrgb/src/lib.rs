//! OpenRGB music lighting (ADR 0061): a client for the OpenRGB SDK and the drawing of the spectrum on RGB devices.
//!
//! - [`protocol`]: the wire format, written from the public protocol document only (OpenRGB itself is GPL-2.0; no
//!   OpenRGB code is used or linked, and the GPL Rust clients `openrgb` / `openrgb2` are not used).
//! - [`client`]: a blocking std TCP client with bounded waits.
//! - [`lighting`]: colours, the palette and the 頻譜 drawing: one colour per LED from the smoothed spectrum, by zone
//!   type only (no per-device rules).
//! - [`effects`]: the lighting effects engine (ADR 0066): 表演, 流光, 脈衝, 流星 and 頻譜 on each zone's virtual canvas, from
//!   one shared clock and one shared set of beat events.
//!
//! The same code runs on Windows and Android.

pub mod client;
pub mod effects;
pub mod lighting;
pub mod protocol;
