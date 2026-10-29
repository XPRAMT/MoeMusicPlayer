# Subsonic／OpenSubsonic 媒體伺服器來源（Navidrome 為主，評估 Jellyfin）研究

狀態：提議（研究完成，待使用者決策；尚未實作任何程式碼）

日期：2026-10-29（Asia/Taipei）

相關：[ADR 0026](0026-remote-music-sources.md)（遠端來源）、[ADR 0035](0035-webdav-ftp-sftp-remote-sources.md)（WebDAV／SFTP／FTPS）、[ADR 0040](0040-library-sync-and-local-lyrics-data.md)（曲庫同步與歌詞資料）、[ADR 0041](0041-word-timed-lyrics-and-subtitle-formats.md)（逐字歌詞）、[ADR 0010](0010-explicit-playlist-favorites-writeback.md)（收藏寫回）、[ADR 0020](0020-wasapi-exclusive-and-dop.md)、[ADR 0016](0016-dsd-playback-pcm-conversion.md)／[0049](0049-android-native-dsd-passthrough.md)（DSD）、`docs/status/remote-sources.md`

> 寫法：每條規格附來源。**硬性限制**＝規格或伺服器實作決定、我們改不了；**慣例／建議**＝我們可以選。標「實測」的項目是 2026-10-29 對公開示範站 `demo.navidrome.org`（Navidrome 0.64.2，帳密 demo/demo）以 curl 發出的唯讀請求結果；標「未驗證」的沒有實測。

## 1. 目標與非目標

**目標**
- 新增一種遠端來源「媒體伺服器」：連上 Subsonic API 相容伺服器（主要對象 Navidrome；其他 OpenSubsonic 伺服器盡量相容），曲目與本機、SMB、WebDAV 曲目一起出現在曲庫、列表、搜尋、播放清單。
- 手機不需自己掃檔與讀標籤：曲目資料由伺服器 API 取得。
- 盡量保留本專案的強項：原檔串流（不轉碼）＋本機解碼，讓 WASAPI 獨佔、DSD、取樣率轉換、DoP 等行為與本機檔案相同。
- 伺服器連不上時，不影響本機與其他來源（沿用 ADR 0026 硬性規則）。

**非目標（這一版不做）**
- 不做伺服器端（不讓 MoeMusicPlayer 當 Subsonic 伺服器）。
- 不做影片、Podcast、網路電台、Jukebox、分享連結、聊天、使用者管理。
- 不支援透過 API 編輯標籤（規格沒有這種端點，見 §4.5）。
- Jellyfin 原生 API 不在 MVP（見 §3.3、§5）。

## 2. 名詞解釋

- **Subsonic API**：Subsonic 伺服器（2009 年起）定義的 HTTP REST API，最後版本 1.16.1。所有呼叫為 `GET /rest/<方法>[.view]?u=…&v=…&c=…&f=json…`，回應包在 `subsonic-response` 內。來源：http://www.subsonic.org/pages/api.jsp
- **OpenSubsonic**：社群維護的 Subsonic API 延伸規格：向後相容，新增欄位（`bitDepth`、`samplingRate`、`played`、`replayGain`…）、釐清行為，以及以「擴充（extension）」形式增加功能；伺服器以 `getOpenSubsonicExtensions` 宣告支援哪些擴充與版本。來源：https://opensubsonic.netlify.app/docs/api-reference/ 、https://opensubsonic.netlify.app/docs/extensions/
- **Navidrome**：開源（GPL-3.0）自架音樂伺服器，實作 Subsonic 1.16.1 與多數 OpenSubsonic 擴充。我們只是 HTTP 用戶端，不連結它的程式碼，GPL 不影響本專案授權。來源：https://www.navidrome.org/docs/developers/subsonic-api/
- **Jellyfin**：開源全能媒體伺服器，有自己的 REST API（不是 Subsonic）；Subsonic 相容需靠社群外掛。來源：https://api.jellyfin.org/
- **ID3 瀏覽 vs 資料夾瀏覽**：`getArtists`／`getArtist`／`getAlbum`／`getAlbumList2`／`search3` 依標籤組織；`getIndexes`／`getMusicDirectory` 依資料夾組織。
- **轉碼**：伺服器把原檔即時轉成其他格式或位元率（`format`、`maxBitRate`）。`format=raw` 代表不轉碼、送原檔。
- **scrobble**：回報「這首播放了」，伺服器據此增加 `playCount`、更新 `played`，也可轉送 Last.fm／ListenBrainz。
- **star**：伺服器端的「收藏」（星號），歌曲、專輯、演出者都可。
- **鏡像（mirror）**：把伺服器的曲目清單複製一份到本機 SQLite，讓列表、搜尋、排序在本機做。

