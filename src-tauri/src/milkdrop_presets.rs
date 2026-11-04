//! The MilkDrop preset library of the Now Playing `milkdrop` style (ADR 0058).
//!
//! Presets are not bundled. The user browses the online list (the community presets in the `jberg/butterchurn-presets`
//! repository, MIT engine data converted for Butterchurn), previews one in the page, and installs the ones they want;
//! installed presets are plain JSON files in the `milkdrop-presets` folder of the per-user data directory and work
//! offline.
//!
//! Everything online is fail-soft: an unreachable or misbehaving server never affects playback or the rest of the app,
//! the last good list is kept, and the UI gets a short message only when there is no list at all. No network call is
//! made inside a lock other than this module's own async list lock (never a database lock), and every URL is built
//! only from the constants below and a name taken from the cached list.
//!
//! Two sources in the repository hold one JSON per preset: `presets/converted/` (the Butterchurn 3 beta format with
//! `*_eqs_eel` keys, which the Butterchurn 2.6 engine of the page cannot load) and `presets/full/` (the same presets
//! with the `*_eqs_str` keys and the GLSL `warp`/`comp` that Butterchurn 2.x loads). The library reads `full`.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::lyrics_provider::{
    HttpMethod, HttpRequest, HttpResponse, HttpTransport, ProviderError, ReqwestHttpTransport,
};

/// The preset repository (`owner/name`); the only place the app ever downloads presets from.
pub const REPOSITORY: &str = "jberg/butterchurn-presets";
/// The branch the list and the files are read from.
const BRANCH: &str = "master";
/// The directories from the repository root to the preset files (one JSON per preset, `<author> - <title>.json`).
const PRESET_PATH: [&str; 2] = ["presets", "full"];
const USER_AGENT: &str = "MoeMusicPlayer";
/// How long a list is reused before it is revalidated (with `If-None-Match`).
pub const LIST_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long after a failed refresh the next request tries again.
pub const FAILURE_RETRY: Duration = Duration::from_secs(5 * 60);
/// Longest preset JSON accepted (online and installed).
pub const MAX_PRESET_BYTES: usize = 512 * 1024;
/// Largest tree response read.
const MAX_TREE_BYTES: usize = 2 * 1024 * 1024;
/// Names kept from one list.
const MAX_LIST_ENTRIES: usize = 5_000;
/// Longest preset name, in characters (and in UTF-8 bytes: [`MAX_NAME_BYTES`]).
pub const MAX_NAME_CHARS: usize = 120;
const MAX_NAME_BYTES: usize = 240;
/// Folder of the installed presets inside the user data directory.
pub const FOLDER: &str = "milkdrop-presets";
/// The cached online list inside the user data directory.
const LIST_CACHE_FILE: &str = "milkdrop-online-list.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Keys of a preset object that hold equations or shaders; one of them must be a string.
const CONTENT_KEYS: [&str; 5] = [
    "frame_eqs_str",
    "init_eqs_str",
    "pixel_eqs_str",
    "warp",
    "comp",
];
const EEL_KEYS: [&str; 3] = ["frame_eqs_eel", "init_eqs_eel", "pixel_eqs_eel"];

// ---------------------------------------------------------------------------------------------------------------------
// Names and validation
// ---------------------------------------------------------------------------------------------------------------------

/// Check a preset name (the file name without `.json`). Returns the name unchanged.
///
/// Rejected: empty, over [`MAX_NAME_CHARS`] characters or [`MAX_NAME_BYTES`] bytes, leading or trailing whitespace,
/// a trailing dot, control characters, path separators and the characters Windows forbids in file names
/// (`\ / : * ? " < > |`), `.` and `..`, and the reserved Windows device names (`CON`, `NUL`, `COM1`, ... also with an
/// extension-like suffix).
pub fn sanitize_name(name: &str) -> Result<&str, String> {
    let bad = |reason: &str| Err(format!("預設名稱不可用：{reason}"));
    if name.is_empty() {
        return bad("名稱是空的");
    }
    if name.chars().count() > MAX_NAME_CHARS || name.len() > MAX_NAME_BYTES {
        return bad("名稱太長");
    }
    if name != name.trim() || name.ends_with('.') {
        return bad("名稱前後不可有空白，結尾不可是句點");
    }
    if name.chars().any(char::is_control) {
        return bad("名稱含有控制字元");
    }
    if name
        .chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return bad("名稱含有不允許的字元");
    }
    if name == "." || name == ".." {
        return bad("名稱不可是 . 或 ..");
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && matches!(upper.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        return bad("名稱是系統保留名稱");
    }
    Ok(name)
}

/// Validate a preset JSON text and return it parsed.
///
/// Accepted: at most [`MAX_PRESET_BYTES`] bytes (a leading UTF-8 BOM is ignored), a JSON object with an object
/// `baseVals` and at least one string among `frame_eqs_str`, `init_eqs_str`, `pixel_eqs_str`, `warp`, `comp`. A preset
/// that only has the Butterchurn 3 `*_eqs_eel` keys is rejected: the engine of the page cannot load it.
pub fn validate_preset_json(text: &str) -> Result<Value, String> {
    if text.len() > MAX_PRESET_BYTES {
        return Err("預設檔太大（上限 512 KB）".to_owned());
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("預設檔不是有效的 JSON：{error}"))?;
    let Some(object) = value.as_object() else {
        return Err("預設檔不是 JSON 物件".to_owned());
    };
    if !object.get("baseVals").is_some_and(Value::is_object) {
        return Err("預設檔缺少 baseVals".to_owned());
    }
    let has_content = CONTENT_KEYS
        .iter()
        .any(|key| object.get(*key).is_some_and(Value::is_string));
    if !has_content {
        let eel_only = EEL_KEYS.iter().any(|key| object.contains_key(*key));
        return Err(if eel_only {
            "預設檔是不支援的新格式（只有 eel 欄位）".to_owned()
        } else {
            "預設檔沒有任何方程式或著色器欄位".to_owned()
        });
    }
    Ok(value)
}

