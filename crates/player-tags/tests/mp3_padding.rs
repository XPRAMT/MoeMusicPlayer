//! An MP3 whose ID3v2 tag is followed by zero padding outside the tag's declared size (some tag editors leave it) can be
//! saved: lofty reads such a file by its extension but finds no format in its content when writing, so the save used to
//! fail with "failed to write to file".

use std::fs;
use std::path::PathBuf;

use player_tags::{read_details, write_edit, TagEdit};

fn temp_dir(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "moe-tags-mp3-padding-{name}-{}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).unwrap();
    directory
}

/// Ten MPEG-1 Layer III frames (128 kbit/s, 44.1 kHz, 417 bytes each).
fn mpeg_frames() -> Vec<u8> {
    let mut frames = Vec::new();
    for _ in 0..10 {
        let mut frame = vec![0_u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        frames.extend_from_slice(&frame);
    }
    frames
}

fn edit_with_title(path: &std::path::Path, title: &str) -> TagEdit {
    let mut edit = TagEdit {
        fields: read_details(path).unwrap().fields,
        ..TagEdit::default()
    };
    edit.fields.title = title.to_owned();
    edit
}

/// Bytes after the ID3v2 tag declared by the header.
fn audio_start(bytes: &[u8]) -> usize {
    let size = (usize::from(bytes[6] & 0x7F) << 21)
        | (usize::from(bytes[7] & 0x7F) << 14)
        | (usize::from(bytes[8] & 0x7F) << 7)
        | usize::from(bytes[9] & 0x7F);
    10 + size
}

#[test]
fn zero_padding_between_the_tag_and_the_first_frame_does_not_stop_a_save() {
    let directory = temp_dir("padded");
    let path = directory.join("padded.mp3");
    fs::write(&path, mpeg_frames()).unwrap();
    // A first save writes a normal ID3v2.4 tag in front of the frames.
    write_edit(&path, &edit_with_title(&path, "第一次")).unwrap();
    // Padding after the declared tag, as some editors leave it.
    let bytes = fs::read(&path).unwrap();
    let start = audio_start(&bytes);
    let mut padded = bytes[..start].to_vec();
    padded.extend(std::iter::repeat_n(0_u8, 7411));
    padded.extend_from_slice(&bytes[start..]);
    fs::write(&path, &padded).unwrap();

    let details = write_edit(&path, &edit_with_title(&path, "第二次"))
        .unwrap_or_else(|error| panic!("saving a padded MP3 failed: {error}"));
    assert_eq!(details.fields.title, "第二次");
    let saved = fs::read(&path).unwrap();
    let saved_start = audio_start(&saved);
    assert_eq!(
        &saved[saved_start..],
        &mpeg_frames()[..],
        "the audio frames are kept byte for byte and the padding is gone"
    );
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn a_file_without_padding_is_saved_as_before() {
    let directory = temp_dir("plain");
    let path = directory.join("plain.mp3");
    fs::write(&path, mpeg_frames()).unwrap();
    write_edit(&path, &edit_with_title(&path, "甲")).unwrap();
    let details = write_edit(&path, &edit_with_title(&path, "乙")).unwrap();
    assert_eq!(details.fields.title, "乙");
    let saved = fs::read(&path).unwrap();
    assert_eq!(&saved[audio_start(&saved)..], &mpeg_frames()[..]);
    let _ = fs::remove_dir_all(&directory);
}
