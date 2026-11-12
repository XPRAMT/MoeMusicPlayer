//! The OpenRGB SDK wire format: packet headers, the controller data block and the request bodies this app sends.
//!
//! Written from the public protocol document (`Documentation/OpenRGBSDK.md`) only. Every integer is little-endian.
//! Parsing never panics: a short, truncated or oversized block is an [`ProtocolError`].

use std::fmt;

/// The highest protocol version this client speaks.
pub const CLIENT_PROTOCOL_VERSION: u32 = 5;
/// Header magic.
pub const MAGIC: [u8; 4] = *b"ORGB";
/// Header length in bytes.
pub const HEADER_LEN: usize = 16;
/// The largest packet body accepted (a controller data block of a very large device is well below this).
pub const MAX_PACKET_SIZE: u32 = 16 * 1024 * 1024;

pub const REQUEST_CONTROLLER_COUNT: u32 = 0;
pub const REQUEST_CONTROLLER_DATA: u32 = 1;
pub const REQUEST_PROTOCOL_VERSION: u32 = 40;
pub const SET_CLIENT_NAME: u32 = 50;
pub const DEVICE_LIST_UPDATED: u32 = 100;
pub const UPDATE_LEDS: u32 = 1050;
pub const SET_CUSTOM_MODE: u32 = 1100;
pub const UPDATE_MODE: u32 = 1101;

/// Mode flag: the mode takes a colour per LED (the server's `MODE_FLAG_HAS_PER_LED_COLOR`, bit 5; every "Direct" mode
/// of the owner's devices reports it, ADR 0061).
pub const MODE_FLAG_HAS_PER_LED_COLOR: u32 = 1 << 5;
/// A matrix map cell without an LED.
pub const MATRIX_NO_LED: u32 = 0xFFFF_FFFF;

