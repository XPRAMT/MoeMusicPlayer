use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::{ItemKey, TagExt};
use lofty::tag::{MergeTag, SplitTag, Tag, TagType};
use serde::{Deserialize, Serialize};

use crate::ape_cover::{ape_front_cover_of_path, is_ape_family, read_ape_tag};
use crate::cover::{prepare_cover, CoverOptions, PreparedCover};

/// Common editable fields. Empty string means "absent".
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagFields {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub composer: String,
    pub genre: String,
    pub track_number: String,
    pub track_total: String,
    pub disc_number: String,
    pub disc_total: String,
    pub date: String,
    pub lyrics: String,
}

type FieldAccess = (
    ItemKey,
    fn(&TagFields) -> &String,
    fn(&mut TagFields) -> &mut String,
);

const FIELD_KEYS: [FieldAccess; 12] = [
    (ItemKey::TrackTitle, |f| &f.title, |f| &mut f.title),
    (ItemKey::TrackArtist, |f| &f.artist, |f| &mut f.artist),
    (ItemKey::AlbumTitle, |f| &f.album, |f| &mut f.album),
    (
        ItemKey::AlbumArtist,
        |f| &f.album_artist,
        |f| &mut f.album_artist,
    ),
    (ItemKey::Composer, |f| &f.composer, |f| &mut f.composer),
    (ItemKey::Genre, |f| &f.genre, |f| &mut f.genre),
    (
        ItemKey::TrackNumber,
        |f| &f.track_number,
        |f| &mut f.track_number,
    ),
    (
        ItemKey::TrackTotal,
        |f| &f.track_total,
        |f| &mut f.track_total,
    ),
    (
        ItemKey::DiscNumber,
        |f| &f.disc_number,
        |f| &mut f.disc_number,
    ),
    (ItemKey::DiscTotal, |f| &f.disc_total, |f| &mut f.disc_total),
    (ItemKey::RecordingDate, |f| &f.date, |f| &mut f.date),
    (ItemKey::Lyrics, |f| &f.lyrics, |f| &mut f.lyrics),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioProperties {
    pub duration_ms: u64,
    pub overall_bitrate_kbps: Option<u32>,
    pub audio_bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverInfo {
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackDetails {
    pub path: String,
    pub file_name: String,
    pub file_size: u64,
    pub modified_unix_ms: Option<u64>,
    /// File creation time when the platform reports it (Windows); `None` otherwise.
    pub created_unix_ms: Option<u64>,
    /// The two times are absolute instants (NTFS, ReFS, Android internal storage, SMB, WebDAV), so the panel shows them
    /// in local time without a zone; `false` when they may be a wall-clock time without one (FAT, exFAT, an SD card,
    /// unknown), and the panel adds the UTC offset (`file_times`).
    #[serde(default)]
    pub times_absolute: bool,
    pub format: String,
    /// e.g. "ID3v2.3", "VorbisComments", "MP4 ilst"; empty when no tag.
    pub tag_format: String,
    pub read_only: bool,
    pub read_only_reason: Option<String>,
    /// The file is on a remote server, not on this device (it has no local folder to open).
    #[serde(default)]
    pub remote: bool,
    pub fields: TagFields,
    pub properties: AudioProperties,
    pub cover: Option<CoverInfo>,
}

/// Staged edit applied on Save. `fields` is the full desired state of the common fields
/// (empty = remove); only fields that differ from the file are touched.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagEdit {
    pub fields: TagFields,
    /// Replacement cover image bytes (any decodable image).
    #[serde(default)]
    pub replace_cover: Option<Vec<u8>>,
    #[serde(default)]
    pub remove_cover: bool,
    #[serde(default)]
    pub cover_options: CoverOptions,
}

/// The formats whose tags are only shown (the capability table decides): DFF and Matroska.
fn is_read_only_format(path: &Path) -> bool {
    !player_formats::tag_write_supported(path)
}

fn is_matroska(path: &Path) -> bool {
    player_formats::format_of_path(path)
        .is_some_and(|format| format.id == player_formats::FormatId::Matroska)
}

fn read_only_message(path: &Path) -> String {
    if is_matroska(path) {
        "Matroska 目前僅支援唯讀（ADR 0013）".to_owned()
    } else {
        "DFF 目前僅支援唯讀（ADR 0013 D10）".to_owned()
    }
}

/// The scan reader's view of the file: the properties and the date the library shows (ADR 0040). `None` when it cannot
/// read the file.
fn shared_metadata(path: &Path) -> Option<player_track_metadata::TrackMetadata> {
    player_track_metadata::read_track_metadata(&player_track_metadata::PathSource(path)).ok()
}

/// The source format of a file as the scan reader sees it (the spectrogram's info row shows it like the Now Playing top
/// bar). Every field is `None` when the file cannot be read; bit depth is the source depth only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceFormat {
    pub codec: Option<String>,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_bps: Option<u32>,
}

/// Read the source format of `path`; an unreadable file gives the empty format instead of an error.
pub fn read_source_format(path: &Path) -> SourceFormat {
    shared_metadata(path)
        .map(|metadata| SourceFormat {
            codec: metadata.codec,
            sample_rate_hz: metadata.sample_rate_hz,
            bit_depth: metadata.bit_depth,
            bitrate_bps: metadata.bitrate_bps,
        })
        .unwrap_or_default()
}

/// A Matroska file: nothing is written back, so the panel shows what the scan reader finds.
fn fill_matroska_details(details: &mut TrackDetails, path: &Path) -> Result<(), String> {
    let metadata = shared_metadata(path).ok_or_else(|| "讀取標籤失敗".to_owned())?;
    details.format = "MKA".to_owned();
    details.fields.title = metadata.title.unwrap_or_default();
    details.fields.artist = metadata.artist.unwrap_or_default();
    details.fields.album = metadata.album.unwrap_or_default();
    details.fields.album_artist = metadata.album_artist.unwrap_or_default();
    details.fields.track_number = metadata
        .track_number
        .map(|n| n.to_string())
        .unwrap_or_default();
    details.fields.disc_number = metadata
        .disc_number
        .map(|n| n.to_string())
        .unwrap_or_default();
    details.fields.date = metadata.release_date.unwrap_or_default();
    let bitrate_kbps = metadata.bitrate_bps.map(|bps| bps / 1000);
    details.properties = AudioProperties {
        duration_ms: metadata.duration_ms.unwrap_or_default(),
        overall_bitrate_kbps: bitrate_kbps,
        audio_bitrate_kbps: bitrate_kbps,
        sample_rate: metadata.sample_rate_hz,
        bit_depth: metadata.bit_depth,
        channels: None,
    };
    details.tag_format = "Matroska".to_owned();
    Ok(())
}

fn id3v2_version(path: &Path) -> Option<u8> {
    let mut header = [0u8; 4];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    (&header[..3] == b"ID3").then_some(header[3])
}

fn file_meta(path: &Path) -> Result<(u64, Option<u64>, Option<u64>), String> {
    let meta = fs::metadata(path).map_err(|e| format!("無法讀取檔案資訊：{e}"))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    let created = match meta.created() {
        Ok(time) => time
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as u64),
        Err(error) => {
            // Not every file system keeps a creation time (Android's user storage, a FUSE mount, reports none).
            eprintln!("[details] no creation time for {}: {error}", path.display());
            None
        }
    };
    Ok((meta.len(), modified, created))
}

