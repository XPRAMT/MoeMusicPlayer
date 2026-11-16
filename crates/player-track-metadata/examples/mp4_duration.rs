//! Print the duration the shared reader finds for MP4 files, and how many bytes the box-header fallback reads.
//!
//! cargo run -p player-track-metadata --example mp4_duration -- <file> [file...]
//!
//! Reads only.

use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::Instant,
};

use player_track_metadata::{mp4_duration::read_mp4_box_duration, read_track_metadata, PathSource};

struct Counting<R> {
    inner: R,
    bytes: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        self.bytes += count as u64;
        Ok(count)
    }
}

impl<R: Seek> Seek for Counting<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

fn main() {
    let started = Instant::now();
    for argument in std::env::args().skip(1) {
        let path = Path::new(&argument);
        let file_started = Instant::now();
        match read_track_metadata(&PathSource(path)) {
            Ok(metadata) => println!(
                "{}: duration_ms={:?} codec={:?} bitrate_bps={:?} sample_rate_hz={:?}",
                path.display(),
                metadata.duration_ms,
                metadata.codec,
                metadata.bitrate_bps,
                metadata.sample_rate_hz
            ),
            Err(error) => println!("{}: error {}", path.display(), error.message),
        }
        if let Ok(file) = std::fs::File::open(path) {
            let mut counting = Counting {
                inner: file,
                bytes: 0,
            };
            let boxes = read_mp4_box_duration(&mut counting);
            println!(
                "  box headers: {:?}, {} bytes read, {} ms",
                boxes.map(|found| found.duration_ms),
                counting.bytes,
                file_started.elapsed().as_millis()
            );
        }
    }
    println!("done in {} ms", started.elapsed().as_millis());
}
