//! Dev-only: runs the real analysis over a raw PCM file the way the app's emitter does and writes every frame's
//! results. Not part of the app; used by offline tuning scripts.
//!
//! `bands_dump <pcm.f32le> <sample rate> <channels> <out> [fps] [voice] [melody.<field>=<value>] [onset.<field>=<value>] ...`
//!
//! The PCM is interleaved little-endian f32. Frame `i` shows the window ending at sample `(i + 1) * rate / fps`
//! (the playhead sits at the newest pushed sample, like the Windows output); `fps` defaults to 60. Files written
//! (little-endian):
//! - `<out>`: the bytes `MOEBANDS`, then u32 frames per second, sample rate, frame count, values per frame (96), then
//!   per frame the 96 band levels (left 48, right 48; all zero while the analyzer has no full window yet).
//! - `<out>.melody`: per frame 4 f32: level, position, confidence, pitch in Hz ([`MelodyTracker`]).
//! - `<out>.onsets`: per frame 12 f32: for the low, mid and high group and then the snare ([`OnsetDetector::drums`];
//!   the kick is the low group) onset (0 or 1), strength, energy ([`OnsetDetector`], stepped with the mixed band
//!   levels at 100 % sensitivity like the app does).
//! - `<out>.voice` (only with the argument `voice`): per frame the [`VoiceSpectrum`] as 2 * 216 f32 (centre, fast).
//!
//! It also prints the mean time per frame of each stage (run a release build to measure).

use std::io::Read;
use std::time::{Duration, Instant};

use player_visualizer::follower::mixed_targets;
use player_visualizer::melody::{MelodyParams, MelodyTracker};
use player_visualizer::onset::{OnsetDetector, OnsetParams};
use player_visualizer::{BandAnalyzer, VoiceSpectrum, STEREO_BANDS, VOICE_BINS};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: bands_dump <pcm.f32le> <sample rate> <channels> <out> [fps] [voice] [melody.<field>=<value>] [onset.<field>=<value>]");
        std::process::exit(2);
    }
    let rate: u32 = args[2].parse().expect("sample rate");
    let channels: u16 = args[3].parse().expect("channels");
    let mut fps = 60u64;
    let mut write_voice = false;
    let mut melody_params = MelodyParams::default();
    let mut onset_params = OnsetParams::default();
    for arg in &args[5..] {
        if arg == "voice" {
            write_voice = true;
        } else if let Some((name, value)) = arg.split_once('=') {
            let value: f32 = value.parse().expect("a number");
            let known = match name.split_once('.') {
                Some(("melody", field)) => melody_params.set(field, value),
                Some(("onset", field)) => onset_params.set(field, value),
                _ => false,
            };
            assert!(known, "unknown parameter {name}");
        } else {
            fps = arg.parse().expect("fps");
        }
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&args[1])
        .expect("open pcm")
        .read_to_end(&mut bytes)
        .expect("read pcm");
    let samples: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect();
    let total = samples.len() as u64 / u64::from(channels);
    let frames = total * fps / u64::from(rate);
    let dt = 1.0 / fps as f32;
    let mut analyzer = BandAnalyzer::new();
    let mut plain = BandAnalyzer::new();
    let mut tracker = MelodyTracker::new();
    let mut detector = OnsetDetector::new();
    let mut out = Vec::with_capacity(24 + frames as usize * STEREO_BANDS);
    out.extend_from_slice(b"MOEBANDS");
    for value in [fps as u32, rate, frames as u32, STEREO_BANDS as u32] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let mut voice = Vec::new();
    let mut melody = Vec::with_capacity(frames as usize * 16);
    let mut onsets = Vec::with_capacity(frames as usize * 48);
    let mut pushed = 0u64;
    let (mut plain_time, mut voice_time, mut melody_time, mut onset_time) = (
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
    );
    let mut counted = 0u32;
    for frame in 0..frames {
        let end = (frame + 1) * u64::from(rate) / fps;
        let slice =
            &samples[(pushed * u64::from(channels)) as usize..(end * u64::from(channels)) as usize];
        analyzer.push_interleaved(slice, rate, channels);
        plain.push_interleaved(slice, rate, channels);
        pushed = end;
        // Far more than one frame: the playhead stops at the newest sample.
        analyzer.advance(Duration::from_secs(1));
        plain.advance(Duration::from_secs(1));
        // What the app did before the voice spectrum existed, for the cost comparison.
        let started = Instant::now();
        let reference = plain.stereo_bands();
        plain_time += started.elapsed();
        let mut spectrum = VoiceSpectrum::ZERO;
        let started = Instant::now();
        let bands = analyzer.stereo_bands_with_voice(&mut spectrum);
        voice_time += started.elapsed();
        assert_eq!(
            bands, reference,
            "the voice spectrum must not change the bands"
        );
        let Some(bands) = bands else {
            out.extend_from_slice(&[0; STEREO_BANDS]);
            melody.extend_from_slice(&[0u8; 16]);
            onsets.extend_from_slice(&[0u8; 48]);
            if write_voice {
                voice.extend_from_slice(&[0u8; VOICE_BINS * 8]);
            }
            continue;
        };
        counted += 1;
        out.extend_from_slice(&bands);
        let started = Instant::now();
        let result = tracker.step(&spectrum, dt, &melody_params);
        melody_time += started.elapsed();
        for value in [
            result.level,
            result.position,
            result.confidence,
            result.pitch_hz,
        ] {
            melody.extend_from_slice(&value.to_le_bytes());
        }
        let started = Instant::now();
        let levels = mixed_targets(&bands, 100.0);
        let beat = detector.step(&levels, dt, &onset_params);
        onset_time += started.elapsed();
        for group in beat.groups().into_iter().chain([detector.drums().snare]) {
            for value in [
                f32::from(u8::from(group.onset)),
                group.strength,
                group.energy,
            ] {
                onsets.extend_from_slice(&value.to_le_bytes());
            }
        }
        if write_voice {
            for value in spectrum.centre.iter().chain(spectrum.fast.iter()) {
                voice.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
    std::fs::write(&args[4], &out).expect("write bands");
    std::fs::write(format!("{}.melody", args[4]), &melody).expect("write melody");
    std::fs::write(format!("{}.onsets", args[4]), &onsets).expect("write onsets");
    if write_voice {
        std::fs::write(format!("{}.voice", args[4]), &voice).expect("write voice");
    }
    let micros = |time: Duration| time.as_secs_f64() * 1e6 / f64::from(counted.max(1));
    println!(
        "frames {frames} rate {rate} fps {fps} us/frame: stereo_bands {:.1} with_voice {:.1} melody {:.2} onset {:.2}",
        micros(plain_time),
        micros(voice_time),
        micros(melody_time),
        micros(onset_time)
    );
}