## 3. API 能力對照表

圖例：✓＝有；△＝部分／有條件；✗＝沒有；—＝不適用；（擴充名）＝OpenSubsonic 擴充。

### 3.1 對照表

| 功能 | Subsonic 1.16.1 原版 | OpenSubsonic | Navidrome 實作 | Jellyfin |
|---|---|---|---|---|
| 驗證：明文／`enc:` 十六進位密碼 `p` | ✓ | ✓（只建議測試用） | ✓ | 原生 API 用 `Authorization: MediaBrowser … Token=`；Subsonic 外掛另有 app 密碼 |
| 驗證：token＋salt（`t=md5(密碼+salt)`、`s`，1.13.0 起） | ✓ | ✓（相容用，標為過時） | ✓ | 外掛：△ |
| 驗證：API key（`apiKey`） | ✗ | ✓（`apiKeyAuthentication`） | △ 已合併進主線（PR #6219，每個 player 一把、伺服器只存雜湊）；**0.64.2 示範站未宣告**（實測），需較新版本 | 原生有 API key（管理員產生） |
| HTTP form POST | ✗ | ✓（`formPost`） | ✓（實測宣告） | — |
| 宣告擴充 `getOpenSubsonicExtensions` | ✗ | ✓ | ✓ | 外掛：依外掛 |
| 音樂資料夾 `getMusicFolders` | ✓ | ✓ | ✓（＝使用者可存取的 library） | 原生：Library／Views |
| ID3 瀏覽 `getArtists`／`getArtist`／`getAlbum`／`getSong` | ✓ | ✓ | ✓ | 原生 `/Items` 等 |
| 專輯列表分頁 `getAlbumList2`（`type`、`size`≤500、`offset`） | ✓ | ✓ | ✓ | 原生 `/Items?IncludeItemTypes=MusicAlbum&StartIndex&Limit` |
| 資料夾瀏覽 `getIndexes`／`getMusicDirectory` | ✓（真實資料夾） | ✓ | △ **模擬**的 `/Artist/Album/Song` 樹，不是真實資料夾 | — |
| 搜尋 `search3`（分頁 `songCount`／`songOffset`） | ✓ | ✓；**空查詢必須回傳全部**（供離線同步） | ✓ 簡單自動完成、不支援 Lucene；空查詢列出全部（實測 `query=` 有分頁結果） | 原生 `/Items?SearchTerm=` |
| 串流 `stream`（`format`、`maxBitRate`、`estimateContentLength`） | ✓ | ✓；**伺服器不得把 `stream` 算成播放** | ✓；`format=raw` 原檔且支援 Range（實測 206＋`Accept-Ranges: bytes`）；轉碼時 `Accept-Ranges: none`、回 200（實測） | 原生 `/Audio/{id}/stream?static=true`、`/Audio/{id}/universal` |
| 轉碼起點 `timeOffset`（音樂） | ✗（只限影片） | ✓（`transcodeOffset`） | ✓（宣告） | 原生有 `StartTimeTicks` |
| 轉碼決策 `getTranscodeDecision`／`getTranscodeStream` | ✗ | ✓（`transcoding`，POST JSON 宣告用戶端能力） | ✓（宣告） | 原生 `PlaybackInfo`＋DeviceProfile |
| 下載原檔 `download` | ✓ | ✓ | ✓（也接受專輯／演出者／清單 id 與轉碼參數） | 原生 `/Items/{id}/Download` |
| 封面 `getCoverArt`（`size`） | ✓ | ✓ | ✓ | 原生 `/Items/{id}/Images/Primary` |
| 歌詞（純文字）`getLyrics(artist,title)` | ✓ | ✓ | ✓ 內嵌與外部檔 | — |
| 結構化歌詞 `getLyricsBySongId` | ✗ | ✓（`songLyrics` v1：多語、`synced`、`offset`；v2 `enhanced=true`：逐字 `cueLine`、`kind`=translation／pronunciation、`agents`） | ✓ v1、v2 皆宣告（實測） | 原生 `/Audio/{id}/Lyrics`（10.9 起，未驗證細節） |
| 播放清單 CRUD `getPlaylists`／`getPlaylist`／`createPlaylist`／`updatePlaylist`／`deletePlaylist` | ✓ | ✓（`formPost` 解決長參數） | ✓（`getPlaylists` 不支援 `username`） | 原生 `/Playlists` |
| 收藏 `star`／`unstar`／`getStarred2`；欄位 `starred` | ✓ | ✓ | ✓ | 原生 `IsFavorite`（`/UserFavoriteItems`） |
| 評分 `setRating`（0–5，0＝清除）；欄位 `userRating`、`averageRating` | ✓ | ✓ | ✓ | 原生有 `UserData.Rating`，用途不同（未驗證） |
| 播放紀錄 `scrobble`（`id`、`time` 毫秒、`submission`） | ✓ | ✓ | ✓ 只有 `submission=true` 才計次 | 原生 `/Sessions/Playing*`、`PlayedItems` |
| 欄位 `playCount`、`played`（最後播放時間） | `playCount` ✓ | `played` ✓ | ✓（實測） | 原生 `UserData.PlayCount`、`LastPlayedDate` |
| 播放時間軸回報 | ✗ | ✓（`playbackReport`） | ✓（宣告） | 原生 `/Sessions/Playing/Progress` |
| 播放佇列同步 `getPlayQueue`／`savePlayQueue` | ✓ | ✓（`indexBasedQueue`） | ✓（`current` 是字串 id） | 原生 Sessions |
| 書籤 `getBookmarks` 等 | ✓ | ✓ | ✓ | — |
| 掃描狀態 `getScanStatus`／`startScan` | ✓ | ✓ | ✓ 另回 `lastScan`、`folderCount`（實測），`startScan` 可 `fullScan` | 原生 `/Library/Refresh` |
| 增量：`getIndexes ifModifiedSince`／`lastModified` | ✓（只針對「演出者集合」） | ✓ | ✓ 回 `lastModified`（實測） | 原生可依 `MinDateLastSaved` 過濾（未驗證） |
| 音訊細節 `bitDepth`、`samplingRate`、`channelCount` | ✗ | ✓ | ✓（實測；MP3 `bitDepth`=0） | 原生 `MediaStreams` |
| ReplayGain | ✗ | ✓ `replayGain` | ✓（實測） | 原生有 normalization 欄位 |
| 多值演出者 `artists`、`albumArtists`、`contributors` | ✗ | ✓ | ✓（實測） | 原生 `Artists`、`AlbumArtists` |
| 檔案路徑 `path` | ✓（選用） | ✓ | ✓ 預設是組合出來的路徑（實測），可設定為真實路徑（未驗證） | 原生 `Path`（需權限） |
| 修改標籤 | ✗ | ✗ | ✗（Navidrome 只讀檔案） | ✗（Jellyfin 只改它自己的資料庫中繼資料，不寫回檔案，未驗證） |
| 「歌曲何時修改」的增量列表 | ✗ | ✗ | ✗ | 原生較好（`MinDateLastSaved`，未驗證） |

