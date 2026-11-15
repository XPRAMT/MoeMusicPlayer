//! CPU cost of the shared converter: seconds of audio converted per second of one core, for the conversions the
//! outputs need (ADR 0065). Usage: `cargo run --release -p player-resample --example bench`
//! (an ARM phone core is slower than a desktop one; the numbers are a lower bound for the phone's cost).

use player_resample::pcm::{Encoding, PcmConverter};
use std::time::Instant;

fn main() {
    let started = Instant::now();
    for (from, to) in [
        (44_100u32, 48_000u32),
        (176_400, 96_000),
        (192_000, 96_000),
        (352_800, 96_000),
        (96_000, 48_000),
    ] {
        let seconds = 10usize;
        let channels = 2;
        let frames = from as usize * seconds;
        let input: Vec<u8> = (0..frames * channels)
            .flat_map(|i| (((i as f32 * 0.001).sin() * 0.5) as f32).to_ne_bytes())
            .collect();
        let mut converter = PcmConverter::new(Encoding::F32, from, to, channels).unwrap();
        let mut output = vec![0u8; 8_192 * channels * 4];
        let step = Instant::now();
        let mut at = 0;
        while at < input.len() {
            let end = (at + 100 * from as usize / 1000 * channels * 4).min(input.len());
            let mut slice = &input[at..end];
            while !slice.is_empty() {
                let (consumed, _) = converter.process(slice, &mut output);
                slice = &slice[consumed..];
            }
            at = end;
        }
        converter.end();
        while !converter.is_finished() {
            converter.drain(&mut output);
        }
        let elapsed = step.elapsed().as_secs_f64();
        println!(
            "{from} -> {to} Hz stereo: {seconds} s of audio in {:.1} ms = {:.2} % of one core",
            elapsed * 1000.0,
            elapsed / seconds as f64 * 100.0
        );
    }
    println!("done in {:.2} s", started.elapsed().as_secs_f64());
}