/// Zone type values of the controller data block.
pub const ZONE_TYPE_SINGLE: i32 = 0;
pub const ZONE_TYPE_LINEAR: i32 = 1;
pub const ZONE_TYPE_MATRIX: i32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    BadMagic,
    /// A packet announces more than [`MAX_PACKET_SIZE`] bytes.
    TooLarge(u32),
    /// The block ended before the named field.
    Truncated(&'static str),
    /// A count or size inside the block does not fit the block.
    Inconsistent(&'static str),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => write!(f, "not an OpenRGB packet"),
            Self::TooLarge(size) => write!(f, "packet of {size} bytes is too large"),
            Self::Truncated(field) => write!(f, "data ends before {field}"),
            Self::Inconsistent(field) => write!(f, "inconsistent {field}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

/// A packet header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub device: u32,
    pub id: u32,
    pub size: u32,
}

impl Header {
    pub fn parse(bytes: &[u8; HEADER_LEN]) -> Result<Self, ProtocolError> {
        if bytes[..4] != MAGIC {
            return Err(ProtocolError::BadMagic);
        }
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let header = Self {
            device: word(4),
            id: word(8),
            size: word(12),
        };
        if header.size > MAX_PACKET_SIZE {
            return Err(ProtocolError::TooLarge(header.size));
        }
        Ok(header)
    }
}

/// One whole packet (header and body).
pub fn packet(device: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&device.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// A colour as the protocol stores it: `R | G << 8 | B << 16`.
pub fn rgb_color(r: u8, g: u8, b: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

/// One entry of a controller's mode list, with every field so it can be sent back unchanged (`UpdateMode`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    /// Protocol 3 and later.
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    /// Protocol 3 and later.
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<u32>,
}

impl Mode {
    pub fn has_per_led_color(&self) -> bool {
        self.flags & MODE_FLAG_HAS_PER_LED_COLOR != 0
    }

    /// The mode data block for `protocol`.
    pub fn encode(&self, protocol: u32, out: &mut Vec<u8>) {
        put_string(out, &self.name);
        out.extend_from_slice(&self.value.to_le_bytes());
        for word in [self.flags, self.speed_min, self.speed_max] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        if protocol >= 3 {
            out.extend_from_slice(&self.brightness_min.to_le_bytes());
            out.extend_from_slice(&self.brightness_max.to_le_bytes());
        }
        for word in [self.colors_min, self.colors_max, self.speed] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        if protocol >= 3 {
            out.extend_from_slice(&self.brightness.to_le_bytes());
        }
        out.extend_from_slice(&self.direction.to_le_bytes());
        out.extend_from_slice(&self.color_mode.to_le_bytes());
        let count = self.colors.len().min(usize::from(u16::MAX));
        out.extend_from_slice(&(count as u16).to_le_bytes());
        for color in &self.colors[..count] {
            out.extend_from_slice(&color.to_le_bytes());
        }
    }
}

/// A zone's matrix map: `height` rows of `width` cells, each the LED index within the zone or [`MATRIX_NO_LED`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matrix {
    pub height: u32,
    pub width: u32,
    pub map: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    pub zone_type: i32,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
    pub matrix: Option<Matrix>,
    /// Protocol 5 and later (0 before).
    pub flags: u32,
}

/// The controller data block, with what this app uses (segments and LED names are read past).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub device_type: i32,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<Mode>,
    pub zones: Vec<Zone>,
    pub led_count: usize,
    /// The colours the controller holds now (one per LED).
    pub colors: Vec<u32>,
    /// Protocol 5 and later (0 before).
    pub flags: u32,
}

impl Device {
    /// The active mode with its index, if `active_mode` names one.
    pub fn active(&self) -> Option<(i32, &Mode)> {
        usize::try_from(self.active_mode)
            .ok()
            .and_then(|index| self.modes.get(index))
            .map(|mode| (self.active_mode, mode))
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &'static str) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .at
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or(ProtocolError::Truncated(field))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn u16(&mut self, field: &'static str) -> Result<u16, ProtocolError> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, field: &'static str) -> Result<u32, ProtocolError> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self, field: &'static str) -> Result<i32, ProtocolError> {
        self.u32(field).map(|v| v as i32)
    }

    /// A length-prefixed string; the length includes the terminating NUL, which is dropped.
    fn string(&mut self, field: &'static str) -> Result<String, ProtocolError> {
        let len = usize::from(self.u16(field)?);
        let bytes = self.take(len, field)?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    /// `count` items of at least `min_len` bytes each must still fit (guards huge counts before allocating).
    fn check_count(
        &self,
        count: usize,
        min_len: usize,
        field: &'static str,
    ) -> Result<(), ProtocolError> {
        let remaining = self.data.len() - self.at;
        if count.saturating_mul(min_len) > remaining {
            return Err(ProtocolError::Inconsistent(field));
        }
        Ok(())
    }

    fn colors(&mut self, field: &'static str) -> Result<Vec<u32>, ProtocolError> {
        let count = usize::from(self.u16(field)?);
        self.check_count(count, 4, field)?;
        (0..count).map(|_| self.u32(field)).collect()
    }
}

fn put_string(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    let len = bytes.len().min(usize::from(u16::MAX) - 1);
    out.extend_from_slice(&((len + 1) as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
    out.push(0);
}

fn parse_mode(reader: &mut Reader<'_>, protocol: u32) -> Result<Mode, ProtocolError> {
    let name = reader.string("mode name")?;
    let value = reader.i32("mode value")?;
    let flags = reader.u32("mode flags")?;
    let speed_min = reader.u32("mode speed")?;
    let speed_max = reader.u32("mode speed")?;
    let (brightness_min, brightness_max) = if protocol >= 3 {
        (
            reader.u32("mode brightness")?,
            reader.u32("mode brightness")?,
        )
    } else {
        (0, 0)
    };
    let colors_min = reader.u32("mode colours")?;
    let colors_max = reader.u32("mode colours")?;
    let speed = reader.u32("mode speed")?;
    let brightness = if protocol >= 3 {
        reader.u32("mode brightness")?
    } else {
        0
    };
    let direction = reader.u32("mode direction")?;
    let color_mode = reader.u32("mode colour mode")?;
    let colors = reader.colors("mode colours")?;
    Ok(Mode {
        name,
        value,
        flags,
        speed_min,
        speed_max,
        brightness_min,
        brightness_max,
        colors_min,
        colors_max,
        speed,
        brightness,
        direction,
        color_mode,
        colors,
    })
}

fn parse_zone(reader: &mut Reader<'_>, protocol: u32) -> Result<Zone, ProtocolError> {
    let name = reader.string("zone name")?;
    let zone_type = reader.i32("zone type")?;
    let leds_min = reader.u32("zone LEDs")?;
    let leds_max = reader.u32("zone LEDs")?;
    let leds_count = reader.u32("zone LEDs")?;
    let matrix_len = usize::from(reader.u16("zone matrix")?);
    let matrix = if matrix_len > 0 {
        if matrix_len < 8 {
            return Err(ProtocolError::Inconsistent("zone matrix"));
        }
        let height = reader.u32("zone matrix")?;
        let width = reader.u32("zone matrix")?;
        let cells = usize::try_from(u64::from(height) * u64::from(width))
            .map_err(|_| ProtocolError::Inconsistent("zone matrix"))?;
        if cells.checked_mul(4) != Some(matrix_len - 8) {
            return Err(ProtocolError::Inconsistent("zone matrix"));
        }
        let map = (0..cells)
            .map(|_| reader.u32("zone matrix"))
            .collect::<Result<Vec<_>, _>>()?;
        Some(Matrix { height, width, map })
    } else {
        None
    };
    if protocol >= 4 {
        let segments = usize::from(reader.u16("zone segments")?);
        reader.check_count(segments, 14, "zone segments")?;
        for _ in 0..segments {
            reader.string("segment name")?;
            reader.take(12, "segment")?;
        }
    }
    let flags = if protocol >= 5 {
        reader.u32("zone flags")?
    } else {
        0
    };
    Ok(Zone {
        name,
        zone_type,
        leds_min,
        leds_max,
        leds_count,
        matrix,
        flags,
    })
}

/// Parses a controller data block (the body of a [`REQUEST_CONTROLLER_DATA`] response) sent for `protocol`.
pub fn parse_device(body: &[u8], protocol: u32) -> Result<Device, ProtocolError> {
    let mut reader = Reader { data: body, at: 0 };
    let data_size = reader.u32("data size")? as usize;
    if data_size > body.len() {
        return Err(ProtocolError::Truncated("the announced data size"));
    }
    // Parse only the announced block.
    let mut reader = Reader {
        data: &body[..data_size],
        at: 4,
    };
    let device_type = reader.i32("device type")?;
    let name = reader.string("name")?;
    let vendor = if protocol >= 1 {
        reader.string("vendor")?
    } else {
        String::new()
    };
    let description = reader.string("description")?;
    let version = reader.string("version")?;
    let serial = reader.string("serial")?;
    let location = reader.string("location")?;
    let mode_count = usize::from(reader.u16("mode count")?);
    let active_mode = reader.i32("active mode")?;
    reader.check_count(mode_count, 40, "mode count")?;
    let modes = (0..mode_count)
        .map(|_| parse_mode(&mut reader, protocol))
        .collect::<Result<Vec<_>, _>>()?;
    let zone_count = usize::from(reader.u16("zone count")?);
    reader.check_count(zone_count, 20, "zone count")?;
    let zones = (0..zone_count)
        .map(|_| parse_zone(&mut reader, protocol))
        .collect::<Result<Vec<_>, _>>()?;
    let led_count = usize::from(reader.u16("LED count")?);
    reader.check_count(led_count, 6, "LED count")?;
    for _ in 0..led_count {
        reader.string("LED name")?;
        reader.u32("LED value")?;
    }
    let colors = reader.colors("colours")?;
    let flags = if protocol >= 5 {
        let alt_names = usize::from(reader.u16("LED alternate names")?);
        reader.check_count(alt_names, 2, "LED alternate names")?;
        for _ in 0..alt_names {
            reader.string("LED alternate name")?;
        }
        reader.u32("flags")?
    } else {
        0
    };
    Ok(Device {
        device_type,
        name,
        vendor,
        description,
        version,
        serial,
        location,
        active_mode,
        modes,
        zones,
        led_count,
        colors,
        flags,
    })
}

/// The `u32` body of a count or protocol-version response.
pub fn parse_u32_body(body: &[u8]) -> Result<u32, ProtocolError> {
    let bytes: [u8; 4] = body
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .ok_or(ProtocolError::Truncated("the value"))?;
    Ok(u32::from_le_bytes(bytes))
}

/// The body of [`UPDATE_LEDS`]: `data_size` (of the whole block), the colour count and the colours.
pub fn update_leds_body(colors: &[u32]) -> Vec<u8> {
    let count = colors.len().min(usize::from(u16::MAX));
    let size = 4 + 2 + 4 * count;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    for color in &colors[..count] {
        out.extend_from_slice(&color.to_le_bytes());
    }
    out
}

/// The body of [`UPDATE_MODE`]: `data_size` (of the whole block), the mode index and the mode data.
pub fn update_mode_body(mode_index: i32, mode: &Mode, protocol: u32) -> Vec<u8> {
    let mut out = vec![0u8; 4];
    out.extend_from_slice(&mode_index.to_le_bytes());
    mode.encode(protocol, &mut out);
    let size = out.len() as u32;
    out[..4].copy_from_slice(&size.to_le_bytes());
    out
}

/// The body of [`SET_CLIENT_NAME`]: the name and a NUL.
pub fn client_name_body(name: &str) -> Vec<u8> {
    let mut out = name.as_bytes().to_vec();
    out.push(0);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds controller data blocks by hand for the tests (field order of the protocol document).
    pub(crate) struct Block(pub Vec<u8>);

    impl Block {
        pub(crate) fn new() -> Self {
            Self(vec![0; 4])
        }
        pub(crate) fn u16(mut self, v: u16) -> Self {
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub(crate) fn u32(mut self, v: u32) -> Self {
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub(crate) fn s(mut self, v: &str) -> Self {
            put_string(&mut self.0, v);
            self
        }
        pub(crate) fn mode(mut self, mode: &Mode, protocol: u32) -> Self {
            mode.encode(protocol, &mut self.0);
            self
        }
        pub(crate) fn done(mut self) -> Vec<u8> {
            let size = self.0.len() as u32;
            self.0[..4].copy_from_slice(&size.to_le_bytes());
            self.0
        }
    }

    pub(crate) fn sample_mode(name: &str, flags: u32) -> Mode {
        Mode {
            name: name.into(),
            value: 7,
            flags,
            speed_min: 1,
            speed_max: 9,
            brightness_min: 0,
            brightness_max: 100,
            colors_min: 1,
            colors_max: 2,
            speed: 5,
            brightness: 80,
            direction: 1,
            color_mode: 2,
            colors: vec![rgb_color(1, 2, 3)],
        }
    }

    /// A keyboard: one matrix zone 3×2 with an empty cell, 5 LEDs, two modes (Direct active).
    pub(crate) fn keyboard_block(protocol: u32) -> Vec<u8> {
        let mut b = Block::new().u32(5).s("Board");
        if protocol >= 1 {
            b = b.s("Vendor");
        }
        b = b
            .s("desc")
            .s("1.0")
            .s("SN")
            .s("HID: x")
            .u16(2)
            .u32(1)
            .mode(&sample_mode("Wave", 0x1), protocol)
            .mode(
                &sample_mode("Direct", MODE_FLAG_HAS_PER_LED_COLOR),
                protocol,
            )
            .u16(1)
            .s("Keys")
            .u32(ZONE_TYPE_MATRIX as u32)
            .u32(5)
            .u32(5)
            .u32(5)
            .u16(8 + 6 * 4)
            .u32(2)
            .u32(3);
        for cell in [0, 1, 2, 3, MATRIX_NO_LED, 4] {
            b = b.u32(cell);
        }
        if protocol >= 4 {
            b = b.u16(1).s("seg").u32(0).u32(0).u32(5);
        }
        if protocol >= 5 {
            b = b.u32(0x4);
        }
        b = b.u16(5);
        for led in 0..5 {
            b = b.s(&format!("Key {led}")).u32(led);
        }
        b = b.u16(5);
        for led in 0..5 {
            b = b.u32(rgb_color(led as u8, 0, 0));
        }
        if protocol >= 5 {
            b = b.u16(1).s("alt").u32(0x8);
        }
        b.done()
    }

    #[test]
    fn a_header_round_trips_and_rejects_bad_input() {
        let bytes = packet(3, UPDATE_LEDS, &[1, 2, 3]);
        let header = Header::parse(bytes[..16].try_into().unwrap()).unwrap();
        assert_eq!(
            header,
            Header {
                device: 3,
                id: UPDATE_LEDS,
                size: 3
            }
        );
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert_eq!(
            Header::parse(bad[..16].try_into().unwrap()),
            Err(ProtocolError::BadMagic)
        );
        let mut huge = packet(0, 1, &[]);
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            Header::parse(huge[..16].try_into().unwrap()),
            Err(ProtocolError::TooLarge(u32::MAX))
        );
    }

    #[test]
    fn devices_parse_in_protocol_3_4_and_5() {
        for protocol in [0, 1, 3, 4, 5] {
            let device = parse_device(&keyboard_block(protocol), protocol)
                .unwrap_or_else(|e| panic!("protocol {protocol}: {e}"));
            assert_eq!(device.name, "Board");
            assert_eq!(device.vendor, if protocol >= 1 { "Vendor" } else { "" });
            assert_eq!(device.location, "HID: x");
            assert_eq!(device.modes.len(), 2);
            let (index, active) = device.active().unwrap();
            assert_eq!(index, 1);
            assert!(active.has_per_led_color());
            let mut expected = sample_mode("Direct", MODE_FLAG_HAS_PER_LED_COLOR);
            if protocol < 3 {
                expected.brightness_min = 0;
                expected.brightness_max = 0;
                expected.brightness = 0;
            }
            assert_eq!(active, &expected, "protocol {protocol}");
            let zone = &device.zones[0];
            assert_eq!(zone.zone_type, ZONE_TYPE_MATRIX);
            assert_eq!(zone.leds_count, 5);
            let matrix = zone.matrix.as_ref().unwrap();
            assert_eq!((matrix.width, matrix.height), (3, 2));
            assert_eq!(matrix.map[4], MATRIX_NO_LED);
            assert_eq!(zone.flags, if protocol >= 5 { 4 } else { 0 });
            assert_eq!(device.led_count, 5);
            assert_eq!(device.colors[2], rgb_color(2, 0, 0));
            assert_eq!(device.flags, if protocol >= 5 { 8 } else { 0 });
        }
    }

    #[test]
    fn every_truncation_is_an_error_not_a_panic() {
        let block = keyboard_block(5);
        for len in 0..block.len() {
            let mut cut = block[..len].to_vec();
            // Keep the announced size consistent with the cut so the parser walks into the missing fields.
            if cut.len() >= 4 {
                let size = cut.len() as u32;
                cut[..4].copy_from_slice(&size.to_le_bytes());
            }
            assert!(parse_device(&cut, 5).is_err(), "cut at {len}");
        }
        // The announced size larger than the body.
        let mut long = block.clone();
        long[..4].copy_from_slice(&(block.len() as u32 + 10).to_le_bytes());
        assert!(parse_device(&long, 5).is_err());
    }

    #[test]
    fn huge_counts_are_rejected_before_allocating() {
        let body = Block::new()
            .u32(0)
            .s("n")
            .s("v")
            .s("d")
            .s("v")
            .s("s")
            .s("l")
            .u16(u16::MAX)
            .u32(0)
            .done();
        assert_eq!(
            parse_device(&body, 5),
            Err(ProtocolError::Inconsistent("mode count"))
        );
        // A matrix whose size does not match its announced length.
        let body = Block::new()
            .u32(0)
            .s("n")
            .s("v")
            .s("d")
            .s("v")
            .s("s")
            .s("l")
            .u16(0)
            .u32(0)
            .u16(1)
            .s("z")
            .u32(2)
            .u32(0)
            .u32(0)
            .u32(0)
            .u16(8 + 4)
            .u32(0xFFFF)
            .u32(0xFFFF)
            .done();
        assert_eq!(
            parse_device(&body, 5),
            Err(ProtocolError::Inconsistent("zone matrix"))
        );
    }

    #[test]
    fn request_bodies_follow_the_document() {
        let body = update_leds_body(&[rgb_color(0x11, 0x22, 0x33), 0]);
        assert_eq!(body.len(), 14);
        assert_eq!(&body[..4], &14u32.to_le_bytes());
        assert_eq!(&body[4..6], &2u16.to_le_bytes());
        assert_eq!(&body[6..10], &[0x11, 0x22, 0x33, 0]);
        let mode = sample_mode("Static", 0x21);
        for protocol in [0, 3, 5] {
            let body = update_mode_body(4, &mode, protocol);
            assert_eq!(&body[..4], &(body.len() as u32).to_le_bytes());
            assert_eq!(&body[4..8], &4i32.to_le_bytes());
            let mut reader = Reader { data: &body, at: 8 };
            let mut expected = mode.clone();
            if protocol < 3 {
                expected.brightness_min = 0;
                expected.brightness_max = 0;
                expected.brightness = 0;
            }
            assert_eq!(parse_mode(&mut reader, protocol).unwrap(), expected);
            assert_eq!(reader.at, body.len());
        }
        assert_eq!(client_name_body("Moe"), b"Moe\0");
        assert_eq!(rgb_color(1, 2, 3), 0x0003_0201);
    }
}