來源：
- Subsonic：http://www.subsonic.org/pages/api.jsp
- OpenSubsonic API 參考與驗證：https://opensubsonic.netlify.app/docs/api-reference/
- 擴充列表：https://opensubsonic.netlify.app/docs/extensions/
- `stream`：https://opensubsonic.netlify.app/docs/endpoints/stream/
- `search3`：https://opensubsonic.netlify.app/docs/endpoints/search3/
- `getIndexes`：https://opensubsonic.netlify.app/docs/endpoints/getindexes/
- `scrobble`：https://opensubsonic.netlify.app/docs/endpoints/scrobble/
- `getLyricsBySongId`：https://opensubsonic.netlify.app/docs/endpoints/getlyricsbysongid/
- Child 欄位：https://opensubsonic.netlify.app/docs/responses/child/
- `transcoding`：https://opensubsonic.netlify.app/docs/extensions/transcoding/
- API key：https://opensubsonic.netlify.app/docs/extensions/apikeyauth/
- Navidrome 相容表：https://www.navidrome.org/docs/developers/subsonic-api/
- Navidrome 擴充進度：https://github.com/navidrome/navidrome/issues/2695
- Navidrome API key：https://github.com/navidrome/navidrome/pull/4022（關閉，改由 #6219 合併）
- Jellyfin API：https://api.jellyfin.org/
- Jellyfin Subsonic 需求：https://features.jellyfin.org/posts/19/subsonic-client-support
- Jellyfin 外掛 Subfin：https://github.com/williamkray/subfin-plugin