// ---------------------------------------------------------------------------------------------------------------------
// Installed presets (files)
// ---------------------------------------------------------------------------------------------------------------------

/// One installed preset.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPreset {
    pub name: String,
    pub size_bytes: u64,
}

/// The installed-presets folder inside `user_data`.
pub fn folder_in(user_data: &Path) -> PathBuf {
    user_data.join(FOLDER)
}

fn preset_path(folder: &Path, name: &str) -> Result<PathBuf, String> {
    Ok(folder.join(format!("{}.json", sanitize_name(name)?)))
}

fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// The installed presets, sorted by name. A missing folder is an empty list; files that are not `<valid name>.json`
/// are ignored.
pub fn installed_in(folder: &Path) -> Result<Vec<InstalledPreset>, String> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("無法讀取預設資料夾：{error}")),
    };
    let mut presets = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name
            .to_str()
            .and_then(|file| file.strip_suffix(".json"))
        else {
            continue;
        };
        if sanitize_name(name).is_err() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file() {
            presets.push(InstalledPreset {
                name: name.to_owned(),
                size_bytes: metadata.len(),
            });
        }
    }
    presets.sort_by(|a, b| compare_names(&a.name, &b.name));
    Ok(presets)
}

/// Write `bytes` to `path` through a temporary file in the same folder and a rename, so a reader never sees half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let folder = path.parent().ok_or("沒有目標資料夾")?;
    fs::create_dir_all(folder).map_err(|error| format!("無法建立資料夾：{error}"))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let temporary = folder.join(format!(".write-{}-{nonce}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("無法寫入檔案：{error}"));
    }
    Ok(())
}

/// Validate and store a preset (an existing one of the same name is replaced). Returns the stored entry.
pub fn install_in(folder: &Path, name: &str, json: &str) -> Result<InstalledPreset, String> {
    let path = preset_path(folder, name)?;
    validate_preset_json(json)?;
    write_atomic(&path, json.as_bytes())?;
    Ok(InstalledPreset {
        name: name.to_owned(),
        size_bytes: json.len() as u64,
    })
}

/// Delete an installed preset; a preset that is not installed is not an error.
pub fn remove_in(folder: &Path, name: &str) -> Result<(), String> {
    let path = preset_path(folder, name)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("無法刪除預設：{error}")),
    }
}

/// The JSON text of an installed preset.
pub fn read_in(folder: &Path, name: &str) -> Result<String, String> {
    let path = preset_path(folder, name)?;
    let metadata = fs::metadata(&path).map_err(|error| format!("找不到已安裝的預設：{error}"))?;
    if metadata.len() > MAX_PRESET_BYTES as u64 {
        return Err("預設檔太大".to_owned());
    }
    let text = fs::read_to_string(&path).map_err(|error| format!("無法讀取預設：{error}"))?;
    validate_preset_json(&text)?;
    Ok(text)
}

// ---------------------------------------------------------------------------------------------------------------------
// Online list
// ---------------------------------------------------------------------------------------------------------------------

/// One entry of the online list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct OnlinePreset {
    pub name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskList {
    version: u32,
    fetched_at_ms: u64,
    etag: Option<String>,
    names: Vec<String>,
}

#[derive(Default)]
struct ListState {
    /// The names shown to the user (valid install names, sorted); `raw[i]` is the repository file name of `names[i]`.
    names: Arc<Vec<String>>,
    raw: Arc<Vec<String>>,
    /// The `ETag` of the repository root tree the list was read for; a 304 for it means nothing in the repository changed.
    etag: Option<String>,
    /// When the list was last confirmed (unix ms); 0 = never.
    fetched_at_ms: u64,
    /// When the last refresh failed (unix ms), to space the retries.
    failed_at_ms: Option<u64>,
    last_error: Option<String>,
    disk_loaded: bool,
}

/// The online list and downloads, over an injectable transport.
pub struct OnlineLibrary<T = ReqwestHttpTransport> {
    transport: T,
    state: tokio::sync::Mutex<ListState>,
    ttl: Duration,
}