/// Human-readable tag format label (e.g. "Vorbis Comments" instead of `VorbisComments`).
fn friendly_tag_type(tag_type: TagType) -> String {
    match tag_type {
        TagType::VorbisComments => "Vorbis Comments".to_owned(),
        TagType::Mp4Ilst => "MP4 (iTunes ilst)".to_owned(),
        TagType::Ape => "APEv2".to_owned(),
        TagType::Id3v1 => "ID3v1".to_owned(),
        TagType::RiffInfo => "RIFF INFO".to_owned(),
        TagType::AiffText => "AIFF Text".to_owned(),
        other => format!("{other:?}"),
    }
}

/// ID3v2 cannot hold `ItemKey::Lyrics`; lyrics (including LRC text) go to USLT there.
fn effective_key(key: ItemKey, tag_type: TagType) -> ItemKey {
    if key == ItemKey::Lyrics && tag_type == TagType::Id3v2 {
        ItemKey::UnsyncLyrics
    } else {
        key
    }
}

/// Tag type we read from and write to. WAV uses its ID3v2 chunk (RIFF INFO lacks lyrics,
/// album artist, etc.).
fn target_tag_type(file: &lofty::file::TaggedFile) -> TagType {
    if file.file_type() == FileType::Wav {
        TagType::Id3v2
    } else {
        file.primary_tag_type()
    }
}