### 3.2 Navidrome 實測（0.64.2 示範站）

- `getOpenSubsonicExtensions`：`transcodeOffset`、`formPost`、`songLyrics`[1,2]、`indexBasedQueue`、`transcoding`、`playbackReport`、`topSongsByArtistId`；**沒有** `apiKeyAuthentication`。
- `stream?format=raw` 加 `Range: bytes=1000-1999` → `206`、`Content-Range: bytes 1000-1999/4459520`、`Accept-Ranges: bytes`、`Last-Modified`、`X-Content-Duration`。
- `stream?format=mp3&maxBitRate=128` 加 Range → `200`、`Accept-Ranges: none`：**轉碼串流不能 seek**，要 seek 只能用 `timeOffset` 重開。
- `search3?query=` 回傳分頁的歌曲，含 `size`、`suffix`、`samplingRate`、`bitDepth`、`created`、`played`、`playCount`、`starred`、`replayGain`。
- `getIndexes` 回 `lastModified`（毫秒）；`getScanStatus` 回 `lastScan`、`count`（歌曲數）、`folderCount`。
- ID 是字串（例如 `12CyVV6UsF1YXW0YbJQiRe`），不是整數；`coverArt` 是另一種 id（`mf-…_<hash>`、`al-…`、`ar-…`）。

### 3.3 Jellyfin 評估

- **原生 API**：功能完整（轉碼、歌詞、收藏、播放紀錄、增量條件），但模型與 Subsonic 完全不同（`/Items` 通用物件、DeviceProfile、Session 回報），等於第二套用戶端。
- **Subsonic 相容外掛**：只有社群專案。Jellyfin 官方需求單自 2019 年仍「Started」；`jellysub`、`JellySonic` 已停止維護；`Subfin` 是較新的外掛（Jellyfin 10.11.x，每個用戶端各有 app 密碼），作者自述大量由 AI 產生、可能有錯。來源見 §3.1。
- **結論（建議）**：MVP 不專門支援 Jellyfin。使用者若裝 Subfin，就是一般 Subsonic 伺服器，能用多少算多少（標示「未測試」）。原生 Jellyfin 用戶端留到有實際需求時再評估。

## 4. 與 MoeMusicPlayer 現有架構的對應

### 4.1 本機資料庫：鏡像，不即時查詢（建議）

第一原理：本專案的列表、搜尋、排序、分組、計數都由 SQLite 完成（`crates/AGENTS.md`、ADR 0011、0037），而且「從列表建立的佇列＝頁面顯示的列」是硬性規則（ADR 0037）。如果媒體伺服器的曲目只即時查 API，就要為每個列表與搜尋寫第二條查詢路徑，違反「佇列共用頁面查詢、不另寫 SQL」，也會讓伺服器離線時曲目消失。所以：

- **把伺服器曲目鏡像進本機 DB**：在 `library_roots` 新增 `source_kind`（例如 `subsonic`），每個伺服器帳號（或每個 `musicFolderId`）一個來源。`tracks` 存 title／artist／album／album_artist／track／disc／duration／codec(`suffix`)／bitrate／sample_rate；OpenSubsonic 額外欄位（`bitDepth`、`replayGain`、`artists`）視需要擴充。
- **ID 映射**：`source_mappings.source_item_id` ＝伺服器歌曲 id（字串）；`locator_key` 用帳號層級鍵，例如 `subsonic-acct:{帳號 id}:{歌曲 id}`（比照 `remote-acct:`）；`MediaLocator` 新增一種，或沿用 `MediaLocator::Remote { source_id, path }` 並把 `path` 定義為 `song/<id>`（待實作時決定，前者語意較清楚）。TrackId 仍由本專案產生，伺服器 id 只是對應。
- `size_bytes`＝`size`，`modified_at_utc_ms`：規格沒有歌曲修改時間；可用 `created`（加入時間）或下載時的 `Last-Modified`（Navidrome 有，實測）——**硬性限制：API 無法可靠得知「這首的標籤被改了」**，只能比對整筆中繼資料。
- **硬性風險：伺服器 id 是否穩定由伺服器決定**。規格只說是字串；Navidrome 文件說「通常是 MD5 或 UUID」。檔案搬移、改名或重建資料庫後 id 可能改變，本機的播放統計、歌詞延遲、播放清單項目就會對不上。對策：同步時若 id 消失、又出現一筆「同大小＋同 duration＋同 title／album」的新 id，就沿用原 TrackId（比照 `unify_remote_tracks`／`merge_tracks`），並以 `path`、`musicBrainzId` 輔助。

