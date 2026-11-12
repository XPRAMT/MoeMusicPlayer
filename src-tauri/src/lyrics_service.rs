//! Track-scoped lyric lookup and IPC DTO conversion.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use player_core::{
    auto_lyric_candidate, merge_lrc_auxiliary, merge_lrc_auxiliary_nearest,
    merge_same_timestamp_lines, parse_any_lyrics, parse_lrc, parse_qrc, parse_yrc, preserve_qrc,
    rank_lyric_candidates, restore_words_from_raw_karaoke, traditional_word_texts,
    with_raw_karaoke, yrc_matches_lrc, LocalLyricsKinds, LyricAuxiliaryKind, LyricCandidate,
    LyricFormat, LyricLine, LyricProvider, LyricSidecarLookup, LyricsContent, LyricsTrackMetadata,
    ParsedLyrics, TrackId, TrackLyrics, TrackSummary,
};
use player_db::Database;
use serde::Serialize;
use tauri::{AppHandle, State};
use tokio::{
    sync::{OnceCell, Semaphore},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::lyrics_provider::{
    LyricsProviderClient, ProviderCandidate, ProviderError, RawLyricCandidate, ReqwestHttpTransport,
};
use crate::settings::LyricsSearchSettings;

const LYRIC_BATCH_SIZE: usize = 10;
const MAX_CONCURRENT_LYRIC_FETCHES: usize = 3;
/// QQ hits per fetched batch that are also looked up in the AMLL TTML DB (ADR 0041 D6).
const AMLL_LOOKUPS_PER_BATCH: usize = 3;
const AMLL_AUXILIARY_TOLERANCE_MS: u64 = 300;
const HIGH_CONFIDENCE_SCORE: f32 = 0.90;
const MAX_REQUEST_ID_BYTES: usize = 128;
const MAX_PROVIDER_SEARCH_DURATION: Duration = Duration::from_secs(20);
const QQ_MISSING_RETRY_DELAY: Duration = Duration::from_millis(500);

#[cfg(target_os = "windows")]
use player_platform_windows::{find_all_lyrics_of_kinds, find_lyrics_of_kinds, LyricsLookup};

const LOCAL_SIDECAR_CANDIDATE_ID: &str = "local:sidecar";
const LOCAL_EMBEDDED_CANDIDATE_ID: &str = "local:embedded";
/// Persisted after 「移除歌詞」: blocks the automatic provider search until the user manually picks
/// lyrics again. The file's own embedded and sidecar lyrics are still read and shown (ADR 0041).
const CLEARED_LYRICS_CANDIDATE_ID: &str = "cleared:";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum LyricsSourceDto {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "embedded")]
    Embedded,
    #[serde(rename = "netease")]
    NetEase,
    #[serde(rename = "qqmusic")]
    QqMusic,
    #[serde(rename = "hanserlyrics")]
    HanserLyrics,
    #[serde(rename = "manual")]
    Manual,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLineDto {
    pub start_ms: Option<u64>,
    pub text: String,
    pub translation: Option<String>,
    pub romanization: Option<String>,
    /// `text` in Taiwan Traditional glyphs (player-zh, ADR 0030), only when that differs; the
    /// Simplified-to-Traditional display preference picks it without another round trip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_traditional: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation_traditional: Option<String>,
    /// The end of the line when its source gives one (SRT, ASS, yrc, QRC, enhanced LRC closing stamp).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    /// Word timing (ADR 0041), short keys to keep the IPC small; empty for line-level lyrics.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<LyricWordDto>,
    /// The Traditional text of each word, cut at the same places, only when it differs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words_traditional: Option<Vec<String>>,
    /// Word timing of the romanization row; empty when it is line-level (translations never have words).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub romanization_words: Vec<LyricWordDto>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct LyricWordDto {
    pub s: u64,
    pub e: u64,
    pub t: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackLyricsDto {
    pub track_id: String,
    pub source: LyricsSourceDto,
    /// Underlying provider even when `source` is `manual` (the song panel's import button
    /// only accepts online providers).
    pub provider: LyricsProviderDto,
    /// The provider's own display name when it publishes one (the hanser-lyrics manifest `name`, read live);
    /// the UI shows it verbatim and otherwise its built-in label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    /// LRC offsets are already applied by the parser, so the renderer must not apply them again.
    pub offset_ms: i64,
    pub synced: bool,
    pub lines: Vec<LyricLineDto>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsResultStatusDto {
    Ready,
    Empty,
    /// User cleared lyrics for this track and it has no local lyrics: show nothing and do not
    /// auto-search providers.
    Cleared,
    Candidates,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum LyricsProviderDto {
    #[serde(rename = "netease")]
    NetEase,
    #[serde(rename = "qqmusic")]
    QqMusic,
    #[serde(rename = "hanserlyrics")]
    HanserLyrics,
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "embedded")]
    Embedded,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsConfidenceDto {
    High,
    Medium,
    Low,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsCandidateDto {
    pub id: String,
    pub provider: LyricsProviderDto,
    /// See `TrackLyricsDto::provider_name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub score: f32,
    pub confidence: LyricsConfidenceDto,
    pub reasons: Vec<String>,
    pub preview_lines: Vec<String>,
    pub has_synced_lyrics: bool,
    pub has_word_synced_lyrics: bool,
    pub has_translation: bool,
    pub has_romanization: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsTrackResultDto {
    pub lyrics: Option<TrackLyricsDto>,
    pub candidates: Vec<LyricsCandidateDto>,
    pub status: LyricsResultStatusDto,
    pub error: Option<String>,
    /// More provider songs can still be downloaded, ten lyrics at a time.
    pub has_more: bool,
}

struct ActiveLyricsSearch {
    generation: u64,
    cancellation: CancellationToken,
}

struct LyricBrowseSession {
    track_id: TrackId,
    score_metadata: LyricsTrackMetadata,
    search_metadata: Vec<LyricsTrackMetadata>,
    pending: VecDeque<ProviderCandidate>,
    seen: HashSet<String>,
    /// Next 1-based provider page to request once `pending` is empty.
    next_page: u32,
    exhausted: bool,
    generation: u64,
    /// The sources switched on when this search began; paging more results keeps asking the same ones.
    search: LyricsSearchSettings,
}

/// What one automatic search produced, shared by every window that asked for the same track.
#[derive(Clone)]
struct AutoSearchOutcome {
    result: Result<LyricsTrackResultDto, String>,
    /// The search was cancelled before it finished: it says nothing about the lyrics, so a window that was only
    /// waiting for it must search again itself.
    cancelled: bool,
}

/// One automatic search in flight: the track, the online sources and the local kinds that were on.
type AutoFlightKey = (TrackId, LyricsSearchSettings, LocalLyricsKinds);

pub struct LyricsService<T: crate::lyrics_provider::HttpTransport = ReqwestHttpTransport> {
    client: Arc<LyricsProviderClient<T>>,
    active_searches: Arc<Mutex<HashMap<String, ActiveLyricsSearch>>>,
    next_generation: AtomicU64,
    browse: Mutex<Option<LyricBrowseSession>>,
    /// Automatic searches in flight, one per track. The main window's lyrics view and the taskbar-lyrics window both
    /// look for lyrics when a track starts, and a second search would cancel the first (`begin_search` keeps one
    /// search alive), which showed "no lyrics found" in the window whose search was cancelled.
    auto_flights: Mutex<HashMap<AutoFlightKey, Arc<OnceCell<AutoSearchOutcome>>>>,
}

impl Default for LyricsService<ReqwestHttpTransport> {
    fn default() -> Self {
        Self::new(LyricsProviderClient::default())
    }
}

impl<T: crate::lyrics_provider::HttpTransport + 'static> LyricsService<T> {
    fn new(client: LyricsProviderClient<T>) -> Self {
        Self {
            client: Arc::new(client),
            active_searches: Arc::new(Mutex::new(HashMap::new())),
            next_generation: AtomicU64::new(1),
            browse: Mutex::new(None),
            auto_flights: Mutex::new(HashMap::new()),
        }
    }

    /// Run `search` for an automatic request on `track_id`, or wait for the identical search another window already
    /// started and share its result (identical includes the enabled online sources and local kinds: a search made under other
    /// switches is never shared). `search` returns the result and whether its search was cancelled; a cancelled
    /// search someone else started is not trusted, the caller then searches itself.
    async fn shared_auto_search<F, Fut>(
        &self,
        track_id: TrackId,
        enabled: LyricsSearchSettings,
        local: LocalLyricsKinds,
        search: F,
    ) -> Result<LyricsTrackResultDto, String>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = (Result<LyricsTrackResultDto, String>, bool)>,
    {
        loop {
            let (flight, leader) = {
                let mut flights = self
                    .auto_flights
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match flights.get(&(track_id, enabled, local)) {
                    Some(flight) => (Arc::clone(flight), false),
                    None => {
                        let flight = Arc::new(OnceCell::new());
                        flights.insert((track_id, enabled, local), Arc::clone(&flight));
                        (flight, true)
                    }
                }
            };
            let outcome = flight
                .get_or_init(|| async {
                    let (result, cancelled) = search().await;
                    AutoSearchOutcome { result, cancelled }
                })
                .await
                .clone();
            {
                let mut flights = self
                    .auto_flights
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if flights
                    .get(&(track_id, enabled, local))
                    .is_some_and(|current| Arc::ptr_eq(current, &flight))
                {
                    flights.remove(&(track_id, enabled, local));
                }
            }
            if outcome.cancelled && !leader {
                continue;
            }
            return outcome.result;
        }
    }

    fn begin_search(
        &self,
        request_id: &str,
    ) -> Result<(CancellationToken, LyricsSearchGuard), String> {
        validate_request_id(request_id)?;
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let cancellation = CancellationToken::new();
        let mut active = self
            .active_searches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The UI owns one current-track lyrics view. A newer request replaces any abandoned
        // request, keeping both queued searches and provider work bounded to one track.
        for search in active.values() {
            search.cancellation.cancel();
        }
        active.clear();
        active.insert(
            request_id.to_owned(),
            ActiveLyricsSearch {
                generation,
                cancellation: cancellation.clone(),
            },
        );
        let guard = LyricsSearchGuard {
            request_id: request_id.to_owned(),
            generation,
            active_searches: self.active_searches.clone(),
            cancellation: cancellation.clone(),
        };
        Ok((cancellation, guard))
    }

    fn cancel_search(&self, request_id: &str) {
        if request_id.len() > MAX_REQUEST_ID_BYTES {
            return;
        }
        let mut active = self
            .active_searches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(search) = active.remove(request_id) {
            search.cancellation.cancel();
        }
    }

    /// Provider search for one track. QQ Music and NetEase index mainly Simplified text, so the
    /// query (or the track's title, artist and album) is always converted to Simplified first and
    /// only that one spelling is searched (ADR 0030); Japanese text with kana stays as it is.
    #[allow(clippy::too_many_arguments)]
    async fn search_track(
        &self,
        database: &Database,
        track_id: TrackId,
        track: &TrackSummary,
        cancellation: CancellationToken,
        allow_auto_apply: bool,
        query_override: Option<String>,
        enabled: LyricsSearchSettings,
    ) -> Result<LyricsTrackResultDto, String> {
        let metadata = LyricsTrackMetadata {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
        };
        let simplified = |value: &Option<String>| {
            value
                .as_deref()
                .map(|value| player_zh::to_simplified(value).into_owned())
        };
        let search_metadata = match query_override
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(query) => vec![LyricsTrackMetadata {
                title: Some(player_zh::to_simplified(query).into_owned()),
                artist: None,
                album: None,
                duration_ms: metadata.duration_ms,
            }],
            None => vec![LyricsTrackMetadata {
                title: simplified(&metadata.title),
                artist: simplified(&metadata.artist),
                album: simplified(&metadata.album),
                duration_ms: metadata.duration_ms,
            }],
        };
        self.open_browse(track_id, metadata.clone(), search_metadata, enabled);
        let (candidates, has_more) = match tokio::time::timeout(
            MAX_PROVIDER_SEARCH_DURATION,
            self.next_lyric_batch(&cancellation, LYRIC_BATCH_SIZE),
        )
        .await
        {
            Err(_) => {
                cancellation.cancel();
                return Ok(LyricsTrackResultDto::empty(Some(provider_error_message(
                    &ProviderError::Timeout,
                ))));
            }
            Ok(Ok(batch)) => batch,
            Ok(Err(ProviderError::Cancelled)) => return Ok(LyricsTrackResultDto::empty(None)),
            Ok(Err(error)) => {
                return Ok(LyricsTrackResultDto::empty(Some(provider_error_message(
                    &error,
                ))))
            }
        };
        if cancellation.is_cancelled() {
            return Ok(LyricsTrackResultDto::empty(None));
        }
        if candidates.is_empty() {
            return Ok(LyricsTrackResultDto::empty(None));
        }

        let ranked = rank_lyric_candidates(&metadata, candidates);
        let now = super::now_utc_epoch_ms()?;
        database
            .cache_lyric_candidates(track_id, &ranked, now)
            .map_err(|error| error.to_string())?;

        if allow_auto_apply {
            if let Some(best) = auto_lyric_candidate(&metadata, &ranked) {
                let automatic = TrackLyrics {
                    track_id,
                    provider: best.provider,
                    candidate_id: Some(best.candidate_id.clone()),
                    lyrics: best.lyrics.clone(),
                    manually_selected: false,
                    updated_at_utc_ms: now,
                };
                if database
                    .save_automatic_track_lyrics(&automatic)
                    .map_err(|error| error.to_string())?
                {
                    return Ok(LyricsTrackResultDto::ready(track_lyrics_dto(
                        track_id,
                        track,
                        automatic.provider,
                        false,
                        &automatic.lyrics,
                    )));
                }
                // A manual selection may have landed while the provider request was in flight.
                if let Some(selected) = database
                    .get_track_lyrics(track_id)
                    .map_err(|error| error.to_string())?
                {
                    if let Some(lyrics) =
                        manual_lyrics_dto(None, database, track, &selected).await?
                    {
                        return Ok(LyricsTrackResultDto::ready(lyrics));
                    }
                }
            }
        }

        let candidates = ranked
            .iter()
            .map(|candidate| candidate_dto(&metadata, candidate))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            Ok(LyricsTrackResultDto::empty(None))
        } else {
            Ok(LyricsTrackResultDto {
                lyrics: None,
                candidates,
                status: LyricsResultStatusDto::Candidates,
                error: None,
                has_more,
            })
        }
    }

    fn open_browse(
        &self,
        track_id: TrackId,
        score_metadata: LyricsTrackMetadata,
        search_metadata: Vec<LyricsTrackMetadata>,
        search: LyricsSearchSettings,
    ) {
        *self
            .browse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(LyricBrowseSession {
            track_id,
            score_metadata,
            search_metadata,
            pending: VecDeque::new(),
            seen: HashSet::new(),
            next_page: 1,
            exhausted: false,
            generation: self.next_generation.fetch_add(1, Ordering::Relaxed),
            search,
        });
    }

    async fn next_lyric_batch(
        &self,
        cancellation: &CancellationToken,
        limit: usize,
    ) -> Result<(Vec<LyricCandidate>, bool), ProviderError> {
        let mut session = self
            .browse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| ProviderError::InvalidResponse("lyric search is not active".into()))?;
        let generation = session.generation;
        let pulled = pull_lyric_batch(self.client.clone(), &mut session, cancellation, limit).await;
        let has_more = !session.pending.is_empty() || !session.exhausted;
        let mut slot = self
            .browse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot
            .as_ref()
            .is_none_or(|current| current.generation == generation)
        {
            *slot = Some(session);
        }
        pulled.map(|candidates| (candidates, has_more))
    }

    pub async fn load_more_track(
        &self,
        database: &Database,
        track_id: TrackId,
        cancellation: CancellationToken,
    ) -> Result<LyricsTrackResultDto, String> {
        if self
            .browse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_none_or(|session| session.track_id != track_id)
        {
            return Ok(LyricsTrackResultDto::empty(None));
        }
        let (candidates, has_more) = match tokio::time::timeout(
            MAX_PROVIDER_SEARCH_DURATION,
            self.next_lyric_batch(&cancellation, LYRIC_BATCH_SIZE),
        )
        .await
        {
            Err(_) => {
                cancellation.cancel();
                return Ok(LyricsTrackResultDto::empty(Some(provider_error_message(
                    &ProviderError::Timeout,
                ))));
            }
            Ok(Ok(batch)) => batch,
            Ok(Err(ProviderError::Cancelled)) => return Ok(LyricsTrackResultDto::empty(None)),
            Ok(Err(error)) => {
                return Ok(LyricsTrackResultDto::empty(Some(provider_error_message(
                    &error,
                ))))
            }
        };
        if candidates.is_empty() {
            return Ok(LyricsTrackResultDto {
                lyrics: None,
                candidates: Vec::new(),
                status: LyricsResultStatusDto::Candidates,
                error: None,
                has_more: false,
            });
        }
        let now = super::now_utc_epoch_ms()?;
        database
            .append_lyric_candidates(track_id, &candidates, now)
            .map_err(|error| error.to_string())?;
        let metadata = self
            .browse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|session| session.score_metadata.clone())
            .unwrap_or_else(|| LyricsTrackMetadata {
                title: None,
                artist: None,
                album: None,
                duration_ms: None,
            });
        Ok(LyricsTrackResultDto {
            lyrics: None,
            candidates: candidates
                .iter()
                .map(|candidate| candidate_dto(&metadata, candidate))
                .collect(),
            status: LyricsResultStatusDto::Candidates,
            error: None,
            has_more,
        })
    }
}

#[cfg(test)]
async fn fetch_provider_candidates<T: crate::lyrics_provider::HttpTransport + 'static>(
    client: Arc<LyricsProviderClient<T>>,
    metadata: LyricsTrackMetadata,
    cancellation: CancellationToken,
    search: LyricsSearchSettings,
) -> Result<Vec<LyricCandidate>, ProviderError> {
    let mut session = LyricBrowseSession {
        track_id: TrackId::new(),
        score_metadata: metadata.clone(),
        search_metadata: vec![metadata],
        pending: VecDeque::new(),
        seen: HashSet::new(),
        next_page: 1,
        exhausted: false,
        generation: 0,
        search,
    };
    pull_lyric_batch(client, &mut session, &cancellation, LYRIC_BATCH_SIZE).await
}

async fn pull_lyric_batch<T: crate::lyrics_provider::HttpTransport + 'static>(
    client: Arc<LyricsProviderClient<T>>,
    session: &mut LyricBrowseSession,
    cancellation: &CancellationToken,
    limit: usize,
) -> Result<Vec<LyricCandidate>, ProviderError> {
    let mut batch = Vec::new();
    while batch.len() < limit {
        if cancellation.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if let Some(hit) = session.pending.pop_front() {
            batch.push(hit);
            continue;
        }
        if session.exhausted {
            break;
        }
        let page = session.next_page;
        let (fresh, might_have_more) = load_search_page(
            client.clone(),
            &session.search_metadata,
            page,
            cancellation,
            session.search,
        )
        .await?;
        session.next_page = page.saturating_add(1);
        let mut added = Vec::new();
        for hit in fresh {
            if hit.candidate_id.is_empty()
                || hit.candidate_id.len() > 256
                || hit.provider_track_id.len() > 128
            {
                continue;
            }
            if session.seen.insert(hit.candidate_id.clone()) {
                added.push(hit);
            }
        }
        if added.is_empty() || !might_have_more {
            session.exhausted = true;
        }
        if added.is_empty() {
            break;
        }
        let mut queued: Vec<_> = session.pending.drain(..).collect();
        queued.extend(added);
        let ranked = rank_lyric_candidates(
            &session.score_metadata,
            queued.iter().map(provider_hit_to_lyric_candidate),
        );
        let mut by_id = queued
            .into_iter()
            .map(|hit| (hit.candidate_id.clone(), hit))
            .collect::<HashMap<_, _>>();
        for candidate in ranked {
            if let Some(hit) = by_id.remove(&candidate.candidate_id) {
                session.pending.push_back(hit);
            }
        }
    }
    fetch_lyrics_for_hits(client, batch, cancellation, session.search.amll_enabled()).await
}