fn front_cover(tag: &Tag) -> Option<&Picture> {
    tag.pictures()
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| tag.pictures().first())
}

/// Read the front cover bytes and mime type (for export).
pub fn read_cover(path: &Path) -> Result<Option<(Vec<u8>, String)>, String> {
    let dsd_tag;
    let file;
    let tag = if is_dsd(path) {
        dsd_tag = player_dsd::id3::read_dsf(path)
            .map_err(|e| e.to_string())?
            .1;
        dsd_tag.as_ref()
    } else if is_read_only_format(path) {
        return Ok(None);
    } else {
        file = lofty::read_from_path(path).map_err(|e| format!("讀取標籤失敗：{e}"))?;
        file.primary_tag().or_else(|| file.first_tag())
    };
    let ape_cover = match tag.and_then(front_cover) {
        Some(_) => None,
        None => ape_front_cover_of_path(path),
    };
    let cover = tag.and_then(front_cover).or(ape_cover.as_ref());
    Ok(cover.map(|p| {
        let mime = p
            .mime_type()
            .map(|m| m.as_str().to_owned())
            .unwrap_or_else(|| sniff_mime(p.data()).to_owned());
        (p.data().to_vec(), mime)
    }))
}

fn sniff_mime(data: &[u8]) -> &'static str {
    match image::guess_format(data) {
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        Ok(image::ImageFormat::Bmp) => "image/bmp",
        _ => "image/jpeg",
    }
}

fn is_dsd(path: &Path) -> bool {
    player_formats::decode_engine(path) == player_formats::DecodeEngine::Dsd
}

/// DSF properties from the file header and tag fields from its trailing ID3v2 tag (read-only).
fn fill_dsf_details(details: &mut TrackDetails, path: &Path) -> Result<(), String> {
    let (info, tag) = player_dsd::id3::read_dsf(path).map_err(|e| e.to_string())?;
    details.format = info.rate_name();
    let duration_ms = info.duration().as_millis() as u64;
    let bitrate_kbps = info.sample_rate.saturating_mul(u32::from(info.channels)) / 1000;
    details.properties = AudioProperties {
        duration_ms,
        overall_bitrate_kbps: Some(bitrate_kbps),
        audio_bitrate_kbps: Some(bitrate_kbps),
        sample_rate: Some(info.sample_rate),
        bit_depth: Some(1),
        channels: u8::try_from(info.channels).ok(),
    };
    if let Some(tag) = tag.as_ref() {
        details.tag_format = "ID3v2".to_owned();
        for (key, _, get_mut) in FIELD_KEYS.iter() {
            if let Some(value) = tag.get_string(effective_key(*key, tag.tag_type())) {
                *get_mut(&mut details.fields) = value.to_owned();
            }
        }
        if let Some(pic) = front_cover(tag) {
            let (width, height) = image::load_from_memory(pic.data())
                .map(|i| (i.width(), i.height()))
                .unwrap_or((0, 0));
            details.cover = Some(CoverInfo {
                mime: pic
                    .mime_type()
                    .map(|m| m.as_str().to_owned())
                    .unwrap_or_else(|| sniff_mime(pic.data()).to_owned()),
                width,
                height,
                bytes: pic.data().len() as u64,
            });
        }
    }
    Ok(())
}

/// lofty reports a DSD-in-WavPack file the way the container stores it: a tenth of the 1-bit rate (352.8 kHz for DSD64)
/// and 8 bits per sample. The panel shows what the audio is, like it does for a DSF: the 1-bit rate, 1 bit, and the
/// raw bit stream's rate as the bitrate.
fn fill_wavpack_dsd_properties(properties: &mut AudioProperties, path: &Path) {
    let Ok(reader) = player_wavpack::WavPackReader::open_path(path) else {
        return;
    };
    let info = reader.info();
    if !info.dsd {
        return;
    }
    let bit_rate_kbps = info
        .native_sample_rate
        .saturating_mul(u32::from(info.channels))
        / 1000;
    properties.sample_rate = Some(info.native_sample_rate);
    properties.bit_depth = Some(1);
    properties.overall_bitrate_kbps = Some(bit_rate_kbps);
    properties.audio_bitrate_kbps = Some(bit_rate_kbps);
}