### 4.2 與 SMB／WebDAV「檔案來源」的差異

| 面向 | SMB／WebDAV（現況） | Subsonic（提議） |
|---|---|---|
| 列舉 | `RemoteFs::list` 走資料夾 | `search3` 空查詢分頁或 `getAlbumList2`＋`getAlbum` |
| 中繼資料 | 本機讀標籤（16 執行緒 Range 讀） | 直接取 API 欄位，不讀檔 |
| 讀取音訊 | `RemoteFs::open` → Range | `stream?id=&format=raw` → Range（Navidrome 實測可） |
| 封面 | 讀內嵌／`cover.jpg` | `getCoverArt?id=&size=` |
| 歌詞 | 內嵌＋`.lrc` 旁檔 | `getLyricsBySongId`（伺服器讀內嵌＋外部檔） |
| 播放清單 | 伺服器上的 `.m3u` 檔、寫回保留 `.bak` | 伺服器資料庫中的清單，API CRUD，沒有檔案 |
| 收藏 | 寫入清單檔 | `star`／`unstar` |
| 標籤編輯 | ✓（`save_remote`） | ✗（§4.5） |
| 資料夾瀏覽／排除資料夾 | ✓ | ✗（Navidrome 是模擬樹） |

**可沿用**：`player-remote` 的 `reqwest`＋rustls（`webdav.rs`）、`tls.rs` 釘選、`secret.rs` 帳號加密、`cache.rs` 磁碟快取（鍵是大小＋mtime，可改用大小＋id）、`prefetch.rs` 斷線退避與 `REMOTE_LINK_LOST`、`RemoteContent`（Windows `remote_input.rs`、Android `DsdDataSource`／`open_remote`）、`RemoteConnections` 的 `LinkHealth`／`UNREACHABLE_BACKOFF`。

**建議做法**：寫一個「只讀的 `RemoteFile`」，`read_at` 對 `stream?format=raw` 發 Range 請求，讓整條播放、快取、預取、解碼路徑不改；`RemoteFs::list`／`replace_file` 對 Subsonic 不適用，所以**掃描不走 `RemoteMediaIndex`，另寫 `SubsonicIndex`**（API 列舉→直接寫 DB）。伺服器回 200（不支援 Range，例如轉碼）時要能偵測並退回「整首循序讀」模式。

### 4.3 歌詞優先序（建議，待決定）

現況（ADR 0040、0041）：內嵌與旁檔歌詞由本機解析（`parse_any_lyrics`、`lyric_roles.rs`）、線上候選自動套用、使用者手選優先；不存歌詞內容（schema 21），`remote_lyric_cache` 只存遠端結果。

Subsonic 曲目沒有「檔案」可讀旁檔，但原檔串流時**我們仍拿得到原檔位元組**，所以有兩條路取得內嵌歌詞：

1. `getLyricsBySongId?enhanced=true`（伺服器解析，含翻譯 `kind=translation`、羅馬拼音 `kind=pronunciation`、逐字 `cueLine`、`offset`）。
2. 用現有本機解析器讀原檔內嵌標籤（Range 讀標籤區，和 SMB 相同），但**讀不到伺服器上的 `.lrc` 旁檔**（API 不給檔案）。

建議順序：使用者手選 ＞ `getLyricsBySongId`（v2 優先，退 v1，再退 `getLyrics`）＞ 原檔內嵌（本機解析）＞ 線上自動候選。理由：伺服器版本已涵蓋旁檔；本機解析只補伺服器不支援 `songLyrics` 的情況。對應方式：
- `kind=main`→原文、`translation`→譯文、`pronunciation`→羅馬拼音，與本專案三軌（ADR 0041）對應；`lang` 可能是任意值，`xxx` 視為未指定（規格）。
- `offset`（毫秒）：規格說是「應套用的偏移」，正負號方向要以實測 LRC `[offset:]` 確認（**未驗證**）；套用在解析結果上，與使用者逐曲延遲（`track_lyrics_timing_offsets`）相加，不覆蓋。
- `cueLine` 逐字時間→本專案逐字歌詞模型；`agents`（對唱、和聲）先忽略，只用 `line` 的合併文字。
- 結果存 `remote_lyric_cache` 類的快取（以 id＋大小為鍵），離線可讀；不寫回伺服器（API 沒有寫入歌詞的方法）。

