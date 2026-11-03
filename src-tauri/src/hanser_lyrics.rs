//! The hanser-lyrics online source (ADR 0041 D11): the user's own repository of hand-corrected word-timed LRC files,
//! `https://github.com/XPRAMT/hanser-lyrics` (branch `main`).
//!
//! The repository root holds a manifest `index.json` that lists every song; the app never scans the `lyrics/` folder.
//! Everything here is fail-soft: a missing (404), empty, malformed, oversized or wrong-version manifest means "no
//! candidates", never an error the user sees, and nothing touches local playback or local lyrics.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use player_core::lyrics::{
    title_similarity, LyricProvider, LyricsTrackMetadata, AUTO_MATCH_TITLE_MIN_SIMILARITY,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::lyrics_provider::{
    contains_lrc_timestamp, HttpMethod, HttpRequest, HttpTransport, LyricsProviderClient,
    ProviderCandidate, ProviderError, RawLyricCandidate, MAX_RESPONSE_BYTES,
};

const MANIFEST_URL: &str = "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/index.json";
const FILE_BASE_URL: &str = "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/";
const USER_AGENT: &str = "MoeMusicPlayer";
/// The only manifest schema version understood.
pub const MANIFEST_VERSION: u64 = 1;
/// Largest manifest read; a bigger one is treated as absent.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// Songs kept from one manifest (the rest are ignored).
pub const MAX_MANIFEST_SONGS: usize = 20_000;
/// Longest `file` path accepted (the candidate's provider track id is capped at 128 bytes by the search).
const MAX_FILE_PATH_BYTES: usize = 128;
/// How long a parsed manifest is reused before it is asked for again (with `If-None-Match` when an ETag is known).
pub const DEFAULT_MANIFEST_TTL: Duration = Duration::from_secs(10 * 60);
/// How long after a failed manifest request the next search tries again.
pub const MANIFEST_FAILURE_RETRY: Duration = Duration::from_secs(60);

/// One valid manifest entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestSong {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    /// Repo-relative path under `lyrics/`.
    pub file: String,
}

/// Parse the manifest. `Err` means the whole manifest is unusable (not JSON, not an object, wrong version, no
/// `songs` array); a single bad entry is skipped and the rest kept.
#[cfg(test)]
pub fn parse_manifest(bytes: &[u8]) -> Result<Vec<ManifestSong>, ProviderError> {
    parse_manifest_with_name(bytes).map(|(_, songs)| songs)
}

/// Longest source name kept (in characters); a longer or non-string `name` is ignored.
pub const MAX_PROVIDER_NAME_CHARS: usize = 64;