/// The full name of a WavPack file's kind (the library lists use the short labels WVDSD, WVLL and WVL): DSD, lossless,
/// or lossy (a hybrid file without its correction file). A file that cannot be read keeps the plain `WV`.
fn wavpack_format_name(path: &Path) -> String {
    match player_wavpack::summarize(path).map(|summary| summary.codec) {
        Some("WVDSD") => "WavPack DSD".to_owned(),
        Some("WVLL") => "WavPack Lossless".to_owned(),
        Some("WVL") => "WavPack Loss".to_owned(),
        _ => "WV".to_owned(),
    }
}

/// Short uppercase container name shown in the details panel (matches the app's codec labels:
/// MP3, FLAC, WAV, ...). MP4 audio keeps its file extension (M4A / MP4 / M4B).
fn format_name(file_type: FileType, path: &Path) -> String {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    match file_type {
        FileType::Mpeg => "MP3".to_owned(),
        FileType::Flac => "FLAC".to_owned(),
        FileType::Wav => "WAV".to_owned(),
        FileType::Aiff => "AIFF".to_owned(),
        FileType::Aac => "AAC".to_owned(),
        FileType::Ape => "APE".to_owned(),
        FileType::Opus => "OPUS".to_owned(),
        FileType::Vorbis => "OGG".to_owned(),
        FileType::Speex => "SPEEX".to_owned(),
        FileType::WavPack => wavpack_format_name(path),
        FileType::Mpc => "MPC".to_owned(),
        FileType::Mp4 if !extension.is_empty() => extension,
        FileType::Mp4 => "MP4".to_owned(),
        other => format!("{other:?}").to_uppercase(),
    }
}

pub fn read_details(path: &Path) -> Result<TrackDetails, String> {
    let (file_size, modified_unix_ms, created_unix_ms) = file_meta(path)?;
    let mut details = TrackDetails {
        path: path.to_string_lossy().into_owned(),
        file_name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        file_size,
        modified_unix_ms,
        created_unix_ms,
        times_absolute: crate::file_times::times_absolute(path),
        format: path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default(),
        tag_format: String::new(),
        read_only: false,
        read_only_reason: None,
        remote: false,
        fields: TagFields::default(),
        properties: AudioProperties::default(),
        cover: None,
    };
    if is_dsd(path) {
        // DSF: properties from the header, tag from the trailing ID3v2; editable (ADR 0013 D10, revised).
        fill_dsf_details(&mut details, path)?;
        return Ok(details);
    }
    if is_read_only_format(path) {
        details.read_only = true;
        details.read_only_reason = Some(read_only_message(path));
        if is_matroska(path) {
            fill_matroska_details(&mut details, path)?;
        }
        return Ok(details);
    }
    let file = lofty::read_from_path(path).map_err(|e| format!("讀取標籤失敗：{e}"))?;
    let shared = shared_metadata(path);
    details.format = format_name(file.file_type(), path);
    if shared.as_ref().and_then(|m| m.codec.as_deref()) == Some("ALAC") {
        details.format = "ALAC".to_owned();
    }
    let p = file.properties();
    details.properties = AudioProperties {
        duration_ms: p.duration().as_millis() as u64,
        overall_bitrate_kbps: p.overall_bitrate(),
        audio_bitrate_kbps: p.audio_bitrate(),
        sample_rate: p.sample_rate(),
        bit_depth: p.bit_depth(),
        channels: p.channels(),
    };
    // The bit depth is the one the library shows: the encoded depth of a lossless file, none for a lossy one.
    if let Some(metadata) = &shared {
        details.properties.bit_depth = metadata.bit_depth;
    }
    if file.file_type() == FileType::WavPack {
        fill_wavpack_dsd_properties(&mut details.properties, path);
    }
    let target = target_tag_type(&file);
    if let Some(tag) = file
        .tag(target)
        .or_else(|| file.primary_tag())
        .or_else(|| file.first_tag())
    {
        details.tag_format = match (tag.tag_type(), id3v2_version(path)) {
            (TagType::Id3v2, Some(v)) => format!("ID3v2.{v}"),
            (TagType::Id3v2, None) => "ID3v2".to_owned(),
            (t, _) => friendly_tag_type(t),
        };
        for (key, _, get_mut) in FIELD_KEYS.iter() {
            if let Some(value) = tag.get_string(effective_key(*key, tag.tag_type())) {
                *get_mut(&mut details.fields) = value.to_owned();
            }
        }
        // Lofty cuts a date written without zero padding (2024-2-9) to 2024-02; the scan reader keeps the day.
        if let Some(full) = shared.as_ref().and_then(|m| m.release_date.as_deref()) {
            let shown = &details.fields.date;
            if !shown.is_empty() && full.len() > shown.len() && full.starts_with(shown.as_str()) {
                details.fields.date = full.to_owned();
            }
        }
        let ape_cover = match front_cover(tag) {
            Some(_) => None,
            None => ape_front_cover_of_path(path),
        };
        let cover = front_cover(tag).or(ape_cover.as_ref());
        if let Some(pic) = cover {
            let (width, height) = image::load_from_memory(pic.data())
                .map(|i| (i.width(), i.height()))
                .unwrap_or((0, 0));
            details.cover = Some(CoverInfo {
                mime: pic
                    .mime_type()
                    .map(|m| m.as_str().to_owned())
                    .unwrap_or_else(|| sniff_mime(pic.data()).to_owned()),
                width,
                height,
                bytes: pic.data().len() as u64,
            });
        }
    }
    Ok(details)
}