### 4.4 播放次數與收藏：單向或雙向

現況：本機的播放統計是「累積播放毫秒」（`track_playback_statistics.played_ms`，ADR 0005），不是次數；「我的最愛」是本機播放清單檔（ADR 0010），遠端清單不算「我的最愛」。

- **播放次數（建議：單向上傳＋唯讀顯示）**：本機照舊累積毫秒（加權隨機用）。達到門檻（建議比照 Last.fm：播放超過一半或 4 分鐘）時呼叫 `scrobble(id, time, submission=true)`；開始播放時可送 `submission=false`（「正在播放」）。伺服器的 `playCount`／`played` 只顯示，不倒灌成本機毫秒（單位不同、會跟其他用戶端重複計算）。離線時 scrobble 先排入本機佇列，帶 `time` 補送（規格支援 `time` 參數）。**硬性限制**：Navidrome 只有 `scrobble submission=true` 才計次（文件），OpenSubsonic 規定 `stream` 不得計次。
- **收藏（建議：雙向，以伺服器為準）**：伺服器上的 `starred` 就是這個來源的「收藏」，在本機以伺服器星號顯示；按收藏立刻 `star`／`unstar`，離線時排隊、上線後送出；同步時以伺服器值覆蓋本機（伺服器是權威，與 SMB 清單檔「寫入前先從伺服器讀」的原則一致）。是否把伺服器星號也算進本機「我的最愛」清單，待決定（§7）。
- **評分**：本專案目前沒有評分功能；MVP 只讀取 `userRating` 不顯示，或完全不做。

### 4.5 標籤編輯在 Subsonic 下不可行（硬性限制）

Subsonic 1.16.1 與 OpenSubsonic 都**沒有**修改曲目中繼資料或上傳檔案的端點（見 §3.1 來源的方法清單）；Navidrome 也只讀音樂檔。所以：
- 歌曲資訊面板對媒體伺服器曲目必須是唯讀，儲存鍵停用並說明原因；不能用「下載→改→上傳」繞過（沒有上傳 API）。
- 若使用者同時用 SMB／WebDAV 掛同一批檔案，可在那個來源編輯；伺服器重掃後才會反映。兩個來源的曲目在本機會是不同 TrackId（不同帳號），**不自動合併**（避免誤判）。
- 播放清單檔的寫回、`.bak` 規則（ADR 0010、remote-sources 單一備份）不適用；伺服器清單改用 API。

### 4.6 串流、轉碼、bit-perfect、WASAPI 獨佔與 DSD

- **原檔模式（建議預設）**：`stream?format=raw`（1.9.0 起規格保留值）或 `download`。位元組與原檔相同，本機解碼，所以 WASAPI 獨佔、DoP、rubato 取樣率轉換、DSD 轉 PCM、Android USB 獨佔（ADR 0047）與本機檔案**行為一致**——這是我們相對多數 Subsonic 用戶端的優勢。DSF／DFF／WavPack DSD 也一樣（前提：伺服器有索引這些副檔名，Navidrome 是否掃描 DSF **未驗證**）。
- **注意**：Navidrome 的轉碼設定綁在「player」（`c` 參數＋使用者）上；API key 請求也綁定 player 的轉碼設定（PR #6219 說明）。所以一定要明確送 `format=raw`，並在讀取時檢查 `Content-Type`／`Content-Length` 與 API 的 `size`／`suffix` 相符，不相符就視為被轉碼並提示。
- **轉碼模式（可選，行動網路省流量）**：`format=opus|mp3`＋`maxBitRate`。轉碼串流不支援 Range（實測），seek 要用 `timeOffset` 重開（`transcodeOffset` 擴充），快取鍵要含轉碼參數，而且**不得標示 bit-perfect**（與 Android「不得稱 bit-perfect」規則一致）。這一模式與現有 `RemoteFile` 隨機讀模型不合，工作量大，建議放後續。
- **Range／seek**：原檔模式 Range 正常（實測），沿用 1 MiB 區塊與預取。

### 4.7 離線快取

