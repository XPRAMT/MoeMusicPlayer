//! The duration of an MP4 file whose audio track says nothing about it. lofty takes an MP4 file's duration from the
//! audio track's `mdhd` box only; a fragmented MP4 (`ftyp`, `moov` with `mvex`, `sidx`, then `moof`+`mdat` pairs, as
//! live recordings and DASH segments are written) keeps no samples in `moov`, so that duration is 0. The file still says
//! how long it is, in the first of these that is set:
//!
//! 1. `moov/mvhd` duration over its timescale (the whole presentation);
//! 2. `moov/mvex/mehd` fragment_duration, over the `mvhd` timescale (the whole presentation once fragmented);
//! 3. the top-level `sidx` boxes (the segment index): the span they cover.
//!
//! Only the box headers before the first `moof` and the few small boxes above are read, never the media: a remote
//! source reads over the network, and a fragmented file is thousands of fragments.

use std::io::{Read, Seek, SeekFrom};

/// How many top-level boxes are looked at before giving up (a fragmented file has a handful before its first `moof`).
const MAX_TOP_LEVEL_BOXES: usize = 256;
/// How many children of `moov` / `mvex` are looked at (one per track plus a few).
const MAX_CHILD_BOXES: usize = 256;
/// The largest `sidx` read (65,535 references of 12 bytes is under 800 KiB).
const MAX_SIDX_BYTES: u64 = 1 << 20;

/// What the box headers say about the whole file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mp4BoxDuration {
    pub duration_ms: u64,
    /// The file's length in bytes.
    pub file_len: u64,
}

struct BoxHeader {
    kind: [u8; 4],
    /// Offset of the first byte after the header (size, type and any largesize).
    body: u64,
    /// Offset of the first byte after the box.
    end: u64,
}

/// The duration from the box headers, or `None` when none of them sets one (or the file cannot be read).
pub fn read_mp4_box_duration(mut reader: impl Read + Seek) -> Option<Mp4BoxDuration> {
    let file_len = reader.seek(SeekFrom::End(0)).ok()?;
    let mut position = 0u64;
    let mut movie: Option<MovieHeader> = None;
    let mut fragment_duration: Option<u64> = None;
    let mut segment_index = SegmentIndexSpan::default();
    for _ in 0..MAX_TOP_LEVEL_BOXES {
        let Some(header) = read_box_header(&mut reader, position, file_len) else {
            break;
        };
        match &header.kind {
            b"moov" => {
                let (header_movie, header_fragment) = read_moov(&mut reader, &header);
                movie = movie.or(header_movie);
                fragment_duration = fragment_duration.or(header_fragment);
            }
            b"sidx" => {
                // `moov` comes first; when it already says how long the file is, the index is not needed.
                if movie_duration_ms(movie, fragment_duration).is_some() {
                    break;
                }
                if let Some(index) = read_sidx(&mut reader, &header) {
                    segment_index.add(&index);
                }
            }
            // The media starts here: every `sidx` that indexes the whole file comes before it, and later ones are
            // reached through the `sidx` already read (see `SegmentIndexSpan`).
            b"moof" => break,
            _ => {}
        }
        if header.end <= position {
            break;
        }
        position = header.end;
    }

    let duration_ms = movie_duration_ms(movie, fragment_duration)
        .or_else(|| segment_index.duration_ms())
        .filter(|ms| *ms > 0)?;
    Some(Mp4BoxDuration {
        duration_ms,
        file_len,
    })
}

/// `mvhd` duration, else `mehd` fragment_duration, over the `mvhd` timescale.
fn movie_duration_ms(movie: Option<MovieHeader>, fragment_duration: Option<u64>) -> Option<u64> {
    let movie = movie?;
    to_ms(movie.duration, movie.timescale)
        .or_else(|| fragment_duration.and_then(|duration| to_ms(duration, movie.timescale)))
}

#[derive(Clone, Copy)]
struct MovieHeader {
    timescale: u32,
    duration: u64,
}