fn temp_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".moetmp-{name}"))
}

/// The original file's creation time, read before the edit (Windows only: the library shows it as 新增時間; other
/// platforms cannot set it, so it is not read there).
fn original_creation_time(path: &Path) -> Option<SystemTime> {
    if !cfg!(windows) {
        return None;
    }
    match fs::metadata(path).and_then(|meta| meta.created()) {
        Ok(time) => Some(time),
        Err(error) => {
            eprintln!(
                "[details] cannot keep the creation time of {}: reading it failed: {error}",
                path.display()
            );
            None
        }
    }
}

/// Replace the original with the written temp file. On Windows the temp file first gets the original's creation time
/// (`created`), so saving tags does not change it; after the rename it is read back and checked. Keeping it is best
/// effort: a file system that cannot store or set it only logs a warning, the save itself still succeeds.
fn replace_original(temp: &Path, path: &Path, created: Option<SystemTime>) -> Result<(), String> {
    #[cfg(windows)]
    if let Some(created) = created {
        use std::os::windows::fs::FileTimesExt;
        let set = fs::OpenOptions::new()
            .write(true)
            .open(temp)
            .and_then(|file| file.set_times(fs::FileTimes::new().set_created(created)));
        if let Err(error) = set {
            eprintln!(
                "[details] cannot keep the creation time of {}: setting it failed: {error}",
                path.display()
            );
        }
    }
    fs::rename(temp, path).map_err(|e| format!("取代原檔失敗（檔案可能被占用）：{e}"))?;
    if let Some(created) = created {
        let kept = fs::metadata(path).and_then(|meta| meta.created());
        match kept {
            Ok(now) if same_to_file_system_resolution(now, created) => {}
            Ok(now) => eprintln!(
                "[details] creation time of {} not kept: {now:?} instead of {created:?}",
                path.display()
            ),
            Err(error) => eprintln!(
                "[details] creation time of {} not checked: {error}",
                path.display()
            ),
        }
    }
    Ok(())
}

/// FAT and exFAT store creation times in 10 ms steps (NTFS in 100 ns); anything closer than that counts as kept.
fn same_to_file_system_resolution(a: SystemTime, b: SystemTime) -> bool {
    let difference = a.duration_since(b).or_else(|_| b.duration_since(a));
    difference.is_ok_and(|d| d < std::time::Duration::from_millis(10))
}