- 沿用 `cache.rs`：整首區塊都在才算已快取；已快取的曲目不連伺服器即可播放。鍵改為「帳號＋歌曲 id＋size」（沒有 mtime）。
- 鏡像 DB 讓伺服器離線時列表仍完整；未快取曲目照現有規則顯示「伺服器無法連線」。
- 封面：`getCoverArt` 結果放現有封面快取（`coverCacheLimitMb`）；`coverArt` id 含雜湊（實測 `mf-…_<hash>`），可直接當快取鍵。
- 「下載整張專輯離線」是後續功能。

### 4.8 Android 背景播放

- Android 播放已經由 Rust 經 `RemoteContent` 提供位元組給 Media3（`DsdDataSource`、JNI `open_remote`），Kotlin 不需改；Subsonic 原檔模式只是另一種 `RemoteContent` 實作，背景播放、前景服務與現有 SMB 相同。
- 不建議讓 Media3 直接用 HTTP 播 `stream` URL：會繞過本專案的快取、轉換橋（DSF／WavPack／FLAC→float WAV）、斷線處理，也會把含驗證參數的 URL 交給系統元件（記錄檔外洩風險）。
- 「只在 Wi-Fi」沿用帳號設定。

### 4.9 安全

- **HTTPS 與自簽憑證**：沿用 `webdav.rs` 的 reqwest＋rustls 與 `tls.rs` 指紋釘選（`TlsMode::Pinned`、「信任這個伺服器的憑證？」面板），同一套程式、同一個帳號欄位 `tls`；不另寫。
- **http**：OpenSubsonic 規定用 http 時用戶端「應警告使用者」；沿用 WebDAV 的「使用未加密的 http（不建議）」勾選。
- **驗證順序（建議）**：伺服器宣告 `apiKeyAuthentication` 時優先用 API key（不送 `u`，否則錯誤 43）；否則 token＋salt（每次請求新 salt）；收到 41／42 才退明文 `p`，且只在 https。支援 `formPost` 時用 POST，避免帳密進伺服器／代理的存取記錄。
- **儲存**：token＋salt 需要用戶端保有**明文密碼**（每次請求重新計算），所以密碼仍以 `secret.rs` 加密存放；API key 同樣加密。備份不得含明文（ADR 0026 規則）。記錄檔不得印出含 `t`／`s`／`p`／`apiKey` 的 URL（`[remote]` 日誌需過濾）。
- MD5 token 的弱點（規格自己承認「obsolete and broken」）是相容性代價，無法在用戶端解決。

## 5. 建議分期與工作量（粗估，未含使用者實機驗收時間）

| 階段 | 內容 | 估計 |
|---|---|---|
| **P0 測試環境** | WSL 測試機加 Navidrome（官方單一執行檔或 Docker，唯讀掛 `/srv/moemusic-test`，只聽區網），加 `real_subsonic.rs` ignored 測試（`MOE_SUBSONIC_*` 環境變數、帳密在 repo 外）；平時用示範站做唯讀測試 | 0.5–1 天 |
| **P1 MVP：瀏覽與原檔播放** | `player-remote/src/subsonic.rs`：用戶端（JSON、錯誤碼、擴充偵測、token／apiKey、formPost、https 釘選）；帳號表單新增「媒體伺服器」與測試連線；`SubsonicIndex` 以 `search3` 空查詢分頁鏡像到 DB（新 `source_kind`、ID 映射、TrackId 沿用規則）；`stream?format=raw` Range 的 `RemoteFile` 接上 Windows／Android 播放與磁碟快取；`getCoverArt` 封面；歌曲資訊唯讀；i18n | 6–9 天 |
| **P2 歌詞與收藏、播放紀錄** | `getLyricsBySongId` v1／v2 對應三軌與逐字、`offset` 實測、快取；`star`／`unstar` 與離線佇列；`scrobble`（正在播放＋計次、離線補送） | 4–6 天 |
| **P3 增量同步與播放清單** | `getScanStatus.lastScan`／`getIndexes lastModified` 判斷是否需要重抓；伺服器播放清單讀取，之後 CRUD（新增、刪除、排序） | 4–6 天 |
| **P4 轉碼模式（可選）** | `format`／`maxBitRate`、`timeOffset` seek、不可 Range 的循序讀取器、行動網路自動切換 | 5–8 天 |
| **P5 Jellyfin 原生（可選）** | 第二套 API 用戶端 | 8–12 天 |