/// The optional top-level `name` of the manifest: the label the UI shows for this source. Trimmed; absent, not a
/// string, empty or longer than `MAX_PROVIDER_NAME_CHARS` means `None` (the manifest stays valid).
fn parse_provider_name(root: &Value) -> Option<String> {
    let name = root.get("name")?.as_str()?.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_PROVIDER_NAME_CHARS
        && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

/// `parse_manifest` plus the optional source name.
pub fn parse_manifest_with_name(
    bytes: &[u8],
) -> Result<(Option<String>, Vec<ManifestSong>), ProviderError> {
    let root: Value = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
        .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;
    if root.get("version").and_then(Value::as_u64) != Some(MANIFEST_VERSION) {
        return Err(ProviderError::InvalidResponse(
            "unsupported hanser-lyrics manifest version".to_owned(),
        ));
    }
    let songs = root
        .get("songs")
        .and_then(Value::as_array)
        .ok_or_else(|| ProviderError::InvalidResponse("manifest has no songs array".to_owned()))?;
    Ok((
        parse_provider_name(&root),
        songs
            .iter()
            .filter_map(parse_song)
            .take(MAX_MANIFEST_SONGS)
            .collect(),
    ))
}

/// The source name of the manifest read most recently (process-wide, like the manifest cache it mirrors). The DTO
/// builders of `lyrics_service` attach it as `providerName` to hanser candidates and applied lyrics, so the label is
/// read live from `index.json`. `None` until a manifest with a valid `name` has been read; the UI then falls back to
/// its generic label.
#[cfg(not(test))]
static KNOWN_PROVIDER_NAME: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
// Tests run in parallel; each test (its own thread) gets its own name so they cannot see each other's manifests.
#[cfg(test)]
thread_local! {
    static KNOWN_PROVIDER_NAME: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn set_known_provider_name(name: Option<String>) {
    *KNOWN_PROVIDER_NAME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = name;
}

#[cfg(test)]
fn set_known_provider_name(name: Option<String>) {
    KNOWN_PROVIDER_NAME.with(|known| *known.borrow_mut() = name);
}

#[cfg(not(test))]
fn known_provider_name() -> Option<String> {
    KNOWN_PROVIDER_NAME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
fn known_provider_name() -> Option<String> {
    KNOWN_PROVIDER_NAME.with(|known| known.borrow().clone())
}

/// `providerName` for a DTO of `provider`: only the hanser source has a live name.
pub fn provider_name_for(provider: LyricProvider) -> Option<String> {
    (provider == LyricProvider::HanserLyrics)
        .then(known_provider_name)
        .flatten()
}

fn parse_song(entry: &Value) -> Option<ManifestSong> {
    let title = entry.get("title")?.as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let artists = entry
        .get("artists")?
        .as_array()?
        .iter()
        .map(|artist| {
            artist
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
        })
        .collect::<Option<Vec<_>>>()?;
    if artists.is_empty() {
        return None;
    }
    let album = match entry.get("album") {
        None | Some(Value::Null) => None,
        Some(Value::String(album)) => {
            Some(album.trim().to_owned()).filter(|album| !album.is_empty())
        }
        Some(_) => return None,
    };
    let duration_ms = match entry.get("durationMs") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_u64()?),
    };
    let file = entry.get("file")?.as_str()?;
    if !is_safe_lyrics_path(file) {
        return None;
    }
    Some(ManifestSong {
        title: title.to_owned(),
        artists: artists.into_iter().map(str::to_owned).collect(),
        album,
        duration_ms,
        file: file.to_owned(),
    })
}

/// A repo-relative path below `lyrics/`: no scheme, no `..`/`.` or empty segments, no backslash or control chars.
fn is_safe_lyrics_path(file: &str) -> bool {
    file.len() <= MAX_FILE_PATH_BYTES
        && file.starts_with("lyrics/")
        && !file.contains(':')
        && !file.contains('\\')
        && !file.chars().any(char::is_control)
        && file
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && file.split('/').count() >= 2
}

/// Percent-encode one URL path segment (everything but unreserved characters, so spaces and CJK are encoded).
fn encode_segment(segment: &str) -> String {
    let mut output = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

/// The raw URL of a manifest `file`.
pub fn file_url(file: &str) -> String {
    let path = file
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    format!("{FILE_BASE_URL}{path}")
}

/// Manifest songs that are candidates for `local`: the normalized title is at least
/// `AUTO_MATCH_TITLE_MIN_SIMILARITY` similar (the shared threshold). The artist is not a filter; it is carried on the
/// candidate and only affects the shared score. A track without a title has no candidates.
pub fn matching_songs<'a>(
    songs: &'a [ManifestSong],
    local: &LyricsTrackMetadata,
) -> Vec<&'a ManifestSong> {
    let Some(title) = local
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    else {
        return Vec::new();
    };
    songs
        .iter()
        .filter(|song| title_similarity(title, &song.title) >= AUTO_MATCH_TITLE_MIN_SIMILARITY)
        .collect()
}

fn candidate_for(song: &ManifestSong) -> ProviderCandidate {
    ProviderCandidate {
        candidate_id: format!("hanserlyrics:{}", song.file),
        provider: LyricProvider::HanserLyrics,
        provider_track_id: song.file.clone(),
        title: Some(song.title.clone()),
        artist: Some(song.artists.join(" / ")),
        album: song.album.clone(),
        duration_ms: song.duration_ms,
        source_url: file_url(&song.file),
        qq_song_id: None,
    }
}

/// What the client remembers of the manifest, shared by every search of the process.
#[derive(Default)]
pub struct ManifestCache {
    state: tokio::sync::Mutex<CacheState>,
    /// `None` means `DEFAULT_MANIFEST_TTL`; tests set a shorter one.
    ttl: Option<Duration>,
}

#[derive(Default)]
struct CacheState {
    songs: Arc<Vec<ManifestSong>>,
    /// The manifest's `name`, refreshed with the songs.
    name: Option<String>,
    etag: Option<String>,
    /// When the manifest was last settled (answered or failed) and for how long that answer is reused.
    settled: Option<(Instant, Duration)>,
    /// A manifest was read successfully at some point (its songs and ETag are worth keeping on a later failure).
    has_manifest: bool,
}

impl ManifestCache {
    #[cfg(test)]
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            state: tokio::sync::Mutex::default(),
            ttl: Some(ttl),
        }
    }

    fn ttl(&self) -> Duration {
        self.ttl.unwrap_or(DEFAULT_MANIFEST_TTL)
    }
}