impl Default for OnlineLibrary<ReqwestHttpTransport> {
    fn default() -> Self {
        Self::new(ReqwestHttpTransport::default())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Percent-encode one URL path segment (everything but unreserved characters, so spaces, `#` and CJK are encoded).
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

fn tree_url(reference: &str) -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/git/trees/{reference}")
}

fn raw_url(name: &str) -> String {
    format!(
        "https://raw.githubusercontent.com/{REPOSITORY}/{BRANCH}/{}/{}.json",
        PRESET_PATH.join("/"),
        encode_segment(name)
    )
}

/// The entries of a (non-recursive) tree response: `(path, type, sha)`. `Err` for anything that is not a complete tree.
fn parse_tree(bytes: &[u8]) -> Result<Vec<(String, String, String)>, String> {
    let root: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if root.get("truncated").and_then(Value::as_bool) == Some(true) {
        return Err("清單被 GitHub 截斷".to_owned());
    }
    let tree = root
        .get("tree")
        .and_then(Value::as_array)
        .ok_or("回應沒有 tree")?;
    Ok(tree
        .iter()
        .filter_map(|entry| {
            Some((
                entry.get("path")?.as_str()?.to_owned(),
                entry.get("type")?.as_str()?.to_owned(),
                entry.get("sha")?.as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// Longest repository file name (without `.json`) accepted, in characters.
const MAX_RAW_NAME_CHARS: usize = 300;

/// Whether `raw` (a file name without `.json`) can be put in a URL safely: not blank, not long, no control characters
/// and no path separators. (It is percent-encoded when used, so other characters are harmless.)
fn valid_raw(raw: &str) -> bool {
    !raw.trim().is_empty()
        && raw.chars().count() <= MAX_RAW_NAME_CHARS
        && !raw.chars().any(|c| c.is_control() || c == '/' || c == '\\')
}

/// The install name for a repository file name: surrounding whitespace and trailing dots removed, characters Windows
/// forbids in file names replaced by `_`, cut to [`MAX_NAME_CHARS`] characters / [`MAX_NAME_BYTES`] bytes. `None` when
/// nothing usable is left (a reserved device name, for example).
fn display_name(raw: &str) -> Option<String> {
    let mut name: String = raw
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while name.chars().count() > MAX_NAME_CHARS || name.len() > MAX_NAME_BYTES {
        name.pop();
    }
    let name = name.trim_end_matches(['.', ' ']).trim_start();
    sanitize_name(name).ok().map(str::to_owned)
}

/// Pair every repository file name with a unique install name (case-insensitively unique, as Windows file names are:
/// a clash gets ` (2)`, ` (3)`, ...). The result is sorted by install name; names without a usable install name are
/// dropped. Returns `(names, raw)`, index for index.
fn build_entries(mut raws: Vec<String>) -> (Vec<String>, Vec<String>) {
    raws.sort_by(|a, b| compare_names(a, b));
    let mut used = HashSet::new();
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(raws.len());
    for raw in raws {
        let Some(base) = display_name(&raw) else {
            continue;
        };
        let mut candidate = base.clone();
        let mut counter = 2;
        while !used.insert(candidate.to_lowercase()) {
            let suffix = format!(" ({counter})");
            let mut stem = base.clone();
            while stem.chars().count() + suffix.chars().count() > MAX_NAME_CHARS
                || stem.len() + suffix.len() > MAX_NAME_BYTES
            {
                stem.pop();
            }
            candidate = format!("{}{suffix}", stem.trim_end());
            counter += 1;
        }
        pairs.push((candidate, raw));
    }
    pairs.sort_by(|a, b| compare_names(&a.0, &b.0));
    pairs.into_iter().unzip()
}

/// The repository file names (`*.json` blobs, without the extension), without duplicates.
fn names_from_tree(entries: &[(String, String, String)]) -> Vec<String> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter(|(_, kind, _)| kind == "blob")
        .filter_map(|(path, _, _)| path.strip_suffix(".json"))
        .filter(|name| valid_raw(name))
        .filter(|name| seen.insert((*name).to_owned()))
        .take(MAX_LIST_ENTRIES)
        .map(str::to_owned)
        .collect()
}

impl<T: HttpTransport> OnlineLibrary<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            state: tokio::sync::Mutex::default(),
            ttl: LIST_TTL,
        }
    }

    #[cfg(test)]
    fn with_ttl(transport: T, ttl: Duration) -> Self {
        Self {
            ttl,
            ..Self::new(transport)
        }
    }

    async fn get(
        &self,
        url: String,
        etag: Option<&str>,
        max_bytes: usize,
    ) -> Result<HttpResponse, String> {
        let mut headers = vec![
            ("User-Agent".to_owned(), USER_AGENT.to_owned()),
            (
                "Accept".to_owned(),
                "application/vnd.github+json".to_owned(),
            ),
        ];
        if let Some(etag) = etag {
            headers.push(("If-None-Match".to_owned(), etag.to_owned()));
        }
        let request = HttpRequest {
            method: HttpMethod::Get,
            url,
            body: None,
            headers,
        };
        let cancellation = CancellationToken::new();
        let response =
            tokio::time::timeout(REQUEST_TIMEOUT, self.transport.send(request, &cancellation))
                .await
                .map_err(|_| "連線逾時".to_owned())?
                .map_err(|error: ProviderError| error.to_string())?;
        if response.body.len() > max_bytes {
            return Err("回應太大".to_owned());
        }
        Ok(response)
    }

    /// Walk root -> `presets` -> `full` by sha (three requests; the tree API's 1000-entry limit of the contents API
    /// and the truncation of recursive trees do not apply) and return the names plus the root's ETag. `Ok(None)` means
    /// the root answered 304: nothing changed.
    async fn fetch_names(
        &self,
        known_etag: Option<&str>,
    ) -> Result<Option<(Vec<String>, Option<String>)>, String> {
        let root = self
            .get(tree_url(BRANCH), known_etag, MAX_TREE_BYTES)
            .await?;
        if root.status == 304 && known_etag.is_some() {
            return Ok(None);
        }
        if root.status != 200 {
            return Err(format!("GitHub 回應 HTTP {}", root.status));
        }
        let mut entries = parse_tree(&root.body)?;
        for directory in PRESET_PATH {
            let sha = entries
                .iter()
                .find(|(path, kind, _)| path == directory && kind == "tree")
                .map(|(_, _, sha)| sha.clone())
                .ok_or_else(|| format!("找不到資料夾 {directory}"))?;
            let response = self.get(tree_url(&sha), None, MAX_TREE_BYTES).await?;
            if response.status != 200 {
                return Err(format!("GitHub 回應 HTTP {}", response.status));
            }
            entries = parse_tree(&response.body)?;
        }
        let names = names_from_tree(&entries);
        if build_entries(names.clone()).0.is_empty() {
            return Err("線上清單是空的".to_owned());
        }
        Ok(Some((names, root.etag)))
    }

    /// The online list, sorted. Reused from memory (or from the disk cache after a restart) while it is younger than
    /// the TTL; then revalidated with the root tree's ETag (one request, and a 304 does not count against GitHub's rate
    /// limit; a changed repository costs three). A failed refresh keeps the last list and is retried after
    /// [`FAILURE_RETRY`]; only when there is no list at all is the error returned.
    pub async fn list(&self, cache_file: Option<&Path>) -> Result<Arc<Vec<String>>, String> {
        let mut state = self.state.lock().await;
        if !state.disk_loaded {
            state.disk_loaded = true;
            if let Some(cached) = cache_file.and_then(read_disk_list) {
                let (names, raw) = build_entries(cached.names);
                state.names = Arc::new(names);
                state.raw = Arc::new(raw);
                state.etag = cached.etag;
                state.fetched_at_ms = cached.fetched_at_ms;
            }
        }
        let now = now_ms();
        let have_list = !state.names.is_empty();
        let fresh =
            have_list && now.saturating_sub(state.fetched_at_ms) < self.ttl.as_millis() as u64;
        if fresh {
            return Ok(state.names.clone());
        }
        let backing_off = state
            .failed_at_ms
            .is_some_and(|at| now.saturating_sub(at) < FAILURE_RETRY.as_millis() as u64);
        if backing_off {
            return if have_list {
                Ok(state.names.clone())
            } else {
                Err(state.last_error.clone().unwrap_or_else(unreachable_text))
            };
        }
        let etag = state.etag.clone().filter(|_| have_list);
        match self.fetch_names(etag.as_deref()).await {
            Ok(result) => {
                if let Some((raw_names, etag)) = result {
                    let (names, raw) = build_entries(raw_names);
                    state.names = Arc::new(names);
                    state.raw = Arc::new(raw);
                    state.etag = etag;
                }
                state.fetched_at_ms = now_ms();
                state.failed_at_ms = None;
                state.last_error = None;
                if let Some(path) = cache_file {
                    write_disk_list(path, &state);
                }
                Ok(state.names.clone())
            }
            Err(error) => {
                state.failed_at_ms = Some(now_ms());
                state.last_error = Some(format!("{}：{error}", unreachable_text()));
                if have_list {
                    Ok(state.names.clone())
                } else {
                    Err(state.last_error.clone().unwrap_or_else(unreachable_text))
                }
            }
        }
    }

    /// Download one preset of the list (a name that is not in the list is refused, so no arbitrary URL is ever built)
    /// and return its validated JSON text.
    pub async fn fetch(&self, name: &str, cache_file: Option<&Path>) -> Result<String, String> {
        sanitize_name(name)?;
        self.list(cache_file).await?;
        let raw = {
            let state = self.state.lock().await;
            state
                .names
                .iter()
                .position(|known| known == name)
                .and_then(|index| state.raw.get(index).cloned())
        };
        let Some(raw) = raw else {
            return Err("線上清單裡沒有這個預設".to_owned());
        };
        let response = self.get(raw_url(&raw), None, MAX_PRESET_BYTES).await?;
        if response.status != 200 {
            return Err(format!("下載預設失敗：HTTP {}", response.status));
        }
        let text =
            String::from_utf8(response.body).map_err(|_| "預設檔不是 UTF-8 文字".to_owned())?;
        validate_preset_json(&text)?;
        Ok(text)
    }
}

fn unreachable_text() -> String {
    "無法取得線上預設清單".to_owned()
}

fn read_disk_list(path: &Path) -> Option<DiskList> {
    let bytes = fs::read(path).ok()?;
    let mut cached: DiskList = serde_json::from_slice(&bytes).ok()?;
    if cached.version != 1 {
        return None;
    }
    let mut seen = HashSet::new();
    cached
        .names
        .retain(|name| valid_raw(name) && seen.insert(name.clone()));
    (!build_entries(cached.names.clone()).0.is_empty()).then_some(cached)
}

fn write_disk_list(path: &Path, state: &ListState) {
    let cached = DiskList {
        version: 1,
        fetched_at_ms: state.fetched_at_ms,
        etag: state.etag.clone(),
        names: state.raw.as_ref().clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&cached) {
        let _ = write_atomic(path, &bytes);
    }
}

/// The cached list file inside `user_data`.
pub fn list_cache_in(user_data: &Path) -> PathBuf {
    user_data.join(LIST_CACHE_FILE)
}

// ---------------------------------------------------------------------------------------------------------------------
// Tauri commands (the same code on Windows and Android)
// ---------------------------------------------------------------------------------------------------------------------

static ONLINE: std::sync::LazyLock<OnlineLibrary> =
    std::sync::LazyLock::new(OnlineLibrary::default);

fn data_directory(state: &crate::AppState) -> Result<PathBuf, String> {
    crate::user_data_directory(state)
}

async fn blocking<R: Send + 'static>(
    work: impl FnOnce() -> Result<R, String> + Send + 'static,
) -> Result<R, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| format!("背景工作失敗：{error}"))?
}