MVP＝P0＋P1（約 7–10 個工作天），P2 緊接著做才算「好用」。

### 5.1 增量同步策略（P1 先全量，P3 再優化）

- 規格**沒有**「列出某時間後變更的歌曲」（硬性限制）。`getIndexes ifModifiedSince` 只告訴你演出者集合是否變過。
- 建議：每次同步先呼叫 `getScanStatus`（Navidrome 有 `lastScan`、`count`）與 `getIndexes`（`lastModified`）；兩者都沒變就跳過。變了才全量分頁 `search3?query=&songCount=500&songOffset=…`（每頁數量上限依伺服器，未驗證 Navidrome 上限），與本機比對：新增、刪除、中繼資料變更都在同一交易內處理（沿用掃描交易與 `merge_tracks`）。
- 規模：10 萬首、每頁 500 首＝200 次請求，JSON 約數十 MB（未量測），LAN 上預期數十秒；要可取消、可續（沿用「同步與取消續掃」）。

## 6. 風險與已知限制

1. **伺服器 id 不穩定**（最大風險）：檔案搬移或伺服器重建後 id 改變，本機統計、歌詞延遲、清單項目對不上；需要比對規則與測試。
2. **轉碼被默默套用**：Navidrome 的 player 轉碼設定可能讓 `stream` 送出非原檔；必須送 `format=raw` 並核對大小／格式。
3. **沒有增量 API**：大曲庫每次變動都要全量分頁比對。
4. **伺服器差異**：Subsonic 原版、Navidrome、Gonic、Airsonic、Ampache、外掛型 Jellyfin 行為不同（模擬資料夾、`path` 是否真實、Range、歌詞擴充版本）；以擴充偵測＋降級處理，MVP 只承諾 Navidrome。
5. **標籤不可編輯、`.lrc` 旁檔讀不到**（只能經伺服器歌詞 API）。
6. **MD5 token 驗證本身不安全**、http 下帳密可被截取；需要 https、API key 與日誌過濾。
7. **DSD 等冷門格式**：伺服器是否索引 DSF／DFF／WavPack、`suffix`／`contentType` 是否正確，未驗證。
8. **播放次數語意不同**：本機是毫秒、伺服器是次數；雙向合併會重複計算，所以建議只上傳。
9. **Jellyfin 支援度低**：只有社群外掛，可能隨 Jellyfin 更新失效。
10. **跨平台規則**：所有行為 Windows／Android 必須相同、共用 Rust 實作（AGENTS.md 硬性規則），不得用 Media3 直連 HTTP 做 Android 專屬路徑。

## 7. 待使用者決策

1. 是否開始做，以及 MVP 範圍是否就是 P0＋P1（瀏覽、原檔播放、封面、唯讀資訊），P2（歌詞、收藏、scrobble）緊接其後？
2. 只正式支援 Navidrome（其他 Subsonic 伺服器「盡量相容、未測試」），可以嗎？Jellyfin 原生 API 是否先不做？
3. 鏡像到本機 DB（建議）vs 每次即時查 API？
4. 預設只用原檔串流（bit-perfect 路徑），轉碼模式（行動網路省流量）要不要做、何時做？
5. 收藏：伺服器星號是否也算進本機「我的最愛」，還是只在該伺服器來源內顯示？
6. 播放次數：同意「單向上傳 scrobble、伺服器次數只顯示」嗎？計次門檻用「超過一半或 4 分鐘」？
7. 歌詞優先序是否同意 §4.3（手選＞伺服器歌詞＞原檔內嵌＞線上自動）？
8. 評分（`setRating`）要不要做？本專案目前沒有評分 UI。
9. 伺服器播放清單：MVP 只讀，還是一開始就要新增／編輯？
10. 驗證：是否允許在 http 下使用（加警告），以及伺服器不支援 token 時是否允許退回明文密碼（只限 https）？
11. 測試機：是否在 WSL 測試機裝 Navidrome（埠、是否 Windows 防火牆放行）？

## 參考

見 §3.1 來源清單；本專案：ADR 0026、0035、0040、0041、`crates/player-remote/src/{webdav,tls,secret,cache,prefetch,fs,index}.rs`、`crates/player-core/src/remote.rs`（`RemoteContent`）、`crates/player-db/src/database.rs`（`library_roots`、`tracks`、`source_mappings`、`track_playback_statistics`、`remote_lyric_cache`）。