/// Apply a staged edit atomically: copy to a sibling temp file (`.moetmp-<name>`, same extension so the format is detected), write tags there (MP3 as
/// ID3v2.4), verify by re-reading, then rename over the original. The file's mtime is
/// updated normally; on Windows its creation time is kept (see `replace_original`). On failure the original is untouched.
pub fn write_edit(path: &Path, edit: &TagEdit) -> Result<TrackDetails, String> {
    if is_read_only_format(path) {
        return Err(read_only_message(path));
    }
    let cover = match &edit.replace_cover {
        Some(bytes) => Some(prepare_cover(bytes, edit.cover_options)?),
        None => None,
    };
    let temp = temp_path_for(path);
    // Read before anything is written: the temp file gets a new creation time, and the original's is put back on it.
    let created = original_creation_time(path);
    let result = (|| {
        if is_dsd(path) {
            return write_dsf_edit(path, &temp, edit, cover.as_ref(), created);
        }
        fs::copy(path, &temp).map_err(|e| format!("建立暫存檔失敗：{e}"))?;
        trim_zero_padding_after_id3v2(&temp)?;
        if let Some(file_type) = FileType::from_path(&temp).filter(|t| is_ape_family(*t)) {
            write_ape_edit(&temp, file_type, edit, cover.as_ref())?;
            lofty::read_from_path(&temp).map_err(|e| format!("寫入後驗證失敗：{e}"))?;
            replace_original(&temp, path, created)?;
            return Ok(());
        }
        let mut file = lofty::read_from_path(&temp).map_err(|e| format!("讀取標籤失敗：{e}"))?;
        let tag_type = target_tag_type(&file);
        if file.tag(tag_type).is_none() {
            file.insert_tag(Tag::new(tag_type));
        }
        let tag = file.tag_mut(tag_type).ok_or("無法建立標籤")?;
        apply_edit_to_tag(tag, tag_type, edit, cover.as_ref())?;
        // Default WriteOptions write ID3v2.4 (decision D3: always upgrade MP3 to v2.4).
        tag.save_to_path(&temp, WriteOptions::default())
            .map_err(|e| format!("寫入標籤失敗：{e}"))?;
        // Verify the temp file still parses before replacing the original.
        lofty::read_from_path(&temp).map_err(|e| format!("寫入後驗證失敗：{e}"))?;
        replace_original(&temp, path, created)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    read_details(path)
}

/// Remove zero bytes that sit between an ID3v2 tag (as its header declares it) and the data after it. Some tag editors
/// leave such padding outside the tag's declared size; lofty then reads the file by its extension but finds no format in
/// its content when writing, and the save fails. The padding is neither tag nor audio, and the tag is rewritten anyway.
/// Works on the temporary copy only; a file without an ID3v2 header, without such padding, or made only of zeros after
/// the tag is left as it is.
fn trim_zero_padding_after_id3v2(temp: &Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom, Write};

    let io_error = |e: std::io::Error| format!("整理暫存檔失敗：{e}");
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(temp)
        .map_err(io_error)?;
    let mut header = [0_u8; 10];
    if file.read_exact(&mut header).is_err()
        || &header[..3] != b"ID3"
        || header[6..10].iter().any(|byte| byte & 0x80 != 0)
    {
        return Ok(());
    }
    let size = (u64::from(header[6]) << 21)
        | (u64::from(header[7]) << 14)
        | (u64::from(header[8]) << 7)
        | u64::from(header[9]);
    // A footer (ID3v2.4 flag 0x10) is 10 bytes more.
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    let end = 10 + size + footer;
    let length = file.metadata().map_err(io_error)?.len();
    if end >= length {
        return Ok(());
    }
    file.seek(SeekFrom::Start(end)).map_err(io_error)?;
    let mut zeros = 0_u64;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            // Nothing but zeros up to the end: not padding in front of data.
            return Ok(());
        }
        match buffer[..read].iter().position(|byte| *byte != 0) {
            Some(first) => {
                zeros += first as u64;
                break;
            }
            None => zeros += read as u64,
        }
    }
    if zeros == 0 {
        return Ok(());
    }
    // Move the rest of the file down over the padding, then cut the end.
    let mut read_at = end + zeros;
    let mut write_at = end;
    while read_at < length {
        file.seek(SeekFrom::Start(read_at)).map_err(io_error)?;
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            break;
        }
        file.seek(SeekFrom::Start(write_at)).map_err(io_error)?;
        file.write_all(&buffer[..read]).map_err(io_error)?;
        read_at += read as u64;
        write_at += read as u64;
    }
    file.set_len(write_at).map_err(io_error)?;
    file.flush().map_err(io_error)
}

