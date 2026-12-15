//! Every format the player plays gets a spectrogram with the same decoder on Windows and Android: formats whose
//! Symphonia feature only Windows playback used to enable (AIFF, MP2), and Opus in Matroska/WebM (libopus).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use player_tags::{render_spectrogram, Spectrogram, SpectrogramOptions};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn render(path: &Path) -> Spectrogram {
    let options = SpectrogramOptions {
        columns: 32,
        height: 512,
        ..SpectrogramOptions::default()
    };
    render_spectrogram(path, options, &AtomicBool::new(false))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The frequency of the brightest row of the middle column (linear axis up to Nyquist).
fn peak_hz(image: &Spectrogram) -> f64 {
    let column = image.columns / 2;
    let brightest = (0..image.height)
        .max_by_key(|row| image.levels[(row * image.columns + column) as usize])
        .unwrap();
    (1.0 - (f64::from(brightest) + 0.5) / f64::from(image.height))
        * f64::from(image.max_frequency_hz)
}

fn assert_tone(image: &Spectrogram, rate: u32, duration_ms: u64, name: &str) {
    assert_tone_channels(image, rate, 1, duration_ms, name);
}

fn assert_tone_channels(
    image: &Spectrogram,
    rate: u32,
    channels: u32,
    duration_ms: u64,
    name: &str,
) {
    assert_eq!(
        (image.sample_rate, image.channels),
        (rate, channels),
        "{name}"
    );
    assert!(
        image.duration_ms.abs_diff(duration_ms) <= 60,
        "{name}: {} ms",
        image.duration_ms
    );
    let hz = peak_hz(image);
    assert!((hz - 1_000.0).abs() < 150.0, "{name}: peak at {hz} Hz");
}

/// A 16-bit mono AIFF file of one second of a 1 kHz sine at 44.1 kHz.
fn write_aiff(path: &Path) {
    let frames = 44_100_u32;
    let mut bytes = Vec::new();
    let ssnd_size = 8 + frames * 2;
    bytes.extend_from_slice(b"FORM");
    bytes.extend_from_slice(&(4 + 8 + 18 + 8 + ssnd_size).to_be_bytes());
    bytes.extend_from_slice(b"AIFFCOMM");
    bytes.extend_from_slice(&18_u32.to_be_bytes());
    bytes.extend_from_slice(&1_u16.to_be_bytes());
    bytes.extend_from_slice(&frames.to_be_bytes());
    bytes.extend_from_slice(&16_u16.to_be_bytes());
    // 44100 as an 80-bit IEEE extended float.
    bytes.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    bytes.extend_from_slice(b"SSND");
    bytes.extend_from_slice(&ssnd_size.to_be_bytes());
    bytes.extend_from_slice(&[0; 8]);
    for i in 0..frames {
        let value = (0.5
            * (2.0 * std::f64::consts::PI * 1_000.0 * f64::from(i) / 44_100.0).sin()
            * 32_767.0) as i16;
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn aiff_has_a_spectrogram() {
    let directory =
        std::env::temp_dir().join(format!("moe-aiff-spectrogram-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for name in ["tone.aiff", "tone.aif"] {
        let path = directory.join(name);
        write_aiff(&path);
        assert_tone(&render(&path), 44_100, 1_000, name);
    }
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn mp2_has_a_spectrogram() {
    // One second of 1 kHz, mono 48 kHz, 32 kbit/s (ffmpeg's mp2 encoder).
    assert_tone(&render(&fixture("tone-1khz.mp2")), 48_000, 1_000, "mp2");
}

#[test]
fn opus_in_matroska_and_webm_decodes_with_libopus() {
    // One second of 1 kHz, mono, 16 kbit/s (ffmpeg with libopus), pre-skip dropped as for Ogg Opus.
    let mka = fixture("tone-1khz-opus.mka");
    assert_tone(&render(&mka), 48_000, 1_000, "mka");
    let directory =
        std::env::temp_dir().join(format!("moe-webm-spectrogram-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let webm = directory.join("tone.webm");
    std::fs::copy(&mka, &webm).unwrap();
    assert_tone(&render(&webm), 48_000, 1_000, "webm");
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn flac_in_matroska_uses_container_time_base() {
    // Matroska reports duration in container ticks (1 ms), not PCM sample frames; a 1 s 48 kHz
    // FLAC track in MKV must render the full 1,000 ms rather than 1,000 / 48,000 = 20 ms.
    assert_tone(
        &render(&fixture("tone-1khz-flac.mkv")),
        48_000,
        1_000,
        "mkv-flac",
    );
}

#[test]
fn m4a_with_utf8_one_byte_gnre_atom_renders_spectrogram() {
    assert_tone_channels(
        &render(&fixture("tone-1khz-aac-text-gnre.m4a")),
        44_100,
        2,
        1_000,
        "m4a-text-gnre",
    );
}
