//! The source format shown in the spectrogram info row: codec, source rate, source bit depth and bitrate of a file,
//! and nothing (not an error) for a file that cannot be read.

use std::fs;
use std::path::{Path, PathBuf};

use player_dsd::testing::build_dsf;
use player_tags::{read_source_format, SourceFormat};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../player-audio-windows/tests/fixtures")
        .join(name)
}

#[test]
fn flac_and_wav_report_codec_rate_and_source_bit_depth() {
    let flac = read_source_format(&fixture("seek-tone.flac"));
    assert_eq!(
        flac.codec.as_deref().map(str::to_lowercase).as_deref(),
        Some("flac")
    );
    assert!(flac.sample_rate_hz.is_some_and(|rate| rate > 0));
    assert!(flac.bit_depth.is_some_and(|depth| depth > 0));
    let wav = read_source_format(&fixture("seek-tone.wav"));
    assert!(wav.codec.is_some());
    assert!(wav.bit_depth.is_some());
}

#[test]
fn a_lossy_file_has_no_bit_depth() {
    let mp3 = read_source_format(&fixture("seek-tone.mp3"));
    assert_eq!(
        mp3.codec.as_deref().map(str::to_lowercase).as_deref(),
        Some("mp3")
    );
    assert!(mp3.sample_rate_hz.is_some());
    assert_eq!(mp3.bit_depth, None);
}

#[test]
fn dsf_reports_the_dsd_rate_not_an_analysis_rate() {
    let directory = std::env::temp_dir().join(format!("moe-source-format-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("tone.dsf");
    fs::write(
        &path,
        build_dsf(2_822_400, 8_000, 4096, true, &[vec![0x69; 1000]]),
    )
    .unwrap();
    let dsf = read_source_format(&path);
    assert_eq!(dsf.sample_rate_hz, Some(2_822_400));
    assert!(dsf
        .codec
        .is_some_and(|codec| codec.to_lowercase().contains("dsd")));
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn an_unreadable_file_gives_the_empty_format() {
    assert_eq!(
        read_source_format(&fixture("does-not-exist.flac")),
        SourceFormat::default()
    );
}