impl<T: HttpTransport> LyricsProviderClient<T> {
    /// The manifest's songs, from the in-process cache while it is fresh. Never fails except for cancellation: a
    /// failed request keeps the previous songs (a 404 drops them) and is retried after `MANIFEST_FAILURE_RETRY`.
    /// Only one manifest request is ever in flight; searches that arrive meanwhile wait for its answer.
    pub(crate) async fn hanser_manifest_songs(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Arc<Vec<ManifestSong>>, ProviderError> {
        let cache = &self.hanser;
        let mut state = tokio::select! {
            _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
            state = cache.state.lock() => state,
        };
        if let Some((at, valid_for)) = state.settled {
            if at.elapsed() < valid_for {
                return Ok(state.songs.clone());
            }
        }
        let mut headers = vec![("User-Agent".to_owned(), USER_AGENT.to_owned())];
        if let Some(etag) = state.etag.as_ref().filter(|_| state.has_manifest) {
            headers.push(("If-None-Match".to_owned(), etag.clone()));
        }
        let request = HttpRequest {
            method: HttpMethod::Get,
            url: MANIFEST_URL.to_owned(),
            body: None,
            headers,
        };
        let outcome = self
            .request_limited(request, cancellation, MAX_MANIFEST_BYTES)
            .await;
        let valid_for = match outcome {
            Err(ProviderError::Cancelled) => return Err(ProviderError::Cancelled),
            Ok(response) => match parse_manifest_with_name(&response.body) {
                Ok((name, songs)) => {
                    state.songs = Arc::new(songs);
                    state.name = name.clone();
                    set_known_provider_name(name);
                    state.etag = response.etag;
                    state.has_manifest = true;
                    cache.ttl()
                }
                Err(_) => {
                    state.songs = Arc::default();
                    state.name = None;
                    set_known_provider_name(None);
                    state.etag = None;
                    state.has_manifest = false;
                    MANIFEST_FAILURE_RETRY
                }
            },
            Err(ProviderError::HttpStatus(304)) if state.has_manifest => cache.ttl(),
            Err(ProviderError::HttpStatus(404)) => {
                state.songs = Arc::default();
                state.name = None;
                set_known_provider_name(None);
                state.etag = None;
                state.has_manifest = false;
                MANIFEST_FAILURE_RETRY
            }
            Err(_) => MANIFEST_FAILURE_RETRY,
        };
        state.settled = Some((Instant::now(), valid_for));
        Ok(state.songs.clone())
    }

    /// Search the manifest. The whole manifest is one page: later pages are empty, and any manifest problem is an
    /// empty result.
    pub(crate) async fn search_hanser_lyrics(
        &self,
        metadata: &LyricsTrackMetadata,
        page: u32,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ProviderCandidate>, ProviderError> {
        if page > 1 {
            return Ok(Vec::new());
        }
        let songs = self.hanser_manifest_songs(cancellation).await?;
        Ok(matching_songs(&songs, metadata)
            .into_iter()
            .map(candidate_for)
            .collect())
    }

    /// Download one lyric file of a manifest hit.
    pub(crate) async fn fetch_hanser_lyrics(
        &self,
        candidate: &ProviderCandidate,
        cancellation: &CancellationToken,
    ) -> Result<RawLyricCandidate, ProviderError> {
        if !is_safe_lyrics_path(&candidate.provider_track_id) {
            return Err(ProviderError::InvalidResponse(
                "unsafe hanser-lyrics file path".to_owned(),
            ));
        }
        let request = HttpRequest {
            method: HttpMethod::Get,
            url: file_url(&candidate.provider_track_id),
            body: None,
            headers: vec![("User-Agent".to_owned(), USER_AGENT.to_owned())],
        };
        let response = self
            .request_limited(request, cancellation, MAX_RESPONSE_BYTES)
            .await?;
        let text = String::from_utf8(response.body)
            .map_err(|_| ProviderError::InvalidResponse("lyric file is not UTF-8".to_owned()))?;
        let text = text.trim_start_matches('\u{feff}').to_owned();
        if text.trim().is_empty() {
            return Err(ProviderError::InvalidResponse(
                "lyric file is empty".to_owned(),
            ));
        }
        let synced = contains_lrc_timestamp(&text);
        Ok(RawLyricCandidate {
            candidate_id: candidate.candidate_id.clone(),
            provider: candidate.provider,
            provider_track_id: candidate.provider_track_id.clone(),
            title: candidate.title.clone(),
            artist: candidate.artist.clone(),
            album: candidate.album.clone(),
            duration_ms: candidate.duration_ms,
            source_url: candidate.source_url.clone(),
            synced_lyrics: synced.then(|| text.clone()),
            plain_lyrics: (!synced).then_some(text),
            translation: None,
            romanization: None,
            raw_yrc: None,
            yrc_translation: None,
            yrc_romanization: None,
            raw_karaoke: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics_provider::{HttpResponse, ProviderError};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    const MERCURY: &str = include_str!("../../tests/fixtures/hanser-lyrics-mercury.lrc");
    const ELEMENT: &str = include_str!("../../tests/fixtures/hanser-lyrics-element-concerto.lrc");

    /// Answers by URL; every request is recorded.
    #[derive(Clone, Default)]
    struct RoutedTransport {
        routes: Arc<Mutex<HashMap<String, Result<HttpResponse, ProviderError>>>>,
        requests: Arc<Mutex<Vec<HttpRequest>>>,
    }

    impl RoutedTransport {
        fn route(&self, url: &str, response: Result<HttpResponse, ProviderError>) {
            self.routes.lock().unwrap().insert(url.to_owned(), response);
        }

        fn ok(&self, url: &str, body: &str, etag: Option<&str>) {
            self.route(
                url,
                Ok(HttpResponse {
                    status: 200,
                    body: body.as_bytes().to_vec(),
                    etag: etag.map(str::to_owned),
                }),
            );
        }

        fn status(&self, url: &str, status: u16) {
            self.route(
                url,
                Ok(HttpResponse {
                    status,
                    body: Vec::new(),
                    etag: None,
                }),
            );
        }

        fn requests_to(&self, url: &str) -> Vec<HttpRequest> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|request| request.url == url)
                .cloned()
                .collect()
        }
    }

    impl HttpTransport for RoutedTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            request: HttpRequest,
            _cancellation: &'a CancellationToken,
        ) -> impl std::future::Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a
        {
            async move {
                self.requests.lock().unwrap().push(request.clone());
                self.routes
                    .lock()
                    .unwrap()
                    .get(&request.url)
                    .cloned()
                    .unwrap_or_else(|| Err(ProviderError::Transport("no route".to_owned())))
            }
        }
    }

    fn manifest_json() -> String {
        serde_json::json!({
            "version": 1,
            "songs": [
                {"title": "水星", "artists": ["hanser"], "album": null, "durationMs": null,
                 "file": "lyrics/hanser - 水星.lrc"},
                {"title": "元素協奏", "artists": ["2233"], "file": "lyrics/2233 - 元素協奏.lrc"},
                {"title": "Known", "artists": ["A", "B"], "durationMs": 200000, "album": "Alb",
                 "file": "lyrics/A - Known.lrc"},
            ]
        })
        .to_string()
    }

    #[test]
    fn the_manifest_name_is_trimmed_and_optional() {
        let name = |json: serde_json::Value| {
            parse_manifest_with_name(json.to_string().as_bytes())
                .unwrap()
                .0
        };
        let with =
            |name: serde_json::Value| serde_json::json!({"version": 1, "name": name, "songs": []});
        assert_eq!(
            name(with(" hanser歌詞庫 ".into())),
            Some("hanser歌詞庫".to_owned())
        );
        assert_eq!(name(serde_json::json!({"version": 1, "songs": []})), None);
        assert_eq!(name(with("".into())), None);
        assert_eq!(name(with("   ".into())), None);
        assert_eq!(name(with(5.into())), None);
        assert_eq!(name(with(serde_json::Value::Null)), None);
        assert_eq!(name(with("a\u{1}b".into())), None);
        assert_eq!(
            name(with("x".repeat(MAX_PROVIDER_NAME_CHARS).into())).map(|n| n.len()),
            Some(MAX_PROVIDER_NAME_CHARS)
        );
        assert_eq!(
            name(with("x".repeat(MAX_PROVIDER_NAME_CHARS + 1).into())),
            None
        );
        // A bad name never invalidates the manifest or its songs.
        let mut bom = vec![0xEF_u8, 0xBB, 0xBF];
        bom.extend_from_slice(br#"{"version":1,"name":"N","songs":[]}"#);
        assert_eq!(
            parse_manifest_with_name(&bom).unwrap().0,
            Some("N".to_owned())
        );
        assert_eq!(parse_manifest(manifest_json().as_bytes()).unwrap().len(), 3);
    }

    #[test]
    fn a_title_with_a_trailing_bracket_label_finds_the_plain_manifest_title() {
        let songs = parse_manifest(
            serde_json::json!({"version": 1, "songs": [
                {"title": "不眠之夜", "artists": ["x"], "file": "lyrics/x - 不眠之夜.lrc"}
            ]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let found = matching_songs(&songs, &meta("不眠之夜 (DSEE HX)", Some("x"), None));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "不眠之夜");
    }

    #[tokio::test]
    async fn the_name_is_read_live_with_the_manifest_and_reaches_the_dtos() {
        let transport = RoutedTransport::default();
        let body = serde_json::json!({"version": 1, "name": "My Lyrics", "songs": [
            {"title": "Song", "artists": ["A"], "durationMs": 180000, "file": "lyrics/A - Song.lrc"}
        ]})
        .to_string();
        transport.ok(MANIFEST_URL, &body, Some("\"e1\""));
        let client = client_with(&transport);
        assert_eq!(provider_name_for(LyricProvider::HanserLyrics), None);
        let hits = client
            .search_hanser_lyrics(
                &meta("Song", None, Some(180_000)),
                1,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(
            provider_name_for(LyricProvider::HanserLyrics),
            Some("My Lyrics".to_owned())
        );
        assert_eq!(provider_name_for(LyricProvider::NetEase), None);
        // Renamed in the repository: the next refresh changes the label with no app change.
        let renamed = body.replace("My Lyrics", "Renamed");
        transport.ok(MANIFEST_URL, &renamed, Some("\"e2\""));
        let client = {
            let mut fresh = client_with(&transport);
            fresh.hanser = ManifestCache::with_ttl(Duration::ZERO);
            fresh
        };
        client
            .search_hanser_lyrics(&meta("Song", None, None), 1, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            provider_name_for(LyricProvider::HanserLyrics),
            Some("Renamed".to_owned())
        );
        // A manifest without a name clears it: the repository name is shown.
        transport.ok(MANIFEST_URL, &manifest_json(), None);
        client
            .search_hanser_lyrics(&meta("Song", None, None), 1, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(provider_name_for(LyricProvider::HanserLyrics), None);
    }

    fn meta(title: &str, artist: Option<&str>, duration_ms: Option<u64>) -> LyricsTrackMetadata {
        LyricsTrackMetadata {
            title: Some(title.to_owned()),
            artist: artist.map(str::to_owned),
            album: None,
            duration_ms,
        }
    }

    fn client_with(transport: &RoutedTransport) -> LyricsProviderClient<RoutedTransport> {
        LyricsProviderClient::new(transport.clone())
    }

    fn ids(candidates: &[ProviderCandidate]) -> Vec<&str> {
        candidates
            .iter()
            .map(|candidate| candidate.candidate_id.as_str())
            .collect()
    }

    #[test]
    fn manifest_keeps_valid_entries_and_skips_every_kind_of_bad_one() {
        let text = serde_json::json!({
            "version": 1,
            "songs": [
                {"title": "ok", "artists": ["a"], "file": "lyrics/ok.lrc"},
                {"title": "", "artists": ["a"], "file": "lyrics/x.lrc"},
                {"title": "no artists", "artists": [], "file": "lyrics/x.lrc"},
                {"title": "blank artist", "artists": [" "], "file": "lyrics/x.lrc"},
                {"title": "artists not array", "artists": "a", "file": "lyrics/x.lrc"},
                {"title": "no file", "artists": ["a"]},
                {"title": "outside", "artists": ["a"], "file": "other/x.lrc"},
                {"title": "parent", "artists": ["a"], "file": "lyrics/../x.lrc"},
                {"title": "scheme", "artists": ["a"], "file": "lyrics/http://evil/x.lrc"},
                {"title": "absolute", "artists": ["a"], "file": "/lyrics/x.lrc"},
                {"title": "backslash", "artists": ["a"], "file": "lyrics\\x.lrc"},
                {"title": "empty segment", "artists": ["a"], "file": "lyrics//x.lrc"},
                {"title": "bad duration", "artists": ["a"], "durationMs": "5", "file": "lyrics/x.lrc"},
                {"title": "bad album", "artists": ["a"], "album": 3, "file": "lyrics/x.lrc"},
                "not an object",
                {"title": "also ok", "artists": ["b", "c"], "album": "Al", "durationMs": 1234,
                 "file": "lyrics/b - also ok.lrc"},
            ]
        })
        .to_string();
        let songs = parse_manifest(text.as_bytes()).unwrap();
        assert_eq!(
            songs,
            vec![
                ManifestSong {
                    title: "ok".into(),
                    artists: vec!["a".into()],
                    album: None,
                    duration_ms: None,
                    file: "lyrics/ok.lrc".into(),
                },
                ManifestSong {
                    title: "also ok".into(),
                    artists: vec!["b".into(), "c".into()],
                    album: Some("Al".into()),
                    duration_ms: Some(1234),
                    file: "lyrics/b - also ok.lrc".into(),
                },
            ]
        );
    }

    #[test]
    fn manifest_with_a_bom_empty_songs_or_wrong_shape() {
        let mut with_bom = b"\xEF\xBB\xBF".to_vec();
        with_bom.extend_from_slice(manifest_json().as_bytes());
        assert_eq!(parse_manifest(&with_bom).unwrap().len(), 3);
        assert!(parse_manifest(br#"{"version":1,"songs":[]}"#)
            .unwrap()
            .is_empty());
        for bad in [
            &b"not json"[..],
            b"",
            b"[]",
            br#"{"version":2,"songs":[]}"#,
            br#"{"songs":[]}"#,
            br#"{"version":"1","songs":[]}"#,
            br#"{"version":1}"#,
            br#"{"version":1,"songs":{}}"#,
        ] {
            assert!(
                parse_manifest(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn file_urls_encode_spaces_and_cjk_but_keep_the_path_separators() {
        assert_eq!(
            file_url("lyrics/hanser - 水星.lrc"),
            "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/lyrics/hanser%20-%20%E6%B0%B4%E6%98%9F.lrc"
        );
        assert_eq!(
            file_url("lyrics/幽舞越山,hanser - 吉巳行歌.lrc"),
            "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/lyrics/%E5%B9%BD%E8%88%9E%E8%B6%8A%E5%B1%B1%2Chanser%20-%20%E5%90%89%E5%B7%B3%E8%A1%8C%E6%AD%8C.lrc"
        );
        assert_eq!(
            file_url("lyrics/a&b#c?.lrc"),
            "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/lyrics/a%26b%23c%3F.lrc"
        );
    }

    #[test]
    fn matching_needs_only_a_close_title() {
        let songs = parse_manifest(manifest_json().as_bytes()).unwrap();
        let hit = |title: &str, artist: Option<&str>| {
            matching_songs(&songs, &meta(title, artist, None))
                .iter()
                .map(|song| song.file.clone())
                .collect::<Vec<_>>()
        };
        let mercury = vec!["lyrics/hanser - 水星.lrc".to_owned()];
        assert_eq!(hit("水星", Some("hanser")), mercury);
        assert_eq!(hit("水星", Some("HANSER")), mercury);
        // Traditional and simplified spellings are one title.
        assert_eq!(
            hit("元素協奏", Some("2233")),
            vec!["lyrics/2233 - 元素協奏.lrc"]
        );
        assert_eq!(
            hit("元素协奏", Some("2233")),
            vec!["lyrics/2233 - 元素協奏.lrc"]
        );
        // The artist is not a filter: any artist (or none) finds the song; it only affects the shared score.
        for artist in ["x / hanser", "someone else", ""] {
            assert_eq!(hit("水星", Some(artist)), mercury, "{artist}");
        }
        // A similar title below the shared threshold and an unknown title are not candidates.
        assert!(hit("水星之歌", Some("hanser")).is_empty());
        assert!(hit("Knowing", Some("A")).is_empty());
        assert!(hit("nothing", Some("hanser")).is_empty());
        assert_eq!(hit("水星", None), mercury);
        assert!(matching_songs(
            &songs,
            &LyricsTrackMetadata {
                title: None,
                artist: Some("hanser".to_owned()),
                album: None,
                duration_ms: None
            }
        )
        .is_empty());
    }

    #[tokio::test]
    async fn search_builds_candidates_from_the_manifest() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), Some("\"v1\""));
        let client = client_with(&transport);
        let token = CancellationToken::new();
        let hits = client
            .search_page(
                LyricProvider::HanserLyrics,
                &meta("Known", Some("A"), Some(1)),
                1,
                &token,
            )
            .await
            .unwrap();
        assert_eq!(ids(&hits), ["hanserlyrics:lyrics/A - Known.lrc"]);
        let hit = &hits[0];
        assert_eq!(hit.provider, LyricProvider::HanserLyrics);
        assert_eq!(hit.provider_track_id, "lyrics/A - Known.lrc");
        assert_eq!(hit.artist.as_deref(), Some("A / B"));
        assert_eq!(hit.album.as_deref(), Some("Alb"));
        assert_eq!(hit.duration_ms, Some(200_000));
        // Later pages are empty and need no request.
        let before = transport.requests.lock().unwrap().len();
        assert!(client
            .search_page(
                LyricProvider::HanserLyrics,
                &meta("Known", Some("A"), None),
                2,
                &token
            )
            .await
            .unwrap()
            .is_empty());
        assert_eq!(transport.requests.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn repeated_searches_use_one_manifest_request() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), Some("\"v1\""));
        let client = client_with(&transport);
        let token = CancellationToken::new();
        for _ in 0..5 {
            let hits = client
                .search_page(
                    LyricProvider::HanserLyrics,
                    &meta("水星", Some("hanser"), None),
                    1,
                    &token,
                )
                .await
                .unwrap();
            assert_eq!(hits.len(), 1);
        }
        assert_eq!(transport.requests_to(MANIFEST_URL).len(), 1);
        assert!(transport.requests_to(MANIFEST_URL)[0]
            .headers
            .iter()
            .all(|(name, _)| name != "If-None-Match"));
    }

    #[tokio::test]
    async fn concurrent_searches_share_one_manifest_request() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), None);
        let client = client_with(&transport);
        let token = CancellationToken::new();
        let metadata = meta("水星", Some("hanser"), None);
        let (a, b, c) = tokio::join!(
            client.search_hanser_lyrics(&metadata, 1, &token),
            client.search_hanser_lyrics(&metadata, 1, &token),
            client.search_hanser_lyrics(&metadata, 1, &token),
        );
        assert_eq!(
            (a.unwrap().len(), b.unwrap().len(), c.unwrap().len()),
            (1, 1, 1)
        );
        assert_eq!(transport.requests_to(MANIFEST_URL).len(), 1);
    }

    #[tokio::test]
    async fn an_expired_cache_revalidates_with_the_etag_and_a_304_keeps_it() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), Some("\"v1\""));
        let mut client = client_with(&transport);
        client.hanser = ManifestCache::with_ttl(Duration::ZERO);
        let token = CancellationToken::new();
        let metadata = meta("水星", Some("hanser"), None);
        assert_eq!(
            client
                .search_hanser_lyrics(&metadata, 1, &token)
                .await
                .unwrap()
                .len(),
            1
        );
        transport.status(MANIFEST_URL, 304);
        assert_eq!(
            client
                .search_hanser_lyrics(&metadata, 1, &token)
                .await
                .unwrap()
                .len(),
            1
        );
        let requests = transport.requests_to(MANIFEST_URL);
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .headers
            .contains(&("If-None-Match".to_owned(), "\"v1\"".to_owned())));
        // A changed manifest replaces the songs and the ETag.
        transport.ok(
            MANIFEST_URL,
            r#"{"version":1,"songs":[{"title":"New","artists":["n"],"file":"lyrics/n - New.lrc"}]}"#,
            Some("\"v2\""),
        );
        assert!(client
            .search_hanser_lyrics(&metadata, 1, &token)
            .await
            .unwrap()
            .is_empty());
        let new = meta("New", Some("n"), None);
        assert_eq!(
            client
                .search_hanser_lyrics(&new, 1, &token)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(transport
            .requests_to(MANIFEST_URL)
            .last()
            .unwrap()
            .headers
            .contains(&("If-None-Match".to_owned(), "\"v2\"".to_owned())));
    }

    #[tokio::test]
    async fn a_missing_or_broken_manifest_means_no_candidates_and_is_not_asked_again_at_once() {
        let metadata = meta("水星", Some("hanser"), None);
        let token = CancellationToken::new();
        let cases: Vec<(&str, Result<HttpResponse, ProviderError>)> = vec![
            (
                "404",
                Ok(HttpResponse {
                    status: 404,
                    body: b"404: Not Found".to_vec(),
                    etag: None,
                }),
            ),
            (
                "500",
                Ok(HttpResponse {
                    status: 500,
                    body: Vec::new(),
                    etag: None,
                }),
            ),
            (
                "empty",
                Ok(HttpResponse {
                    status: 200,
                    body: Vec::new(),
                    etag: None,
                }),
            ),
            (
                "malformed",
                Ok(HttpResponse {
                    status: 200,
                    body: b"{ not json".to_vec(),
                    etag: None,
                }),
            ),
            (
                "wrong version",
                Ok(HttpResponse {
                    status: 200,
                    body: br#"{"version":9,"songs":[]}"#.to_vec(),
                    etag: None,
                }),
            ),
            (
                "oversized",
                Ok(HttpResponse {
                    status: 200,
                    body: vec![b' '; MAX_MANIFEST_BYTES + 1],
                    etag: None,
                }),
            ),
            (
                "network error",
                Err(ProviderError::Transport("offline".to_owned())),
            ),
            ("timeout", Err(ProviderError::Timeout)),
        ];
        for (name, response) in cases {
            let transport = RoutedTransport::default();
            transport.route(MANIFEST_URL, response);
            let client = client_with(&transport);
            for _ in 0..3 {
                let hits = client.search_hanser_lyrics(&metadata, 1, &token).await;
                assert_eq!(hits, Ok(Vec::new()), "{name}");
            }
            assert_eq!(transport.requests_to(MANIFEST_URL).len(), 1, "{name}");
        }
    }

    #[tokio::test]
    async fn a_failed_refresh_keeps_the_songs_already_read() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), Some("\"v1\""));
        let mut client = client_with(&transport);
        client.hanser = ManifestCache::with_ttl(Duration::ZERO);
        let token = CancellationToken::new();
        let metadata = meta("水星", Some("hanser"), None);
        assert_eq!(
            client
                .search_hanser_lyrics(&metadata, 1, &token)
                .await
                .unwrap()
                .len(),
            1
        );
        transport.route(
            MANIFEST_URL,
            Err(ProviderError::Transport("offline".to_owned())),
        );
        assert_eq!(
            client
                .search_hanser_lyrics(&metadata, 1, &token)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn cancellation_is_reported_and_not_cached() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), None);
        let client = client_with(&transport);
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let metadata = meta("水星", Some("hanser"), None);
        assert_eq!(
            client.search_hanser_lyrics(&metadata, 1, &cancelled).await,
            Err(ProviderError::Cancelled)
        );
        assert_eq!(
            client
                .search_hanser_lyrics(&metadata, 1, &CancellationToken::new())
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn the_lyric_file_is_fetched_by_its_encoded_url_and_a_bom_is_dropped() {
        let transport = RoutedTransport::default();
        transport.ok(MANIFEST_URL, &manifest_json(), None);
        let url = "https://raw.githubusercontent.com/XPRAMT/hanser-lyrics/main/lyrics/hanser%20-%20%E6%B0%B4%E6%98%9F.lrc";
        transport.ok(url, MERCURY, None);
        let client = client_with(&transport);
        let token = CancellationToken::new();
        let hit = client
            .search_hanser_lyrics(&meta("水星", Some("hanser"), None), 1, &token)
            .await
            .unwrap()
            .remove(0);
        let raw = client.fetch_lyrics(&hit, &token).await.unwrap();
        assert_eq!(transport.requests_to(url).len(), 1);
        let text = raw.synced_lyrics.unwrap();
        assert!(text.starts_with("[00:37.66]"));
        assert!(raw.plain_lyrics.is_none());
        assert_eq!(raw.provider, LyricProvider::HanserLyrics);
    }

    #[tokio::test]
    async fn file_fetch_failures_are_errors_the_caller_may_ignore() {
        let transport = RoutedTransport::default();
        let client = client_with(&transport);
        let token = CancellationToken::new();
        let mut hit = candidate_for(&ManifestSong {
            title: "x".into(),
            artists: vec!["a".into()],
            album: None,
            duration_ms: None,
            file: "lyrics/x.lrc".into(),
        });
        let url = file_url("lyrics/x.lrc");
        transport.status(&url, 404);
        assert_eq!(
            client.fetch_lyrics(&hit, &token).await.unwrap_err(),
            ProviderError::HttpStatus(404)
        );
        transport.ok(&url, "  \n", None);
        assert!(client.fetch_lyrics(&hit, &token).await.is_err());
        transport.route(
            &url,
            Ok(HttpResponse {
                status: 200,
                body: vec![0xFF, 0xFE, 0x00],
                etag: None,
            }),
        );
        assert!(client.fetch_lyrics(&hit, &token).await.is_err());
        transport.route(
            &url,
            Ok(HttpResponse {
                status: 200,
                body: vec![b'a'; MAX_RESPONSE_BYTES + 1],
                etag: None,
            }),
        );
        assert_eq!(
            client.fetch_lyrics(&hit, &token).await.unwrap_err(),
            ProviderError::ResponseTooLarge
        );
        hit.provider_track_id = "lyrics/../secret".into();
        assert!(client.fetch_lyrics(&hit, &token).await.is_err());
        // Plain text without timestamps is kept as plain lyrics.
        transport.ok(&url, "just words", None);
        hit.provider_track_id = "lyrics/x.lrc".into();
        let raw = client.fetch_lyrics(&hit, &token).await.unwrap();
        assert_eq!(raw.plain_lyrics.as_deref(), Some("just words"));
        assert!(raw.synced_lyrics.is_none());
    }

    fn parse_fixture(text: &str) -> player_core::ParsedLyrics {
        match player_core::parse_any_lyrics(text.trim_start_matches('\u{feff}')).unwrap() {
            player_core::LyricsContent::Parsed(parsed) => parsed,
            other => panic!("not parsed: {other:?}"),
        }
    }

    #[test]
    fn the_real_mercury_file_parses_into_word_timed_lines_with_translations() {
        let parsed = parse_fixture(MERCURY);
        assert!(parsed.synced);
        let first = &parsed.lines[0];
        assert_eq!(first.start_ms, Some(37_660));
        assert_eq!(first.text, "君は知ってるかい？踊らな死ぬ事を");
        assert_eq!(first.words.len(), 1);
        assert_eq!(first.words[0].start_ms, 37_660);
        assert_eq!(first.words[0].end_ms, 41_090);
        assert_eq!(first.end_ms, Some(41_090));
        assert_eq!(
            first.translation.as_deref(),
            Some("你知道吗？不跳舞就会死的那件事")
        );
        let timed = parsed
            .lines
            .iter()
            .filter(|line| !line.words.is_empty())
            .count();
        assert_eq!(timed, parsed.lines.len());
        assert!(parsed.lines.len() >= 20);
        let translated = parsed
            .lines
            .iter()
            .filter(|line| line.translation.is_some())
            .count();
        assert!(
            translated * 10 >= parsed.lines.len() * 9,
            "{translated}/{}",
            parsed.lines.len()
        );
    }

    #[test]
    fn the_real_element_concerto_file_parses_into_word_timed_lines() {
        let parsed = parse_fixture(ELEMENT);
        assert!(parsed.synced);
        let first = &parsed.lines[0];
        assert_eq!(first.start_ms, Some(59_320));
        assert_eq!(first.text, "珠光折射林间第一缕光明");
        assert_eq!(first.words.len(), 1);
        assert_eq!(first.words[0].end_ms, 64_480);
        assert!(parsed.lines.iter().all(|line| !line.words.is_empty()));
        assert!(parsed.lines.iter().all(|line| line.translation.is_none()));
    }
}