async fn load_search_page<T: crate::lyrics_provider::HttpTransport + 'static>(
    client: Arc<LyricsProviderClient<T>>,
    metadata_variants: &[LyricsTrackMetadata],
    page: u32,
    cancellation: &CancellationToken,
    enabled: LyricsSearchSettings,
) -> Result<(Vec<ProviderCandidate>, bool), ProviderError> {
    // Every source is optional (Settings → lyrics → search); with none on there is nothing to ask and no request is
    // made: the usual "no candidates" outcome, not an error.
    if enabled.none_enabled() {
        return Ok((Vec::new(), false));
    }
    let mut variant_hits = vec![Vec::new(); metadata_variants.len()];
    let mut might_have_more = false;
    let mut successful_requests = 0usize;
    let mut first_error = None;

    // Keep script variants in the supplied order (Traditional before Simplified),
    // while querying both lyric providers concurrently within each variant.
    for (variant_index, metadata) in metadata_variants.iter().enumerate() {
        if cancellation.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        // A source that is switched off is never asked (`None`).
        let (netease, mut qqmusic, hanser) = tokio::join!(
            async {
                if enabled.netease {
                    Some(
                        client
                            .search_page(LyricProvider::NetEase, metadata, page, cancellation)
                            .await,
                    )
                } else {
                    None
                }
            },
            async {
                if enabled.qqmusic {
                    Some(
                        client
                            .search_page(LyricProvider::Qq, metadata, page, cancellation)
                            .await,
                    )
                } else {
                    None
                }
            },
            async {
                if enabled.hanser_lyrics {
                    Some(
                        client
                            .search_page(LyricProvider::HanserLyrics, metadata, page, cancellation)
                            .await,
                    )
                } else {
                    None
                }
            },
        );
        // The hanser-lyrics repository (ADR 0041 D11) is fail-soft: its failure is never an error of the search,
        // and it only counts as a successful request when it found something.
        match hanser {
            Some(Ok(mut hanser_hits)) => {
                if !hanser_hits.is_empty() {
                    successful_requests += 1;
                    variant_hits[variant_index].append(&mut hanser_hits);
                }
            }
            Some(Err(ProviderError::Cancelled)) => return Err(ProviderError::Cancelled),
            Some(Err(_)) | None => {}
        }
        let qq_missing = match &qqmusic {
            Some(Ok(hits)) => hits.is_empty(),
            Some(Err(ProviderError::Cancelled)) => return Err(ProviderError::Cancelled),
            Some(Err(_)) => true,
            None => false,
        };
        if page <= 1 && qq_missing && !cancellation.is_cancelled() {
            tokio::select! {
                _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
                _ = tokio::time::sleep(QQ_MISSING_RETRY_DELAY) => {}
            }
            qqmusic = Some(
                client
                    .search_page(LyricProvider::Qq, metadata, page, cancellation)
                    .await,
            );
        }

        for result in [netease, qqmusic].into_iter().flatten() {
            match result {
                Ok(mut provider_hits) => {
                    successful_requests += 1;
                    might_have_more |= provider_hits.len() >= 10;
                    variant_hits[variant_index].append(&mut provider_hits);
                }
                Err(ProviderError::Cancelled) => return Err(ProviderError::Cancelled),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
    }
    if successful_requests == 0 {
        return Err(first_error.unwrap_or(ProviderError::InvalidResponse(
            "provider search failed".to_owned(),
        )));
    }
    let hits = variant_hits.into_iter().flatten().collect();
    Ok((hits, might_have_more))
}

enum FetchOutcome {
    Lyrics(LyricCandidate),
    /// The AMLL QRC text found for a QQ hit, if any.
    Amll(ProviderCandidate, Option<String>),
}

/// A QQ candidate backed by the AMLL TTML DB: the word-timed lines from the QRC plus the
/// translation and romanization of the same song's regular QQ candidate (matched by line start
/// within 300 ms). `None` when the file has no word-timed lines.
fn amll_candidate(
    hit: &ProviderCandidate,
    qrc: &str,
    base: Option<&LyricCandidate>,
) -> Option<LyricCandidate> {
    let mut lyrics = parse_qrc(qrc).ok()?;
    if !lyrics.lines.iter().any(|line| !line.words.is_empty()) {
        return None;
    }
    if let Some(base) = base {
        let mut used = vec![false; base.lyrics.lines.len()];
        for line in &mut lyrics.lines {
            let Some(start) = line.start_ms else { continue };
            let nearest = base
                .lyrics
                .lines
                .iter()
                .enumerate()
                .filter(|(index, other)| {
                    !used[*index]
                        && other.start_ms.is_some_and(|other| {
                            other.abs_diff(start) <= AMLL_AUXILIARY_TOLERANCE_MS
                        })
                })
                .min_by_key(|(_, other)| other.start_ms.unwrap_or_default().abs_diff(start));
            if let Some((index, other)) = nearest {
                used[index] = true;
                line.translation = other.translation.clone();
                line.romanization = other.romanization.clone();
            }
        }
    }
    Some(LyricCandidate {
        candidate_id: format!("qqmusic-amll:{}", hit.provider_track_id),
        provider: LyricProvider::Qq,
        provider_track_id: Some(hit.provider_track_id.clone()),
        title: hit.title.clone(),
        artist: hit.artist.clone(),
        album: hit.album.clone(),
        duration_ms: hit.duration_ms,
        lyrics,
        score: 0.0,
    })
}

async fn fetch_lyrics_for_hits<T: crate::lyrics_provider::HttpTransport + 'static>(
    client: Arc<LyricsProviderClient<T>>,
    hits: Vec<ProviderCandidate>,
    cancellation: &CancellationToken,
    amll_enabled: bool,
) -> Result<Vec<LyricCandidate>, ProviderError> {
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_LYRIC_FETCHES));
    let mut tasks = JoinSet::new();
    // The first few QQ hits (best ranked first) are also looked up in the AMLL TTML DB for
    // word-timed lyrics; that lookup is optional and never fails the search.
    let amll_hits: Vec<ProviderCandidate> = hits
        .iter()
        .filter(|hit| amll_enabled && hit.provider == LyricProvider::Qq)
        .take(AMLL_LOOKUPS_PER_BATCH)
        .cloned()
        .collect();
    for hit in hits {
        let client = client.clone();
        let cancellation = cancellation.clone();
        let permits = permits.clone();
        tasks.spawn(async move {
            let _permit = tokio::select! {
                _ = cancellation.cancelled() => return Err(ProviderError::Cancelled),
                permit = permits.acquire_owned() => permit.map_err(|_| ProviderError::Cancelled)?,
            };
            let raw = client.fetch_lyrics(&hit, &cancellation).await?;
            raw_to_lyric_candidate(raw).map(FetchOutcome::Lyrics)
        });
    }
    for hit in amll_hits {
        let client = client.clone();
        let cancellation = cancellation.clone();
        tasks.spawn(async move {
            match client.fetch_amll_qq_qrc(&hit, &cancellation).await {
                Ok(qrc) => Ok(FetchOutcome::Amll(hit, qrc)),
                Err(ProviderError::Cancelled) => Err(ProviderError::Cancelled),
                Err(_) => Ok(FetchOutcome::Amll(hit, None)),
            }
        });
    }
    let mut candidates = Vec::new();
    let mut amll_found = Vec::new();
    let mut first_fetch_error = None;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(FetchOutcome::Amll(hit, qrc))) => {
                if let Some(qrc) = qrc {
                    amll_found.push((hit, qrc));
                }
            }
            Ok(Ok(FetchOutcome::Lyrics(candidate))) => {
                if !candidate.lyrics.lines.is_empty()
                    || candidate.lyrics.raw_karaoke.is_some()
                    || !candidate.lyrics.raw_text.is_empty()
                {
                    candidates.push(candidate);
                }
            }
            Ok(Err(ProviderError::Cancelled)) if cancellation.is_cancelled() => {
                return Err(ProviderError::Cancelled)
            }
            Ok(Err(error)) => {
                first_fetch_error.get_or_insert(error);
            }
            Err(error) => {
                first_fetch_error.get_or_insert(ProviderError::Transport(error.to_string()));
            }
        };
    }
    for (hit, qrc) in amll_found {
        let base = candidates.iter().find(|candidate| {
            candidate.provider == LyricProvider::Qq
                && candidate.provider_track_id.as_deref() == Some(hit.provider_track_id.as_str())
        });
        if let Some(candidate) = amll_candidate(&hit, &qrc, base) {
            candidates.push(candidate);
        }
    }
    if cancellation.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    if candidates.is_empty() {
        if let Some(error) = first_fetch_error {
            return Err(error);
        }
    }
    Ok(candidates)
}

fn provider_hit_to_lyric_candidate(hit: &ProviderCandidate) -> LyricCandidate {
    LyricCandidate {
        candidate_id: hit.candidate_id.clone(),
        provider: hit.provider,
        provider_track_id: Some(hit.provider_track_id.clone()),
        title: hit.title.clone(),
        artist: hit.artist.clone(),
        album: hit.album.clone(),
        duration_ms: hit.duration_ms,
        lyrics: empty_parsed_lyrics(),
        score: 0.0,
    }
}

fn raw_to_lyric_candidate(raw: RawLyricCandidate) -> Result<LyricCandidate, ProviderError> {
    let mut lyrics = if let Some(text) = raw
        .synced_lyrics
        .as_deref()
        .filter(|_| raw.provider == LyricProvider::HanserLyrics)
    {
        // One file holds the word-timed lines and their translation lines (enhanced LRC, ADR 0041).
        match parse_any_lyrics(text) {
            Ok(LyricsContent::Parsed(parsed)) => Ok(parsed),
            Ok(LyricsContent::Unusable) => Ok(empty_parsed_lyrics()),
            Err(error) => Err(error),
        }
    } else if let Some(text) = raw.synced_lyrics.as_deref() {
        if looks_like_yrc(text) {
            parse_yrc(text)
        } else {
            parse_lrc(text)
        }
    } else if let Some(text) = raw.plain_lyrics.as_deref() {
        parse_lrc(text)
    } else if let Some(qrc) = raw
        .raw_karaoke
        .as_ref()
        .and_then(|payload| payload.qrc_base64.as_deref())
    {
        preserve_qrc(qrc)
    } else {
        Ok(empty_parsed_lyrics())
    }
    .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;

    if lyrics.lines.is_empty() {
        if let Some(plain) = raw.plain_lyrics.as_deref() {
            lyrics = parse_lrc(plain)
                .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;
        }
    }
    // NetEase word timing (ADR 0041): the yrc becomes the lyrics when it covers the LRC; the
    // translation and romanization aligned to it (`ytlrc`/`yromalrc`) are matched exactly, the
    // LRC-aligned ones (`tlyric`/`romalrc`) to the nearest line within 300 ms.
    if let Some(yrc) = raw
        .raw_yrc
        .as_deref()
        .and_then(|text| parse_yrc(text).ok())
        .filter(|yrc| lyrics.format != LyricFormat::Yrc && yrc_matches_lrc(yrc, &lyrics))
    {
        lyrics = yrc;
    }
    if lyrics.format == LyricFormat::Yrc {
        let to_error = |error: player_core::lyrics::LyricsParseError| {
            ProviderError::InvalidResponse(error.to_string())
        };
        for (aligned, fallback, kind) in [
            (
                raw.yrc_translation.as_deref(),
                raw.translation.as_deref(),
                LyricAuxiliaryKind::Translation,
            ),
            (
                raw.yrc_romanization.as_deref(),
                raw.romanization.as_deref(),
                LyricAuxiliaryKind::Romanization,
            ),
        ] {
            if let Some(aligned) = aligned {
                merge_lrc_auxiliary(&mut lyrics, aligned, kind).map_err(to_error)?;
            }
            if let Some(fallback) = fallback {
                merge_lrc_auxiliary_nearest(&mut lyrics, fallback, kind, 300).map_err(to_error)?;
            }
        }
    } else if lyrics.synced {
        if let Some(translation) = raw.translation.as_deref() {
            merge_lrc_auxiliary(&mut lyrics, translation, LyricAuxiliaryKind::Translation)
                .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;
        }
        if let Some(romanization) = raw.romanization.as_deref() {
            merge_lrc_auxiliary(&mut lyrics, romanization, LyricAuxiliaryKind::Romanization)
                .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;
        }
    }

    let raw_karaoke_json = preserve_raw_karaoke(&raw)?;
    if raw_karaoke_json.is_some() {
        lyrics = with_raw_karaoke(lyrics, raw_karaoke_json);
    }
    Ok(LyricCandidate {
        candidate_id: raw.candidate_id,
        provider: raw.provider,
        provider_track_id: Some(raw.provider_track_id),
        title: raw.title,
        artist: raw.artist,
        album: raw.album,
        duration_ms: raw.duration_ms,
        lyrics,
        score: 0.0,
    })
}

#[derive(Serialize)]
struct PreservedKaraoke<'a> {
    yrc: Option<&'a str>,
    qrc_base64: Option<&'a str>,
    translation_base64: Option<&'a str>,
    romanization_base64: Option<&'a str>,
}

fn preserve_raw_karaoke(raw: &RawLyricCandidate) -> Result<Option<String>, ProviderError> {
    let preserved = PreservedKaraoke {
        yrc: raw.raw_yrc.as_deref(),
        qrc_base64: raw
            .raw_karaoke
            .as_ref()
            .and_then(|payload| payload.qrc_base64.as_deref()),
        translation_base64: raw
            .raw_karaoke
            .as_ref()
            .and_then(|payload| payload.translation_base64.as_deref()),
        romanization_base64: raw
            .raw_karaoke
            .as_ref()
            .and_then(|payload| payload.romanization_base64.as_deref()),
    };
    if preserved.yrc.is_none()
        && preserved.qrc_base64.is_none()
        && preserved.translation_base64.is_none()
        && preserved.romanization_base64.is_none()
    {
        return Ok(None);
    }
    serde_json::to_string(&preserved)
        .map(Some)
        .map_err(|error| ProviderError::InvalidResponse(error.to_string()))
}

fn empty_parsed_lyrics() -> ParsedLyrics {
    ParsedLyrics {
        format: LyricFormat::Plain,
        lines: Vec::new(),
        raw_text: String::new(),
        raw_karaoke: None,
        synced: false,
    }
}

fn looks_like_yrc(text: &str) -> bool {
    text.lines().any(|line| {
        let Some((timing, _)) = line
            .trim()
            .strip_prefix('[')
            .and_then(|line| line.split_once(']'))
        else {
            return false;
        };
        let mut parts = timing.split(',');
        matches!((parts.next(), parts.next(), parts.next()), (Some(start), Some(duration), None)
            if start.parse::<u64>().is_ok() && duration.parse::<u64>().is_ok())
    })
}

fn provider_error_message(_error: &ProviderError) -> String {
    "線上歌詞來源目前無法使用，請稍後再試。".to_owned()
}

fn candidate_dto(
    _metadata: &LyricsTrackMetadata,
    candidate: &LyricCandidate,
) -> LyricsCandidateDto {
    let confidence = if candidate.score >= HIGH_CONFIDENCE_SCORE {
        LyricsConfidenceDto::High
    } else if candidate.score >= 0.72 {
        LyricsConfidenceDto::Medium
    } else {
        LyricsConfidenceDto::Low
    };
    // Only notes about the candidate itself; the title / artist / length / album comparison is not
    // listed (user decision 2026-10-22: the picker no longer shows a match-explanation line).
    let mut reasons = Vec::new();
    if candidate.lyrics.format == LyricFormat::Qrc && candidate.lyrics.lines.is_empty() {
        reasons.push("僅保留未解碼的 QRC 原始資料，沒有可顯示的歌詞文字".to_owned());
    } else if !candidate.lyrics.synced {
        reasons.push("此候選沒有逐行時間戳，僅作未同步歌詞顯示".to_owned());
    }
    LyricsCandidateDto {
        id: candidate.candidate_id.clone(),
        provider: match candidate.provider {
            LyricProvider::NetEase => LyricsProviderDto::NetEase,
            LyricProvider::Qq => LyricsProviderDto::QqMusic,
            LyricProvider::HanserLyrics => LyricsProviderDto::HanserLyrics,
            LyricProvider::Sidecar => LyricsProviderDto::Local,
            LyricProvider::Embedded => LyricsProviderDto::Embedded,
        },
        provider_name: crate::hanser_lyrics::provider_name_for(candidate.provider),
        title: candidate.title.clone().unwrap_or_default(),
        artist: candidate.artist.clone().unwrap_or_default(),
        album: candidate.album.clone(),
        duration_ms: candidate.duration_ms,
        score: candidate.score,
        confidence,
        reasons,
        preview_lines: candidate
            .lyrics
            .lines
            .iter()
            .filter(|line| !line.text.trim().is_empty())
            .take(3)
            .map(|line| line.text.clone())
            .collect(),
        has_synced_lyrics: candidate.lyrics.synced,
        has_word_synced_lyrics: has_word_synced_lyrics(&candidate.lyrics),
        has_translation: has_translation(&candidate.lyrics),
        has_romanization: has_romanization(&candidate.lyrics),
    }
}

/// Whether the lyrics a player would show have word timing. Encrypted QRC kept alongside a QQ
/// result does not count: it is never decoded (ADR 0041).
fn has_word_synced_lyrics(lyrics: &ParsedLyrics) -> bool {
    lyrics.lines.iter().any(|line| !line.words.is_empty())
}

fn has_translation(lyrics: &ParsedLyrics) -> bool {
    lyrics.lines.iter().any(|line| {
        line.translation
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    }) || preserved_karaoke_has_nonempty_field(lyrics, &["translation_base64", "translationBase64"])
}

fn has_romanization(lyrics: &ParsedLyrics) -> bool {
    lyrics.lines.iter().any(|line| {
        line.romanization
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    }) || preserved_karaoke_has_nonempty_field(
        lyrics,
        &["romanization_base64", "romanizationBase64"],
    )
}

fn preserved_karaoke_has_nonempty_field(lyrics: &ParsedLyrics, keys: &[&str]) -> bool {
    let Some(raw_karaoke) = lyrics.raw_karaoke.as_deref() else {
        return false;
    };
    let Ok(preserved) = serde_json::from_str::<serde_json::Value>(raw_karaoke) else {
        return false;
    };
    keys.iter().any(|key| {
        preserved
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|payload| !payload.trim().is_empty())
    })
}

struct LyricsSearchGuard {
    request_id: String,
    generation: u64,
    active_searches: Arc<Mutex<HashMap<String, ActiveLyricsSearch>>>,
    cancellation: CancellationToken,
}

impl Drop for LyricsSearchGuard {
    fn drop(&mut self) {
        self.cancellation.cancel();
        let mut active = self
            .active_searches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active
            .get(&self.request_id)
            .is_some_and(|search| search.generation == self.generation)
        {
            active.remove(&self.request_id);
        }
    }
}

fn validate_request_id(request_id: &str) -> Result<(), String> {
    if request_id.is_empty()
        || request_id.len() > MAX_REQUEST_ID_BYTES
        || request_id.chars().any(char::is_control)
    {
        return Err("歌詞搜尋識別碼無效。".to_owned());
    }
    Ok(())
}

impl LyricsTrackResultDto {
    fn ready(lyrics: TrackLyricsDto) -> Self {
        Self {
            lyrics: Some(lyrics),
            candidates: Vec::new(),
            status: LyricsResultStatusDto::Ready,
            error: None,
            has_more: false,
        }
    }

    fn empty(error: Option<String>) -> Self {
        Self {
            lyrics: None,
            candidates: Vec::new(),
            status: if error.is_some() {
                LyricsResultStatusDto::Error
            } else {
                LyricsResultStatusDto::Empty
            },
            error,
            has_more: false,
        }
    }

    fn cleared() -> Self {
        Self {
            lyrics: None,
            candidates: Vec::new(),
            status: LyricsResultStatusDto::Cleared,
            error: None,
            has_more: false,
        }
    }
}

fn is_cleared_lyrics(lyrics: &TrackLyrics) -> bool {
    lyrics.manually_selected
        && lyrics.candidate_id.as_deref() == Some(CLEARED_LYRICS_CANDIDATE_ID)
        && lyrics.lyrics.lines.is_empty()
        && lyrics.lyrics.raw_text.is_empty()
}