/// `mvhd` and `mvex/mehd` of a `moov`, each `None` when missing or unreadable.
fn read_moov(
    reader: &mut (impl Read + Seek),
    moov: &BoxHeader,
) -> (Option<MovieHeader>, Option<u64>) {
    let mut movie = None;
    let mut fragment = None;
    for child in children(reader, moov) {
        match &child.kind {
            b"mvhd" => movie = read_mvhd(reader, &child),
            b"mvex" => {
                for grandchild in children(reader, &child) {
                    if &grandchild.kind == b"mehd" {
                        fragment = read_mehd(reader, &grandchild);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    (movie, fragment)
}

/// The child boxes of `parent`, read one header at a time.
fn children(reader: &mut (impl Read + Seek), parent: &BoxHeader) -> Vec<BoxHeader> {
    let mut found = Vec::new();
    let mut position = parent.body;
    while found.len() < MAX_CHILD_BOXES {
        let Some(header) = read_box_header(reader, position, parent.end) else {
            break;
        };
        if header.end <= position {
            break;
        }
        position = header.end;
        found.push(header);
    }
    found
}

/// The header of the box at `position`, which must end by `limit`. Handles the 64-bit `largesize` (size 1) and a box
/// that runs to the end of its parent (size 0).
fn read_box_header(
    reader: &mut (impl Read + Seek),
    position: u64,
    limit: u64,
) -> Option<BoxHeader> {
    if position.checked_add(8)? > limit {
        return None;
    }
    reader.seek(SeekFrom::Start(position)).ok()?;
    let mut head = [0u8; 8];
    reader.read_exact(&mut head).ok()?;
    let size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
    let kind = [head[4], head[5], head[6], head[7]];
    let (body, end) = match size {
        0 => (position + 8, limit),
        1 => {
            let mut large = [0u8; 8];
            reader.read_exact(&mut large).ok()?;
            let large = u64::from_be_bytes(large);
            (position + 16, position.checked_add(large)?)
        }
        _ => (position + 8, position.checked_add(size)?),
    };
    if end < body || end > limit {
        return None;
    }
    Some(BoxHeader { kind, body, end })
}

/// The body of a small box, at most `max` bytes.
fn read_body(reader: &mut (impl Read + Seek), header: &BoxHeader, max: u64) -> Option<Vec<u8>> {
    let len = header.end - header.body;
    if len > max {
        return None;
    }
    reader.seek(SeekFrom::Start(header.body)).ok()?;
    let mut body = vec![0u8; usize::try_from(len).ok()?];
    reader.read_exact(&mut body).ok()?;
    Some(body)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|bytes| {
            u64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])
        })
    }

    /// A 64-bit field in version 1 of a full box, 32-bit in version 0.
    fn versioned(&mut self, version: u8) -> Option<u64> {
        if version == 1 {
            self.u64()
        } else {
            self.u32().map(u64::from)
        }
    }

    /// Version and flags of a full box; only versions 0 and 1 exist.
    fn full_box_version(&mut self) -> Option<u8> {
        let version = self.u8()?;
        self.take(3)?;
        (version <= 1).then_some(version)
    }
}

/// A duration field of all ones means "unknown" (ISO/IEC 14496-12), as does 0.
fn known(duration: u64, version: u8) -> Option<u64> {
    let unknown = if version == 1 {
        u64::MAX
    } else {
        u64::from(u32::MAX)
    };
    (duration != 0 && duration != unknown).then_some(duration)
}

fn read_mvhd(reader: &mut (impl Read + Seek), header: &BoxHeader) -> Option<MovieHeader> {
    let body = read_body(reader, header, 256)?;
    let mut cursor = Cursor::new(&body);
    let version = cursor.full_box_version()?;
    // creation_time, modification_time
    cursor.versioned(version)?;
    cursor.versioned(version)?;
    let timescale = cursor.u32()?;
    let duration = known(cursor.versioned(version)?, version).unwrap_or(0);
    Some(MovieHeader {
        timescale,
        duration,
    })
}

fn read_mehd(reader: &mut (impl Read + Seek), header: &BoxHeader) -> Option<u64> {
    let body = read_body(reader, header, 64)?;
    let mut cursor = Cursor::new(&body);
    let version = cursor.full_box_version()?;
    known(cursor.versioned(version)?, version)
}

struct SegmentIndex {
    reference_id: u32,
    timescale: u32,
    earliest_presentation_time: u64,
    /// Sum of every reference's subsegment_duration.
    duration: u64,
}

fn read_sidx(reader: &mut (impl Read + Seek), header: &BoxHeader) -> Option<SegmentIndex> {
    let body = read_body(reader, header, MAX_SIDX_BYTES)?;
    let mut cursor = Cursor::new(&body);
    let version = cursor.full_box_version()?;
    let reference_id = cursor.u32()?;
    let timescale = cursor.u32()?;
    let earliest_presentation_time = cursor.versioned(version)?;
    // first_offset
    cursor.versioned(version)?;
    // reserved
    cursor.u16()?;
    let count = cursor.u16()?;
    let mut duration = 0u64;
    for _ in 0..count {
        // reference_type (1 bit) + referenced_size (31 bits)
        cursor.u32()?;
        let subsegment_duration = cursor.u32()?;
        // starts_with_SAP, SAP_type, SAP_delta_time
        cursor.u32()?;
        duration = duration.saturating_add(u64::from(subsegment_duration));
    }
    (timescale > 0).then_some(SegmentIndex {
        reference_id,
        timescale,
        earliest_presentation_time,
        duration,
    })
}

/// The time span the top-level `sidx` boxes before the first `moof` cover, for the stream of the first one (a file
/// with several tracks has one index per track; they cover the same time).
///
/// Every reference counts, whether it points at media (reference_type 0) or at another `sidx` (reference_type 1): for
/// the latter, ISO/IEC 14496-12 8.16.3 makes subsegment_duration the sum of the referenced index, so the indexes after
/// the first `moof` (a daisy chain) are already counted and need not be read. Several top-level indexes are combined as
/// the span from the earliest start to the latest end, which holds for each layout a writer uses: one index for the
/// whole file; a hierarchy (the children lie inside the parent's span); or consecutive indexes, one per segment.
#[derive(Default)]
struct SegmentIndexSpan {
    reference_id: Option<u32>,
    start_ms: Option<u128>,
    end_ms: Option<u128>,
}

impl SegmentIndexSpan {
    fn add(&mut self, index: &SegmentIndex) {
        if *self.reference_id.get_or_insert(index.reference_id) != index.reference_id {
            return;
        }
        let timescale = u128::from(index.timescale);
        let start = u128::from(index.earliest_presentation_time) * 1000 / timescale;
        let end = (u128::from(index.earliest_presentation_time) + u128::from(index.duration))
            * 1000
            / timescale;
        self.start_ms = Some(self.start_ms.map_or(start, |current| current.min(start)));
        self.end_ms = Some(self.end_ms.map_or(end, |current| current.max(end)));
    }

    fn duration_ms(&self) -> Option<u64> {
        let span = self.end_ms?.checked_sub(self.start_ms?)?;
        u64::try_from(span).ok().filter(|ms| *ms > 0)
    }
}

/// `duration / timescale` in milliseconds, rounded to nearest; `None` for 0 or no timescale.
fn to_ms(duration: u64, timescale: u32) -> Option<u64> {
    if duration == 0 || timescale == 0 {
        return None;
    }
    let timescale = u128::from(timescale);
    let ms = (u128::from(duration) * 1000 + timescale / 2) / timescale;
    u64::try_from(ms).ok().filter(|ms| *ms > 0)
}

#[cfg(test)]
pub(crate) mod test_boxes {
    //! Builders of the boxes the tests need.

    pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len() + 8);
        out.extend_from_slice(&u32::try_from(body.len() + 8).unwrap().to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    /// A box with the 64-bit largesize header.
    pub fn large_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len() + 16);
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(&u64::try_from(body.len() + 16).unwrap().to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    pub fn full_box(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
        let mut inner = vec![version, 0, 0, 0];
        inner.extend_from_slice(body);
        mp4_box(kind, &inner)
    }

    pub fn mvhd(version: u8, timescale: u32, duration: u64) -> Vec<u8> {
        let mut body = Vec::new();
        if version == 1 {
            body.extend_from_slice(&0u64.to_be_bytes());
            body.extend_from_slice(&0u64.to_be_bytes());
            body.extend_from_slice(&timescale.to_be_bytes());
            body.extend_from_slice(&duration.to_be_bytes());
        } else {
            body.extend_from_slice(&0u32.to_be_bytes());
            body.extend_from_slice(&0u32.to_be_bytes());
            body.extend_from_slice(&timescale.to_be_bytes());
            body.extend_from_slice(&u32::try_from(duration).unwrap().to_be_bytes());
        }
        // rate, volume, reserved, matrix, pre_defined, next_track_ID
        body.extend_from_slice(&[0u8; 80]);
        full_box(b"mvhd", version, &body)
    }

    pub fn mehd(version: u8, fragment_duration: u64) -> Vec<u8> {
        let body = if version == 1 {
            fragment_duration.to_be_bytes().to_vec()
        } else {
            u32::try_from(fragment_duration)
                .unwrap()
                .to_be_bytes()
                .to_vec()
        };
        full_box(b"mehd", version, &body)
    }

    /// A `sidx` of `durations`, every reference to media.
    pub fn sidx(
        version: u8,
        reference_id: u32,
        timescale: u32,
        earliest: u64,
        durations: &[u32],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&reference_id.to_be_bytes());
        body.extend_from_slice(&timescale.to_be_bytes());
        if version == 1 {
            body.extend_from_slice(&earliest.to_be_bytes());
            body.extend_from_slice(&0u64.to_be_bytes());
        } else {
            body.extend_from_slice(&u32::try_from(earliest).unwrap().to_be_bytes());
            body.extend_from_slice(&0u32.to_be_bytes());
        }
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&u16::try_from(durations.len()).unwrap().to_be_bytes());
        for duration in durations {
            body.extend_from_slice(&1000u32.to_be_bytes());
            body.extend_from_slice(&duration.to_be_bytes());
            body.extend_from_slice(&0x9000_0000u32.to_be_bytes());
        }
        full_box(b"sidx", version, &body)
    }

    pub fn ftyp() -> Vec<u8> {
        mp4_box(b"ftyp", b"iso6\0\0\0\0iso6mp41")
    }

    /// `moof` + `mdat` pairs standing in for the media.
    pub fn fragments(count: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..count {
            out.extend(mp4_box(b"moof", &[0u8; 16]));
            out.extend(mp4_box(b"mdat", &[0u8; 64]));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_boxes::*;
    use super::*;
    use std::io::Cursor as IoCursor;

    fn duration(bytes: Vec<u8>) -> Option<u64> {
        read_mp4_box_duration(IoCursor::new(bytes)).map(|found| found.duration_ms)
    }

    fn file(moov_children: &[Vec<u8>], after_moov: &[Vec<u8>]) -> Vec<u8> {
        let mut out = ftyp();
        out.extend(mp4_box(b"moov", &moov_children.concat()));
        for part in after_moov {
            out.extend_from_slice(part);
        }
        out.extend(fragments(3));
        out
    }

    #[test]
    fn mvhd_duration_over_its_timescale() {
        for version in [0, 1] {
            let bytes = file(&[mvhd(version, 1000, 8_995_627)], &[]);
            assert_eq!(duration(bytes), Some(8_995_627), "mvhd v{version}");
        }
        assert_eq!(
            duration(file(&[mvhd(0, 44_100, 441_000)], &[])),
            Some(10_000)
        );
    }

    #[test]
    fn mehd_when_mvhd_has_no_duration() {
        for version in [0, 1] {
            let mvex = mp4_box(
                b"mvex",
                &[mehd(version, 7_257_712), full_box(b"trex", 0, &[0u8; 20])].concat(),
            );
            let bytes = file(&[mvhd(0, 1000, 0), mvex], &[]);
            assert_eq!(duration(bytes), Some(7_257_712), "mehd v{version}");
        }
        // All ones in mvhd means unknown, as does 0.
        let mvex = mp4_box(b"mvex", &mehd(0, 90_000));
        assert_eq!(
            duration(file(&[mvhd(0, 1000, u64::from(u32::MAX)), mvex], &[])),
            Some(90_000)
        );
    }

    #[test]
    fn sidx_when_moov_has_no_duration() {
        for version in [0, 1] {
            let index = sidx(version, 1, 44_100, 0, &[441_000, 441_000, 220_500]);
            let bytes = file(&[mvhd(0, 1000, 0)], &[index]);
            assert_eq!(duration(bytes), Some(25_000), "sidx v{version}");
        }
    }

    #[test]
    fn consecutive_and_nested_sidx_count_their_span_once() {
        // Two indexes one after the other: 10 s from 0, then 5 s from 10 s.
        let first = sidx(0, 1, 1000, 0, &[10_000]);
        let second = sidx(0, 1, 1000, 10_000, &[5_000]);
        assert_eq!(
            duration(file(&[mvhd(0, 1000, 0)], &[first, second])),
            Some(15_000)
        );
        // A parent whose two references are the two children (each counted already by the parent).
        let parent = sidx(0, 1, 1000, 0, &[10_000, 5_000]);
        let child_a = sidx(0, 1, 1000, 0, &[4_000, 6_000]);
        let child_b = sidx(0, 1, 1000, 10_000, &[5_000]);
        assert_eq!(
            duration(file(&[mvhd(0, 1000, 0)], &[parent, child_a, child_b])),
            Some(15_000)
        );
        // A second track's index does not add to the first one's.
        let audio = sidx(0, 1, 1000, 0, &[10_000]);
        let other = sidx(0, 2, 1000, 0, &[30_000]);
        assert_eq!(
            duration(file(&[mvhd(0, 1000, 0)], &[audio, other])),
            Some(10_000)
        );
    }

    #[test]
    fn sidx_after_the_first_fragment_is_not_read() {
        let mut bytes = file(&[mvhd(0, 1000, 0)], &[sidx(0, 1, 1000, 0, &[2_000])]);
        bytes.extend(sidx(0, 1, 1000, 2_000, &[50_000]));
        assert_eq!(duration(bytes), Some(2_000));
    }

    #[test]
    fn largesize_and_size_zero_boxes() {
        let mut bytes = ftyp();
        bytes.extend(large_box(b"moov", &mvhd(1, 48_000, 480_000)));
        bytes.extend(fragments(1));
        assert_eq!(duration(bytes), Some(10_000));

        // A last box of size 0 runs to the end of the file.
        let mut bytes = ftyp();
        bytes.extend(mp4_box(b"free", &[0u8; 4]));
        let mut moov = mp4_box(b"moov", &mvhd(0, 1000, 3_000));
        moov[0..4].copy_from_slice(&0u32.to_be_bytes());
        bytes.extend(moov);
        assert_eq!(duration(bytes), Some(3_000));
    }

    #[test]
    fn nothing_known_or_damaged_is_none() {
        assert_eq!(duration(file(&[mvhd(0, 1000, 0)], &[])), None);
        assert_eq!(duration(Vec::new()), None);
        assert_eq!(duration(b"not an mp4 file at all".to_vec()), None);
        // A box that claims to be larger than the file.
        let mut bytes = ftyp();
        let mut moov = mp4_box(b"moov", &mvhd(0, 1000, 3_000));
        moov[0..4].copy_from_slice(&0x00ff_ffffu32.to_be_bytes());
        bytes.extend(moov);
        assert_eq!(duration(bytes), None);
        // A truncated mvhd.
        let mut bytes = ftyp();
        bytes.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &[0, 0, 0, 0, 1])));
        assert_eq!(duration(bytes), None);
    }

    #[test]
    fn reports_the_file_length() {
        let bytes = file(&[mvhd(0, 1000, 1_000)], &[]);
        let len = bytes.len() as u64;
        assert_eq!(
            read_mp4_box_duration(IoCursor::new(bytes)).map(|found| found.file_len),
            Some(len)
        );
    }
}