/// The online list as `[{ name }]`, sorted. Fails (with a message for the UI) only when there is no list at all.
#[tauri::command]
pub async fn milkdrop_online_list(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<OnlinePreset>, String> {
    let cache = list_cache_in(&data_directory(&state)?);
    let names = ONLINE.list(Some(&cache)).await?;
    Ok(names
        .iter()
        .map(|name| OnlinePreset { name: name.clone() })
        .collect())
}

/// Download one preset of the online list; returns its JSON text.
#[tauri::command]
pub async fn milkdrop_online_fetch(
    state: tauri::State<'_, crate::AppState>,
    name: String,
) -> Result<String, String> {
    let cache = list_cache_in(&data_directory(&state)?);
    ONLINE.fetch(&name, Some(&cache)).await
}

/// The installed presets as `[{ name, sizeBytes }]`, sorted.
#[tauri::command]
pub async fn milkdrop_installed(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<InstalledPreset>, String> {
    let folder = folder_in(&data_directory(&state)?);
    blocking(move || installed_in(&folder)).await
}

/// Install (or replace) a preset from its JSON text; returns `{ name, sizeBytes }`.
#[tauri::command]
pub async fn milkdrop_install(
    state: tauri::State<'_, crate::AppState>,
    name: String,
    json: String,
) -> Result<InstalledPreset, String> {
    let folder = folder_in(&data_directory(&state)?);
    blocking(move || install_in(&folder, &name, &json)).await
}

/// Remove an installed preset (a preset that is not installed is not an error).
#[tauri::command]
pub async fn milkdrop_remove(
    state: tauri::State<'_, crate::AppState>,
    name: String,
) -> Result<(), String> {
    let folder = folder_in(&data_directory(&state)?);
    blocking(move || remove_in(&folder, &name)).await
}

/// The JSON text of an installed preset.
#[tauri::command]
pub async fn milkdrop_read(
    state: tauri::State<'_, crate::AppState>,
    name: String,
) -> Result<String, String> {
    let folder = folder_in(&data_directory(&state)?);
    blocking(move || read_in(&folder, &name)).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    fn temp_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "moemusicplayer-milkdrop-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test directory");
        path
    }

    const PRESET: &str = r#"{"version":2,"baseVals":{"decay":0.9},"shapes":[],"waves":[],"init_eqs_str":"a.q1=0;","frame_eqs_str":"","pixel_eqs_str":"","warp":"shader_body { }","comp":"shader_body { }"}"#;

    // ---- names -------------------------------------------------------------------------------------------------

    #[test]
    fn real_preset_names_are_accepted() {
        for name in [
            "$$$ Royal - Mashup (157)",
            "Flexi - reality tunnel",
            "bdrv - ultramix2 #43",
            "never suggest things roam glance at sun for galactic upgrade",
            "Flexi, martin + geiss - dedicated to the sherwin maxawow",
            "測試 - 預設 ｜全形",
            "Aderrasi - Potion of Spirits (Mystic Dusk) [v2]",
        ] {
            assert_eq!(sanitize_name(name), Ok(name), "{name}");
        }
    }

    #[test]
    fn unsafe_names_are_rejected() {
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        let long_bytes = "測".repeat(MAX_NAME_CHARS); // 360 bytes
        for name in [
            "",
            " ",
            " lead",
            "trail ",
            "dot.",
            ".",
            "..",
            "../escape",
            "..\\escape",
            "a/b",
            "a\\b",
            "C:evil",
            "c:\\x",
            "a*b",
            "a?b",
            "a\"b",
            "a<b",
            "a>b",
            "a|b",
            "tab\tname",
            "nul\0name",
            "line\nbreak",
            "\u{7f}",
            "CON",
            "con",
            "NUL.txt",
            "Aux.x.y",
            "com1",
            "LPT9",
            long.as_str(),
            long_bytes.as_str(),
        ] {
            assert!(sanitize_name(name).is_err(), "{name:?}");
        }
        // Lookalikes that are fine.
        for name in ["CONSOLE", "com10", "com0", "LPT", "nullable", "a..b"] {
            assert!(sanitize_name(name).is_ok(), "{name}");
        }
        // 120 characters of CJK are 360 bytes: refused by the byte cap; 80 are 240 bytes: accepted.
        assert!(sanitize_name(&"測".repeat(80)).is_ok());
        assert!(sanitize_name(&"測".repeat(81)).is_err());
    }

    // ---- validation --------------------------------------------------------------------------------------------

    #[test]
    fn presets_are_validated() {
        assert!(validate_preset_json(PRESET).is_ok());
        assert!(validate_preset_json(&format!("\u{feff}{PRESET}")).is_ok());
        // One content key is enough.
        assert!(validate_preset_json(r#"{"baseVals":{},"comp":"x"}"#).is_ok());
        for bad in [
            "",
            "not json",
            "[]",
            "\"text\"",
            "{}",
            r#"{"frame_eqs_str":"x"}"#,
            r#"{"baseVals":[],"frame_eqs_str":"x"}"#,
            r#"{"baseVals":{}}"#,
            r#"{"baseVals":{},"frame_eqs_str":5}"#,
            // Butterchurn 3 format: only the eel keys.
            r#"{"baseVals":{},"frame_eqs_eel":"x","init_eqs_eel":"y"}"#,
        ] {
            assert!(validate_preset_json(bad).is_err(), "{bad}");
        }
        let big = format!(
            r#"{{"baseVals":{{}},"warp":"{}"}}"#,
            "x".repeat(MAX_PRESET_BYTES)
        );
        assert!(validate_preset_json(&big).is_err());
        let edge_padding = MAX_PRESET_BYTES - r#"{"baseVals":{},"warp":""}"#.len();
        let edge = format!(
            r#"{{"baseVals":{{}},"warp":"{}"}}"#,
            "x".repeat(edge_padding)
        );
        assert_eq!(edge.len(), MAX_PRESET_BYTES);
        assert!(validate_preset_json(&edge).is_ok());
    }

    // ---- installed files ---------------------------------------------------------------------------------------

    #[test]
    fn install_read_list_remove_round_trip() {
        let user_data = temp_directory("round-trip");
        let folder = folder_in(&user_data);
        assert_eq!(installed_in(&folder), Ok(vec![]), "no folder yet");
        let stored = install_in(&folder, "b - second", PRESET).unwrap();
        assert_eq!(stored.size_bytes, PRESET.len() as u64);
        install_in(&folder, "A - first", PRESET).unwrap();
        install_in(&folder, "測試", PRESET).unwrap();
        assert_eq!(read_in(&folder, "b - second").unwrap(), PRESET);
        let names: Vec<String> = installed_in(&folder)
            .unwrap()
            .into_iter()
            .map(|preset| preset.name)
            .collect();
        assert_eq!(names, ["A - first", "b - second", "測試"]);
        // Replacing keeps one file.
        let other = PRESET.replace("0.9", "0.5");
        install_in(&folder, "b - second", &other).unwrap();
        assert_eq!(read_in(&folder, "b - second").unwrap(), other);
        assert_eq!(installed_in(&folder).unwrap().len(), 3);
        remove_in(&folder, "b - second").unwrap();
        remove_in(&folder, "b - second").unwrap();
        assert!(read_in(&folder, "b - second").is_err());
        assert_eq!(installed_in(&folder).unwrap().len(), 2);
        let _ = fs::remove_dir_all(user_data);
    }

    #[test]
    fn install_refuses_bad_names_and_bad_json_and_leaves_no_files() {
        let user_data = temp_directory("refuse");
        let folder = folder_in(&user_data);
        for name in ["../x", "a/b", "CON", ""] {
            assert!(install_in(&folder, name, PRESET).is_err(), "{name}");
            assert!(read_in(&folder, name).is_err());
            assert!(remove_in(&folder, name).is_err());
        }
        assert!(install_in(&folder, "ok", "{}").is_err());
        assert!(install_in(&folder, "ok", "nope").is_err());
        assert_eq!(installed_in(&folder), Ok(vec![]));
        assert!(!user_data.join("x.json").exists());
        let leftovers = fs::read_dir(&folder).map_or(0, Iterator::count);
        assert_eq!(leftovers, 0, "no temporary files");
        let _ = fs::remove_dir_all(user_data);
    }

    #[test]
    fn the_install_is_atomic_and_foreign_files_are_ignored() {
        let user_data = temp_directory("atomic");
        let folder = folder_in(&user_data);
        install_in(&folder, "keep", PRESET).unwrap();
        // A failed replacement (invalid JSON) leaves the old file untouched.
        assert!(install_in(&folder, "keep", "{ broken").is_err());
        assert_eq!(read_in(&folder, "keep").unwrap(), PRESET);
        // Temporary leftovers, other extensions, folders and invalid names are not listed.
        fs::write(folder.join(".write-1-2.tmp"), "x").unwrap();
        fs::write(folder.join("notes.txt"), "x").unwrap();
        fs::write(folder.join("trailing .json"), "x").unwrap();
        fs::create_dir_all(folder.join("dir.json")).unwrap();
        let names: Vec<String> = installed_in(&folder)
            .unwrap()
            .into_iter()
            .map(|preset| preset.name)
            .collect();
        assert_eq!(names, ["keep"]);
        // A corrupted installed file is refused on read.
        fs::write(folder.join("keep.json"), "garbage").unwrap();
        assert!(read_in(&folder, "keep").is_err());
        let _ = fs::remove_dir_all(user_data);
    }

    // ---- online list -------------------------------------------------------------------------------------------

    #[derive(Clone)]
    struct FakeTransport {
        responses: Arc<Mutex<VecDeque<Result<HttpResponse, ProviderError>>>>,
        requests: Arc<Mutex<Vec<HttpRequest>>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<HttpResponse, ProviderError>>) -> Self {
            Self {
                responses: Arc::new(Mutex::new(responses.into())),
                requests: Arc::default(),
            }
        }

        fn urls(&self) -> Vec<String> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .map(|request| request.url.clone())
                .collect()
        }

        fn request(&self, index: usize) -> HttpRequest {
            self.requests.lock().unwrap()[index].clone()
        }
    }

    impl HttpTransport for FakeTransport {
        #[allow(clippy::manual_async_fn)]
        fn send<'a>(
            &'a self,
            request: HttpRequest,
            _cancellation: &'a CancellationToken,
        ) -> impl std::future::Future<Output = Result<HttpResponse, ProviderError>> + Send + 'a
        {
            async move {
                self.requests.lock().unwrap().push(request);
                self.responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Err(ProviderError::Transport("no response".into())))
            }
        }
    }

    fn ok(body: &str, etag: Option<&str>) -> Result<HttpResponse, ProviderError> {
        Ok(HttpResponse {
            status: 200,
            body: body.as_bytes().to_vec(),
            etag: etag.map(str::to_owned),
        })
    }

    fn status(code: u16) -> Result<HttpResponse, ProviderError> {
        Ok(HttpResponse {
            status: code,
            body: Vec::new(),
            etag: None,
        })
    }

    fn tree(entries: &[(&str, &str, &str)], truncated: bool) -> String {
        let items: Vec<Value> = entries
            .iter()
            .map(|(path, kind, sha)| serde_json::json!({ "path": path, "type": kind, "sha": sha }))
            .collect();
        serde_json::json!({ "sha": "x", "tree": items, "truncated": truncated }).to_string()
    }

    fn walk(files: &[&str], etag: &str) -> Vec<Result<HttpResponse, ProviderError>> {
        let blobs: Vec<(String, &str, &str)> = files
            .iter()
            .map(|file| (file.to_string(), "blob", "b"))
            .collect();
        let blob_refs: Vec<(&str, &str, &str)> = blobs
            .iter()
            .map(|(path, kind, sha)| (path.as_str(), *kind, *sha))
            .collect();
        vec![
            ok(
                &tree(
                    &[
                        ("README.md", "blob", "r"),
                        ("presets", "tree", "sha-presets"),
                    ],
                    false,
                ),
                Some(etag),
            ),
            ok(
                &tree(
                    &[
                        ("converted", "tree", "sha-converted"),
                        ("full", "tree", "sha-full"),
                    ],
                    false,
                ),
                None,
            ),
            ok(&tree(&blob_refs, false), None),
        ]
    }

    #[tokio::test]
    async fn the_list_is_read_in_three_steps_and_sorted() {
        let transport = FakeTransport::new(walk(
            &[
                "b second.json",
                "A first.json",
                "$$$ Royal.json",
                "readme.md",
                "bad|name.json",
                "con.json",
                "dup.json",
                "dup.json",
            ],
            "W/\"root-1\"",
        ));
        let library = OnlineLibrary::new(transport.clone());
        let names = library.list(None).await.unwrap();
        assert_eq!(
            names.as_ref(),
            &["$$$ Royal", "A first", "b second", "bad_name", "dup"].map(str::to_owned)
        );
        assert_eq!(
            transport.urls(),
            [
                "https://api.github.com/repos/jberg/butterchurn-presets/git/trees/master",
                "https://api.github.com/repos/jberg/butterchurn-presets/git/trees/sha-presets",
                "https://api.github.com/repos/jberg/butterchurn-presets/git/trees/sha-full",
            ]
        );
        assert!(transport
            .request(0)
            .headers
            .iter()
            .any(|(name, value)| name == "User-Agent" && value == "MoeMusicPlayer"));
        // Fresh: no more requests.
        library.list(None).await.unwrap();
        assert_eq!(transport.urls().len(), 3);
    }

    #[tokio::test]
    async fn a_truncated_or_incomplete_tree_is_an_error() {
        let truncated = FakeTransport::new(vec![ok(&tree(&[], true), None)]);
        assert!(OnlineLibrary::new(truncated).list(None).await.is_err());
        // No `presets` folder.
        let missing = FakeTransport::new(vec![ok(&tree(&[("a", "blob", "x")], false), None)]);
        assert!(OnlineLibrary::new(missing).list(None).await.is_err());
        // The final tree is truncated.
        let mut responses = walk(&["a.json"], "e");
        responses[2] = ok(&tree(&[("a.json", "blob", "x")], true), None);
        let late = OnlineLibrary::new(FakeTransport::new(responses));
        assert!(late.list(None).await.is_err());
        // An empty list is an error too.
        let empty = OnlineLibrary::new(FakeTransport::new(walk(&["notes.txt"], "e")));
        assert!(empty.list(None).await.is_err());
    }

    #[tokio::test]
    async fn an_etag_304_keeps_the_list_with_one_request() {
        let mut responses = walk(&["one.json", "two.json"], "W/\"root-1\"");
        responses.push(status(304));
        let transport = FakeTransport::new(responses);
        let library = OnlineLibrary::with_ttl(transport.clone(), Duration::ZERO);
        let first = library.list(None).await.unwrap();
        let second = library.list(None).await.unwrap();
        assert_eq!(first, second);
        assert_eq!(transport.urls().len(), 4, "3 for the walk + 1 revalidation");
        assert!(transport
            .request(3)
            .headers
            .contains(&("If-None-Match".to_owned(), "W/\"root-1\"".to_owned())));
        assert!(!transport
            .request(0)
            .headers
            .iter()
            .any(|(name, _)| name == "If-None-Match"));
    }

    #[tokio::test]
    async fn a_changed_repository_is_read_again() {
        let mut responses = walk(&["one.json"], "e1");
        responses.extend(walk(&["one.json", "two.json"], "e2"));
        let transport = FakeTransport::new(responses);
        let library = OnlineLibrary::with_ttl(transport.clone(), Duration::ZERO);
        assert_eq!(library.list(None).await.unwrap().len(), 1);
        assert_eq!(library.list(None).await.unwrap().len(), 2);
        assert_eq!(transport.urls().len(), 6);
    }

    #[tokio::test]
    async fn a_failed_refresh_keeps_the_last_list_and_backs_off() {
        let mut responses = walk(&["one.json"], "e1");
        responses.push(Err(ProviderError::Timeout));
        let transport = FakeTransport::new(responses);
        let library = OnlineLibrary::with_ttl(transport.clone(), Duration::ZERO);
        library.list(None).await.unwrap();
        let kept = library.list(None).await.unwrap();
        assert_eq!(kept.as_ref(), &["one".to_owned()]);
        let requests = transport.urls().len();
        // Within the retry window nothing is requested.
        library.list(None).await.unwrap();
        assert_eq!(transport.urls().len(), requests);
        // No list at all: the error text reaches the UI; HTTP errors count as failures too.
        for failure in [
            status(403),
            status(500),
            Err(ProviderError::Transport("x".into())),
        ] {
            let library = OnlineLibrary::new(FakeTransport::new(vec![failure]));
            let error = library.list(None).await.unwrap_err();
            assert!(error.contains("無法取得線上預設清單"), "{error}");
        }
    }

    #[tokio::test]
    async fn the_list_survives_a_restart_through_the_disk_cache() {
        let user_data = temp_directory("list-cache");
        let cache = list_cache_in(&user_data);
        let first = OnlineLibrary::new(FakeTransport::new(walk(&["one.json", "two.json"], "e1")));
        first.list(Some(&cache)).await.unwrap();
        assert!(cache.exists());
        // A new process: a fresh cache file means no request at all.
        let offline = FakeTransport::new(vec![]);
        let second = OnlineLibrary::new(offline.clone());
        let names = second.list(Some(&cache)).await.unwrap();
        assert_eq!(names.len(), 2);
        assert!(offline.urls().is_empty());
        // An expired cache is revalidated with the stored ETag; a dead server still shows the cached list.
        let stale = OnlineLibrary::with_ttl(FakeTransport::new(vec![status(500)]), Duration::ZERO);
        assert_eq!(stale.list(Some(&cache)).await.unwrap().len(), 2);
        let revalidate = FakeTransport::new(vec![status(304)]);
        let third = OnlineLibrary::with_ttl(revalidate.clone(), Duration::ZERO);
        third.list(Some(&cache)).await.unwrap();
        assert!(revalidate
            .request(0)
            .headers
            .contains(&("If-None-Match".to_owned(), "e1".to_owned())));
        // A damaged cache file is ignored.
        fs::write(&cache, "garbage").unwrap();
        let fourth = OnlineLibrary::new(FakeTransport::new(vec![status(500)]));
        assert!(fourth.list(Some(&cache)).await.is_err());
        let _ = fs::remove_dir_all(user_data);
    }

    #[tokio::test]
    async fn fetch_only_downloads_names_from_the_list_and_validates() {
        let mut responses = walk(&["a b#1.json", "other.json", "bad.json", "big.json"], "e1");
        responses.push(ok(PRESET, None));
        responses.push(ok("{\"nope\":1}", None));
        responses.push(status(404));
        let transport = FakeTransport::new(responses);
        let library = OnlineLibrary::new(transport.clone());
        assert_eq!(library.fetch("a b#1", None).await.unwrap(), PRESET);
        assert_eq!(
            transport.urls()[3],
            "https://raw.githubusercontent.com/jberg/butterchurn-presets/master/presets/full/a%20b%231.json"
        );
        // Not in the list, or not even a valid name: no request.
        let before = transport.urls().len();
        for name in ["missing", "../../etc/passwd", "a/b", "http://evil", ""] {
            assert!(library.fetch(name, None).await.is_err(), "{name}");
        }
        assert_eq!(transport.urls().len(), before);
        // An invalid body and an HTTP error are refused.
        assert!(library.fetch("bad", None).await.is_err());
        assert!(library.fetch("other", None).await.is_err());
    }

    #[test]
    fn repository_names_become_unique_valid_install_names() {
        let long = "x".repeat(148);
        let raws = vec![
            "plain".to_owned(),
            "Plain".to_owned(),
            "spaced out  ".to_owned(),
            "dotted...".to_owned(),
            long.clone(),
            format!("{long}y"),
            "NUL".to_owned(),
            "a:b?c".to_owned(),
            "  ".to_owned(),
        ];
        let (names, raw) = build_entries(raws);
        assert_eq!(names.len(), raw.len());
        for name in &names {
            assert!(sanitize_name(name).is_ok(), "{name}");
        }
        let lower: HashSet<String> = names.iter().map(|name| name.to_lowercase()).collect();
        assert_eq!(lower.len(), names.len(), "unique ignoring case: {names:?}");
        let name_of = |wanted: &str| {
            let index = raw
                .iter()
                .position(|candidate| candidate == wanted)
                .unwrap();
            names[index].clone()
        };
        assert_eq!(name_of("spaced out  "), "spaced out");
        assert_eq!(name_of("dotted..."), "dotted");
        assert_eq!(name_of("a:b?c"), "a_b_c");
        assert_eq!(name_of(&long).chars().count(), MAX_NAME_CHARS);
        assert!(name_of(&format!("{long}y")).ends_with(" (2)"));
        assert!(
            !raw.contains(&"NUL".to_owned()),
            "reserved names are dropped"
        );
        assert!(!raw.contains(&"  ".to_owned()));
        assert_eq!(
            [name_of("Plain"), name_of("plain")]
                .iter()
                .filter(|name| name.ends_with(" (2)"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_trimmed_install_name_downloads_the_original_file() {
        let mut responses = walk(&["padded name  .json"], "e");
        responses.push(ok(PRESET, None));
        let transport = FakeTransport::new(responses);
        let library = OnlineLibrary::new(transport.clone());
        let names = library.list(None).await.unwrap();
        assert_eq!(names.as_ref(), &["padded name".to_owned()]);
        assert_eq!(library.fetch("padded name", None).await.unwrap(), PRESET);
        assert!(transport.urls()[3].ends_with("/padded%20name%20%20.json"));
    }

    #[test]
    fn urls_are_built_from_constants_and_an_encoded_name() {
        assert_eq!(
            raw_url("Flexi, martin + geiss - x"),
            "https://raw.githubusercontent.com/jberg/butterchurn-presets/master/presets/full/Flexi%2C%20martin%20%2B%20geiss%20-%20x.json"
        );
        assert!(raw_url("測").ends_with("/%E6%B8%AC.json"));
        assert!(!raw_url("a/b").contains("a/b"));
    }
}