#[tauri::command]
pub async fn lyrics_get_track(
    state: State<'_, super::AppState>,
    app: AppHandle,
    track_id: String,
) -> Result<LyricsTrackResultDto, String> {
    let track_id = TrackId::parse(&track_id).map_err(|_| "曲目識別碼無效。".to_owned())?;
    let database = super::lyrics_database_for_track(&state, track_id)?;
    let settings = state
        .settings
        .snapshot()
        .map_err(|error| error.to_string())?;
    let started = std::time::Instant::now();
    let result = load_track_result_with_context(
        database.as_database(),
        track_id,
        Some(&app),
        &settings.sources,
        settings.lyrics_local_search.kinds(),
    )
    .await;
    eprintln!(
        "[lyrics] lyrics_get_track took {} ms",
        started.elapsed().as_millis()
    );
    result
}

#[tauri::command]
pub async fn lyrics_search(
    state: State<'_, super::AppState>,
    app: AppHandle,
    track_id: String,
    request_id: String,
    manual: Option<bool>,
    query: Option<String>,
) -> Result<LyricsTrackResultDto, String> {
    let _database_work = super::enter_database_work(&state)?;
    let track_id = TrackId::parse(&track_id).map_err(|_| "曲目識別碼無效。".to_owned())?;
    validate_request_id(&request_id)?;
    if manual.unwrap_or(false) {
        let never_cancelled = Mutex::new(None);
        return lyrics_search_body(
            &state,
            &app,
            track_id,
            &request_id,
            true,
            query,
            &never_cancelled,
        )
        .await;
    }
    // Automatic: every window that asks about this track shares one provider search (with the same switches on).
    let state_ref: &super::AppState = &state;
    let settings = state
        .settings
        .snapshot()
        .map_err(|error| error.to_string())?;
    state
        .lyrics_service
        .shared_auto_search(
            track_id,
            settings.lyrics_search,
            settings.lyrics_local_search.kinds(),
            || async {
                let token_slot = Mutex::new(None);
                let result = lyrics_search_body(
                    state_ref,
                    &app,
                    track_id,
                    &request_id,
                    false,
                    query.clone(),
                    &token_slot,
                )
                .await;
                let cancelled = token_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled);
                (result, cancelled)
            },
        )
        .await
}

#[allow(clippy::too_many_arguments)]
async fn lyrics_search_body(
    state: &super::AppState,
    app: &AppHandle,
    track_id: TrackId,
    request_id: &str,
    manual: bool,
    query: Option<String>,
    token_slot: &Mutex<Option<CancellationToken>>,
) -> Result<LyricsTrackResultDto, String> {
    let database = super::lyrics_database_for_track(state, track_id)?;
    let settings = state
        .settings
        .snapshot()
        .map_err(|error| error.to_string())?;
    search_loaded_track(
        &state.lyrics_service,
        database.as_database(),
        Some(app),
        &settings.sources,
        track_id,
        request_id,
        manual,
        query,
        token_slot,
        settings.lyrics_search,
        settings.lyrics_local_search.kinds(),
    )
    .await
}

/// Load the track's lyrics as `lyrics_get_track` does, then search the providers when that is
/// called for: always for a manual search, for an automatic one only when nothing was found and
/// the user has not removed the lyrics (「移除歌詞」, ADR 0041).
#[allow(clippy::too_many_arguments)]
async fn search_loaded_track<T: crate::lyrics_provider::HttpTransport + 'static>(
    service: &LyricsService<T>,
    database: &Database,
    app: Option<&AppHandle>,
    sources: &[super::settings::SourceEntry],
    track_id: TrackId,
    request_id: &str,
    manual: bool,
    query: Option<String>,
    token_slot: &Mutex<Option<CancellationToken>>,
    lyrics_search: LyricsSearchSettings,
    local: LocalLyricsKinds,
) -> Result<LyricsTrackResultDto, String> {
    // The switches (Settings → lyrics → search) govern only the automatic lookup. A manual search (the picker opening,
    // pressing search or retry) asks every online source and reads every kind of local lyrics, whatever they say.
    let (lyrics_search, local) = if manual {
        (LyricsSearchSettings::default(), LocalLyricsKinds::ALL)
    } else {
        (lyrics_search, local)
    };
    let (cancellation, _guard) = service.begin_search(request_id)?;
    *token_slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cancellation.clone());
    let initial = load_track_result_with_context(database, track_id, app, sources, local).await?;
    // Automatic follow-up after an empty get may rediscover local/embedded lyrics.
    // Explicit manual selection must continue to provider candidates even when lyrics exist.
    // Cleared tracks (no local lyrics either) skip automatic provider search until the user
    // searches manually.
    if !manual
        && (initial.lyrics.is_some() || matches!(initial.status, LyricsResultStatusDto::Cleared))
    {
        return Ok(initial);
    }
    if cancellation.is_cancelled() {
        return Ok(LyricsTrackResultDto::empty(None));
    }
    let track = database
        .get_track_summary(track_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "找不到這首曲目。".to_owned())?;
    let query = query
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let local_candidates = if manual {
        local_source_candidates(database, track_id, &track)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let searched = service
        .search_track(
            database,
            track_id,
            &track,
            cancellation,
            !manual,
            query,
            lyrics_search,
        )
        .await;
    let mut result = match searched {
        Ok(result) => result,
        Err(_) if manual && !local_candidates.is_empty() => LyricsTrackResultDto {
            lyrics: None,
            candidates: Vec::new(),
            status: LyricsResultStatusDto::Candidates,
            error: None,
            has_more: false,
        },
        Err(error) => return Err(error),
    };
    if manual {
        let mut merged = local_candidates;
        merged.append(&mut result.candidates);
        result.candidates = merged;
        if result.lyrics.is_none() {
            // Keep already-playing lyrics so dismiss can restore playback UI without reload.
            result.lyrics = initial.lyrics;
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn lyrics_load_more(
    state: State<'_, super::AppState>,
    track_id: String,
) -> Result<LyricsTrackResultDto, String> {
    let _database_work = super::enter_database_work(&state)?;
    let track_id = TrackId::parse(&track_id).map_err(|_| "曲目識別碼無效。".to_owned())?;
    let database = super::lyrics_database_for_track(&state, track_id)?;
    state
        .lyrics_service
        .load_more_track(database.as_database(), track_id, CancellationToken::new())
        .await
}

#[tauri::command]
pub fn lyrics_cancel_search(state: State<'_, super::AppState>, request_id: String) {
    state.lyrics_service.cancel_search(&request_id);
}

#[tauri::command]
pub async fn lyrics_clear_track(
    state: State<'_, super::AppState>,
    app: AppHandle,
    track_id: String,
) -> Result<LyricsTrackResultDto, String> {
    let _database_work = super::enter_database_work(&state)?;
    let track_id = TrackId::parse(&track_id).map_err(|_| "曲目識別碼無效。".to_owned())?;
    let database = super::lyrics_database_for_track(&state, track_id)?;
    let now = super::now_utc_epoch_ms()?;
    save_cleared_sentinel(database.as_database(), track_id, now)?;
    // The file's own lyrics still show after 「移除歌詞」; only the automatic search stays off.
    let settings = state
        .settings
        .snapshot()
        .map_err(|error| error.to_string())?;
    load_track_result_with_context(
        database.as_database(),
        track_id,
        Some(&app),
        &settings.sources,
        settings.lyrics_local_search.kinds(),
    )
    .await
}

/// 「移除歌詞」: drop the stored lyrics and persist an empty manual sentinel, which keeps the
/// automatic provider search off until the user manually picks lyrics again (ADR 0041).
fn save_cleared_sentinel(
    database: &Database,
    track_id: TrackId,
    now_utc_ms: i64,
) -> Result<(), String> {
    database
        .clear_track_lyrics(track_id)
        .map_err(|error| error.to_string())?;
    database
        .save_manual_track_lyrics(&TrackLyrics {
            track_id,
            provider: LyricProvider::Sidecar,
            candidate_id: Some(CLEARED_LYRICS_CANDIDATE_ID.to_owned()),
            lyrics: empty_parsed_lyrics(),
            manually_selected: true,
            updated_at_utc_ms: now_utc_ms,
        })
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn lyrics_select_candidate(
    state: State<'_, super::AppState>,
    track_id: String,
    candidate_id: String,
) -> Result<TrackLyricsDto, String> {
    let _database_work = super::enter_database_work(&state)?;
    let track_id = TrackId::parse(&track_id).map_err(|_| "曲目識別碼無效。".to_owned())?;
    if candidate_id.is_empty() || candidate_id.len() > 256 {
        return Err("歌詞候選識別碼無效，請重新搜尋。".to_owned());
    }
    let database = super::lyrics_database_for_track(&state, track_id)?;
    select_candidate_from_database(
        database.as_database(),
        track_id,
        &candidate_id,
        super::now_utc_epoch_ms()?,
    )
}

fn select_candidate_from_database(
    database: &Database,
    track_id: TrackId,
    candidate_id: &str,
    selected_at_utc_ms: i64,
) -> Result<TrackLyricsDto, String> {
    if let Some(provider) = local_candidate_provider(candidate_id) {
        return select_local_lyric_candidate(
            database,
            track_id,
            provider,
            candidate_id,
            selected_at_utc_ms,
        );
    }
    let track = database
        .get_track_summary(track_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "找不到這首曲目。".to_owned())?;
    let selected = database
        .select_lyric_candidate(track_id, candidate_id, selected_at_utc_ms)
        .map_err(|error| error.to_string())?;
    Ok(persisted_lyrics_dto(&track, selected))
}

fn local_candidate_provider(candidate_id: &str) -> Option<LyricProvider> {
    match candidate_id {
        LOCAL_SIDECAR_CANDIDATE_ID => Some(LyricProvider::Sidecar),
        LOCAL_EMBEDDED_CANDIDATE_ID => Some(LyricProvider::Embedded),
        _ => None,
    }
}

#[cfg(test)]
async fn load_track_result(
    database: &Database,
    track_id: TrackId,
) -> Result<LyricsTrackResultDto, String> {
    load_track_result_with_context(database, track_id, None, &[], LocalLyricsKinds::ALL).await
}

async fn load_track_result_with_context(
    database: &Database,
    track_id: TrackId,
    app: Option<&AppHandle>,
    sources: &[super::settings::SourceEntry],
    local: LocalLyricsKinds,
) -> Result<LyricsTrackResultDto, String> {
    let track = database
        .get_track_summary(track_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "找不到這首曲目。".to_owned())?;
    let cached = database
        .get_track_lyrics(track_id)
        .map_err(|error| error.to_string())?;

    // Resolution order: a lyric candidate the user explicitly picked is linked to this TrackId in
    // the library database and wins over local sidecar/embedded lyrics until it is cleared or
    // re-picked. A cleared sentinel (empty manual row, 「移除歌詞」) only turns off the automatic
    // online search (ADR 0041): the file's embedded lyrics and sidecar are still read and shown,
    // and with none the result is `Cleared` (nothing shown, no automatic search).
    // Without a manual link, local lyrics beat the automatic provider cache.
    // A pick of the song's own `.lrc` or embedded lyrics is a reference, read live (ADR 0013 lyrics
    // note, 2026-10-22): when that source is empty now, the normal order below applies, and the
    // row's stored text (rows from before this rule kept a snapshot) is never used.
    let mut cached = cached;
    let mut cleared = false;
    if let Some(selected) = cached.as_ref().filter(|cached| cached.manually_selected) {
        if is_cleared_lyrics(selected) {
            cleared = true;
            cached = None;
        } else {
            match manual_lyrics_dto(app, database, &track, selected).await? {
                Some(lyrics) => return Ok(LyricsTrackResultDto::ready(lyrics)),
                None => cached = None,
            }
        }
    }

    let local = local_lyrics_for_track(app, sources, database, track_id, &track, local).await?;
    if cleared {
        return Ok(match local {
            LocalLyricsLookup::Found(lyrics) => LyricsTrackResultDto::ready(lyrics),
            LocalLyricsLookup::Missing | LocalLyricsLookup::Oversized => {
                LyricsTrackResultDto::cleared()
            }
        });
    }
    match local {
        LocalLyricsLookup::Found(lyrics) => Ok(LyricsTrackResultDto::ready(lyrics)),
        LocalLyricsLookup::Oversized => match cached {
            Some(cached) => Ok(LyricsTrackResultDto::ready(persisted_lyrics_dto(
                &track, cached,
            ))),
            None => Ok(LyricsTrackResultDto::empty(Some(
                "本機歌詞檔超過 2 MiB 限制。".to_owned(),
            ))),
        },
        LocalLyricsLookup::Missing => match cached {
            Some(cached) => Ok(LyricsTrackResultDto::ready(persisted_lyrics_dto(
                &track, cached,
            ))),
            None => Ok(LyricsTrackResultDto::empty(None)),
        },
    }
}

enum LocalLyricsLookup {
    Found(TrackLyricsDto),
    Missing,
    Oversized,
}

/// One local lyric source of a track as its file holds it now.
struct FoundLocalLyrics {
    provider: LyricProvider,
    lyrics: ParsedLyrics,
}

/// Where the track's files are and what the library knows of its sidecar: all that is taken from the database (ADR 0040).
fn local_lyric_files(
    database: &Database,
    track_id: TrackId,
) -> Result<(Vec<player_core::MediaLocator>, LyricSidecarLookup), String> {
    let locators = database
        .track_locators(track_id)
        .map_err(|error| error.to_string())?;
    let sidecar = database
        .track_lyric_sidecar(track_id)
        .map_err(|error| error.to_string())?;
    Ok((locators, sidecar))
}

/// The local lyrics of a track, read from its files now (ADR 0040, 0041): the lyrics in its tags, then the sidecar the
/// sync found beside it (only `NotScanned` looks for one). `first_only` stops at the first (the playback order). The
/// second value says a lyric text was skipped for being larger than the limit. `kinds` are the kinds the user lets the
/// lookup read (Settings → lyrics → local): a kind that is off is not read at all. Blocking file (or server) I/O.
#[cfg(target_os = "windows")]
fn read_local_lyrics(
    _app: Option<&AppHandle>,
    locators: &[player_core::MediaLocator],
    sidecar: &LyricSidecarLookup,
    first_only: bool,
    kinds: LocalLyricsKinds,
) -> (Vec<FoundLocalLyrics>, bool) {
    let found = |item: player_platform_windows::FoundLyrics| FoundLocalLyrics {
        provider: item.provider,
        lyrics: item.lyrics,
    };
    if first_only {
        match find_lyrics_of_kinds(locators, sidecar, kinds) {
            LyricsLookup::Found(item) => (vec![found(item)], false),
            LyricsLookup::Missing => (Vec::new(), false),
            LyricsLookup::Oversized => (Vec::new(), true),
        }
    } else {
        (
            find_all_lyrics_of_kinds(locators, sidecar, kinds)
                .into_iter()
                .map(found)
                .collect(),
            false,
        )
    }
}

#[cfg(target_os = "android")]
fn read_local_lyrics(
    app: Option<&AppHandle>,
    locators: &[player_core::MediaLocator],
    sidecar: &LyricSidecarLookup,
    first_only: bool,
    kinds: LocalLyricsKinds,
) -> (Vec<FoundLocalLyrics>, bool) {
    android_find_all_lyrics(app, locators, first_only, sidecar, kinds)
}

#[cfg(not(any(target_os = "windows", target_os = "android")))]
fn read_local_lyrics(
    _app: Option<&AppHandle>,
    _locators: &[player_core::MediaLocator],
    _sidecar: &LyricSidecarLookup,
    _first_only: bool,
    _kinds: LocalLyricsKinds,
) -> (Vec<FoundLocalLyrics>, bool) {
    (Vec::new(), false)
}

/// [`read_local_lyrics`] for a track of the library, on a blocking worker.
async fn read_local_lyrics_of_track(
    app: Option<&AppHandle>,
    database: &Database,
    track_id: TrackId,
    first_only: bool,
    kinds: LocalLyricsKinds,
) -> Result<(Vec<FoundLocalLyrics>, bool), String> {
    // The master switch off (or both kinds off): nothing is opened, not even the library for the sidecar.
    if !kinds.any() {
        return Ok((Vec::new(), false));
    }
    let (locators, sidecar) = local_lyric_files(database, track_id)?;
    if locators.is_empty() {
        return Ok((Vec::new(), false));
    }
    // Only Android reads through the app (a legacy content:// track); elsewhere no handle is moved to the worker.
    #[cfg(target_os = "android")]
    let work = {
        let app = app.cloned();
        move || read_local_lyrics(app.as_ref(), &locators, &sidecar, first_only, kinds)
    };
    #[cfg(not(target_os = "android"))]
    let work = {
        let _ = app;
        move || read_local_lyrics(None, &locators, &sidecar, first_only, kinds)
    };
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| format!("讀取本機歌詞工作失敗：{error}"))
}

/// The lyrics beside and inside the track's file, as the files hold them now.
///
/// Nothing of the lyrics' content is kept in the library (ADR 0040): the tags are read every time (for a remote track
/// the cover lookup of the same song shares its tag read), and the sidecar is looked for beside the song every time (the
/// kinds of `LYRIC_SIDECAR_EXTENSIONS` and the file the sync recorded; read through the disk cache for a remote track),
/// so an edit or a new file made anywhere shows without a sync. The work runs on its own blocking worker, never in the
/// playback path. A server that cannot be reached fails at once (`GuardedFs` backoff); local tracks never wait on one.
async fn local_lyrics_for_track(
    app: Option<&AppHandle>,
    _sources: &[super::settings::SourceEntry],
    database: &Database,
    track_id: TrackId,
    track: &TrackSummary,
    kinds: LocalLyricsKinds,
) -> Result<LocalLyricsLookup, String> {
    let started = std::time::Instant::now();
    let (found, oversized) =
        read_local_lyrics_of_track(app, database, track_id, true, kinds).await?;
    if started.elapsed() > std::time::Duration::from_millis(200) {
        eprintln!(
            "[lyrics] local lyrics read took {} ms",
            started.elapsed().as_millis()
        );
    }
    Ok(match found.into_iter().next() {
        Some(item) => LocalLyricsLookup::Found(track_lyrics_dto(
            track.id,
            track,
            item.provider,
            false,
            &item.lyrics,
        )),
        None if oversized => LocalLyricsLookup::Oversized,
        None => LocalLyricsLookup::Missing,
    })
}

async fn local_source_candidates(
    database: &Database,
    track_id: TrackId,
    track: &TrackSummary,
) -> Result<Vec<LyricsCandidateDto>, String> {
    // Manual: every kind, whatever the automatic-lookup switch says.
    let (found, _) =
        read_local_lyrics_of_track(None, database, track_id, false, LocalLyricsKinds::ALL).await?;
    Ok(found
        .iter()
        .filter_map(|item| local_source_candidate_dto(track, item.provider, &item.lyrics))
        .collect())
}

fn local_source_candidate_dto(
    track: &TrackSummary,
    provider: LyricProvider,
    lyrics: &ParsedLyrics,
) -> Option<LyricsCandidateDto> {
    let (id, dto_provider, reason) = match provider {
        LyricProvider::Sidecar => (
            LOCAL_SIDECAR_CANDIDATE_ID,
            LyricsProviderDto::Local,
            "同資料夾同名 LRC",
        ),
        LyricProvider::Embedded => (
            LOCAL_EMBEDDED_CANDIDATE_ID,
            LyricsProviderDto::Embedded,
            "音訊檔內嵌歌詞",
        ),
        LyricProvider::NetEase | LyricProvider::Qq | LyricProvider::HanserLyrics => return None,
    };
    Some(LyricsCandidateDto {
        id: id.to_owned(),
        provider: dto_provider,
        provider_name: None,
        title: track.title.clone().unwrap_or_default(),
        artist: track.artist.clone().unwrap_or_default(),
        album: track.album.clone(),
        duration_ms: track.duration_ms,
        score: 1.0,
        confidence: LyricsConfidenceDto::High,
        reasons: vec![reason.to_owned()],
        preview_lines: lyrics
            .lines
            .iter()
            .filter(|line| !line.text.trim().is_empty())
            .take(3)
            .map(|line| line.text.clone())
            .collect(),
        has_synced_lyrics: lyrics.synced,
        has_word_synced_lyrics: has_word_synced_lyrics(lyrics),
        has_translation: has_translation(lyrics),
        has_romanization: has_romanization(lyrics),
    })
}

/// The manual row for a pick of a local source: provider and candidate id, no text.
fn local_pick_reference(
    track_id: TrackId,
    provider: LyricProvider,
    candidate_id: &str,
    updated_at_utc_ms: i64,
) -> TrackLyrics {
    TrackLyrics {
        track_id,
        provider,
        candidate_id: Some(candidate_id.to_owned()),
        lyrics: empty_parsed_lyrics(),
        manually_selected: true,
        updated_at_utc_ms,
    }
}

/// Saving the song details with changed lyrics links the track to its embedded lyrics (user decision
/// 2026-10-22): the embedded lyrics then win over a same-name `.lrc` and earlier picks.
pub(crate) fn link_embedded_lyrics(
    database: &Database,
    track_id: TrackId,
    updated_at_utc_ms: i64,
) -> Result<(), String> {
    database
        .save_manual_track_lyrics(&local_pick_reference(
            track_id,
            LyricProvider::Embedded,
            LOCAL_EMBEDDED_CANDIDATE_ID,
            updated_at_utc_ms,
        ))
        .map_err(|error| error.to_string())
}

/// What a manual row shows: an online pick is its stored text; a local pick is the source's current
/// lyrics, or `None` when that source is empty now.
async fn manual_lyrics_dto(
    app: Option<&AppHandle>,
    database: &Database,
    track: &TrackSummary,
    selected: &TrackLyrics,
) -> Result<Option<TrackLyricsDto>, String> {
    match selected
        .candidate_id
        .as_deref()
        .and_then(local_candidate_provider)
    {
        Some(provider) => {
            // A manual pick is a manual action: it reads every kind, whatever the automatic-lookup switch says.
            let (found, _) =
                read_local_lyrics_of_track(app, database, track.id, false, LocalLyricsKinds::ALL)
                    .await?;
            Ok(found
                .into_iter()
                .find(|item| item.provider == provider)
                .map(|item| track_lyrics_dto(track.id, track, provider, true, &item.lyrics)))
        }
        None => Ok(Some(persisted_lyrics_dto(track, selected.clone()))),
    }
}

/// A local lyric text (embedded or sidecar) read by its content (ADR 0041): LRC, yrc, SRT, ASS or
/// plain text. A broken subtitle is `None`, like no lyrics, so the next source is tried.
#[cfg(target_os = "android")]
fn parse_local_lyric_text(raw: &str) -> Option<ParsedLyrics> {
    player_core::parse_any_lyrics(raw)
        .ok()
        .and_then(player_core::LyricsContent::usable)
}

fn select_local_lyric_candidate(
    database: &Database,
    track_id: TrackId,
    provider: LyricProvider,
    candidate_id: &str,
    selected_at_utc_ms: i64,
) -> Result<TrackLyricsDto, String> {
    let track = database
        .get_track_summary(track_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "找不到這首曲目。".to_owned())?;
    let (locators, sidecar) = local_lyric_files(database, track_id)?;
    let lyrics = read_local_lyrics(None, &locators, &sidecar, false, LocalLyricsKinds::ALL)
        .0
        .into_iter()
        .find(|item| item.provider == provider)
        .map(|item| item.lyrics)
        .ok_or_else(|| "找不到這份本機歌詞。".to_owned())?;
    // Only the reference (provider + candidate id) is kept; the text is read live on every load.
    database
        .save_manual_track_lyrics(&local_pick_reference(
            track_id,
            provider,
            candidate_id,
            selected_at_utc_ms,
        ))
        .map_err(|error| error.to_string())?;
    Ok(track_lyrics_dto(track.id, &track, provider, true, &lyrics))
}

/// Android counterpart of Windows `find_all_lyrics`, in the same order (ADR 0041): the lyrics
/// embedded in the track's tags first, then the sidecar beside a real-path or remote track, as
/// `sidecar` says (the file the sync found, none, or a search when never scanned). `first_only`
/// stops after the first hit (playback lookup). A legacy content:// locator is read for embedded
/// tags only when `app` is given.
#[cfg(target_os = "android")]
fn android_find_all_lyrics(
    app: Option<&AppHandle>,
    locators: &[player_core::MediaLocator],
    first_only: bool,
    sidecar: &LyricSidecarLookup,
    kinds: LocalLyricsKinds,
) -> (Vec<FoundLocalLyrics>, bool) {
    use player_core::MAX_LYRIC_PAYLOAD_BYTES;
    use tauri_plugin_media_index::MediaIndexExt;

    let audio_path = locators.iter().find_map(|locator| match locator {
        player_core::MediaLocator::FileSystem(path) if path.is_file() => Some(path.clone()),
        _ => None,
    });
    let audio_uri = locators.iter().find_map(|locator| match locator {
        player_core::MediaLocator::ContentUri(uri) => Some(uri.clone()),
        player_core::MediaLocator::FileSystem(_) | player_core::MediaLocator::Remote { .. } => None,
    });
    let mut found = Vec::new();
    let mut oversized = false;
    let first = |texts: &[String]| texts.iter().find_map(|text| parse_local_lyric_text(text));

    // A remote track (ADR 0026): its embedded lyrics, then the sidecar beside it, both read through the remote reader.
    if let Some((source_id, remote_path)) = locators.iter().find_map(|locator| match locator {
        player_core::MediaLocator::Remote { source_id, path } => Some((*source_id, path.clone())),
        _ => None,
    }) {
        let (sidecars, embedded, remote_oversized) =
            crate::remote_media::remote_lyric_texts(source_id, &remote_path, sidecar, kinds);
        oversized |= remote_oversized;
        if let Some(lyrics) = first(&embedded) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Embedded,
                lyrics,
            });
            if first_only {
                return (found, oversized);
            }
        }
        if let Some(lyrics) = first(&sidecars) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Sidecar,
                lyrics,
            });
        }
        return (found, oversized);
    }

    let tags_path = match (&audio_path, audio_uri, app) {
        _ if !kinds.embedded => None,
        (Some(path), _, _) => Some((path.clone(), None)),
        (None, Some(uri), Some(app)) => app
            .media_index()
            .cache_content_uri(&uri, 512 * 1024 * 1024)
            .ok()
            .map(|lease| (lease.path().to_path_buf(), Some(lease))),
        _ => None,
    };
    if let Some((path, _lease)) = tags_path {
        // The reader every platform and every remote source uses (DSF and APE-family tags included).
        let mut texts = Vec::new();
        if let Ok(file) = std::fs::File::open(&path) {
            for raw in player_tags::embedded::read_embedded_lyric_texts(file, &path) {
                if raw.len() > MAX_LYRIC_PAYLOAD_BYTES {
                    oversized = true;
                } else {
                    texts.push(raw);
                }
            }
        }
        if let Some(lyrics) = first(&texts) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Embedded,
                lyrics,
            });
            if first_only {
                return (found, oversized);
            }
        }
    }

    if let Some(path) = audio_path.as_deref().filter(|_| kinds.sidecar) {
        // The file is the truth (ADR 0040): a file beside the song is looked for every time, whatever the sync recorded
        // (a sidecar added after the last sync, or a better one than the recorded one, shows at once): four stats.
        // The file the sync recorded joins them (it may differ from the probes in the case of its name, which the sync
        // matched without regard to case); the candidates are in the order of `LYRIC_SIDECAR_EXTENSIONS`.
        let mut ranked: Vec<(usize, std::path::PathBuf)> = player_core::LYRIC_SIDECAR_EXTENSIONS
            .iter()
            .enumerate()
            .filter_map(|(rank, extension)| {
                tauri_plugin_media_index::fs_scan::sibling_with_extension(path, extension)
                    .map(|found| (rank, found))
            })
            .collect();
        if let Some(player_core::MediaLocator::FileSystem(recorded)) = sidecar.sidecar_locator() {
            if recorded.parent() == path.parent() {
                let rank = recorded
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(|e| {
                        player_core::LYRIC_SIDECAR_EXTENSIONS
                            .iter()
                            .position(|known| known.eq_ignore_ascii_case(e))
                    })
                    .unwrap_or(usize::MAX);
                if !ranked.iter().any(|(r, p)| {
                    *r == rank && p.as_os_str().eq_ignore_ascii_case(recorded.as_os_str())
                }) {
                    ranked.push((rank, recorded));
                }
            }
        }
        ranked.sort_by_key(|(rank, _)| *rank);
        let candidates: Vec<std::path::PathBuf> = ranked.into_iter().map(|(_, p)| p).collect();
        let mut texts = Vec::new();
        for sidecar_path in candidates {
            match std::fs::metadata(&sidecar_path) {
                Ok(metadata) if metadata.len() > MAX_LYRIC_PAYLOAD_BYTES as u64 => {
                    oversized = true;
                    continue;
                }
                Ok(_) => {}
                Err(_) => continue,
            }
            if let Ok(bytes) = std::fs::read(&sidecar_path) {
                texts.push(
                    String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
                        .into_owned(),
                );
            }
        }
        if let Some(lyrics) = first(&texts) {
            found.push(FoundLocalLyrics {
                provider: LyricProvider::Sidecar,
                lyrics,
            });
        }
    }
    (found, oversized)
}

