//! Dev-only: replays the real [`MelodyTracker`] over voice spectra that `bands_dump` wrote, once per parameter set.
//! Not part of the app; used by offline tuning scripts to try many [`MelodyParams`] quickly (the spectra do not depend
//! on them, so the FFTs are not repeated).
//!
//! `melody_replay <list> [fps]`
//!
//! `<list>` is a text file with one track per line: `<voice file><TAB><skipped frames>`. The voice file is
//! `<out>.voice` of `bands_dump ... voice` (per frame 2 * 216 little-endian f32: centre, fast); the skipped frames are
//! the leading frames `bands_dump` wrote before its analyzer had a full window (it did not step the tracker for them:
//! their pitch in `<out>.melody` is 0). `fps` is the frame rate the spectra were dumped at (default 60).
//!
//! Every line on standard input is one request: `<out file> [<field>=<value> ...]`, the fields being
//! [`MelodyParams`] names over the defaults. The tracks are replayed on separate threads and `<out file>` gets, track
//! after track in the order of the list, per frame 4 little-endian f32: level, position, confidence, pitch in Hz
//! (zeros for the skipped frames), the same values as `<out>.melody` of `bands_dump` with the same parameters. Then
//! `done <out file> <milliseconds>` is printed. The program ends when standard input does.

use std::io::{BufRead, Read, Write};
use std::time::Instant;

use player_visualizer::melody::{MelodyParams, MelodyTracker};
use player_visualizer::{VoiceSpectrum, VOICE_BINS};

/// One track's spectra (frames * 2 * [`VOICE_BINS`] values) and its skipped leading frames.
struct Track {
    values: Vec<f32>,
    skipped: usize,
}

const FRAME_VALUES: usize = 2 * VOICE_BINS;

fn replay(track: &Track, dt: f32, params: &MelodyParams, out: &mut [u8]) {
    let mut tracker = MelodyTracker::new();
    let mut spectrum = VoiceSpectrum::ZERO;
    for (index, (frame, slot)) in track
        .values
        .chunks_exact(FRAME_VALUES)
        .zip(out.chunks_exact_mut(16))
        .enumerate()
    {
        if index < track.skipped {
            continue;
        }
        spectrum.centre.copy_from_slice(&frame[..VOICE_BINS]);
        spectrum.fast.copy_from_slice(&frame[VOICE_BINS..]);
        let result = tracker.step(&spectrum, dt, params);
        for (bytes, value) in slot.chunks_exact_mut(4).zip([
            result.level,
            result.position,
            result.confidence,
            result.pitch_hz,
        ]) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: melody_replay <list> [fps]   (requests on standard input: <out file> [<field>=<value> ...])");
        std::process::exit(2);
    }
    let fps: f32 = args.get(2).map_or(60.0, |arg| arg.parse().expect("fps"));
    let dt = 1.0 / fps;
    let list = std::fs::read_to_string(&args[1]).expect("read the list");
    let tracks: Vec<Track> = list
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (path, skipped) = line.split_once('\t').expect("<voice file><TAB><skipped>");
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .expect("open a voice file")
                .read_to_end(&mut bytes)
                .expect("read a voice file");
            Track {
                values: bytes
                    .chunks_exact(4)
                    .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                    .collect(),
                skipped: skipped.trim().parse().expect("skipped frames"),
            }
        })
        .collect();
    let frames: Vec<usize> = tracks
        .iter()
        .map(|track| track.values.len() / FRAME_VALUES)
        .collect();
    println!(
        "ready {} tracks {} frames",
        tracks.len(),
        frames.iter().sum::<usize>()
    );
    std::io::stdout().flush().expect("flush");
    let mut out = vec![0u8; frames.iter().sum::<usize>() * 16];
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("read a request");
        let mut words = line.split_whitespace();
        let Some(path) = words.next() else {
            continue;
        };
        let mut params = MelodyParams::default();
        for word in words {
            let (name, value) = word.split_once('=').expect("<field>=<value>");
            let value: f32 = value.parse().expect("a number");
            assert!(params.set(name, value), "unknown parameter {name}");
        }
        let started = Instant::now();
        out.fill(0);
        std::thread::scope(|scope| {
            let mut rest = out.as_mut_slice();
            for (track, &count) in tracks.iter().zip(&frames) {
                let (slot, tail) = rest.split_at_mut(count * 16);
                rest = tail;
                let params = &params;
                scope.spawn(move || replay(track, dt, params, slot));
            }
        });
        std::fs::write(path, &out).expect("write the result");
        println!("done {path} {:.1}", started.elapsed().as_secs_f64() * 1e3);
        std::io::stdout().flush().expect("flush");
    }
}