/// WavPack and Monkey's Audio: edit the file's own `ApeTag`. lofty's generic `Tag` neither carries the covers of an
/// APEv2 tag nor writes pictures back, so the existing cover items stay in the `ApeTag` (and are dropped only when the
/// edit replaces or removes the cover) and the new cover is added as a `Cover Art (Front)` item.
fn write_ape_edit(
    temp: &Path,
    file_type: FileType,
    edit: &TagEdit,
    cover: Option<&PreparedCover>,
) -> Result<(), String> {
    let mut ape = {
        let mut file = fs::File::open(temp).map_err(|e| format!("讀取標籤失敗：{e}"))?;
        read_ape_tag(&mut std::io::BufReader::new(&mut file), file_type).unwrap_or_default()
    };
    if edit.remove_cover || cover.is_some() {
        ape.remove("Cover Art (Front)");
        ape.remove("Cover Art (Other)");
    }
    let (remainder, mut tag) = ape.split_tag();
    apply_edit_to_tag(&mut tag, TagType::Ape, edit, cover)?;
    remainder
        .merge_tag(tag)
        .save_to_path(temp, WriteOptions::default())
        .map_err(|e| format!("寫入標籤失敗：{e}"))
}

/// Apply the staged field and cover changes to a tag (shared by every format).
fn apply_edit_to_tag(
    tag: &mut Tag,
    tag_type: TagType,
    edit: &TagEdit,
    cover: Option<&PreparedCover>,
) -> Result<(), String> {
    for (key, get, _) in FIELD_KEYS.iter() {
        let key = &effective_key(*key, tag_type);
        let desired = get(&edit.fields);
        let current = tag.get_string(*key).unwrap_or("");
        if desired == current {
            continue;
        }
        if desired.is_empty() {
            tag.remove_key(*key);
        } else if !tag.insert_text(*key, desired.clone()) {
            return Err(format!("此格式不支援欄位 {key:?}"));
        }
    }
    if edit.remove_cover || cover.is_some() {
        tag.remove_picture_type(PictureType::CoverFront);
        // Single-cover model: drop an untyped "Other" cover too so the new one is used.
        tag.remove_picture_type(PictureType::Other);
    }
    if let Some(cover) = cover {
        let mime = if cover.mime == "image/jpeg" {
            MimeType::Jpeg
        } else {
            MimeType::Png
        };
        tag.push_picture(
            Picture::unchecked(cover.data.clone())
                .pic_type(PictureType::CoverFront)
                .mime_type(mime)
                .build(),
        );
    }
    Ok(())
}

/// DSF: rewrite the file with its trailing ID3v2.4 tag replaced (audio untouched, header pointers fixed), verify
/// the result, then replace the original.
fn write_dsf_edit(
    path: &Path,
    temp: &Path,
    edit: &TagEdit,
    cover: Option<&PreparedCover>,
    created: Option<SystemTime>,
) -> Result<(), String> {
    let (_, existing) =
        player_dsd::id3::read_dsf(path).map_err(|e| format!("讀取標籤失敗：{e}"))?;
    let mut tag = existing.unwrap_or_else(|| Tag::new(TagType::Id3v2));
    apply_edit_to_tag(&mut tag, TagType::Id3v2, edit, cover)?;
    player_dsd::id3::rewrite_dsf_with_tag(path, temp, &tag)
        .map_err(|e| format!("寫入標籤失敗：{e}"))?;
    // Verify: the new file parses and carries the title we wrote, and the stream is as long as before.
    let before = player_dsd::id3::read_dsf(path)
        .map_err(|e| format!("讀取標籤失敗：{e}"))?
        .0;
    let (after, written) =
        player_dsd::id3::read_dsf(temp).map_err(|e| format!("寫入後驗證失敗：{e}"))?;
    if after != before {
        return Err("寫入後驗證失敗：音訊資訊與原檔不一致".into());
    }
    let wrote_title = written
        .as_ref()
        .and_then(|tag| tag.get_string(ItemKey::TrackTitle))
        .unwrap_or("");
    if wrote_title != edit.fields.title {
        return Err("寫入後驗證失敗：標題與預期不符".into());
    }
    replace_original(temp, path, created)?;
    Ok(())
}

#[cfg(test)]
mod format_name_tests {
    use super::*;

    #[test]
    fn container_names_are_short_uppercase() {
        assert_eq!(format_name(FileType::Mpeg, Path::new("a.mp3")), "MP3");
        assert_eq!(format_name(FileType::Flac, Path::new("a.flac")), "FLAC");
        assert_eq!(format_name(FileType::Wav, Path::new("a.wav")), "WAV");
        assert_eq!(format_name(FileType::Mp4, Path::new("a.m4a")), "M4A");
        assert_eq!(format_name(FileType::Mp4, Path::new("a")), "MP4");
    }
}