fn persisted_lyrics_dto(track: &TrackSummary, mut lyrics: TrackLyrics) -> TrackLyricsDto {
    // Provider LRC cached before same-timestamp folding may still hold one row per duplicate
    // timestamp; fold it on read so old cache entries follow the primary/translation/romanization
    // rule without rewriting SQLite.
    if lyrics.lyrics.format == LyricFormat::Lrc {
        lyrics.lyrics.lines = merge_same_timestamp_lines(std::mem::take(&mut lyrics.lyrics.lines));
    }
    // Rows stored before word timing kept the yrc only as the raw payload.
    restore_words_from_raw_karaoke(&mut lyrics.lyrics);
    track_lyrics_dto(
        track.id,
        track,
        lyrics.provider,
        lyrics.manually_selected,
        &lyrics.lyrics,
    )
}

fn track_lyrics_dto(
    track_id: TrackId,
    track: &TrackSummary,
    provider: LyricProvider,
    manually_selected: bool,
    lyrics: &ParsedLyrics,
) -> TrackLyricsDto {
    let source = if manually_selected {
        LyricsSourceDto::Manual
    } else {
        match provider {
            LyricProvider::Sidecar => LyricsSourceDto::Local,
            LyricProvider::Embedded => LyricsSourceDto::Embedded,
            LyricProvider::NetEase => LyricsSourceDto::NetEase,
            LyricProvider::Qq => LyricsSourceDto::QqMusic,
            LyricProvider::HanserLyrics => LyricsSourceDto::HanserLyrics,
        }
    };
    TrackLyricsDto {
        track_id: track_id.to_string(),
        source,
        provider: match provider {
            LyricProvider::NetEase => LyricsProviderDto::NetEase,
            LyricProvider::Qq => LyricsProviderDto::QqMusic,
            LyricProvider::HanserLyrics => LyricsProviderDto::HanserLyrics,
            LyricProvider::Sidecar => LyricsProviderDto::Local,
            LyricProvider::Embedded => LyricsProviderDto::Embedded,
        },
        provider_name: crate::hanser_lyrics::provider_name_for(provider),
        title: track.title.clone().unwrap_or_default(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration_ms: track.duration_ms,
        offset_ms: 0,
        synced: lyrics.synced,
        lines: lyrics.lines.iter().map(line_dto).collect(),
    }
}

/// What 「轉為 LRC」 in the song details reads from the lyrics field (ADR 0041 formats, detected by content).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsConversionDto {
    /// `ass`, `srt`, `yrc`, `qrc`, `lrc`, `plain`, `encrypted`, or `unusable` (a subtitle that gave no line).
    pub format: &'static str,
    pub synced: bool,
    pub lines: Vec<LyricLineDto>,
}

/// Parses a lyric text of any supported format for the page to write back as enhanced LRC (`lyricsToText`).
pub fn convert_lyrics_text(text: &str) -> Result<LyricsConversionDto, String> {
    use player_core::DetectedLyricFormat as F;
    let format = match player_core::detect_lyric_format(text) {
        F::Ass => "ass",
        F::Srt => "srt",
        F::Yrc => "yrc",
        F::Qrc => "qrc",
        F::Lrc => "lrc",
        F::Plain => "plain",
        F::Encrypted => "encrypted",
    };
    let empty = |format| LyricsConversionDto {
        format,
        synced: false,
        lines: Vec::new(),
    };
    if format == "encrypted" {
        return Ok(empty(format));
    }
    match player_core::parse_any_lyrics(text).map_err(|error| error.to_string())? {
        player_core::LyricsContent::Parsed(lyrics) if !lyrics.lines.is_empty() => {
            Ok(LyricsConversionDto {
                format,
                synced: lyrics.synced,
                lines: lyrics.lines.iter().map(line_dto).collect(),
            })
        }
        _ => Ok(empty(if format == "plain" {
            "plain"
        } else {
            "unusable"
        })),
    }
}

#[tauri::command]
pub fn lyrics_convert_text(text: String) -> Result<LyricsConversionDto, String> {
    convert_lyrics_text(&text)
}

fn line_dto(line: &LyricLine) -> LyricLineDto {
    let words_traditional = traditional_word_texts(&line.words);
    LyricLineDto {
        start_ms: line.start_ms,
        text: line.text.clone(),
        translation: line.translation.clone(),
        romanization: line.romanization.clone(),
        // With words, the line's Traditional text is its words' joined so both stay aligned.
        text_traditional: match &words_traditional {
            Some(words) => Some(words.concat()),
            None if line.words.is_empty() => traditional_if_changed(&line.text),
            None => None,
        },
        translation_traditional: line.translation.as_deref().and_then(traditional_if_changed),
        end_ms: line.end_ms,
        words: word_dtos(&line.words),
        words_traditional,
        romanization_words: word_dtos(&line.romanization_words),
    }
}

fn word_dtos(words: &[player_core::LyricWord]) -> Vec<LyricWordDto> {
    words
        .iter()
        .map(|word| LyricWordDto {
            s: word.start_ms,
            e: word.end_ms,
            t: word.text.clone(),
        })
        .collect()
}

fn traditional_if_changed(text: &str) -> Option<String> {
    match player_zh::to_traditional(text) {
        std::borrow::Cow::Owned(converted) => Some(converted),
        std::borrow::Cow::Borrowed(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::LyricsSearchSettings;
    use super::{
        candidate_dto, fetch_provider_candidates, line_dto, raw_to_lyric_candidate, LyricsService,
        LyricsSourceDto, LYRIC_BATCH_SIZE,
    };
    use crate::lyrics_provider::{
        HttpMethod, HttpRequest, HttpResponse, HttpTransport, LyricsProviderClient, ProviderError,
        RawKaraokeData, RawLyricCandidate,
    };
    use player_core::LocalLyricsKinds;
    use player_core::{
        parse_lrc, FileFingerprint, LibraryRepository, LibraryRoot, LyricCandidate, LyricFormat,
        LyricLine, LyricProvider, LyricsTrackMetadata, MediaLocator, MediaSourceKind,
        MediaTrackRecord, SourceId, SourceScanState, TrackId, TrackIdentity, TrackMetadata,
        TrackSummary,
    };
    use player_db::Database;
    use std::{
        fs,
        future::Future,
        path::PathBuf,
        sync::{Arc, Mutex},
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    #[derive(Clone, Default)]
    struct FixtureTransport {
        requests: Arc<Mutex<Vec<HttpRequest>>>,
    }

    impl HttpTransport for FixtureTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            request: HttpRequest,
            cancellation: &'a CancellationToken,
        ) -> impl Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a {
            async move {
                if cancellation.is_cancelled() {
                    return Err(ProviderError::Cancelled);
                }
                self.requests
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request.clone());
                let script_variant = if request.url.contains("%E5%A4%B4")
                    || request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("头发"))
                {
                    "simplified"
                } else if request.url.contains("%E9%A0%AD")
                    || request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("頭髮"))
                {
                    "traditional"
                } else {
                    "default"
                };
                let response = if request.url.contains("/api/search/get/web")
                    || request.url.contains("/api/cloudsearch/pc")
                {
                    netease_search_fixture_for(script_variant)
                } else if request.method == HttpMethod::Post {
                    qq_search_fixture_for(script_variant)
                } else if request.url.contains("/api/song/lyric") {
                    serde_json::json!({
                        "lrc": {"lyric": "[00:01.00]primary"},
                        "tlyric": {"lyric": "[00:01.00]譯文"},
                        "yrc": {"lyric": "[1000,500](1000,500,0)primary"}
                    })
                } else if request.url.contains("c.y.qq.com/lyric/") {
                    serde_json::json!({
                        "lyric": "[00:01.00]primary",
                        "trans": "[00:01.00]譯文",
                        "roma": "[00:01.00]roma",
                        "qrc": "raw-qrc-payload"
                    })
                } else {
                    return Err(ProviderError::InvalidResponse(
                        "unexpected fixture request".to_owned(),
                    ));
                };
                Ok(HttpResponse {
                    etag: None,
                    status: 200,
                    body: serde_json::to_vec(&response)
                        .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?,
                })
            }
        }
    }

    #[derive(Clone, Default)]
    struct CancellationTransport {
        started: Arc<Notify>,
    }

    impl HttpTransport for CancellationTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            _request: HttpRequest,
            cancellation: &'a CancellationToken,
        ) -> impl Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a {
            async move {
                self.started.notify_one();
                cancellation.cancelled().await;
                Err(ProviderError::Cancelled)
            }
        }
    }

    fn netease_search_fixture_for(script_variant: &str) -> serde_json::Value {
        serde_json::json!({
            "result": {
                "songs": (0..25).map(|index| serde_json::json!({
                    "id": if script_variant == "default" {
                        index.to_string()
                    } else {
                        format!("{script_variant}-{index}")
                    },
                    "name": "Song",
                    "artists": [{"name": "Artist"}],
                    "album": {"name": "Album"},
                    "duration": 180_000
                })).collect::<Vec<_>>()
            }
        })
    }

    fn qq_search_fixture_for(script_variant: &str) -> serde_json::Value {
        serde_json::json!({
            "req_1": {
                "data": {
                    "body": {
                        "song": {
                            "list": (0..25).map(|index| serde_json::json!({
                                "songmid": if script_variant == "default" {
                                    format!("qq-{index}")
                                } else {
                                    format!("qq-{script_variant}-{index}")
                                },
                                "songid": index,
                                "songname": "Song",
                                "singer": [{"name": "Artist"}],
                                "albumname": "Album",
                                "interval": 180
                            })).collect::<Vec<_>>()
                        }
                    }
                }
            }
        })
    }

    fn track() -> TrackSummary {
        TrackSummary {
            id: TrackId::new(),
            title: Some("測試曲目".to_owned()),
            artist: Some("測試演出者".to_owned()),
            album: Some("測試專輯".to_owned()),
            album_artist: None,
            track_number: None,
            disc_number: None,
            duration_ms: Some(180_000),
            codec: None,
            bitrate_bps: None,
            sample_rate_hz: None,
            release_date: None,
            year: None,
            created_at_utc_ms: None,
            bit_depth: None,
            played_ms: 0,
            file_name: None,
            source_name: None,
            modified_at_utc_ms: None,
        }
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            // Tests start in parallel and the clock ticks coarsely: a counter keeps the names apart.
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "moe-lyrics-service-{}-{nonce}-{serial}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn seeded_test_database(
        title: &str,
        artist: &str,
        album: &str,
    ) -> (Database, TestDirectory, TrackSummary) {
        let directory = TestDirectory::new();
        let audio_path = directory.0.join("track.mp3");
        fs::write(&audio_path, b"lyrics service test media").expect("write media placeholder");
        let source_id = SourceId::new();
        let root = LibraryRoot {
            id: source_id,
            kind: MediaSourceKind::WindowsFilesystem,
            display_name: "lyrics service test source".to_owned(),
            locator: MediaLocator::FileSystem(directory.0.clone()),
            enabled: true,
        };
        let mut database = Database::open_in_memory().expect("open isolated test database");
        database.save_library_root(&root).expect("save test source");
        let record = MediaTrackRecord {
            identity: TrackIdentity {
                source_id,
                source_item_id: "lyrics-service-track".to_owned(),
                locator_key: None,
            },
            locator: MediaLocator::FileSystem(audio_path.clone()),
            fingerprint: FileFingerprint {
                size_bytes: fs::metadata(&audio_path)
                    .expect("read media metadata")
                    .len(),
                modified_at_utc_ms: None,
                created_at_utc_ms: None,
            },
            metadata: Some(TrackMetadata {
                title: Some(title.to_owned()),
                artist: Some(artist.to_owned()),
                album: Some(album.to_owned()),
                duration_ms: Some(180_000),
                ..TrackMetadata::default()
            }),
        };
        database
            .apply_source_scan(
                &root,
                &SourceScanState::Complete,
                std::slice::from_ref(&record),
                std::slice::from_ref(&record),
                &[],
                1_800_000_000_000,
            )
            .expect("persist test track mapping");
        let track_id = database
            .resolve_track_id_for_locator(&MediaLocator::FileSystem(audio_path))
            .expect("resolve indexed track")
            .expect("track mapping exists");
        let track = database
            .get_track_summary(track_id)
            .expect("read track summary")
            .expect("track summary exists");
        (database, directory, track)
    }

    #[test]
    fn lyrics_dto_uses_the_frontend_camel_case_contract_and_adjusted_timestamps() {
        let track = track();
        let parsed = parse_lrc("[offset:250]\n[00:01.00]第一行").expect("parse LRC");
        let dto = super::track_lyrics_dto(track.id, &track, LyricProvider::Sidecar, false, &parsed);
        let value = serde_json::to_value(&dto).expect("serialize DTO");
        assert_eq!(value["trackId"], track.id.to_string());
        assert_eq!(value["source"], "local");
        assert_eq!(value["title"], "測試曲目");
        assert_eq!(value["durationMs"], 180_000);
        assert_eq!(value["offsetMs"], 0);
        assert_eq!(value["lines"][0]["startMs"], 1_250);
        assert_eq!(value["lines"][0]["translation"], serde_json::Value::Null);
    }

    #[test]
    fn manual_database_result_is_reported_as_manual_source() {
        use player_core::TrackLyrics;

        let track = track();
        let lyrics = parse_lrc("[00:01.00]人工選取").expect("parse LRC");
        let persisted = TrackLyrics {
            track_id: track.id,
            provider: LyricProvider::Qq,
            candidate_id: Some("qqmusic:123".to_owned()),
            lyrics,
            manually_selected: true,
            updated_at_utc_ms: 1_800_000_000_000,
        };
        let dto = super::persisted_lyrics_dto(&track, persisted);
        assert_eq!(serde_json::to_value(dto).unwrap()["source"], "manual");
    }

    #[test]
    fn provider_sources_match_the_typescript_union_exactly() {
        let track = track();
        let parsed = parse_lrc("[00:01.00]歌詞").expect("parse LRC");
        let netease =
            super::track_lyrics_dto(track.id, &track, LyricProvider::NetEase, false, &parsed);
        let qqmusic = super::track_lyrics_dto(track.id, &track, LyricProvider::Qq, false, &parsed);
        assert_eq!(serde_json::to_value(netease).unwrap()["source"], "netease");
        assert_eq!(serde_json::to_value(qqmusic).unwrap()["source"], "qqmusic");
        assert_eq!(
            serde_json::to_value(super::LyricsProviderDto::NetEase).unwrap(),
            "netease"
        );
        assert_eq!(
            serde_json::to_value(super::LyricsProviderDto::QqMusic).unwrap(),
            "qqmusic"
        );
    }

    #[test]
    fn lyrics_result_json_keys_match_the_typescript_contract() {
        use player_core::LyricCandidate;
        use serde_json::Value;
        use std::collections::BTreeSet;

        fn keys(value: &Value) -> BTreeSet<&str> {
            value
                .as_object()
                .expect("DTO serializes as an object")
                .keys()
                .map(String::as_str)
                .collect()
        }

        let track = track();
        let parsed = parse_lrc("[00:01.00]歌詞").expect("parse LRC");
        let lyrics =
            super::track_lyrics_dto(track.id, &track, LyricProvider::Sidecar, false, &parsed);
        let metadata = LyricsTrackMetadata {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
        };
        let candidate = LyricCandidate {
            candidate_id: "netease:1".to_owned(),
            provider: LyricProvider::NetEase,
            provider_track_id: Some("1".to_owned()),
            title: Some("Song".to_owned()),
            artist: Some("Artist".to_owned()),
            album: None,
            duration_ms: None,
            lyrics: parsed,
            score: 0.5,
        };
        let result = super::LyricsTrackResultDto {
            lyrics: Some(lyrics),
            candidates: vec![super::candidate_dto(&metadata, &candidate)],
            status: super::LyricsResultStatusDto::Candidates,
            error: None,
            has_more: false,
        };
        let value = serde_json::to_value(result).expect("serialize result DTO");
        assert_eq!(
            keys(&value),
            ["candidates", "error", "hasMore", "lyrics", "status"]
                .into_iter()
                .collect()
        );
        assert_eq!(value["status"], "candidates");
        assert_eq!(
            keys(&value["lyrics"]),
            [
                "album",
                "artist",
                "durationMs",
                "lines",
                "offsetMs",
                "provider",
                "source",
                "synced",
                "title",
                "trackId",
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(
            keys(&value["lyrics"]["lines"][0]),
            ["romanization", "startMs", "text", "translation"]
                .into_iter()
                .collect()
        );
        assert_eq!(value["lyrics"]["lines"][0]["romanization"], Value::Null);
        assert_eq!(
            keys(&value["candidates"][0]),
            [
                "album",
                "artist",
                "confidence",
                "durationMs",
                "hasSyncedLyrics",
                "hasWordSyncedLyrics",
                "hasTranslation",
                "hasRomanization",
                "id",
                "previewLines",
                "provider",
                "reasons",
                "score",
                "title",
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(value["candidates"][0]["provider"], "netease");
        assert_eq!(value["candidates"][0]["confidence"], "low");
    }

    #[test]
    fn a_matching_yrc_replaces_the_lrc_and_takes_nearby_translations_and_keeps_its_raw_payload() {
        let raw = RawLyricCandidate {
            candidate_id: "netease:1".to_owned(),
            provider: LyricProvider::NetEase,
            provider_track_id: "1".to_owned(),
            title: Some("Song".to_owned()),
            artist: Some("Artist".to_owned()),
            album: None,
            duration_ms: Some(180_000),
            source_url: "https://music.163.com/#/song?id=1".to_owned(),
            synced_lyrics: Some("[00:01.00]primary".to_owned()),
            plain_lyrics: None,
            translation: Some("[00:01.00]譯文".to_owned()),
            romanization: Some("[00:09.00]錯誤時間".to_owned()),
            raw_yrc: Some("[1000,500](1000,500,0)primary".to_owned()),
            yrc_translation: None,
            yrc_romanization: None,
            raw_karaoke: None,
        };
        let candidate = raw_to_lyric_candidate(raw).expect("convert provider response");
        assert_eq!(candidate.lyrics.format, player_core::LyricFormat::Yrc);
        assert!(candidate.lyrics.synced);
        assert_eq!(candidate.lyrics.lines[0].words.len(), 1);
        assert_eq!(
            candidate.lyrics.lines[0].translation.as_deref(),
            Some("譯文")
        );
        assert_eq!(candidate.lyrics.lines[0].romanization, None);
        let preserved: serde_json::Value = serde_json::from_str(
            candidate
                .lyrics
                .raw_karaoke
                .as_deref()
                .expect("retained YRC payload"),
        )
        .expect("parse retained karaoke metadata");
        assert_eq!(preserved["yrc"], "[1000,500](1000,500,0)primary");
    }

    #[test]
    fn yrc_only_collapses_to_line_start_and_qrc_only_stays_unsynced() {
        let yrc = raw_to_lyric_candidate(RawLyricCandidate {
            candidate_id: "netease:yrc".to_owned(),
            provider: LyricProvider::NetEase,
            provider_track_id: "yrc".to_owned(),
            title: Some("Song".to_owned()),
            artist: Some("Artist".to_owned()),
            album: None,
            duration_ms: None,
            source_url: String::new(),
            synced_lyrics: Some("[1200,700](1200,200,0)逐(1400,500,0)行".to_owned()),
            plain_lyrics: None,
            translation: None,
            romanization: None,
            raw_yrc: Some("[1200,700](1200,200,0)逐(1400,500,0)行".to_owned()),
            yrc_translation: None,
            yrc_romanization: None,
            raw_karaoke: None,
        })
        .expect("convert YRC response");
        assert_eq!(yrc.lyrics.format, player_core::LyricFormat::Yrc);
        assert!(yrc.lyrics.synced);
        assert_eq!(yrc.lyrics.lines[0].start_ms, Some(1_200));
        assert_eq!(yrc.lyrics.lines[0].text, "逐行");
        assert!(yrc
            .lyrics
            .raw_karaoke
            .as_deref()
            .unwrap()
            .contains("\"yrc\""));

        let qrc = raw_to_lyric_candidate(RawLyricCandidate {
            candidate_id: "qqmusic:qrc".to_owned(),
            provider: LyricProvider::Qq,
            provider_track_id: "qrc".to_owned(),
            title: Some("Song".to_owned()),
            artist: Some("Artist".to_owned()),
            album: None,
            duration_ms: None,
            source_url: String::new(),
            synced_lyrics: None,
            plain_lyrics: None,
            translation: None,
            romanization: None,
            raw_yrc: None,
            yrc_translation: None,
            yrc_romanization: None,
            raw_karaoke: Some(RawKaraokeData {
                qrc_base64: Some("cmF3LXFyYw==".to_owned()),
                translation_base64: None,
                romanization_base64: None,
            }),
        })
        .expect("convert QRC-only response");
        assert_eq!(qrc.lyrics.format, player_core::LyricFormat::Qrc);
        assert!(!qrc.lyrics.synced);
        assert!(qrc.lyrics.lines.is_empty());
        assert!(qrc.lyrics.raw_karaoke.is_some());
        let qrc_candidate = super::candidate_dto(
            &LyricsTrackMetadata {
                title: Some("Song".to_owned()),
                artist: Some("Artist".to_owned()),
                album: None,
                duration_ms: None,
            },
            &qrc,
        );
        assert!(!qrc_candidate.has_synced_lyrics);
        assert!(qrc_candidate
            .reasons
            .iter()
            .any(|reason| reason.contains("沒有可顯示的歌詞文字")));
        // No match-explanation line (title / artist / length / album) is listed any more.
        assert_eq!(qrc_candidate.reasons.len(), 1);
    }

    #[derive(Clone, Copy)]
    enum AmllMode {
        Found,
        NotFound,
        Failing,
        Oversized,
    }

    /// The fixture providers plus a scripted AMLL TTML DB.
    #[derive(Clone)]
    struct AmllTransport {
        inner: FixtureTransport,
        mode: AmllMode,
    }

    impl HttpTransport for AmllTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            request: HttpRequest,
            cancellation: &'a CancellationToken,
        ) -> impl Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a {
            async move {
                if request.url.contains("/api/search/get/web")
                    || request.url.contains("/api/cloudsearch/pc")
                {
                    // No NetEase hits, so the batch holds QQ hits only.
                    return Ok(HttpResponse {
                        etag: None,
                        status: 200,
                        body: br#"{"result":{"songs":[]}}"#.to_vec(),
                    });
                }
                // The hanser-lyrics manifest fails here (the fixture has no route): that source is fail-soft.
                if !request.url.contains("raw.githubusercontent.com")
                    || request.url.contains("/hanser-lyrics/")
                {
                    return self.inner.send(request, cancellation).await;
                }
                self.inner
                    .requests
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(request);
                match self.mode {
                    AmllMode::Found => Ok(HttpResponse {
                        etag: None,
                        status: 200,
                        body: include_bytes!("../../tests/fixtures/amll-qq-sample.qrc").to_vec(),
                    }),
                    AmllMode::NotFound => Ok(HttpResponse {
                        etag: None,
                        status: 404,
                        body: b"404: Not Found".to_vec(),
                    }),
                    AmllMode::Failing => Err(ProviderError::Timeout),
                    AmllMode::Oversized => Ok(HttpResponse {
                        etag: None,
                        status: 200,
                        body: vec![b'x'; crate::lyrics_provider::AMLL_MAX_BYTES + 1],
                    }),
                }
            }
        }
    }

    fn metadata_for_dto() -> LyricsTrackMetadata {
        LyricsTrackMetadata {
            title: None,
            artist: None,
            album: None,
            duration_ms: None,
        }
    }

    async fn amll_search(mode: AmllMode) -> (Vec<LyricCandidate>, Vec<HttpRequest>) {
        let transport = AmllTransport {
            inner: FixtureTransport::default(),
            mode,
        };
        let metadata = LyricsTrackMetadata {
            title: Some("Song".to_owned()),
            artist: Some("Artist".to_owned()),
            album: Some("Album".to_owned()),
            duration_ms: Some(180_000),
        };
        let candidates = fetch_provider_candidates(
            Arc::new(LyricsProviderClient::new(transport.clone())),
            metadata.clone(),
            CancellationToken::new(),
            LyricsSearchSettings::default(),
        )
        .await
        .expect("search");
        let ranked = player_core::rank_lyric_candidates(&metadata, candidates);
        let requests = transport
            .inner
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|request| request.url.contains("amll-ttml-db"))
            .cloned()
            .collect();
        (ranked, requests)
    }

    fn amll_ids(candidates: &[LyricCandidate]) -> Vec<&str> {
        candidates
            .iter()
            .filter(|candidate| candidate.candidate_id.starts_with("qqmusic-amll:"))
            .map(|candidate| candidate.candidate_id.as_str())
            .collect()
    }

    #[tokio::test]
    async fn amll_word_timed_candidates_are_added_for_the_first_three_qq_hits() {
        let (ranked, requests) = amll_search(AmllMode::Found).await;
        assert_eq!(requests.len(), 3);
        assert!(requests
            .iter()
            .all(|request| request.method == HttpMethod::Get
                && request.url.starts_with(
                    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/main/qq-lyrics/qq-"
                )
                && request.url.ends_with(".qrc")));
        let ids = amll_ids(&ranked);
        assert_eq!(ids.len(), 3);
        let amll = ranked
            .iter()
            .find(|candidate| candidate.candidate_id == ids[0])
            .expect("amll candidate");
        assert_eq!(amll.provider, LyricProvider::Qq);
        assert_eq!(amll.lyrics.format, LyricFormat::Qrc);
        assert!(amll.lyrics.synced);
        assert!(amll.lyrics.lines.iter().all(|line| !line.words.is_empty()));
        assert!(candidate_dto(&metadata_for_dto(), amll).has_word_synced_lyrics);
        // Next to its line-level QQ candidate of the same song, the word-timed one comes first.
        let mid = amll.provider_track_id.clone();
        let position = |id: &str| {
            ranked
                .iter()
                .position(|item| item.candidate_id == id)
                .unwrap()
        };
        assert!(
            position(&format!("qqmusic-amll:{}", mid.as_deref().unwrap()))
                < position(&format!("qqmusic:{}", mid.as_deref().unwrap()))
        );
    }

    #[tokio::test]
    async fn amll_misses_failures_and_oversized_files_add_no_candidate() {
        for mode in [AmllMode::NotFound, AmllMode::Failing, AmllMode::Oversized] {
            let (ranked, requests) = amll_search(mode).await;
            assert_eq!(requests.len(), 3);
            assert!(amll_ids(&ranked).is_empty());
            assert!(!ranked.is_empty(), "the regular candidates are untouched");
        }
    }

    #[test]
    fn amll_candidate_borrows_translation_and_romanization_from_the_qq_lines() {
        let hit = crate::lyrics_provider::ProviderCandidate {
            candidate_id: "qqmusic:mid".to_owned(),
            provider: LyricProvider::Qq,
            provider_track_id: "mid".to_owned(),
            title: Some("Song".to_owned()),
            artist: None,
            album: None,
            duration_ms: Some(180_000),
            source_url: String::new(),
            qq_song_id: None,
        };
        let mut base = LyricCandidate {
            candidate_id: "qqmusic:mid".to_owned(),
            provider: LyricProvider::Qq,
            provider_track_id: Some("mid".to_owned()),
            title: None,
            artist: None,
            album: None,
            duration_ms: None,
            lyrics: parse_lrc("[00:01.20]你好\n[00:09.00]far away").unwrap(),
            score: 0.0,
        };
        base.lyrics.lines[0].translation = Some("Hello".to_owned());
        base.lyrics.lines[0].romanization = Some("nihao".to_owned());
        base.lyrics.lines[1].translation = Some("too far".to_owned());
        let qrc = "[1000,800]你(1000,400)好(1400,400)\n[20000,500]no(20000,500)\n";
        let amll = super::amll_candidate(&hit, qrc, Some(&base)).expect("candidate");
        assert_eq!(amll.candidate_id, "qqmusic-amll:mid");
        assert_eq!(amll.lyrics.lines[0].translation.as_deref(), Some("Hello"));
        assert_eq!(amll.lyrics.lines[0].romanization.as_deref(), Some("nihao"));
        assert_eq!(amll.lyrics.lines[1].translation, None);
        // Plain LRC-like or empty content has no word timing, so no candidate.
        assert!(super::amll_candidate(&hit, "[00:01.00]x", None).is_none());
        assert!(super::amll_candidate(&hit, "", None).is_none());
    }

    fn source_of(request: &HttpRequest) -> &'static str {
        if request.url.contains("amll-ttml-db") {
            "amll"
        } else if request.url.contains("hanser-lyrics") {
            "hanser"
        } else if request.url.contains("/api/search/get/web")
            || request.url.contains("/api/cloudsearch/pc")
            || request.url.contains("/api/song/lyric")
        {
            "netease"
        } else {
            "qq"
        }
    }

    fn sources_requested(requests: &Mutex<Vec<HttpRequest>>) -> Vec<&'static str> {
        let mut kinds: Vec<_> = requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(source_of)
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }

    fn search_settings(
        netease: bool,
        qqmusic: bool,
        hanser_lyrics: bool,
        amll_qrc: bool,
    ) -> LyricsSearchSettings {
        LyricsSearchSettings {
            enabled: true,
            netease,
            qqmusic,
            hanser_lyrics,
            amll_qrc,
        }
    }

    async fn search_with_sources(
        transport: impl HttpTransport + 'static,
        enabled: LyricsSearchSettings,
    ) -> Result<Vec<LyricCandidate>, ProviderError> {
        fetch_provider_candidates(
            Arc::new(LyricsProviderClient::new(transport)),
            LyricsTrackMetadata {
                title: Some("Song".to_owned()),
                artist: Some("Artist".to_owned()),
                album: Some("Album".to_owned()),
                duration_ms: Some(180_000),
            },
            CancellationToken::new(),
            enabled,
        )
        .await
    }

    #[tokio::test]
    async fn only_enabled_sources_are_requested() {
        for (enabled, expected) in [
            (search_settings(true, false, false, true), vec!["netease"]),
            (search_settings(false, true, false, false), vec!["qq"]),
            (
                search_settings(true, true, false, false),
                vec!["netease", "qq"],
            ),
            (search_settings(false, false, true, true), vec!["hanser"]),
        ] {
            let transport = FixtureTransport::default();
            // Whether the search finds anything is not the point (hanser alone fails soft into an error).
            let _ = search_with_sources(transport.clone(), enabled).await;
            assert_eq!(
                sources_requested(&transport.requests),
                expected,
                "{enabled:?}"
            );
        }
    }

    #[tokio::test]
    async fn no_enabled_source_makes_no_request_and_finds_nothing() {
        let transport = FixtureTransport::default();
        let candidates = search_with_sources(
            transport.clone(),
            search_settings(false, false, false, true),
        )
        .await
        .expect("an empty set is not an error");
        assert!(candidates.is_empty());
        assert!(transport
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
        // The page-level search through the service ends in the usual "no candidates" outcome.
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let service = LyricsService::new(LyricsProviderClient::new(transport.clone()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                search_settings(false, false, false, true),
            )
            .await
            .expect("empty search");
        assert!(result.candidates.is_empty() && result.lyrics.is_none() && result.error.is_none());
        assert!(!result.has_more);
        assert!(transport
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
    }

    #[tokio::test]
    async fn amll_is_asked_only_when_qq_and_amll_are_both_on() {
        let amll_requests = |transport: &AmllTransport| {
            transport
                .inner
                .requests
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|request| source_of(request) == "amll")
                .count()
        };
        for (enabled, expected) in [
            (search_settings(true, true, true, true), 3),
            (search_settings(true, true, true, false), 0),
            (search_settings(true, false, true, true), 0),
            (search_settings(true, false, true, false), 0),
        ] {
            let transport = AmllTransport {
                inner: FixtureTransport::default(),
                mode: AmllMode::Found,
            };
            let candidates = search_with_sources(transport.clone(), enabled)
                .await
                .expect("search");
            assert_eq!(amll_requests(&transport), expected, "{enabled:?}");
            assert_eq!(amll_ids(&candidates).len(), expected, "{enabled:?}");
        }
    }

    #[tokio::test]
    async fn qq_missing_retry_runs_only_when_qq_is_on() {
        // NetEase alone: the QQ "no hits, retry once" rule must not fire, so no QQ request is made at all.
        let transport = AmllTransport {
            inner: FixtureTransport::default(),
            mode: AmllMode::Found,
        };
        search_with_sources(transport.clone(), search_settings(true, false, false, true))
            .await
            .expect("netease alone");
        assert!(sources_requested(&transport.inner.requests)
            .iter()
            .all(|kind| *kind != "qq"));
    }

    #[tokio::test]
    async fn auto_flights_are_not_shared_across_different_enabled_sets() {
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let track_id = TrackId::new();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let make = |runs: Arc<std::sync::atomic::AtomicUsize>, release: Arc<Notify>| {
            move || {
                let runs = runs.clone();
                let release = release.clone();
                async move {
                    runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    release.notified().await;
                    (Ok(super::LyricsTrackResultDto::empty(None)), false)
                }
            }
        };
        let first = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let second = service.shared_auto_search(
            track_id,
            search_settings(true, false, true, true),
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let released = async {
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            release.notify_waiters();
        };
        let (first, second, ()) = tokio::join!(first, second, released);
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn master_switch_off_makes_no_request_even_with_every_source_on() {
        let transport = AmllTransport {
            inner: FixtureTransport::default(),
            mode: AmllMode::Found,
        };
        let off = LyricsSearchSettings {
            enabled: false,
            ..LyricsSearchSettings::default()
        };
        assert!(off.netease && off.qqmusic && off.hanser_lyrics && off.amll_qrc);
        assert!(off.none_enabled() && !off.amll_enabled());
        let candidates = search_with_sources(transport.clone(), off)
            .await
            .expect("master off is not an error");
        assert!(candidates.is_empty());
        assert!(transport
            .inner
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
        // Page-level search: the usual "no candidates" outcome, no error.
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let service = LyricsService::new(LyricsProviderClient::new(transport.clone()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                off,
            )
            .await
            .expect("empty search");
        assert!(result.candidates.is_empty() && result.lyrics.is_none() && result.error.is_none());
        assert!(!result.has_more);
        assert!(transport
            .inner
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
        // Switched back on, the same saved flags search normally.
        let on = LyricsSearchSettings {
            enabled: true,
            ..off
        };
        search_with_sources(transport.clone(), on)
            .await
            .expect("master on");
        assert!(!sources_requested(&transport.inner.requests).is_empty());
    }

    #[tokio::test]
    async fn auto_flights_are_not_shared_when_only_the_master_switch_differs() {
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let track_id = TrackId::new();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let make = |runs: Arc<std::sync::atomic::AtomicUsize>, release: Arc<Notify>| {
            move || {
                let runs = runs.clone();
                let release = release.clone();
                async move {
                    runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    release.notified().await;
                    (Ok(super::LyricsTrackResultDto::empty(None)), false)
                }
            }
        };
        let first = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let second = service.shared_auto_search(
            track_id,
            LyricsSearchSettings {
                enabled: false,
                ..LyricsSearchSettings::default()
            },
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let released = async {
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            release.notify_waiters();
        };
        let (first, second, ()) = tokio::join!(first, second, released);
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn provider_results_are_bounded_and_fixture_transport_stays_offline() {
        let transport = FixtureTransport::default();
        let client = Arc::new(LyricsProviderClient::new(transport.clone()));
        let candidates = fetch_provider_candidates(
            client,
            LyricsTrackMetadata {
                title: Some("Song".to_owned()),
                artist: Some("Artist".to_owned()),
                album: Some("Album".to_owned()),
                duration_ms: Some(180_000),
            },
            CancellationToken::new(),
            LyricsSearchSettings::default(),
        )
        .await
        .expect("fixture provider search");
        let requests = transport
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lyric_fetches = requests
            .iter()
            .filter(|request| {
                request.url.contains("/api/song/lyric") || request.url.contains("c.y.qq.com/lyric/")
            })
            .count();
        let search_requests = requests
            .iter()
            .filter(|request| {
                request.url.contains("/api/search/get/web")
                    || request.url.contains("/api/cloudsearch/pc")
                    || request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("SearchCgiService"))
            })
            .count();
        assert!(candidates.len() <= LYRIC_BATCH_SIZE);
        assert!(lyric_fetches <= LYRIC_BATCH_SIZE);
        assert_eq!(search_requests, 3, "one QQ and at most two NetEase queries");
        assert!(requests
            .iter()
            .all(|request| request.url.starts_with("https://")));
    }

    #[tokio::test]
    async fn low_confidence_search_returns_candidates_without_saving_selected_lyrics() {
        let (database, _directory, track) =
            seeded_test_database("完全不同的本機曲名", "本機演出者", "本機專輯");
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("complete fixture search");

        assert!(matches!(
            result.status,
            super::LyricsResultStatusDto::Candidates
        ));
        assert!(result.lyrics.is_none());
        assert!(!result.candidates.is_empty());
        assert!(database
            .get_track_lyrics(track.id)
            .expect("read selected lyric cache")
            .is_none());
    }

    #[tokio::test]
    async fn high_confidence_search_persists_automatic_match_and_get_returns_it() {
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("complete fixture search");

        assert!(matches!(result.status, super::LyricsResultStatusDto::Ready));
        let result_lyrics = result.lyrics.expect("high-confidence lyrics returned");
        assert!(matches!(
            result_lyrics.source,
            super::LyricsSourceDto::NetEase | super::LyricsSourceDto::QqMusic
        ));
        let stored = database
            .get_track_lyrics(track.id)
            .expect("read automatic lyric cache")
            .expect("automatic match is persisted");
        assert!(!stored.manually_selected);
        let candidate_id = stored
            .candidate_id
            .as_deref()
            .expect("matched candidate ID");
        match stored.provider {
            LyricProvider::NetEase => assert!(candidate_id.starts_with("netease:")),
            LyricProvider::Qq => assert!(candidate_id.starts_with("qqmusic:")),
            LyricProvider::HanserLyrics => assert!(candidate_id.starts_with("hanserlyrics:")),
            LyricProvider::Sidecar | LyricProvider::Embedded => {
                panic!("automatic provider cache must be remote")
            }
        }
        assert!(stored.lyrics.synced);

        let loaded = super::load_track_result(&database, track.id)
            .await
            .expect("load cached lyrics through get path");
        assert!(matches!(loaded.status, super::LyricsResultStatusDto::Ready));
        let loaded_lyrics = loaded.lyrics.expect("get returns cached lyrics");
        assert_eq!(loaded_lyrics.source, result_lyrics.source);
        assert_eq!(loaded_lyrics.lines, result_lyrics.lines);
    }

    #[tokio::test]
    async fn service_never_auto_applies_when_duration_cannot_be_verified() {
        let (database, _directory, mut track) = seeded_test_database("Song", "Artisx", "Album");
        // Title/album match and the artist is one character off, but with no local duration
        // the duration gate cannot pass, so nothing is auto-applied (candidates are returned).
        track.duration_ms = None;

        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("complete fixture search");

        assert!(result.lyrics.is_none());
        assert!(database
            .get_track_lyrics(track.id)
            .expect("read selected lyric cache")
            .is_none());
    }

    /// The provider fixtures plus a hanser-lyrics manifest and file; the real GitHub is never contacted.
    #[derive(Clone)]
    struct HanserFixtureTransport {
        inner: FixtureTransport,
        manifest: Arc<Mutex<Option<String>>>,
    }

    impl HanserFixtureTransport {
        fn new(manifest: Option<String>) -> Self {
            Self {
                inner: FixtureTransport::default(),
                manifest: Arc::new(Mutex::new(manifest)),
            }
        }
    }

    impl HttpTransport for HanserFixtureTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            request: HttpRequest,
            cancellation: &'a CancellationToken,
        ) -> impl Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a {
            async move {
                if request.url.ends_with("/hanser-lyrics/main/index.json") {
                    return match self.manifest.lock().unwrap().clone() {
                        Some(body) => Ok(HttpResponse {
                            status: 200,
                            body: body.into_bytes(),
                            etag: None,
                        }),
                        None => Ok(HttpResponse {
                            status: 404,
                            body: Vec::new(),
                            etag: None,
                        }),
                    };
                }
                if request.url.contains("/hanser-lyrics/main/lyrics/") {
                    return Ok(HttpResponse {
                        status: 200,
                        body: include_str!("../../tests/fixtures/hanser-lyrics-mercury.lrc")
                            .as_bytes()
                            .to_vec(),
                        etag: None,
                    });
                }
                self.inner.send(request, cancellation).await
            }
        }
    }

    fn hanser_manifest(duration_ms: Option<u64>) -> String {
        serde_json::json!({
            "version": 1,
            "songs": [{"title": "Song", "artists": ["Artist"], "durationMs": duration_ms,
                       "file": "lyrics/Artist - Song.lrc"}]
        })
        .to_string()
    }

    async fn search_with_hanser(
        manifest: Option<String>,
        track: &TrackSummary,
        database: &Database,
    ) -> super::LyricsTrackResultDto {
        LyricsService::new(LyricsProviderClient::new(HanserFixtureTransport::new(
            manifest,
        )))
        .search_track(
            database,
            track.id,
            track,
            CancellationToken::new(),
            true,
            None,
            LyricsSearchSettings::default(),
        )
        .await
        .expect("search")
    }

    #[tokio::test]
    async fn a_hanser_lyrics_match_wins_and_is_word_timed_with_its_translation() {
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let result =
            search_with_hanser(Some(hanser_manifest(Some(180_000))), &track, &database).await;
        let lyrics = result.lyrics.expect("hanser lyrics auto-applied");
        assert_eq!(lyrics.source, super::LyricsSourceDto::HanserLyrics);
        assert_eq!(lyrics.provider, super::LyricsProviderDto::HanserLyrics);
        assert_eq!(
            lyrics.lines[0].translation.as_deref(),
            Some("你知道吗？不跳舞就会死的那件事")
        );
        assert!(!lyrics.lines[0].words.is_empty());
        let stored = database.get_track_lyrics(track.id).unwrap().unwrap();
        assert_eq!(stored.provider, LyricProvider::HanserLyrics);
        assert_eq!(
            stored.candidate_id.as_deref(),
            Some("hanserlyrics:lyrics/Artist - Song.lrc")
        );
        assert!(!stored.manually_selected);
    }

    #[tokio::test]
    async fn a_hanser_song_without_a_duration_is_a_candidate_but_not_auto_applied() {
        let (database, _directory, mut track) = seeded_test_database("Song", "Artist", "Album");
        track.duration_ms = None;
        let result = search_with_hanser(Some(hanser_manifest(None)), &track, &database).await;
        assert!(result.lyrics.is_none());
        assert!(database.get_track_lyrics(track.id).unwrap().is_none());
        assert!(result
            .candidates
            .iter()
            .any(|candidate| candidate.provider == super::LyricsProviderDto::HanserLyrics));
    }

    #[tokio::test]
    async fn a_manifest_duration_must_match_and_a_broken_manifest_changes_nothing() {
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        // Local 180 s against a manifest 200 s: not hanser, the usual providers apply.
        let far = search_with_hanser(Some(hanser_manifest(Some(200_000))), &track, &database).await;
        assert_ne!(
            far.lyrics.expect("another provider applies").source,
            super::LyricsSourceDto::HanserLyrics
        );
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let near =
            search_with_hanser(Some(hanser_manifest(Some(181_500))), &track, &database).await;
        assert_eq!(
            near.lyrics.expect("applied").source,
            super::LyricsSourceDto::HanserLyrics
        );
        // Missing, malformed or wrong-version manifests: the other providers behave exactly as before.
        for manifest in [
            None,
            Some("{ nope".to_owned()),
            Some(r#"{"version":7,"songs":[]}"#.to_owned()),
        ] {
            let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
            let result = search_with_hanser(manifest, &track, &database).await;
            assert!(matches!(
                result.lyrics.expect("other provider").source,
                super::LyricsSourceDto::NetEase | super::LyricsSourceDto::QqMusic
            ));
        }
    }

    #[tokio::test]
    async fn manual_search_skips_auto_apply_and_returns_candidates() {
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                false,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("manual search without auto-apply");

        assert!(matches!(
            result.status,
            super::LyricsResultStatusDto::Candidates
        ));
        assert!(result.lyrics.is_none());
        assert!(!result.candidates.is_empty());
        assert!(database
            .get_track_lyrics(track.id)
            .expect("read lyric cache")
            .is_none());
    }

    fn qq_queries(transport: &FixtureTransport) -> Vec<String> {
        let requests = transport
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        requests
            .iter()
            .filter_map(|request| request.body.as_deref())
            .filter_map(|body| serde_json::from_str::<serde_json::Value>(body).ok())
            .filter_map(|body| {
                body.get("req_1")?
                    .get("param")?
                    .get("query")?
                    .as_str()
                    .map(str::to_owned)
            })
            .collect()
    }

    #[tokio::test]
    async fn provider_search_sends_only_the_simplified_spelling() {
        let (database, _directory, track) = seeded_test_database("頭髮", "Artist", "Album");

        let transport = FixtureTransport::default();
        let service = LyricsService::new(LyricsProviderClient::new(transport.clone()));
        service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                false,
                Some("頭髮".to_owned()),
                LyricsSearchSettings::default(),
            )
            .await
            .expect("manual query search");
        let manual = qq_queries(&transport);
        assert!(!manual.is_empty());
        assert!(manual.iter().all(|query| query == "头发"), "{manual:?}");

        let transport = FixtureTransport::default();
        let service = LyricsService::new(LyricsProviderClient::new(transport.clone()));
        service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                false,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("automatic search");
        let automatic = qq_queries(&transport);
        assert!(!automatic.is_empty());
        assert!(
            automatic
                .iter()
                .all(|query| query.contains("头发") && !query.contains("頭髮")),
            "{automatic:?}"
        );
    }

    #[test]
    fn lyric_lines_carry_their_traditional_spelling_only_when_it_differs() {
        let simplified = line_dto(&LyricLine {
            start_ms: Some(0),
            text: "这只有我知道".to_owned(),
            translation: Some("君の名は".to_owned()),
            romanization: None,
            ..LyricLine::default()
        });
        assert_eq!(simplified.text_traditional.as_deref(), Some("這只有我知道"));
        assert_eq!(simplified.translation_traditional, None, "kana lines stay");
        let json = serde_json::to_value(&simplified).expect("serialize");
        assert_eq!(json["textTraditional"], "這只有我知道");
        assert!(json.get("translationTraditional").is_none());

        let traditional = line_dto(&LyricLine {
            start_ms: None,
            text: "頭髮".to_owned(),
            translation: None,
            romanization: None,
            ..LyricLine::default()
        });
        assert_eq!(traditional.text_traditional, None);
    }

    #[tokio::test]
    async fn temporary_catalog_keeps_manual_lyrics_and_candidates_in_memory_only() {
        let (persistent, _persistent_dir, persistent_track) =
            seeded_test_database("Persistent Song", "Artist", "Album");
        let (temporary, _temporary_dir, temporary_track) =
            seeded_test_database("Transient Song", "Artist", "Album");
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &temporary,
                temporary_track.id,
                &temporary_track,
                CancellationToken::new(),
                false,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("search candidates using the temporary SQLite database");
        assert!(!result.candidates.is_empty());
        let candidate_id = result
            .candidates
            .iter()
            .find(|candidate| candidate.id == "netease:0")
            .expect("fixture candidate exists")
            .id
            .clone();
        super::select_candidate_from_database(
            &temporary,
            temporary_track.id,
            &candidate_id,
            1_800_000_000_100,
        )
        .expect("save the selected document in the temporary catalog");
        assert!(temporary
            .get_track_lyrics(temporary_track.id)
            .unwrap()
            .is_some());
        assert!(persistent
            .get_track_lyrics(persistent_track.id)
            .unwrap()
            .is_none());
        assert!(persistent
            .get_track_summary(temporary_track.id)
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn searched_candidate_is_cached_and_manual_selection_persists_auxiliary_and_raw_yrc() {
        let (database, _directory, track) =
            seeded_test_database("完全不同的本機曲名", "本機演出者", "本機專輯");
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let result = service
            .search_track(
                &database,
                track.id,
                &track,
                CancellationToken::new(),
                true,
                None,
                LyricsSearchSettings::default(),
            )
            .await
            .expect("complete fixture search");
        let selected_candidate = result
            .candidates
            .iter()
            .find(|candidate| candidate.id == "netease:0")
            .expect("NetEase fixture candidate is offered")
            .id
            .clone();

        assert!(database
            .get_track_lyrics(track.id)
            .expect("read selected lyric cache")
            .is_none());
        let selected = super::select_candidate_from_database(
            &database,
            track.id,
            &selected_candidate,
            1_800_000_000_100,
        )
        .expect("select cached fixture candidate");
        assert_eq!(selected.source, super::LyricsSourceDto::Manual);
        assert_eq!(selected.lines[0].text, "primary");
        assert_eq!(selected.lines[0].start_ms, Some(1_000));
        assert_eq!(selected.lines[0].translation.as_deref(), Some("譯文"));

        let persisted = database
            .get_track_lyrics(track.id)
            .expect("read persisted selection")
            .expect("manual selection is stored");
        assert!(persisted.manually_selected);
        assert_eq!(persisted.candidate_id.as_deref(), Some("netease:0"));
        let raw: serde_json::Value = serde_json::from_str(
            persisted
                .lyrics
                .raw_karaoke
                .as_deref()
                .expect("raw YRC payload is persisted"),
        )
        .expect("parse preserved karaoke metadata");
        assert_eq!(raw["yrc"], "[1000,500](1000,500,0)primary");

        let later_automatic = player_core::TrackLyrics {
            track_id: track.id,
            provider: LyricProvider::NetEase,
            candidate_id: Some("netease:later".to_owned()),
            lyrics: parse_lrc("[00:02.00]later automatic").expect("parse later LRC"),
            manually_selected: false,
            updated_at_utc_ms: 1_800_000_000_200,
        };
        assert!(!database
            .save_automatic_track_lyrics(&later_automatic)
            .expect("attempt later automatic cache"));
        assert_eq!(
            database
                .get_track_lyrics(track.id)
                .expect("re-read selected lyric cache")
                .expect("manual lyrics remain")
                .candidate_id
                .as_deref(),
            Some("netease:0")
        );
    }

    #[tokio::test]
    async fn cancellation_during_provider_search_does_not_write_lyrics_or_candidates() {
        let (database, _directory, track) =
            seeded_test_database("完全不同的本機曲名", "本機演出者", "本機專輯");
        let transport = CancellationTransport::default();
        let started = transport.started.clone();
        let service = Arc::new(LyricsService::new(LyricsProviderClient::new(transport)));
        let database = Arc::new(database);
        let cancellation = CancellationToken::new();
        let search = tokio::spawn({
            let service = service.clone();
            let database = database.clone();
            let track = track.clone();
            let cancellation = cancellation.clone();
            async move {
                service
                    .search_track(
                        &database,
                        track.id,
                        &track,
                        cancellation,
                        true,
                        None,
                        LyricsSearchSettings::default(),
                    )
                    .await
            }
        });

        started.notified().await;
        cancellation.cancel();
        let result = search
            .await
            .expect("provider search task completes")
            .expect("cancelled search returns an empty result");
        assert!(matches!(result.status, super::LyricsResultStatusDto::Empty));
        assert!(database
            .get_track_lyrics(track.id)
            .expect("read selected lyric cache")
            .is_none());
        assert!(database
            .select_lyric_candidate(track.id, "netease:0", 1_800_000_000_300)
            .is_err());
    }

    #[test]
    fn cancellation_is_keyed_by_request_id_and_replaces_prior_search() {
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let (first_token, first_guard) = service.begin_search("request-1").expect("start");
        let (second_token, second_guard) = service.begin_search("request-2").expect("replace");
        assert!(first_token.is_cancelled());
        assert!(!second_token.is_cancelled());
        service.cancel_search("request-2");
        assert!(second_token.is_cancelled());
        drop((first_guard, second_guard));
        assert!(service
            .active_searches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn get_track_follows_enabled_database_locator_to_lrc_sidecar() {
        use player_core::{
            FileFingerprint, LibraryRepository, LibraryRoot, MediaLocator, MediaSourceKind,
            MediaTrackRecord, SourceId, SourceScanState, TrackIdentity, TrackMetadata,
        };
        use player_db::Database;
        use std::{
            fs,
            path::PathBuf,
            time::{SystemTime, UNIX_EPOCH},
        };

        struct TestDirectory(PathBuf);
        impl TestDirectory {
            fn new() -> Self {
                let nonce = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos();
                let path = std::env::temp_dir()
                    .join(format!("moe-lyrics-get-{}-{nonce}", std::process::id()));
                fs::create_dir_all(&path).expect("create test directory");
                Self(path)
            }
        }
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let directory = TestDirectory::new();
        let audio_path = directory.0.join("local.mp3");
        fs::write(&audio_path, b"sidecar lookup does not need audio decoding")
            .expect("write local media placeholder");
        fs::write(
            directory.0.join("local.lrc"),
            "[offset:250]\n[00:01.00]本機逐行歌詞\n[00:01.00]本機譯文",
        )
        .expect("write local LRC sidecar");

        let source_id = SourceId::new();
        let root = LibraryRoot {
            id: source_id,
            kind: MediaSourceKind::WindowsFilesystem,
            display_name: "lyrics test source".to_owned(),
            locator: MediaLocator::FileSystem(directory.0.clone()),
            enabled: true,
        };
        let mut database = Database::open_in_memory().expect("open isolated test database");
        database.save_library_root(&root).expect("save test source");
        let fingerprint = FileFingerprint {
            size_bytes: fs::metadata(&audio_path).expect("media metadata").len(),
            modified_at_utc_ms: None,
            created_at_utc_ms: None,
        };
        let record = MediaTrackRecord {
            identity: TrackIdentity {
                source_id,
                source_item_id: "local-track".to_owned(),
                locator_key: None,
            },
            locator: MediaLocator::FileSystem(audio_path.clone()),
            fingerprint,
            metadata: Some(TrackMetadata {
                title: Some("測試曲目".to_owned()),
                artist: Some("測試演出者".to_owned()),
                album: Some("測試專輯".to_owned()),
                duration_ms: Some(180_000),
                ..TrackMetadata::default()
            }),
        };
        database
            .apply_source_scan(
                &root,
                &SourceScanState::Complete,
                std::slice::from_ref(&record),
                std::slice::from_ref(&record),
                &[],
                1_800_000_000_000,
            )
            .expect("persist test track mapping");
        let track_id = database
            .resolve_track_id_for_locator(&MediaLocator::FileSystem(audio_path))
            .expect("resolve indexed track")
            .expect("track mapping exists");

        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load track lyrics");
        assert!(matches!(result.status, super::LyricsResultStatusDto::Ready));
        let lyrics = result.lyrics.expect("sidecar lyrics returned");
        assert_eq!(lyrics.source, LyricsSourceDto::Local);
        assert_eq!(lyrics.lines.len(), 1);
        assert_eq!(lyrics.lines[0].text, "本機逐行歌詞");
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("本機譯文"));
        assert_eq!(lyrics.lines[0].start_ms, Some(1_250));

        // An automatic provider cache entry must not hide local lyrics.
        let automatic = player_core::TrackLyrics {
            track_id,
            provider: LyricProvider::NetEase,
            candidate_id: Some("netease:auto".to_owned()),
            lyrics: parse_lrc("[00:02.00]自動快取").expect("automatic LRC"),
            manually_selected: false,
            updated_at_utc_ms: 1_800_000_000_000,
        };
        assert!(database
            .save_automatic_track_lyrics(&automatic)
            .expect("save automatic cache"));
        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load with automatic cache");
        assert_eq!(
            result.lyrics.expect("local lyrics").source,
            LyricsSourceDto::Local
        );

        // A manual pick is linked to the TrackId and wins over the sidecar on the next load.
        let manual = player_core::TrackLyrics {
            track_id,
            provider: LyricProvider::Qq,
            candidate_id: Some("qqmusic:manual".to_owned()),
            lyrics: parse_lrc("[00:03.00]人工指定\n[00:03.00]人工譯文").expect("manual LRC"),
            manually_selected: true,
            updated_at_utc_ms: 1_800_000_000_001,
        };
        database
            .save_manual_track_lyrics(&manual)
            .expect("save manual selection");
        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load with manual selection");
        let lyrics = result.lyrics.expect("manual lyrics returned");
        assert_eq!(lyrics.source, LyricsSourceDto::Manual);
        assert_eq!(lyrics.lines[0].text, "人工指定");
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("人工譯文"));

        // Clearing without a suppress sentinel still falls back to local lyrics.
        assert!(database
            .clear_track_lyrics(track_id)
            .expect("clear manual selection"));
        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load after clear");
        assert_eq!(
            result.lyrics.expect("local lyrics after clear").source,
            LyricsSourceDto::Local
        );

        // 「移除歌詞」persists an empty manual sentinel that only turns off the automatic search:
        // the sidecar still shows.
        super::save_cleared_sentinel(&database, track_id, 1_800_000_000_002)
            .expect("save cleared sentinel");
        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load after cleared sentinel");
        assert!(matches!(result.status, super::LyricsResultStatusDto::Ready));
        assert_eq!(
            result.lyrics.expect("sidecar shown after clearing").source,
            LyricsSourceDto::Local
        );

        let track = database
            .get_track_summary(track_id)
            .expect("read track")
            .expect("track summary");
        let candidates = super::local_source_candidates(&database, track_id, &track)
            .await
            .expect("list local lyric sources");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, super::LOCAL_SIDECAR_CANDIDATE_ID);
        assert_eq!(candidates[0].provider, super::LyricsProviderDto::Local);
        assert!(candidates[0]
            .preview_lines
            .iter()
            .any(|line| line.contains("本機逐行歌詞")));
        let selected = super::select_candidate_from_database(
            &database,
            track_id,
            super::LOCAL_SIDECAR_CANDIDATE_ID,
            1_800_000_000_500,
        )
        .expect("select the sidecar candidate");
        assert_eq!(selected.source, LyricsSourceDto::Manual);
        assert_eq!(selected.lines[0].text, "本機逐行歌詞");
        let result = super::load_track_result(&database, track_id)
            .await
            .expect("load after selecting the local sidecar");
        assert_eq!(
            result.lyrics.expect("manual sidecar link").source,
            LyricsSourceDto::Manual
        );
    }

    /// An MP3 whose ID3v2 tag holds `lyrics` as an unsynchronised-lyrics frame (none: no tag), with a few
    /// silent-looking frame headers after it so the file type is recognised.
    fn write_mp3_with_embedded_lyrics(path: &std::path::Path, lyrics: Option<&str>) {
        let mut file = Vec::new();
        if let Some(lyrics) = lyrics {
            let mut content = vec![3, b'e', b'n', b'g', 0];
            content.extend(lyrics.as_bytes());
            content.push(0);
            let syncsafe = |size: usize| {
                let size = u32::try_from(size).expect("small fixture");
                [
                    ((size >> 21) & 0x7f) as u8,
                    ((size >> 14) & 0x7f) as u8,
                    ((size >> 7) & 0x7f) as u8,
                    (size & 0x7f) as u8,
                ]
            };
            let mut frame = b"USLT".to_vec();
            frame.extend(syncsafe(content.len()));
            frame.extend([0, 0]);
            frame.extend(content);
            file.extend(b"ID3\x04\0\0");
            file.extend(syncsafe(frame.len()));
            file.extend(frame);
        }
        for _ in 0..3 {
            file.extend([0xff, 0xfb, 0x90, 0x64]);
            file.resize(file.len() + 413, 0);
        }
        fs::write(path, file).expect("write MP3 fixture");
    }

    /// A track of a scanned folder source whose file's embedded lyrics can be rewritten without a sync.
    struct EmbeddedFixture {
        database: Database,
        directory: TestDirectory,
        record: MediaTrackRecord,
        track_id: TrackId,
    }

    impl EmbeddedFixture {
        fn new(embedded: Option<&str>) -> Self {
            let directory = TestDirectory::new();
            let audio_path = directory.0.join("track.mp3");
            write_mp3_with_embedded_lyrics(&audio_path, embedded);
            let source_id = SourceId::new();
            let root = LibraryRoot {
                id: source_id,
                kind: MediaSourceKind::WindowsFilesystem,
                display_name: "lyrics reference source".to_owned(),
                locator: MediaLocator::FileSystem(directory.0.clone()),
                enabled: true,
            };
            let mut database = Database::open_in_memory().expect("open isolated test database");
            database.save_library_root(&root).expect("save test source");
            let record = MediaTrackRecord {
                identity: TrackIdentity {
                    source_id,
                    source_item_id: "lyrics-reference-track".to_owned(),
                    locator_key: None,
                },
                locator: MediaLocator::FileSystem(audio_path.clone()),
                fingerprint: FileFingerprint {
                    size_bytes: fs::metadata(&audio_path).expect("media metadata").len(),
                    modified_at_utc_ms: None,
                    created_at_utc_ms: None,
                },
                metadata: Some(TrackMetadata {
                    title: Some("參照曲目".to_owned()),
                    artist: Some("參照演出者".to_owned()),
                    duration_ms: Some(180_000),
                    ..TrackMetadata::default()
                }),
            };
            database
                .apply_source_scan(
                    &root,
                    &SourceScanState::Complete,
                    std::slice::from_ref(&record),
                    std::slice::from_ref(&record),
                    &[],
                    1_800_000_000_000,
                )
                .expect("apply scan");
            // The source was looked through for sidecars and this song has none (as a folder sync records it).
            database
                .save_lyric_sidecars(source_id, &[], true)
                .expect("record the sidecar scan");
            let track_id = database
                .resolve_track_id_for_locator(&MediaLocator::FileSystem(audio_path))
                .expect("resolve indexed track")
                .expect("track mapping exists");
            Self {
                database,
                directory,
                record,
                track_id,
            }
        }

        /// The file's embedded lyrics were edited (on another device, say); no sync runs.
        fn edit_embedded(&self, embedded: Option<&str>) {
            write_mp3_with_embedded_lyrics(&self.directory.0.join("track.mp3"), embedded);
        }

        async fn shown(&self) -> Option<(LyricsSourceDto, String)> {
            super::load_track_result(&self.database, self.track_id)
                .await
                .expect("load lyrics")
                .lyrics
                .map(|lyrics| (lyrics.source, lyrics.lines[0].text.clone()))
        }
    }

    /// The bug this rule fixes: the library said "no embedded lyrics" (synced before the edit), so the song went online.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn embedded_lyrics_written_after_the_last_sync_are_shown_without_a_sync() {
        let fixture = EmbeddedFixture::new(None);
        assert_eq!(fixture.shown().await, None);
        fixture.edit_embedded(Some("[00:01.00]後來寫入的內嵌"));
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Embedded, "後來寫入的內嵌".to_owned()))
        );
        fixture.edit_embedded(Some("[00:01.00]再改一次"));
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Embedded, "再改一次".to_owned()))
        );
        fixture.edit_embedded(None);
        assert_eq!(fixture.shown().await, None);
    }

    /// A sidecar beside a local song is looked for every time, recorded or not: one added after a scan that found none
    /// shows at once, and a recorded one is read with its current content (the file is the truth, ADR 0040).
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn a_local_sidecar_is_found_live_whether_or_not_the_sync_recorded_it() {
        let mut fixture = EmbeddedFixture::new(None);
        fs::write(
            fixture.directory.0.join("track.lrc"),
            "[00:01.00]還沒同步的 LRC",
        )
        .unwrap();
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Local, "還沒同步的 LRC".to_owned())),
            "an unrecorded sidecar is found beside the song"
        );
        fixture
            .database
            .save_lyric_sidecars(
                fixture.record.identity.source_id,
                &[player_core::LyricSidecarWrite {
                    sidecar: player_core::LyricSidecar {
                        track_item_id: fixture.record.identity.source_item_id.clone(),
                        name: "track.lrc".to_owned(),
                    },
                    unchanged: false,
                }],
                true,
            )
            .expect("record the sidecar");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Local, "還沒同步的 LRC".to_owned()))
        );
        fs::write(
            fixture.directory.0.join("track.lrc"),
            "[00:01.00]改過的 LRC",
        )
        .unwrap();
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Local, "改過的 LRC".to_owned()))
        );
    }

    /// A fixture whose song has both kinds: lyrics in its tags and a recorded `.lrc` beside it.
    fn both_kinds_fixture() -> EmbeddedFixture {
        let mut fixture = EmbeddedFixture::new(Some("[00:01.00]內嵌歌詞"));
        fs::write(fixture.directory.0.join("track.lrc"), "[00:01.00]旁檔歌詞").unwrap();
        fixture
            .database
            .save_lyric_sidecars(
                fixture.record.identity.source_id,
                &[player_core::LyricSidecarWrite {
                    sidecar: player_core::LyricSidecar {
                        track_item_id: fixture.record.identity.source_item_id.clone(),
                        name: "track.lrc".to_owned(),
                    },
                    unchanged: false,
                }],
                true,
            )
            .expect("record the sidecar");
        fixture
    }

    async fn shown_with(
        fixture: &EmbeddedFixture,
        kinds: LocalLyricsKinds,
    ) -> Option<(LyricsSourceDto, String)> {
        super::load_track_result_with_context(&fixture.database, fixture.track_id, None, &[], kinds)
            .await
            .expect("load lyrics")
            .lyrics
            .map(|lyrics| (lyrics.source, lyrics.lines[0].text.clone()))
    }

    async fn candidate_ids(fixture: &EmbeddedFixture) -> Vec<String> {
        let track = fixture
            .database
            .get_track_summary(fixture.track_id)
            .unwrap()
            .unwrap();
        super::local_source_candidates(&fixture.database, fixture.track_id, &track)
            .await
            .expect("local candidates")
            .into_iter()
            .map(|candidate| candidate.id)
            .collect()
    }

    /// The sidecar switch of Settings → lyrics → search → local governs only the AUTOMATIC lookup: with it off the
    /// embedded lyrics are still read and the sidecar is not; the candidate list (a manual action) lists both kinds
    /// whatever the switch says.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn the_sidecar_switch_governs_the_automatic_lookup_only() {
        let fixture = both_kinds_fixture();
        let embedded = (LyricsSourceDto::Embedded, "內嵌歌詞".to_owned());
        let sidecar = (LyricsSourceDto::Local, "旁檔歌詞".to_owned());
        let kinds = |embedded, sidecar| LocalLyricsKinds { embedded, sidecar };
        assert_eq!(
            shown_with(&fixture, LocalLyricsKinds::ALL).await,
            Some(embedded.clone())
        );
        // Sidecar off: the embedded lyrics are found, the sidecar is not read.
        assert_eq!(
            shown_with(&fixture, kinds(true, false)).await,
            Some(embedded)
        );
        // The sidecar alone (no embedded lyrics in the file) is not found while its switch is off.
        let mut sidecar_only = EmbeddedFixture::new(None);
        fs::write(
            sidecar_only.directory.0.join("track.lrc"),
            "[00:01.00]旁檔歌詞",
        )
        .unwrap();
        sidecar_only
            .database
            .save_lyric_sidecars(
                sidecar_only.record.identity.source_id,
                &[player_core::LyricSidecarWrite {
                    sidecar: player_core::LyricSidecar {
                        track_item_id: sidecar_only.record.identity.source_item_id.clone(),
                        name: "track.lrc".to_owned(),
                    },
                    unchanged: false,
                }],
                true,
            )
            .expect("record the sidecar");
        assert_eq!(shown_with(&sidecar_only, kinds(true, false)).await, None);
        assert_eq!(
            shown_with(&sidecar_only, kinds(true, true)).await,
            Some(sidecar.clone())
        );

        // The candidate list reads every kind; there is no switch parameter to pass.
        assert_eq!(
            candidate_ids(&fixture).await,
            [
                super::LOCAL_EMBEDDED_CANDIDATE_ID,
                super::LOCAL_SIDECAR_CANDIDATE_ID
            ]
        );
        // Picking the sidecar (a manual action) works as well.
        let picked = super::select_candidate_from_database(
            &fixture.database,
            fixture.track_id,
            super::LOCAL_SIDECAR_CANDIDATE_ID,
            1_800_000_000_100,
        )
        .expect("pick the sidecar");
        assert_eq!(picked.lines[0].text, "旁檔歌詞");
    }

    /// A stored manual pick of the sidecar is read whatever the sidecar switch says (a manual pick is not automatic).
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn a_stored_manual_pick_of_the_sidecar_ignores_the_switch() {
        let fixture = both_kinds_fixture();
        super::select_candidate_from_database(
            &fixture.database,
            fixture.track_id,
            super::LOCAL_SIDECAR_CANDIDATE_ID,
            1_800_000_000_100,
        )
        .expect("pick the sidecar");
        let manual_sidecar = (LyricsSourceDto::Manual, "旁檔歌詞".to_owned());
        for kinds in [
            LocalLyricsKinds::ALL,
            LocalLyricsKinds {
                embedded: true,
                sidecar: false,
            },
        ] {
            assert_eq!(
                shown_with(&fixture, kinds).await,
                Some(manual_sidecar.clone())
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn picked_embedded_lyrics_are_a_reference_that_follows_the_file() {
        let fixture = EmbeddedFixture::new(Some("[00:01.00]舊的內嵌"));
        let selected = super::select_candidate_from_database(
            &fixture.database,
            fixture.track_id,
            super::LOCAL_EMBEDDED_CANDIDATE_ID,
            1_800_000_000_100,
        )
        .expect("pick the embedded lyrics");
        assert_eq!(selected.lines[0].text, "舊的內嵌");
        let row = fixture
            .database
            .get_track_lyrics(fixture.track_id)
            .expect("read manual row")
            .expect("manual row saved");
        assert!(row.manually_selected);
        assert_eq!(row.provider, LyricProvider::Embedded);
        assert_eq!(
            row.candidate_id.as_deref(),
            Some(super::LOCAL_EMBEDDED_CANDIDATE_ID)
        );
        assert!(
            row.lyrics.lines.is_empty() && row.lyrics.raw_text.is_empty(),
            "no text snapshot"
        );
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Manual, "舊的內嵌".to_owned()))
        );

        // The tags were edited: the next load shows the new embedded lyrics, no re-pick needed.
        fixture.edit_embedded(Some("[00:01.00]新的內嵌"));
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Manual, "新的內嵌".to_owned()))
        );

        // The embedded lyrics were removed: the normal order applies (no .lrc, no cache here).
        fixture.edit_embedded(None);
        assert_eq!(fixture.shown().await, None);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn legacy_local_pick_rows_ignore_their_stored_snapshot() {
        let fixture = EmbeddedFixture::new(Some("[00:01.00]檔案裡的內嵌"));
        fixture
            .database
            .save_manual_track_lyrics(&player_core::TrackLyrics {
                track_id: fixture.track_id,
                provider: LyricProvider::Embedded,
                candidate_id: Some(super::LOCAL_EMBEDDED_CANDIDATE_ID.to_owned()),
                lyrics: parse_lrc("[00:01.00]舊快照").expect("legacy snapshot"),
                manually_selected: true,
                updated_at_utc_ms: 1_800_000_000_000,
            })
            .expect("save legacy row");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Manual, "檔案裡的內嵌".to_owned()))
        );
        // An online pick still keeps its stored text.
        fixture
            .database
            .save_manual_track_lyrics(&player_core::TrackLyrics {
                track_id: fixture.track_id,
                provider: LyricProvider::NetEase,
                candidate_id: Some("netease:42".to_owned()),
                lyrics: parse_lrc("[00:01.00]線上選擇").expect("online LRC"),
                manually_selected: true,
                updated_at_utc_ms: 1_800_000_000_001,
            })
            .expect("save online pick");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Manual, "線上選擇".to_owned()))
        );
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn embedded_subtitles_are_parsed_and_broken_ones_fall_through_to_the_sidecar() {
        let fixture = EmbeddedFixture::new(Some("1\n00:00:01,000 --> 00:00:02,000\n內嵌字幕\n"));
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Embedded, "內嵌字幕".to_owned()))
        );
        let mut broken = EmbeddedFixture::new(Some("[Events]\nDialogue: broken"));
        fs::write(broken.directory.0.join("track.lrc"), "[00:01.00]旁邊的 LRC")
            .expect("write sidecar");
        broken
            .database
            .save_lyric_sidecars(
                broken.record.identity.source_id,
                &[player_core::LyricSidecarWrite {
                    sidecar: player_core::LyricSidecar {
                        track_item_id: broken.record.identity.source_item_id.clone(),
                        name: "track.lrc".to_owned(),
                    },
                    unchanged: false,
                }],
                true,
            )
            .expect("record the sidecar");
        assert_eq!(
            broken.shown().await,
            Some((LyricsSourceDto::Local, "旁邊的 LRC".to_owned())),
            "an unusable embedded subtitle counts as no embedded lyrics"
        );
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn saving_details_links_embedded_lyrics_over_a_same_name_lrc() {
        let fixture = EmbeddedFixture::new(Some("[00:01.00]寫入的內嵌"));
        fs::write(
            fixture.directory.0.join("track.lrc"),
            "[00:01.00]旁邊的 LRC",
        )
        .expect("write sidecar");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Embedded, "寫入的內嵌".to_owned())),
            "normal order (ADR 0041): embedded lyrics win over the .lrc"
        );
        super::link_embedded_lyrics(&fixture.database, fixture.track_id, 1_800_000_000_200)
            .expect("link embedded lyrics");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Manual, "寫入的內嵌".to_owned()))
        );
    }

    /// An automatic search (what the page runs after an empty load) through the same path as `lyrics_search`.
    async fn automatic_search(
        service: &LyricsService<FixtureTransport>,
        database: &Database,
        track_id: TrackId,
        manual: bool,
    ) -> super::LyricsTrackResultDto {
        super::search_loaded_track(
            service,
            database,
            None,
            &[],
            track_id,
            if manual {
                "manual-request"
            } else {
                "auto-request"
            },
            manual,
            None,
            &Mutex::new(None),
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
        )
        .await
        .expect("search")
    }

    fn fixture_service() -> (LyricsService<FixtureTransport>, FixtureTransport) {
        let transport = FixtureTransport::default();
        (
            LyricsService::new(LyricsProviderClient::new(transport.clone())),
            transport,
        )
    }

    fn request_count(transport: &FixtureTransport) -> usize {
        transport
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// The bug: a song cleared earlier later gained embedded lyrics, which never showed.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn a_cleared_track_shows_its_embedded_lyrics_without_searching_online() {
        let fixture = EmbeddedFixture::new(None);
        super::save_cleared_sentinel(&fixture.database, fixture.track_id, 1_800_000_000_100)
            .expect("remove lyrics");
        fixture.edit_embedded(Some("[00:01.00]後來寫入的內嵌"));
        let (service, transport) = fixture_service();
        let result = automatic_search(&service, &fixture.database, fixture.track_id, false).await;
        assert!(matches!(result.status, super::LyricsResultStatusDto::Ready));
        let lyrics = result.lyrics.expect("embedded lyrics shown");
        assert_eq!(lyrics.source, LyricsSourceDto::Embedded);
        assert_eq!(lyrics.lines[0].text, "後來寫入的內嵌");
        assert_eq!(request_count(&transport), 0, "no online request");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Embedded, "後來寫入的內嵌".to_owned()))
        );
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn a_cleared_track_shows_its_sidecar() {
        let mut fixture = EmbeddedFixture::new(None);
        fs::write(
            fixture.directory.0.join("track.lrc"),
            "[00:01.00]旁邊的 LRC",
        )
        .expect("write sidecar");
        fixture
            .database
            .save_lyric_sidecars(
                fixture.record.identity.source_id,
                &[player_core::LyricSidecarWrite {
                    sidecar: player_core::LyricSidecar {
                        track_item_id: fixture.record.identity.source_item_id.clone(),
                        name: "track.lrc".to_owned(),
                    },
                    unchanged: false,
                }],
                true,
            )
            .expect("record the sidecar");
        super::save_cleared_sentinel(&fixture.database, fixture.track_id, 1_800_000_000_100)
            .expect("remove lyrics");
        assert_eq!(
            fixture.shown().await,
            Some((LyricsSourceDto::Local, "旁邊的 LRC".to_owned()))
        );
        let (service, transport) = fixture_service();
        let result = automatic_search(&service, &fixture.database, fixture.track_id, false).await;
        assert_eq!(
            result.lyrics.expect("sidecar shown").source,
            LyricsSourceDto::Local
        );
        assert_eq!(request_count(&transport), 0, "no online request");
    }

    /// With no local lyrics a cleared track shows nothing and is not searched online (the fixture would auto-apply a
    /// match for this title); a manual search still works and its pick replaces the cleared state.
    #[tokio::test]
    async fn a_cleared_track_without_local_lyrics_is_not_searched_until_the_user_searches() {
        let (database, _directory, track) = seeded_test_database("Song", "Artist", "Album");
        super::save_cleared_sentinel(&database, track.id, 1_800_000_000_100)
            .expect("remove lyrics");
        let (service, transport) = fixture_service();

        let result = automatic_search(&service, &database, track.id, false).await;
        assert!(result.lyrics.is_none());
        assert!(matches!(
            result.status,
            super::LyricsResultStatusDto::Cleared
        ));
        assert_eq!(request_count(&transport), 0, "no online request");
        let loaded = super::load_track_result(&database, track.id)
            .await
            .expect("load");
        assert!(loaded.lyrics.is_none());
        assert!(matches!(
            loaded.status,
            super::LyricsResultStatusDto::Cleared
        ));

        let searched = automatic_search(&service, &database, track.id, true).await;
        assert!(
            request_count(&transport) > 0,
            "the manual search goes online"
        );
        assert!(
            searched.lyrics.is_none(),
            "a manual search never auto-applies"
        );
        let candidate = searched
            .candidates
            .iter()
            .find(|candidate| candidate.id.starts_with("netease:"))
            .expect("an online candidate");
        let picked = super::select_candidate_from_database(
            &database,
            track.id,
            &candidate.id,
            1_800_000_000_200,
        )
        .expect("pick the candidate");
        assert_eq!(picked.source, LyricsSourceDto::Manual);
        let loaded = super::load_track_result(&database, track.id)
            .await
            .expect("load after the pick");
        assert!(matches!(loaded.status, super::LyricsResultStatusDto::Ready));
        assert_eq!(
            loaded.lyrics.expect("the pick is shown").source,
            LyricsSourceDto::Manual
        );
    }

    /// Every online switch and the sidecar switch govern only the AUTOMATIC lookup: with the master and all sources off
    /// the automatic search makes no request, while a manual search (the picker) still asks every online source and
    /// lists the local rows of every kind.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn manual_search_ignores_every_switch_and_the_automatic_one_obeys_them() {
        let fixture = both_kinds_fixture();
        let (service, transport) = fixture_service();
        let all_off = LyricsSearchSettings {
            enabled: false,
            netease: false,
            qqmusic: false,
            hanser_lyrics: false,
            amll_qrc: false,
        };
        let sidecar_off = LocalLyricsKinds {
            embedded: true,
            sidecar: false,
        };
        let slot = Mutex::new(None);
        let search = |manual: bool| {
            super::search_loaded_track(
                &service,
                &fixture.database,
                None,
                &[],
                fixture.track_id,
                "switch-request",
                manual,
                None,
                &slot,
                all_off,
                sidecar_off,
            )
        };

        // Automatic: the embedded lyrics answer, nothing is requested online.
        let automatic = search(false).await.expect("automatic search");
        assert_eq!(
            automatic.lyrics.expect("embedded lyrics").source,
            LyricsSourceDto::Embedded
        );
        assert_eq!(request_count(&transport), 0);

        // Automatic with nothing local and every source off: still no request.
        let empty = EmbeddedFixture::new(None);
        let nothing = super::search_loaded_track(
            &service,
            &empty.database,
            None,
            &[],
            empty.track_id,
            "switch-request",
            false,
            None,
            &Mutex::new(None),
            all_off,
            sidecar_off,
        )
        .await
        .expect("automatic search without local lyrics");
        assert!(nothing.lyrics.is_none() && nothing.candidates.is_empty());
        assert_eq!(request_count(&transport), 0);

        // Manual: online sources are asked, and both local rows are listed, with every switch off.
        let manual = search(true).await.expect("manual search");
        assert!(
            request_count(&transport) > 0,
            "the manual search goes online"
        );
        let ids: Vec<&str> = manual.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            &ids[..2],
            [
                super::LOCAL_EMBEDDED_CANDIDATE_ID,
                super::LOCAL_SIDECAR_CANDIDATE_ID
            ]
        );
        assert!(
            ids.iter().any(|id| id.starts_with("netease:")),
            "online rows: {ids:?}"
        );
    }

    #[tokio::test]
    async fn refreshing_one_track_stores_its_new_tags() {
        let fixture = EmbeddedFixture::new(Some("[00:01.00]舊的內嵌"));
        let mut metadata = fixture.record.metadata.clone().expect("fixture metadata");
        metadata.title = Some("改過的曲名".to_owned());
        fixture
            .database
            .refresh_track_metadata(fixture.track_id, &metadata, &fixture.record.locator)
            .expect("refresh one track");
        let summary = fixture
            .database
            .get_track_summary(fixture.track_id)
            .expect("read track")
            .expect("track exists");
        assert_eq!(summary.title.as_deref(), Some("改過的曲名"));
    }

    #[test]
    fn album_index_key_follows_an_edited_album_tag() {
        let fixture = EmbeddedFixture::new(None);
        assert_eq!(
            fixture
                .database
                .album_index_key_for_track(player_db::LibrarySourceScope::All, fixture.track_id)
                .expect("album key"),
            Some(("album:unmarked".to_owned(), 1))
        );
        let mut metadata = fixture.record.metadata.clone().expect("fixture metadata");
        metadata.album = Some("新專輯".to_owned());
        fixture
            .database
            .refresh_track_metadata(fixture.track_id, &metadata, &fixture.record.locator)
            .expect("refresh one track");
        let (key, count) = fixture
            .database
            .album_index_key_for_track(player_db::LibrarySourceScope::All, fixture.track_id)
            .expect("album key")
            .expect("track in the library");
        assert!(
            key.starts_with("album:") && key != "album:unmarked",
            "{key}"
        );
        assert_eq!(count, 1);
    }

    #[test]
    fn legacy_cached_lrc_rows_with_shared_timestamps_are_folded_on_read() {
        use player_core::{LyricLine, TrackLyrics};

        let track = track();
        let mut lyrics = parse_lrc("[00:13.64]placeholder").expect("parse LRC");
        let row = |text: &str| LyricLine {
            start_ms: Some(13_640),
            text: text.to_owned(),
            translation: None,
            romanization: None,
            ..LyricLine::default()
        };
        lyrics.lines = vec![row("二番なんて望んでない"), row("才不稀罕當第二呢")];
        let persisted = TrackLyrics {
            track_id: track.id,
            provider: LyricProvider::NetEase,
            candidate_id: Some("netease:legacy".to_owned()),
            lyrics,
            manually_selected: false,
            updated_at_utc_ms: 1_800_000_000_000,
        };
        let dto = super::persisted_lyrics_dto(&track, persisted);
        assert_eq!(dto.lines.len(), 1);
        assert_eq!(dto.lines[0].text, "二番なんて望んでない");
        assert_eq!(
            dto.lines[0].translation.as_deref(),
            Some("才不稀罕當第二呢")
        );
    }

    #[test]
    fn candidate_dto_distinguishes_word_synced_line_synced_and_plain_lyrics() {
        let metadata = LyricsTrackMetadata {
            title: Some("Title".to_owned()),
            artist: Some("Artist".to_owned()),
            album: None,
            duration_ms: None,
        };
        let make_candidate = |format, synced, raw_karaoke: Option<&str>| {
            let mut lyrics = parse_lrc("[00:01.00]line").expect("fixture LRC");
            lyrics.format = format;
            lyrics.synced = synced;
            lyrics.raw_karaoke = raw_karaoke.map(str::to_owned);
            LyricCandidate {
                candidate_id: "candidate-1".to_owned(),
                provider: LyricProvider::NetEase,
                provider_track_id: Some("provider-1".to_owned()),
                title: Some("Title".to_owned()),
                artist: Some("Artist".to_owned()),
                album: None,
                duration_ms: None,
                lyrics,
                score: 1.0,
            }
        };

        // Word timing is what the lines carry (ADR 0041), not the format name or a raw payload.
        let mut worded = make_candidate(LyricFormat::Yrc, true, None);
        worded.lyrics.lines[0].words = vec![player_core::LyricWord {
            start_ms: 1_000,
            end_ms: 1_500,
            text: "line".to_owned(),
        }];
        let yrc = candidate_dto(&metadata, &worded);
        assert!(yrc.has_synced_lyrics);
        assert!(yrc.has_word_synced_lyrics);
        assert!(
            !candidate_dto(&metadata, &make_candidate(LyricFormat::Yrc, true, None))
                .has_word_synced_lyrics
        );

        let qrc = candidate_dto(&metadata, &make_candidate(LyricFormat::Qrc, false, None));
        assert!(!qrc.has_synced_lyrics);
        assert!(
            !qrc.has_word_synced_lyrics,
            "encrypted QRC is never decoded"
        );

        let yrc_preserved = candidate_dto(
            &metadata,
            &make_candidate(
                LyricFormat::Lrc,
                true,
                Some(r#"{"yrc":"[1000,500](1000,500,0)word"}"#),
            ),
        );
        assert!(!yrc_preserved.has_word_synced_lyrics);

        let qrc_preserved = candidate_dto(
            &metadata,
            &make_candidate(
                LyricFormat::Lrc,
                true,
                Some(r#"{"qrc_base64":"cXJj","translation_base64":"dHJhbnNsYXRpb24"}"#),
            ),
        );
        assert!(!qrc_preserved.has_word_synced_lyrics);
        assert!(qrc_preserved.has_translation);
        assert!(!qrc_preserved.has_romanization);

        let qrc_camel_case = candidate_dto(
            &metadata,
            &make_candidate(LyricFormat::Lrc, true, Some(r#"{"qrcBase64":"cXJj"}"#)),
        );
        assert!(!qrc_camel_case.has_word_synced_lyrics);

        let mut parsed_auxiliary = make_candidate(LyricFormat::Lrc, true, None);
        parsed_auxiliary.lyrics.lines[0].translation = Some("translated line".to_owned());
        parsed_auxiliary.lyrics.lines[0].romanization = Some("romanized line".to_owned());
        let parsed_auxiliary = candidate_dto(&metadata, &parsed_auxiliary);
        assert!(parsed_auxiliary.has_translation);
        assert!(parsed_auxiliary.has_romanization);

        let line_only = candidate_dto(&metadata, &make_candidate(LyricFormat::Lrc, true, None));
        assert!(line_only.has_synced_lyrics);
        assert!(!line_only.has_word_synced_lyrics);

        let auxiliary_only = candidate_dto(
            &metadata,
            &make_candidate(
                LyricFormat::Plain,
                false,
                Some(
                    r#"{"translation_base64":"dHJhbnNsYXRpb24","romanization_base64":"cm9tYQ=="}"#,
                ),
            ),
        );
        assert!(!auxiliary_only.has_synced_lyrics);
        assert!(!auxiliary_only.has_word_synced_lyrics);
        assert!(auxiliary_only.has_translation);
        assert!(auxiliary_only.has_romanization);
        let serialized = serde_json::to_value(auxiliary_only).expect("serialize candidate DTO");
        assert_eq!(serialized["hasWordSyncedLyrics"], false);
        assert_eq!(serialized["hasTranslation"], true);
        assert_eq!(serialized["hasRomanization"], true);
    }
    #[tokio::test]
    async fn windows_asking_about_the_same_track_share_one_automatic_search() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let track_id = TrackId::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let search = |runs: Arc<AtomicUsize>, release: Arc<Notify>| {
            move || {
                let runs = runs.clone();
                let release = release.clone();
                async move {
                    runs.fetch_add(1, AtomicOrdering::SeqCst);
                    release.notified().await;
                    (Ok(super::LyricsTrackResultDto::empty(None)), false)
                }
            }
        };
        let first = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            search(runs.clone(), release.clone()),
        );
        let second = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            search(runs.clone(), release.clone()),
        );
        let released = async {
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            release.notify_waiters();
        };
        let (first, second, _) = tokio::join!(first, second, released);
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(
            runs.load(AtomicOrdering::SeqCst),
            1,
            "the second window waited for the first search"
        );
        assert!(
            service.auto_flights.lock().unwrap().is_empty(),
            "finished searches are forgotten"
        );
    }

    #[tokio::test]
    async fn a_waiting_window_searches_again_when_the_search_it_waited_for_was_cancelled() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let service = LyricsService::new(LyricsProviderClient::new(FixtureTransport::default()));
        let track_id = TrackId::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let make = |runs: Arc<AtomicUsize>, release: Arc<Notify>| {
            move || {
                let runs = runs.clone();
                let release = release.clone();
                async move {
                    let run = runs.fetch_add(1, AtomicOrdering::SeqCst);
                    if run == 0 {
                        release.notified().await;
                        // The first search is cancelled: it found nothing out.
                        (Ok(super::LyricsTrackResultDto::empty(None)), true)
                    } else {
                        (
                            Ok(super::LyricsTrackResultDto::empty(Some("second".into()))),
                            false,
                        )
                    }
                }
            }
        };
        let first = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let second = service.shared_auto_search(
            track_id,
            LyricsSearchSettings::default(),
            LocalLyricsKinds::ALL,
            make(runs.clone(), release.clone()),
        );
        let released = async {
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            release.notify_waiters();
        };
        let (_first, second, _) = tokio::join!(first, second, released);
        assert_eq!(
            runs.load(AtomicOrdering::SeqCst),
            2,
            "the waiting window ran its own search"
        );
        assert_eq!(second.unwrap().error.as_deref(), Some("second"));
    }
    #[test]
    fn convert_text_reads_each_format() {
        use super::convert_lyrics_text;
        let srt = "\u{feff}1\r\n00:00:01,234 --> 00:00:03,005\r\nfirst\r\nsecond row\r\n\r\n2\r\n01:02:03,999 --> 01:02:05,000\r\nlater\r\n";
        let out = convert_lyrics_text(srt).unwrap();
        assert_eq!(out.format, "srt");
        assert!(out.synced);
        assert_eq!(out.lines[0].start_ms, Some(1234));
        assert_eq!(out.lines[0].end_ms, Some(3005));
        assert_eq!(out.lines.last().unwrap().start_ms, Some(3_723_999));

        let ass = "[Script Info]\nTitle: x\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nComment: 0,0:00:00.50,0:00:01.00,Default,,0,0,0,,note\nDialogue: 0,0:00:01.00,0:00:04.20,Default,,0,0,0,,{\\an8}Hi there\n";
        let out = convert_lyrics_text(ass).unwrap();
        assert_eq!(out.format, "ass");
        assert_eq!(out.lines.len(), 1);
        assert_eq!(out.lines[0].text, "Hi there");
        assert_eq!(out.lines[0].start_ms, Some(1000));
        assert_eq!(out.lines[0].end_ms, Some(4200));

        let yrc = "[1200,1000](1200,500,0)wo(1700,500,0)rd\n";
        let out = convert_lyrics_text(yrc).unwrap();
        assert_eq!(out.format, "yrc");
        assert_eq!(out.lines[0].words.len(), 2);

        assert_eq!(convert_lyrics_text("[00:01.00]line").unwrap().format, "lrc");
        let plain = convert_lyrics_text("just words\nno times").unwrap();
        assert_eq!(plain.format, "plain");
        assert!(!plain.synced);
        assert_eq!(
            convert_lyrics_text("1\n00:00:01,000 --> broken\n")
                .unwrap()
                .format,
            "unusable"
        );
    }
}
