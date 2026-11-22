import { normalizeSeekPositionMs } from './seek-position.js';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { tr } from './i18n.js';

export type FeatureState = 'ready' | 'notReady' | 'unavailable';

export interface FeatureCapability {
  state: FeatureState;
  detail: string | null;
}

export interface RuntimeCapabilities {
  platform: 'windows' | 'android' | 'unsupported';
  desktopRuntime: FeatureCapability;
  library: FeatureCapability;
  sourceSync: FeatureCapability;
  playback: FeatureCapability;
  playbackNavigation: FeatureCapability;
  playbackModes: FeatureCapability;
  playlistExchange: FeatureCapability;
  systemMediaControls: FeatureCapability;
}

export interface OpenSourceCredit {
  name: string;
  version: string;
  license: string;
  repositoryUrl: string;
}

export interface AboutInfo {
  name: string;
  author: string;
  authorUrl: string;
  repositoryUrl: string;
  buildVersion: string;
  buildTimestampUtc: string;
  gitCommit: string;
  architecture: string;
  credits: OpenSourceCredit[];
}

export interface UpdateRelease {
  buildId: string;
  version: string;
  publishedAt: string;
  notes: string;
  downloadBytes: number;
}

export interface UpdateState {
  status: 'idle' | 'checking' | 'current' | 'available' | 'ignored' | 'downloading' | 'ready' | 'deferred' | 'restarting' | 'installPermission' | 'installing' | 'unpublished' | 'unsupported' | 'error';
  currentBuildId: string;
  latest: UpdateRelease | null;
  downloadedBytes: number;
  totalBytes: number | null;
  error: string | null;
}

export type UpdateInstallMode = 'restartNow' | 'nextLaunch';

/** What the export panel ticked; `passphrase` seals the remote accounts and is only sent with `accounts`. */
export interface BackupExportSelection {
  library: boolean;
  settings: boolean;
  accounts: boolean;
  favourites: boolean;
  passphrase: string | null;
}

export interface BackupExportResult {
  fileName: string;
  sizeBytes: number;
}

/** The parts of a backup: settings, library (database), favourites (MyLove.m3u8). */
export interface BackupImportResult {
  imported: string[];
  pending: string[];
  /** `needsPassphrase` when the file carried remote accounts that wait for their passphrase. */
  remoteAccounts: 'needsPassphrase' | null;
}

export interface ThemePreferences {
  backgroundHex: string;
  accentHex: string;
  /** `auto` takes the accent from the visible image (Now Playing cover / main background, ADR 0057); `accentHex`
   * stays the fallback when there is no image or no usable colour. */
  accentMode: 'fixed' | 'auto';
  /** Opacity multiplier for shared control and surface borders (0–100). */
  borderOpacityPercent: number;
  /** Opacity multiplier for shared content separators (0–100). */
  dividerOpacityPercent: number;
  colorMode: 'autoTextColor' | 'autoBackgroundOpacity';
  backgroundOpacityTextColor: 'white' | 'black';
  /** Main-window background target clarity (0–100), used by autoBackgroundOpacity. */
  mainBackgroundClarityPercent: number;
  /** Now Playing cover-background target clarity (0–100), used by autoBackgroundOpacity. */
  coverBackgroundClarityPercent: number;
  quickSettingsOpacityPercent: number;
  /** Backdrop blur for the Now Playing quick-settings drawer (0–50 px). */
  quickSettingsBlurPx: number;
  mainBackgroundBlurPx: number;
  /** Image opacity percent (0–100); UI label is 背景透明度, same convention as quickSettingsOpacityPercent. */
  mainBackgroundOpacityPercent: number;
  mainBackgroundMode: 'solid' | 'singleImage' | 'slideshow' | 'albumCover' | 'systemWallpaper';
  slideshowFolder: string | null;
  slideshowIntervalMinutes: number;
  slideshowOrder: 'sequential' | 'random';
  /**
   * Relative-luminance Y threshold (0–100). At/above → black text; below → white text.
   * UI label is 自動切換文字顏色閥值.
   */
  autoTextColorThresholdPercent: number;
}

export interface BackdropOpacityCalculation {
  kind: 'ratio' | 'inverseRatio' | 'noAdjustment';
  textColor: 'white' | 'black';
  targetPercent: number;
  imagePercent: number;
  opacityPercent: number;
  displayText: string;
}

export type TrackListColumnId = 'title' | 'artist' | 'album' | 'year' | 'createdAt' | 'modifiedAt' | 'audioFormat' | 'duration' | 'playCount' | 'source';

export interface TrackListColumnPreference {
  id: TrackListColumnId;
  visible: boolean;
}

export interface TrackColumnWidths {
  title: number;
  artist: number;
  album: number;
  source: number;
}

export type LibrarySortDirection = 'asc' | 'desc';

export interface LibraryListSort {
  field: TrackListColumnId;
  direction: LibrarySortDirection;
}

export interface TrackListColumnSettings {
  columns: TrackListColumnPreference[];
  widths?: TrackColumnWidths;
  librarySort?: LibraryListSort;
  rowHeightPx?: number;
  albumCardMaxWidthPx?: number;
  groupingEnabled: boolean;
  textOverflowMode: 'middle' | 'end' | 'marquee';
}

export type NowPlayingLayout = 'a' | 'b';
/** DSD→PCM playback settings: digital gain (1 to 6 dB) and the PCM rate DSD is converted to. */
export interface DsdPlaybackSettings {
  gainDb: number;
  outputRateHz: number;
  /** Send DSD to the device as DoP in exclusive mode instead of converting it to PCM. */
  dop: boolean;
  /** Android: send a DSF's raw DSD to the USB audio device in exclusive mode, no PCM (ADR 0049). */
  nativePassthrough: boolean;
  noNativeDsd256: boolean;
  /** Hidden (no UI): the byte order inside a 32-bit DSD slot, `a` by default (ADR 0049). */
  nativeByteOrder: 'a' | 'b';
}

/** Where one output channel of a device takes its sound from (`source` is 0-based; null is silence). */
export interface ChannelRouteEntry {
  source: number | null;
  gainPercent: number;
}

/** One chosen playback device (id null is "the system default"); the first enabled one is the main output. */
export interface OutputDeviceEntry {
  id: string | null;
  /** The device's name when it was last seen. */
  name: string;
  enabled: boolean;
  delayMs: number;
  /** One route per output channel of the device; null is automatic. */
  channelMap: ChannelRouteEntry[] | null;
}

/** A playback device Windows lists right now. */
export interface AudioOutputDevice {
  id: string;
  name: string;
  isDefault: boolean;
  channels: number;
  sampleRate: number;
  /** The rates the device can be opened at (its mix rate and the rates exclusive mode accepts), ascending. */
  supportedRates?: number[];
}

/** A playback device's real Windows volume (what Windows' volume mixer shows). */
export interface AudioDeviceVolume {
  id: string;
  volumePercent: number;
  muted: boolean;
}

/** Payload of the `device-volume-changed` event: Windows reported a volume or mute change. */
export interface DeviceVolumeChanged {
  id: string;
  volumePercent: number;
  muted: boolean;
}

/** What a chosen playback device is doing right now (id null is the system default). */
export interface AudioOutputDeviceStatus {
  id: string | null;
  state: 'playing' | 'opening' | 'lost';
  message: string | null;
  deviceRateHz: number | null;
  channels: number | null;
  /** The device's rate differs from the track's, so its copy is converted. */
  converted: boolean;
}

/** Interface language choice (ADR 0019). */
export type LanguageChoice = 'system' | 'zh-TW' | 'zh-CN' | 'ja' | 'en';

/** Lyrics drawn on the free part of the Windows taskbar (ADR 0018). */
export interface TaskbarLyricsSettings {
  enabled: boolean;
  align: 'left' | 'center' | 'right';
  fontSizePx: number;
  /** The translation line as a percentage of the main line (1 to 100). */
  translationScalePercent: number;
  useCustomColor: boolean;
  /** `#rrggbb` */
  customColor: string;
  showTranslation: boolean;
  /** The same shadow / outline / off choice as the lyrics on the Now Playing page. */
  textEffect: LyricsTextEffect;
  /** Which taskbars show lyrics (ADR 0031). */
  displayMode: 'all' | 'playerMonitor' | 'custom';
  /** Stable monitor ids chosen in `custom` mode (kept while a monitor is unplugged). */
  customMonitors: string[];
  /** Animation none: the shown line's opacity; continuous: the strip's centre (1 to 100). Saved apart per tab. */
  mainOpacityPercent: number;
  /** Continuous: where the edge ramp starts (10 to 100, may exceed the main); no effect in none. */
  secondaryOpacityPercent: number;
  /** Weight of the original text (100 to 1000, step 50 in the UI); translation rows are 50 lighter. Saved apart per tab. */
  fontWeight: number;
  /** Font family (ADR 0042); null: the default font. Saved apart per tab. */
  fontFamily: string | null;
  /** none: one line at a time; continuous: all lines in one strip that scrolls with playback (ADR 0032). */
  animation: LyricsAnimation;
  /** 「暫停時隱藏」: fade the window out while paused or stopped (not during track changes, buffering or seeking). Saved apart per tab. */
  hideWhenPaused: boolean;
}

export type LyricsAnimation = 'none' | 'continuous';

/** The look options shared by the taskbar and floating lyrics. */
export type LyricsLookSettings = Pick<TaskbarLyricsSettings,
  'align' | 'fontSizePx' | 'translationScalePercent' | 'useCustomColor' | 'customColor' | 'showTranslation' | 'textEffect' | 'mainOpacityPercent' | 'secondaryOpacityPercent' | 'fontWeight' | 'fontFamily' | 'animation' | 'hideWhenPaused'>;

/** One face file of an installed font family (ADR 0042). */
export interface FontFaceFile {
  path: string;
  faceIndex: number;
  weight: number;
  italic: boolean;
}

/** One entry of the font pickers (ADR 0042): `family` is the stored name, `displayName` the OS region's localized one. */
export interface FontFamilyEntry {
  family: string;
  displayName: string;
  group: 'traditional' | 'simplified' | 'japanese' | 'latin';
  faces: FontFaceFile[];
  /** The family's name subset file (only the glyphs of `displayName`); none for a legacy-encoding or symbol font, or
   * a font installed since the last open until the background refresh has made it. */
  subset?: string;
}

/** `fonts_list`: the fonts (the first open answers once every font is scanned and subset); `refreshing` means
 * `fonts-list-updated` follows with the refreshed list. */
export interface FontList {
  fonts: FontFamilyEntry[];
  refreshing: boolean;
  /** Android: the family the system draws its default text in (for 「預設（…）」). */
  systemDefault?: string | null;
}

/** Floating lyrics (ADR 0032): the taskbar look options saved separately, plus the mode and window position. */
export interface FloatingLyricsSettings extends LyricsLookSettings {
  enabled: boolean;
  /** Fixed mode (click-through); false: move mode. Read only for the page: Rust keeps the stored value (both platforms). */
  locked: boolean;
  /** Panel width, 200–4000: CSS px on Windows, dp on Android; narrowed to the screen. The height follows the lines. */
  widthPx: number;
  /** Android only: the width while landscape (`widthPx` is portrait there). */
  landscapeWidthPx: number;
  /**
   * The lyric area's top-left as a ratio of the screen (Windows: the whole virtual desktop; Android: the display, the
   * portrait position); null: centred. Read only for the page.
   */
  position: { x: number; y: number } | null;
  /** Android only: the landscape position (same unit); Windows ignores it. Read only for the page. */
  landscapePosition: { x: number; y: number } | null;
  /** Always `screenRatio` in what Rust returns (its absence marks an older settings file). */
  positionUnit?: 'screenRatio';
}

/** The Android output device the user chose (ADR 0044): kind + product name (+ Bluetooth address), since
 *  `AudioDeviceInfo` ids change on every plug. */
export interface AndroidOutputDevice {
  kind: string;
  productName: string;
  address?: string | null;
}

/** One attached Android output device as `AudioDeviceInfo` describes it (empty lists mean "any"). */
export interface AndroidOutputDeviceInfo {
  id: number;
  type: number;
  kind: string;
  productName: string;
  address: string;
  sampleRates: number[];
  channelCounts: number[];
  encodings: number[];
  /** What is stored when this device is chosen (null: a device that cannot be chosen). */
  identity: AndroidOutputDevice | null;
}

/** What the AudioTrack of the player opened (Media3 `AudioSink.AudioTrackConfig`). */
export interface AndroidAudioTrackOutput {
  encoding: number;
  sampleRate: number;
  /** The track's own rate when the output stage converts it to `sampleRate` (ADR 0065); null: not converted. */
  sourceSampleRate?: number | null;
  channelCount: number;
  offload: boolean;
  /** The Android mixer's rate for the stream's route (`AudioTrack.getNativeOutputSampleRate`); null when unknown. */
  mixerSampleRate?: number | null;
  /** Where that rate came from (ADR 0048): root or shizuku (the track's real mixer thread), platform (stream-level). */
  mixerRateSource?: 'root' | 'shizuku' | 'platform' | null;
}

/** The USB exclusive output engine (ADR 0047), as `player-usb-audio` reports it. */
export interface AndroidUsbExclusiveEngine {
  state: 'unclaimed' | 'prepared' | 'claimed' | 'streaming' | 'paused' | 'handedBack';
  rate: number | null;
  rateReadBack: number | null;
  channels: number | null;
  alt: number | null;
  subslotBytes: number | null;
  bits: number | null;
  sourceBits: number | null;
  /** The track's own rate when the output stage converted it to `rate` (ADR 0065); null: not converted. */
  sourceRate?: number | null;
  dsd: boolean;
  /** The raw DSD slots of the file go to the device as they are (ADR 0049). */
  dsdNative?: boolean;
  /** Why the bus does not carry the file's samples bit for bit (empty: bit-perfect). */
  notBitPerfect: Array<'volume' | 'float32' | 'unknownBits' | 'dsd' | 'truncated' | 'resampled'>;
  bitPerfect: boolean;
  gain: number;
  underruns: number;
  feedbackAvg: number | null;
  urbErrors: number;
  packetErrors: number;
  error: string | null;
  handedBack: boolean | null;
  handBackErrors: string[];
}

/** The USB exclusive output in `android_audio_output_status` (ADR 0047). */
export interface AndroidUsbExclusiveStatus {
  /** The output mode `androidUsbExclusive` (true: 獨佔) as the service applies it. */
  enabled: boolean;
  /** The track plays through the USB exclusive output now. */
  active: boolean;
  state: AndroidUsbExclusiveEngine['state'] | null;
  /** Why the current track plays through Android although the exclusive mode would drive a USB device. */
  fallbackReason: string | null;
  /** The track plays as native DSD (ADR 0049). */
  dsdNative?: boolean;
  /** Why the DSD track plays as PCM although native passthrough is on (ADR 0049), else null. */
  dsdFallbackReason?: string | null;
  engine: AndroidUsbExclusiveEngine | null;
  /** Where the exclusive mode plays the saved choice (the routing table, `UsbExclusiveRules.route`). */
  route?: AndroidUsbExclusiveRoute | null;
}

/** The routing table's answer for the saved choice in the exclusive mode (ADR 0047). */
export interface AndroidUsbExclusiveRoute {
  /** USB audio devices attached. */
  usbDevices: number;
  /** The system default or a USB device is chosen and no USB audio device is attached: shared as chosen. */
  noUsbDevice: boolean;
  /** The USB device the track plays on exclusively (the first one for the system default); null when shared. */
  usbDevice: { key: string; productName: string | null; permitted: boolean } | null;
}

/** Answer of `android_audio_output_status` (ADR 0044). */
/** The explanation panel's state for the real mixer rate (ADR 0048), from Kotlin `MixerRateRules.panelState`. */
export interface AndroidMixerRateSourceStatus {
  state:
    | 'rootActive'
    | 'shizukuActive'
    | 'shizukuNeedsPermission'
    | 'shizukuDenied'
    | 'shizukuNotRunning'
    | 'none'
    | 'disabled';
  root: 'unknown' | 'available' | 'unavailable';
  shizuku: 'not_installed' | 'not_running' | 'too_old' | 'needs_permission' | 'denied' | 'granted';
  shizukuInstalled: boolean;
  /** The source in use now: root, shizuku or platform. */
  source: 'root' | 'shizuku' | 'platform';
  rootOptIn?: boolean;
}

export interface AndroidAudioOutputStatus {
  devices: AndroidOutputDeviceInfo[];
  /** The attached device the saved choice is (null: the system default is chosen, or the chosen one is not attached). */
  chosenId: number | null;
  /** The device the player is pinned to (the chosen one, attached), or null for the system's choice. */
  pinnedId: number | null;
  /** The device that actually plays: the AudioTrack's routed device, else the system's route for media. */
  routed: AndroidOutputDeviceInfo | null;
  /** `track`: the playing AudioTrack's route; `system`: the system's media route (paused, stopped or no track). */
  routedFrom?: 'track' | 'system';
  /** The open AudioTrack's format, or null when none is open. */
  output: AndroidAudioTrackOutput | null;
  /** 「附近的裝置」 for the Bluetooth codec: held, to ask for, or nothing to read (before Android 13). */
  bluetoothPermission?: 'granted' | 'needed' | 'unavailable';
  /** The codec of each A2DP device the Bluetooth stack reported, by upper-case address. */
  bluetoothCodecs?: Record<string, AndroidBluetoothCodec>;
  /** The Bluetooth codec priority list (ADR 0052): the phone's codecs and what each connected headset supports. */
  bluetoothCodecChoices?: AndroidBluetoothCodecChoices;
  /** The USB exclusive output (ADR 0047). */
  exclusive?: AndroidUsbExclusiveStatus | null;
}

export interface AndroidBluetoothCodecChoices {
  /** The codecs this phone can encode (last known when no headset reported them), in the stack's order. */
  local: Array<{ key: string; name: string }>;
  /** Per upper-case headset address: the codec in use, the keys the headset supports, a recent failure text. */
  devices: Record<string, { active: string | null; supported: string[]; error?: string }>;
}

/** The codec a Bluetooth headset streams with (from the stack's codec broadcast). */
export interface AndroidBluetoothCodec {
  codec: string;
  sampleRate: number | null;
  bitsPerSample: number | null;
  channels: number | null;
  /** LDAC's bitrate for a fixed mode; null for adaptive, default, unread or other codecs. Needs root / Shizuku. */
  ldacKbps: number | null;
  /** LDAC's adaptive-bitrate mode (codecSpecific1 1003). */
  ldacAdaptive: boolean;
  /** LDAC with codecSpecific1 0: no mode is set, the stack's default. Absent in older answers. */
  ldacDefault?: boolean;
}

/** Answer of `floating_lyrics_android('floatingLyricsStatus')`. */
export interface FloatingLyricsAndroidStatus {
  canDrawOverlays: boolean;
  locked: boolean;
  /** Screen width in dp in the current orientation: the width slider's maximum. */
  screenWidthDp?: number;
}

/** A connected monitor for the taskbar-lyrics monitor choice (ADR 0031). */
export interface TaskbarLyricsMonitor {
  id: string;
  /** 1-based, as close to the numbers in Windows Settings → Display as can be read. */
  number: number;
  name: string;
  primary: boolean;
  width: number;
  height: number;
}

/** Now Playing cover size remembered across restarts (shrunk only). */
export interface CoverZoomSettings {
  /** 0.4 to 1; only a shrunk cover is remembered (an enlarged one is stored as 1). */
  scale: number;
}

/** Panel and dialog choices in settings.json (`uiPreferences`); `null`: never chosen (the page uses its defaults). */
export interface UiPreferences {
  spectrogram: { fftSize: number; window: string; colormap: string; channel: { mode: 'mix' | 'separate' | 'channel'; index?: number }; dbFloor: number } | null;
  spectrogramCompare: { mode: string; opacityB: number; difference: boolean; wipe: number } | null;
  coverEdit: { jpegQuality: number; autoResize: boolean; shortEdgePx: number } | null;
  /** 120 to 1200. */
  artistIndexTitleWidthPx: number | null;
  lyricsSettingsTab: 'search' | 'general' | 'taskbar' | 'floating' | null;
  /** The last sub-tab of Settings -> 播放. */
  nowPlayingSettingsTab: 'appearance' | 'shuffle' | 'effects' | 'rgb' | null;
  /** The last sub-tab of Settings -> 輸出. */
  outputSettingsTab: 'sound' | 'rgb' | null;
}

/** Which online lyrics sources a search queries (settings.json `lyricsSearch`). */
export interface LyricsSearchSettings {
  /** Master switch: off means no online source is queried; the per-source values are kept. */
  enabled: boolean;
  netease: boolean;
  qqmusic: boolean;
  hanserLyrics: boolean;
  amllQrc: boolean;
}

/** Which local lyrics sources the automatic search reads (settings.json `lyricsLocalSearch`). */
export interface LyricsLocalSearchSettings {
  /** Whether the automatic search also reads the sidecar lyrics file next to the song; embedded lyrics are always read. */
  sidecar: boolean;
}

/** Shuffle preference and randomness (settings.json `shuffleMode`, ADR 0005). */
export interface ShuffleModeSettings {
  preference: 'less' | 'more' | 'newest' | 'oldest' | 'latest_added' | 'earliest_added' | 'random';
  /** 1 to 100. */
  randomnessPercent: number;
}

/** The page the app was on when it closed, restored at the next start (ADR 0053). */
export interface LastPageSettings {
  view: string;
  playlistId: string | null;
  settingsSection: string | null;
  artistKey: string | null;
  albumKey: string | null;
  nowPlaying: boolean;
}

export interface StartPageRestore {
  lastPage: LastPageSettings;
  /** The program was started to play a file; the remembered page is not restored over that. */
  externalLaunch: boolean;
}

export type ResamplingMode = 'windowsBuiltin' | 'highQuality';
export type CoverCornerStyle = 'rounded' | 'square';
export type TimelineStyle = 'edge';
export type LyricsTextEffect = 'shadow' | 'stroke' | 'none';

export interface LibrarySource {
  id: string;
  /** For a remote folder: the server it is on. */
  remoteAccountId?: string;
  kind: string;
  displayName: string;
  location: string;
  enabled: boolean;
  syncState: string | null;
  lastAttemptUtcMs: number | null;
  lastSuccessUtcMs: number | null;
  errorCount: number;
  lastError: string | null;
}

export interface ExcludedFolder {
  id: string;
  displayName: string;
  location: string;
}

export interface SourceSyncResult {
  sourceId: string;
  displayName: string;
  state: 'complete' | 'incomplete' | 'unavailable' | 'permissionRevoked' | 'unknown';
  observed: number;
  metadataReads: number;
  unchanged: number;
  addedOrUpdated: number;
  removedMappings: number;
  errorCount: number;
  errors: SourceSyncError[];
  errorsTruncated: boolean;
}

export interface SourceSyncError {
  item: string | null;
  message: string;
  /** The file is gone from a reachable volume (ADR 0033). */
  missingFile?: boolean;
  /** Raw item key for `sync_remove_missing_playlist_entry`, missing files only. */
  itemKey?: string | null;
}

export interface LibrarySyncResult {
  sources: SourceSyncResult[];
}

export type LibrarySyncProgressStage = 'enumerating' | 'metadata' | 'persisting' | 'finished';
export type LibrarySyncProgressUnit = 'filesystemEntries' | 'tracks';
export type LibrarySyncProgressOutcome =
  | 'complete'
  | 'incomplete'
  | 'unavailable'
  | 'permissionRevoked'
  | 'cancelled'
  | 'failed';

export interface LibrarySyncProgressEvent {
  runId: string;
  sourceIndex: number;
  sourceCount: number;
  displayName: string;
  sourceId: string;
  stage: LibrarySyncProgressStage;
  processed: number;
  total: number | null;
  unit: LibrarySyncProgressUnit;
  observed: number;
  metadataReads: number;
  unchanged: number;
  errorCount: number;
  outcome: LibrarySyncProgressOutcome | null;
}

export interface LibrarySyncFinishedEvent {
  runId: string;
  sourceCount: number;
  sources: SourceSyncResult[];
  error: string | null;
}

export interface TrackSummary {
  id: string;
  title: string | null;
  artist: string | null;
  album: string | null;
  albumArtist: string | null;
  trackNumber: number | null;
  discNumber: number | null;
  durationMs: number | null;
  codec: string | null;
  bitrateBps: number | null;
  sampleRateHz: number | null;
  /** Normalized YYYY, YYYY-MM, or YYYY-MM-DD when known. */
  releaseDate?: string | null;
  year?: number | null;
  /** Filesystem creation time as UTC Unix milliseconds; display is local YYYY-MM-DD. */
  createdAtUtcMs?: number | null;
  modifiedAtUtcMs?: number | null;
  /** The library source (folder or server) the track comes from; lists of the library only. */
  sourceName?: string | null;
  bitDepth?: number | null;
  /** Cumulative credited listening time in milliseconds. */
  playedMs?: number | null;
  /** File stem used when `title` is missing. Never a directory or URI query. */
  fileName?: string | null;
}

export interface TrackPage {
  items: TrackSummary[];
  offset: number;
  limit: number;
  totalCount: number;
}

export interface TrackPageRequest {
  query: string | null;
  fieldFilter?: TrackFieldFilter | null;
  sort?: LibraryListSort | null;
  offset: number;
  limit: number;
}

export interface AlbumDiscCount {
  discNumber: number;
  count: number;
}

export interface AlbumDetailFacets {
  discCounts: AlbumDiscCount[];
  trackCount: number;
  unknownDiscTrackCount: number;
  quickIndexAscending: QuickIndexSnapshot;
  quickIndexDescending: QuickIndexSnapshot;
}

export interface ArtistNameCount {
  name: string;
  count: number;
}

export interface ArtistIndexEntry {
  key: string;
  names: ArtistNameCount[];
  artistNames: string[];
  displayName: string;
  trackCount: number;
  albumCount: number;
  /** Actual cumulative listening time credited to this artist. */
  playedMs: number;
  /** Sum of the durations of this artist's distinct visible tracks. */
  durationMs: number;
}

export interface AlbumIndexEntry {
  key: string;
  displayName: string;
  aliases: string[];
  trackCount: number;
  durationMs: number;
  playedMs: number;
  unmarked: boolean;
}

export interface IndexSnapshotInfo {
  snapshotId: string;
  quickIndex: QuickIndexSnapshot;
}

export interface QuickIndexSnapshot {
  labels: string[];
  groups: Array<{ label: string; beforeIndex: number }>;
  totalCount: number;
}

export interface IndexPage<T> {
  items: T[];
  offset: number;
  limit: number;
  totalCount: number;
}

export interface AlbumArtworkSelection {
  trackCount: number;
  trackIds: string[];
  representative: boolean;
}

export type ArtistListSortField = 'title' | 'trackCount' | 'albumCount' | 'duration' | 'trackDuration';
export type ArtistListSortDirection = 'asc' | 'desc';
export interface ArtistListSort {
  field: ArtistListSortField;
  direction: ArtistListSortDirection;
}

export type AlbumIndexSortField = 'title' | 'duration' | 'played' | 'trackCount';
export interface AlbumIndexSort {
  field: AlbumIndexSortField;
  direction: ArtistListSortDirection;
}

export type AlbumDetailSortField = 'position' | TrackListColumnId;
/** The album page ordering: `library_get_album_page` arguments, reused by the album queue source. */
export interface AlbumTrackOrder {
  sort: LibraryListSort | null;
  indexSort: LibrarySortDirection | null;
}

export interface AlbumDetailSort {
  field: AlbumDetailSortField;
  direction: LibrarySortDirection;
}

export interface TrackFieldFilter {
  field: 'title' | 'artist' | 'album';
  value: string;
}

export interface PlaylistSummary {
  id: string;
  name: string;
  entryCount: number;
}

export interface PlaylistEntrySummary {
  position: number;
  trackId: string | null;
  title: string | null;
  artist: string | null;
  album: string | null;
  durationMs: number | null;
  hasEnabledMapping: boolean;
  releaseDate?: string | null;
  year?: number | null;
  createdAtUtcMs?: number | null;
  modifiedAtUtcMs?: number | null;
  codec?: string | null;
  sampleRateHz?: number | null;
  bitDepth?: number | null;
  bitrateBps?: number | null;
  playedMs?: number | null;
  /** File stem from the playlist locator when the entry has no title. */
  fileName?: string | null;
  /** The server name (or the local label) of the entry's track; null when unmatched. */
  sourceName?: string | null;
}

export interface PlaylistPage {
  items: PlaylistEntrySummary[];
  offset: number;
  limit: number;
  totalCount: number;
}

export type PlaylistSortField = 'position' | TrackListColumnPreference['id'];
export interface PlaylistListSort {
  field: PlaylistSortField;
  direction: 'asc' | 'desc';
}

export interface PlaybackQueuePageItem {
  traversalPosition: number;
  entryPosition: number;
  sourcePosition: number | null;
  trackId: string;
  track: TrackSummary | null;
  isCurrent: boolean;
}

export interface PlaybackQueuePage {
  revision: number;
  total: number;
  offset: number;
  cursor: number | null;
  currentEntryPosition: number | null;
  items: PlaybackQueuePageItem[];
  /** Grows when the traversal order or the entries change (not when the cursor moves); absent from an older backend. */
  orderGeneration?: number;
}

/** Payload of the `playback-queue-changed` event (the name is `PLAYBACK_QUEUE_CHANGED_EVENT`). */
export interface PlaybackQueueChangedPayload {
  orderGeneration: number;
  total: number;
}

export interface PlaylistImportResult {
  playlist: PlaylistSummary;
  matchedEntries: number;
}

export interface PlaylistExportResult {
  playlistName: string;
  entryCount: number;
}

export interface FavoritePlaylist {
  sourceId: string;
  displayName: string;
  selected: boolean;
  isMyLove: boolean;
  writable: boolean;
  /** Why a playlist on a remote server cannot take this song: `notOnServer` or `noAccount`. */
  reason?: 'notOnServer' | 'noAccount';
}

export interface FavoritePlaylists {
  playlists: FavoritePlaylist[];
  myLoveSetupRequired: boolean;
}

export type RepeatMode = 'off' | 'one' | 'all';

export type PlaybackQueueSource =
  // queryAlternates: only in queue sources saved before ADR 0030; the backend now derives 繁簡 terms itself.
  | { kind: 'library'; query: string | null; queryAlternates?: string[]; fieldFilter?: TrackFieldFilter | null; sort?: LibraryListSort | null }
  /** Playlist page: `sort` is the page's own sort, so the queue follows the order the page shows. */
  | { kind: 'playlist'; playlistId: string; entryPosition: number; sort: PlaylistListSort }
  /** Artist detail page: the same arguments as `library_get_artist_page`, so the queue holds exactly its rows. */
  | { kind: 'artist'; artistNames: string[]; query: string | null; sort: LibraryListSort | null }
  /** Album detail page: the same arguments as `library_get_album_page`, so the queue follows the page order. */
  | { kind: 'album'; albumNames: string[]; sort: LibraryListSort | null; indexSort: LibrarySortDirection | null }
  | { kind: 'queue'; traversalPosition: number };
export type PlaybackState =
  | 'initializing'
  | 'empty'
  | 'loading'
  | 'ready'
  | 'playing'
  /** Android: told to play but still buffering (right after a seek); counts as playing for the controls. */
  | 'buffering'
  | 'paused'
  | 'stopped'
  | 'ended'
  | 'error';

/** Sleep timer owned by the Rust core; `endsAtMs` is a Unix epoch millisecond deadline. */
export interface SleepTimerSnapshot {
  endsAtMs: number | null;
}

export interface PlaybackSnapshot {
  currentTrack: TrackSummary | null;
  state: PlaybackState;
  isPlaying: boolean;
  positionMs: number;
  durationMs: number | null;
  volume: number;
  lastError: string | null;
  repeatMode: RepeatMode;
  shuffle: boolean;
  queueSort?: LibraryListSort | null;
  canNext: boolean;
  canPrevious: boolean;
  /** Windows only: the output's sample-rate path. */
  outputFormat?: PlaybackOutputFormat | null;
  /** The newest start of a track that could not happen; `sequence` grows with each one (ADR 0036). */
  startFailure?: { kind: 'unreachable' | 'unplayable'; sequence: number } | null;
  /** The queue's order generation (0 without a queue): a change means the list of the queue page is out of date. */
  queueOrderGeneration?: number;
}

export interface PlaybackOutputFormat {
  mode: ResamplingMode;
  sourceRateHz: number | null;
  outputRateHz: number;
  deviceRateHz: number;
  conversion: 'none' | 'highQuality' | 'windows' | 'basic';
  fallbackReason: string | null;
  dseeHx: 'off' | 'active' | 'bypassed' | 'unavailable';
  dseeNotice: string | null;
  dseeOutputRateHz: number | null;
  /** Set while the output is WASAPI exclusive mode. */
  exclusive?: ExclusiveOutput | null;
  /** Exclusive mode is on but could not play this track; it plays in shared mode, and this says why. */
  exclusiveFallback?: string | null;
}

/** The exclusive-mode stream as opened for the current track. */
export interface ExclusiveOutput {
  bits: number;
  channels: number;
  sourceChannels: number;
  bitPerfect: boolean;
  volumeApplied: boolean;
  underruns: number;
  /** The 1-bit rate of the DSD file when the stream carries it as DoP. */
  dopDsdRateHz?: number | null;
  /** DoP is on but this track plays as converted PCM, and why. */
  dopFallback?: string | null;
  /** Timing diagnostics (not shown in any UI); 0 = not measured yet. Periods are in 100 ns units. */
  bufferFrames?: number;
  periodHns?: number;
  defaultPeriodHns?: number;
  minPeriodHns?: number;
  eventIntervalMsAvg?: number;
  eventIntervalMsMin?: number;
  eventIntervalMsMax?: number;
  writtenFramesPerSecond?: number;
  eventsBufferFree?: number;
  eventsBufferPartial?: number;
  /** Times the stream was reopened at the current position because the device consumed frames far too slowly. */
  slowdownRestarts?: number;
}

export interface LyricLine {
  startMs: number | null;
  text: string;
  translation: string | null;
  romanization: string | null;
  /** `text` in Taiwan Traditional glyphs, only when that differs (ADR 0030). */
  textTraditional?: string;
  /** `translation` in Taiwan Traditional glyphs, only when that differs. */
  translationTraditional?: string;
  /** The end of the line when its source gives one (SRT, ASS, yrc, QRC, enhanced LRC closing stamp). */
  endMs?: number;
  /** Word timing (ADR 0041): start, end (ms) and text; `text` is the texts joined. Absent for line-level lyrics. */
  words?: LyricWord[];
  /** Each word's Traditional text, cut at the same places, only when it differs. */
  wordsTraditional?: string[];
  /** Word timing of the romanization row; absent when it is line-level. Translations never have words. */
  romanizationWords?: LyricWord[];
}

export interface LyricWord {
  s: number;
  e: number;
  t: string;
}

export type LyricsSource = 'local' | 'embedded' | 'netease' | 'qqmusic' | 'hanserlyrics' | 'manual';

export interface TrackLyrics {
  trackId: string;
  source: LyricsSource;
  /** The provider's own display name (hanser-lyrics manifest `name`), shown verbatim when present. */
  providerName?: string;
  title: string;
  artist: string | null;
  album: string | null;
  durationMs: number | null;
  offsetMs: number;
  synced: boolean;
  lines: LyricLine[];
}

export type LyricsProvider = 'netease' | 'qqmusic' | 'hanserlyrics' | 'local' | 'embedded';
export type LyricsConfidence = 'high' | 'medium' | 'low';

export interface LyricsCandidate {
  id: string;
  provider: LyricsProvider;
  /** See `TrackLyrics.providerName`. */
  providerName?: string;
  title: string;
  artist: string;
  album: string | null;
  durationMs: number | null;
  score: number;
  confidence: LyricsConfidence;
  reasons: string[];
  previewLines: string[];
  hasSyncedLyrics: boolean;
  hasWordSyncedLyrics: boolean;
  hasTranslation: boolean;
  hasRomanization: boolean;
}

export type LyricsResultStatus = 'ready' | 'empty' | 'cleared' | 'candidates' | 'error';

export type ShortcutAction = 'fullscreen' | 'playPause' | 'seekBack' | 'seekForward' | 'previous' | 'next';
export type ShortcutDevice = 'keyboard' | 'mouse' | 'gamepad';
export interface ShortcutBinding {
  device: ShortcutDevice;
  code: string;
}
export type ShortcutSettings = Record<ShortcutAction, ShortcutBinding[]>;

export interface LyricsTrackResult {
  lyrics: TrackLyrics | null;
  candidates: LyricsCandidate[];
  status: LyricsResultStatus;
  error: string | null;
  hasMore?: boolean;
}

export interface LyricsPreferences {
  showTranslation: boolean;
  showRomanization: boolean;
  /** Opacity of the current line (1 to 100). */
  mainOpacityPercent: number;
  /** Opacity of the other lines (10 to 100, may exceed the main). */
  secondaryOpacityPercent: number;
  primaryFontSizePx: number;
  /** Translation and romanization size, percent of primaryFontSizePx (1–100). */
  auxiliaryScalePercent: number;
  /** Weight of the original text (100 to 1000); translation and romanization are 50 lighter. */
  fontWeight: number;
  /** Font family of the playing page's lyrics (ADR 0042); null: the default font. */
  fontFamily: string | null;
  lineGapPx: number;
  textEffect: LyricsTextEffect;
  simplifiedToTraditional: boolean;
}

export interface NowPlayingAppearancePreferences {
  backgroundBlurPx: number;
  /** Cover backdrop image opacity percent (0–100); UI label is 封面背景透明度. */
  backgroundOpacityPercent: number;
  coverCornerStyle: CoverCornerStyle;
  timelineStyle: TimelineStyle;
}

/** Now-playing "flowing light ribbons" effect over the whole window (settings.json; defaults in `now-playing-visualizer.js` equal the Rust ones). */
export interface VisualizerSettings {
  enabled: boolean;
  style: 'ribbons' | 'particles' | 'ring' | 'milkdrop' | 'waveform';
  /** Every style keeps its own values (ADR 0056); a style stores only the settings it uses. */
  ribbons: VisualizerRibbonsSettings;
  particles: VisualizerParticlesSettings;
  ring: VisualizerRingSettings;
  milkdrop: VisualizerMilkdropSettings;
  waveform: VisualizerWaveformSettings;
}
/** Waveform (ADR 0059): one lane draws the left/right mix, two lanes draw the left and the right channel. */
export interface VisualizerWaveformSettings extends VisualizerRibbonsSettings {
  /** 1..100, the height of the curve at a full-scale band as a share of the window height. */
  heightPercent: number;
  /** 1 = one lane (the mix, at `positionPercent`); 2 = the left channel above, the right channel below (`gapPercent` apart). */
  laneCount: 1 | 2;
  /** true = filled areas, dense at the far boundary of the fill and fading toward the line (the only fill look; a stored `fillStyle` from an older file is dropped); false = thin lines (all lanes). The fill always lies on the side opposite the peaks. */
  fill: boolean;
  /** One lane: where its peaks point (`up`; vertical: right) or `down` (vertical: left); the fill lies on the other side. */
  singleDirection: 'up' | 'down';
  /** Two lanes: peaks away from the centre (`outward`, fill between the lines) or toward it (`inward`, fill from each window edge to its line). */
  pairDirection: 'outward' | 'inward';
  /** 0..100, the one-lane centre: the lane rests on it (share of the window height; 0 = the waveform's base, the side opposite its peaks: up 0 = bottom edge, down 0 = top edge; vertical: bottom / top become left / right). */
  positionPercent: number;
  /** 0..100, the two-lane centre, kept apart from `positionPercent`: the lanes rest at centre ∓ gap / 2 (0 = the bottom edge, vertical: the left edge; two inward lanes ignore it). */
  pairPositionPercent: number;
  /** 0..100, the distance between the two lanes' rest lines (share of the window height); used only with two lanes. */
  gapPercent: number;
  /** Show the frequency labels (Hz, on the band scale of the drawing) along the bottom of the window (vertical: the left edge). */
  frequencyScale: boolean;
  /** `horizontal`: bands from left to right, peaks up; `vertical`: bands from top to bottom, peaks right (the horizontal picture turned 90° clockwise). */
  orientation: 'horizontal' | 'vertical';
  /** The low bands at the right (vertical: the bottom) instead of the left (the top). */
  flip: boolean;
  /** What is drawn through the 48 bands: the smooth curve or 48 steps without gaps. */
  shape: 'curve' | 'steps';
  /** 0..200, the strength of the glow around the thin line (100 = the original glow); used only without a fill. */
  glowPercent: number;
}
/** Community MilkDrop presets drawn by Butterchurn (ADR 0058); it uses only these settings. */
export interface VisualizerMilkdropSettings {
  /** 1..100, 100 = fully opaque. */
  opacityPercent: number;
  /** `cycle` through the installed presets, or hold `fixedPreset`. */
  presetMode: 'cycle' | 'fixed';
  /** The preset held in `fixed` mode (null = none chosen). */
  fixedPreset: string | null;
  /** 5..600, seconds each preset stays in `cycle` mode. */
  cycleSeconds: number;
  /** 0..10, seconds of the blend between two presets. */
  blendSeconds: number;
}
export interface MilkdropOnlinePreset {
  name: string;
}
export interface MilkdropInstalledPreset {
  name: string;
  sizeBytes: number;
}
export interface VisualizerRibbonsSettings {
  /** 10..200 (100 = the approved previews). */
  speedPercent: number;
  /** 1..100, 100 = fully opaque. */
  opacityPercent: number;
  /** 0..100, how slowly the levels fall back (0 = follow the sound at once). */
  smoothingPercent: number;
}
export interface VisualizerParticlesSettings extends VisualizerRibbonsSettings {
  /** Away from / toward the cover centre, or all along `angleDeg`. */
  spreadMode: 'outward' | 'inward' | 'linear';
  /** 0..360, counter-clockwise from the right (90 = up); used by `linear`. */
  angleDeg: number;
}
/** No style has a sound sensitivity (removed, the owner's decision): every effect reacts at 100 %, so the ring stores the same values as the ribbons. */
export type VisualizerRingSettings = VisualizerRibbonsSettings;

/** `visualizer-bands` event: 48 band levels 0..255, about 60 per second while active; nothing during silence. */
export const VISUALIZER_BANDS_EVENT = 'visualizer-bands';
export interface VisualizerBandsEvent {
  bands: number[];
  /** Upper edge of the highest band in Hz: min(20 kHz, half the analysed sample rate) (Rust `BandAnalyzer::high_hz`). */
  highHz: number;
}

/** OpenRGB music lighting (settings.json `openrgb`, ADR 0061 and 0066; defaults in `openrgb-settings.js` equal the Rust ones). */
/** Every stored value; the settings page offers only performance and spectrum (`OPENRGB_SHOWN_EFFECT_KINDS`). */
export type OpenRgbEffectKind = 'performance' | 'flow' | 'pulse' | 'comet' | 'spectrum';
/** A stored `accent` (removed) or `gradient` reads as `palette`. */
export type OpenRgbColorMode = 'palette' | 'rainbow';
export interface OpenRgbEffectSettings {
  /** Which effect is drawn (ADR 0066 D1). */
  kind: OpenRgbEffectKind;
  /** palette: the accent the page uses and its secondary colour; rainbow: a hue that drifts with time. */
  colorMode: OpenRgbColorMode;
  /** 0..100: how strongly beats show on top of the floor glow. */
  rhythmPercent: number;
  /** 0..100: how fast colour moves. */
  flowSpeedPercent: number;
  /** 1..100: brightness cap. */
  brightnessPercent: number;
  /** 0..100: the page effect's follower with this value. */
  smoothingPercent: number;
  /** 0..100: accent glow kept while quiet. */
  floorPercent: number;
  /** 表演 › 聲部: the drum highlights (on by default). */
  performanceDrums: boolean;
  /** 表演 › 聲部: the voice glow (on by default). */
  performanceVoice: boolean;
  /** 表演 › 聲部: the high shimmer, twinkles and sparkles (on by default). */
  performanceShimmer: boolean;
}
/** A device's choices, keyed by name and location; a device that is not listed is checked and not reversed. */
export interface OpenRgbDeviceChoice {
  name: string;
  location: string;
  enabled: boolean;
  /** Moving effects run from the last LED to the first. */
  reversed: boolean;
}
export interface OpenRgbSettings {
  enabled: boolean;
  host: string;
  port: number;
  devices: OpenRgbDeviceChoice[];
  effect: OpenRgbEffectSettings;
}
export interface OpenRgbZoneStatus {
  name: string;
  /** How the lighting draws it. */
  kind: 'single' | 'linear' | 'matrix';
  ledCount: number;
  width: number | null;
  height: number | null;
}
export interface OpenRgbDeviceStatus {
  name: string;
  location: string;
  ledCount: number;
  zones: OpenRgbZoneStatus[];
  /** Checked in the settings. */
  selected: boolean;
  /** The lighting drives it now. */
  active: boolean;
}
export interface OpenRgbStatus {
  state: 'disabled' | 'connecting' | 'connected' | 'disconnected';
  host: string;
  port: number;
  protocolVersion: number | null;
  /** Why the last connection failed or ended; null while connected. */
  error: string | null;
  /** Drawing now (connected, playing, at least one device lit). */
  lightsActive: boolean;
  devices: OpenRgbDeviceStatus[];
  /** The colours the lighting draws with now; null while not connected. Sent again whenever either colour changes. */
  palette: OpenRgbPalette | null;
}
/** `#RRGGBB`: the accent in use and its secondary colour. */
export interface OpenRgbPalette {
  primary: string;
  secondary: string;
}
/** One tunable of the live tuning entry (ADR 0066 D6; no interface shows it, memory only, defaults again after a restart). */
export interface OpenRgbTuningField {
  /** effect: Rust `EffectTuning`; onset: Rust `OnsetParams`; melody: Rust `MelodyParams` (the voice estimator);
   * accent: the secondary colour's minimum hue distance. */
  group: 'effect' | 'onset' | 'melody' | 'accent';
  /** The full name: `effect.<field>`, `onset.<field>`, `melody.<field>` or `accent.secondaryMinHueDistanceDeg`. */
  name: string;
  value: number;
  default: number;
}
export interface OpenRgbTuningListing {
  fields: OpenRgbTuningField[];
}
/** A device the lighting sent a frame to since the app started. */
export interface OpenRgbDebugDevice {
  name: string;
  location: string;
  leds: number;
  /** The setting in use when its last frame was drawn. */
  reversed: boolean;
  /** The lighting drives it now. */
  active: boolean;
  /** `UpdateLEDs` packets written to it since the app started. */
  framesSent: number;
  /** How long writing the last one took; null before the first. */
  lastSendMs: number | null;
  /** How long ago the last one was written; null before the first. */
  sinceLastSendMs: number | null;
}
/** What the lighting does right now, for checking it without seeing the lights (ADR 0066 D6/D7). */
export interface OpenRgbDebugStatus {
  connected: boolean;
  playing: boolean;
  lightsActive: boolean;
  /** The effect and the colour mode the lighting thread draws with. */
  effectKind: OpenRgbEffectKind;
  colorMode: OpenRgbColorMode;
  devices: OpenRgbDebugDevice[];
  /** Frames drawn per second in the last full second; 0 when nothing was drawn for two seconds. */
  framesPerSecond: number;
  /** Beat events per group the effects got in the last ten seconds. */
  beatCounts: { low: number; mid: number; high: number };
  /** Drum hits (kick = low onset, snare = broadband burst) the effects got in the last ten seconds. */
  drumCounts: { kick: number; snare: number };
  /** The effects' smoothed loudness 0..1. */
  loudness: number;
  /** Light waves, comets and sparkle bursts alive now. */
  liveEvents: number;
  /** The voice the 表演 effect follows. */
  voice: {
    /** Smoothed singing level 0..1. */
    level: number;
    /** Smoothed place 0..1 of the voice glow. */
    position: number;
    /** The estimate's confidence 0..1: how far the pitch stands out against `usualStandOut`. */
    confidence: number;
    /** The estimate's pitch of its last frame, unsmoothed (0 before the first one). */
    pitchHz: number;
    /** The estimate's level 0..1. */
    rawLevel: number;
    /** The estimate's pitch height 0..1. */
    rawPosition: number;
    /** The pitch at `rawPosition` 0: the fixed low end, or that of the singer's recent range (`melody.position_adaptive`). */
    rangeLowHz: number;
    /** The pitch at `rawPosition` 1 (see `rangeLowHz`). */
    rangeHighHz: number;
    /** How far a picked pitch usually stands out in this song (`melody.confidence_usual_start` at first; 0 before the first frame). */
    usualStandOut: number;
  };
  palette: OpenRgbPalette;
}
/** `openrgb-status` event: the new {@link OpenRgbStatus} whenever it changes. */
export const OPENRGB_STATUS_EVENT = 'openrgb-status';

interface IpcContract {
  library_get_quick_index_for_tracks: {
    args: { query: string | null; fieldFilter: TrackFieldFilter | null; sort: LibraryListSort };
    result: { labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number };
  };
  library_get_quick_index_for_artists: {
    args: { artistNames: string[]; sort: LibraryListSort };
    result: { labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number };
  };
  library_get_quick_index_for_album_tracks: {
    args: { albumNames: string[]; sort: LibraryListSort };
    result: { labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number };
  };
  playlist_get_quick_index_groupings: {
    args: { playlistId: string; sort: PlaylistListSort };
    result: { labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number };
  };
  playback_get_queue_quick_index_groupings: {
    args: { field: 'title' | 'artist' | 'album' };
    result: { labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number };
  };
  about_get_info: { args: Record<string, never>; result: AboutInfo };
  windows_register_audio_associations: { args: Record<string, never>; result: void };
  windows_open_default_apps_settings: { args: Record<string, never>; result: void };
  app_open_external_url: { args: { url: string }; result: void };
  update_get_state: { args: Record<string, never>; result: UpdateState };
  update_check: { args: { manual?: boolean }; result: UpdateState };
  update_ignore: { args: Record<string, never>; result: UpdateState };
  album_artwork_cache_stats: { args: Record<string, never>; result: RemoteCacheView };
  album_artwork_cache_set_limit: { args: { limitMb: number }; result: RemoteCacheView };
  album_artwork_cache_clear: { args: Record<string, never>; result: RemoteCacheView };
  backup_export: { args: { selection: BackupExportSelection }; result: BackupExportResult | null };
  backup_import: { args: Record<string, never>; result: BackupImportResult | null };
  backup_pending: { args: Record<string, never>; result: string[] };
  update_download: { args: { mode: UpdateInstallMode }; result: UpdateState };
  settings_get_recovery_warning: {
    args: Record<string, never>;
    result: string | null;
  };
  settings_source_registry_authoritative: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_confirm_source_registry: {
    args: Record<string, never>;
    result: boolean;
  };
  theme_get_preferences: {
    args: Record<string, never>;
    result: ThemePreferences;
  };
  theme_set_preferences: {
    args: { preferences: ThemePreferences };
    result: ThemePreferences;
  };
  appearance_pick_main_background: {
    args: Record<string, never>;
    result: boolean | null;
  };
  appearance_pick_slideshow_folder: {
    args: Record<string, never>;
    result: boolean | null;
  };
  appearance_clear_main_background: {
    args: Record<string, never>;
    result: void;
  };
  appearance_get_main_background: {
    args: Record<string, never>;
    result: ArrayBuffer;
  };
  appearance_next_slideshow_background: {
    args: Record<string, never>;
    result: ArrayBuffer;
  };
  android_all_files_access_status: {
    args: Record<string, never>;
    result: AndroidAllFilesAccessStatus | null;
  };
  android_request_all_files_access: {
    args: Record<string, never>;
    result: void;
  };
  android_system_wallpaper_reason: {
    args: Record<string, never>;
    result: string | null;
  };
  android_request_media_images_permission: {
    args: Record<string, never>;
    result: AndroidMediaImagesPermission | null;
  };
  android_media_images_permission_status: {
    args: Record<string, never>;
    result: AndroidMediaImagesPermission | null;
  };
  remote_accounts_list: {
    args: Record<string, never>;
    result: RemoteAccountView[];
  };
  remote_account_save: {
    args: { input: RemoteAccountInput };
    result: RemoteAccountView;
  };
  remote_account_delete: {
    args: { id: string };
    result: boolean;
  };
  remote_account_test: {
    args: { input: RemoteAccountInput };
    result: RemoteTestView;
  };
  remote_certificate_probe: {
    args: { host: string; port: number | null };
    result: string;
  };
  remote_smb_shares: {
    args: { input: RemoteAccountInput };
    result: string[];
  };
  remote_browse_draft: {
    args: { input: RemoteAccountInput; path: string };
    result: RemoteFolderView[];
  };
  remote_excluded_list: {
    args: Record<string, never>;
    result: RemoteExcludedView[];
  };
  remote_excluded_add: {
    args: { accountId: string; path: string };
    result: RemoteExcludedView[];
  };
  remote_excluded_remove: {
    args: { id: string };
    result: RemoteExcludedView[];
  };
  remote_cache_get: {
    args: Record<string, never>;
    result: RemoteCacheView;
  };
  remote_cache_set_limit: {
    args: { limitMb: number };
    result: RemoteCacheView;
  };
  remote_cache_clear: {
    args: Record<string, never>;
    result: RemoteCacheView;
  };
  remote_browse: {
    args: { accountId: string; path: string };
    result: RemoteFolderView[];
  };
  remote_browse_playlists: {
    args: { accountId: string; path: string };
    result: RemotePlaylistBrowseView;
  };
  remote_playlist_add: {
    args: { accountId: string; path: string };
    result: LibrarySource;
  };
  remote_source_add: {
    args: { accountId: string; path: string; displayName: string | null };
    result: LibrarySource;
  };
  backup_remote_pending: {
    args: Record<string, never>;
    result: boolean;
  };
  backup_remote_accounts_import: {
    args: { passphrase: string };
    result: RemoteAccountsImportResult;
  };
  backup_remote_accounts_discard: {
    args: Record<string, never>;
    result: void;
  };
  android_list_directories: {
    args: { path: string | null };
    result: DirectoryListing;
  };
  android_folder_picker_result: {
    args: { requestId: number; path: string | null };
    result: boolean;
  };
  /** The automatic accent of the image a slot last handed the page (ADR 0057). */
  appearance_image_accent: {
    args: { slot: 'cover' | 'mainBackground'; tag: string };
    result: string | null;
  };
  appearance_set_android_wallpaper_backdrop: {
    args: { enabled: boolean; blurPx: number };
    result: AndroidWallpaperBackdropStatus | null;
  };
  settings_get_track_list_columns: {
    args: Record<string, never>;
    result: TrackListColumnSettings;
  };
  settings_set_track_list_columns: {
    args: { preferences: TrackListColumnSettings };
    result: TrackListColumnSettings;
  };
  settings_get_artist_list_sort: {
    args: Record<string, never>;
    result: ArtistListSort;
  };
  settings_set_artist_list_sort: {
    args: { preference: ArtistListSort };
    result: ArtistListSort;
  };
  settings_get_album_index_sort: {
    args: Record<string, never>;
    result: AlbumIndexSort;
  };
  settings_set_album_index_sort: {
    args: { preference: AlbumIndexSort };
    result: AlbumIndexSort;
  };
  settings_get_album_detail_sort: {
    args: Record<string, never>;
    result: AlbumDetailSort;
  };
  settings_set_album_detail_sort: {
    args: { preference: AlbumDetailSort };
    result: AlbumDetailSort;
  };
  settings_get_now_playing_layout: {
    args: Record<string, never>;
    result: NowPlayingLayout;
  };
  settings_set_now_playing_layout: {
    args: { layout: NowPlayingLayout };
    result: NowPlayingLayout;
  };
  settings_get_dsee_hx: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_dsee_hx: {
    args: { enabled: boolean };
    result: boolean;
  };
  settings_get_language: {
    args: Record<string, never>;
    result: LanguageChoice;
  };
  settings_get_interface_font: {
    args: Record<string, never>;
    result: string | null;
  };
  settings_set_interface_font: {
    args: { family: string | null };
    result: string | null;
  };
  fonts_list: {
    args: Record<string, never>;
    result: FontList;
  };
  fonts_resolve: {
    args: { family: string };
    result: FontFamilyEntry | null;
  };
  settings_set_language: {
    args: { language: LanguageChoice };
    result: LanguageChoice;
  };
  settings_get_taskbar_lyrics: {
    args: Record<string, never>;
    result: TaskbarLyricsSettings;
  };
  settings_set_taskbar_lyrics: {
    args: { settings: TaskbarLyricsSettings };
    result: TaskbarLyricsSettings;
  };
  settings_get_floating_lyrics: {
    args: Record<string, never>;
    result: FloatingLyricsSettings;
  };
  settings_set_floating_lyrics: {
    args: { settings: FloatingLyricsSettings };
    result: FloatingLyricsSettings;
  };
  floating_lyrics_set_locked: {
    args: { locked: boolean };
    result: FloatingLyricsSettings;
  };
  floating_lyrics_reset_position: {
    args: Record<string, never>;
    result: FloatingLyricsSettings;
  };
  floating_lyrics_centre_axis: {
    args: { horizontal: boolean };
    result: null;
  };
  floating_lyrics_screen_width: {
    args: Record<string, never>;
    result: number | null;
  };
  floating_lyrics_nudge: {
    args: { dx: number; dy: number };
    result: null;
  };
  floating_lyrics_fit: {
    args: { hasTranslation: boolean };
    result: null;
  };
  floating_lyrics_android: {
    args: { command: 'floatingLyricsUpdate' | 'floatingLyricsStatus' | 'openOverlayPermissionSettings'; payload?: unknown };
    result: unknown;
  };
  taskbar_lyrics_theme: {
    args: Record<string, never>;
    result: boolean;
  };
  taskbar_lyrics_monitors: {
    args: Record<string, never>;
    result: TaskbarLyricsMonitor[];
  };
  audio_list_output_devices: {
    args: Record<string, never>;
    result: AudioOutputDevice[];
  };
  audio_output_device_status: {
    args: Record<string, never>;
    result: AudioOutputDeviceStatus[];
  };
  settings_get_android_output_device: {
    args: Record<string, never>;
    result: AndroidOutputDevice | null;
  };
  settings_set_android_output_device: {
    args: { device: AndroidOutputDevice | null };
    result: AndroidOutputDevice | null;
  };
  android_audio_output_status: {
    args: Record<string, never>;
    result: AndroidAudioOutputStatus | null;
  };
  android_request_bluetooth_connect: {
    args: Record<string, never>;
    result: { granted: boolean; openedSettings: boolean } | null;
  };
  android_mixer_rate_source_status: {
    args: Record<string, never>;
    result: AndroidMixerRateSourceStatus | null;
  };
  android_mixer_rate_source_action: {
    args: { action: 'checkRoot' | 'requestShizuku' | 'openShizuku' | 'recheck' };
    result: AndroidMixerRateSourceStatus | null;
  };
  settings_get_android_usb_exclusive: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_android_usb_exclusive: {
    args: { enabled: boolean };
    result: boolean;
  };
  settings_get_android_bluetooth_rate_follow: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_android_bluetooth_rate_follow: {
    args: { enabled: boolean };
    result: boolean;
  };
  settings_get_android_bluetooth_codec_custom: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_android_bluetooth_codec_custom: {
    args: { enabled: boolean };
    result: boolean;
  };
  settings_get_android_bluetooth_codec_order: {
    args: Record<string, never>;
    result: string[];
  };
  settings_set_android_bluetooth_codec_order: {
    args: { order: string[] };
    result: string[];
  };
  android_request_usb_exclusive_permission: {
    args: { productName: string | null };
    result: { granted: boolean; found: boolean } | null;
  };
  settings_get_shuffle_mode: {
    args: Record<string, never>;
    result: ShuffleModeSettings;
  };
  /** Saved (the percent is clamped) and applied the next time a shuffle traversal is generated. */
  settings_set_shuffle_mode: {
    args: { mode: ShuffleModeSettings };
    result: ShuffleModeSettings;
  };
  settings_get_output_volume_sync: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_output_volume_sync: {
    args: { enabled: boolean };
    result: boolean;
  };
  settings_get_lyrics_search: {
    args: Record<string, never>;
    result: LyricsSearchSettings;
  };
  settings_set_lyrics_search: {
    args: { settings: LyricsSearchSettings };
    result: LyricsSearchSettings;
  };
  settings_get_lyrics_local_search: {
    args: Record<string, never>;
    result: LyricsLocalSearchSettings;
  };
  settings_set_lyrics_local_search: {
    args: { settings: LyricsLocalSearchSettings };
    result: LyricsLocalSearchSettings;
  };
  audio_get_device_volumes: {
    args: Record<string, never>;
    result: AudioDeviceVolume[];
  };
  audio_set_device_volume: {
    args: { id: string; volumePercent: number };
    result: void;
  };
  settings_get_output_exclusive: {
    args: Record<string, never>;
    result: boolean;
  };
  settings_set_output_exclusive: {
    args: { exclusive: boolean };
    result: boolean;
  };
  settings_get_output_presets: {
    args: Record<string, never>;
    result: (OutputDeviceEntry[] | null)[];
  };
  settings_save_output_preset: {
    args: { slot: number };
    result: (OutputDeviceEntry[] | null)[];
  };
  settings_clear_output_preset: {
    args: { slot: number };
    result: (OutputDeviceEntry[] | null)[];
  };
  settings_apply_output_preset: {
    args: { slot: number };
    result: OutputDeviceEntry[];
  };
  settings_get_output_devices: {
    args: Record<string, never>;
    result: OutputDeviceEntry[];
  };
  settings_set_output_devices: {
    args: { devices: OutputDeviceEntry[] };
    result: OutputDeviceEntry[];
  };
  settings_get_dsd: {
    args: Record<string, never>;
    result: DsdPlaybackSettings;
  };
  settings_set_dsd: {
    args: { gainDb: number; outputRateHz: number; dop?: boolean; nativePassthrough?: boolean; noNativeDsd256?: boolean; nativeByteOrder?: 'a' | 'b' };
    result: DsdPlaybackSettings;
  };
  settings_get_cover_zoom: {
    args: Record<string, never>;
    result: CoverZoomSettings;
  };
  settings_set_cover_zoom: {
    args: { scale: number };
    result: CoverZoomSettings;
  };
  settings_get_ui_preferences: {
    args: Record<string, never>;
    result: UiPreferences;
  };
  /** Only the keys of `patch` change (`null` forgets one); values are normalized by the backend. */
  settings_set_ui_preferences: {
    args: { patch: Partial<UiPreferences> };
    result: UiPreferences;
  };
  settings_get_last_page: {
    args: Record<string, never>;
    result: StartPageRestore;
  };
  /** Android 「開啟方式」 (ADR 0054): take the file another app opened and play it; false when none waits. */
  android_external_open: {
    args: Record<string, never>;
    result: boolean;
  };
  /** One diagnostic line into stderr (Android logcat shows Rust output, not the WebView console). */
  debug_log_line: {
    args: { line: string };
    result: void;
  };
  settings_set_last_page: {
    args: { page: LastPageSettings };
    result: void;
  };
  settings_get_shortcuts: {
    args: Record<string, never>;
    result: ShortcutSettings;
  };
  settings_set_shortcuts: {
    args: { shortcuts: ShortcutSettings };
    result: ShortcutSettings;
  };
  settings_get_lyrics_preferences: {
    args: Record<string, never>;
    result: LyricsPreferences;
  };
  settings_set_lyrics_preferences: {
    args: { preferences: LyricsPreferences };
    result: LyricsPreferences;
  };
  get_visualizer_settings: {
    args: Record<string, never>;
    result: VisualizerSettings;
  };
  set_visualizer_settings: {
    args: { settings: VisualizerSettings };
    result: VisualizerSettings;
  };
  /** One waveform frame, 3072 bytes: 0..1024 mixed, 1024..2048 left, 2048..3072 right (128 = zero, at 44.1 kHz-equivalent); 128s when nothing is available. */
  visualizer_waveform: {
    args: Record<string, never>;
    result: ArrayBuffer;
  };
  openrgb_get_settings: {
    args: Record<string, never>;
    result: OpenRgbSettings;
  };
  openrgb_set_settings: {
    args: { settings: OpenRgbSettings };
    result: OpenRgbSettings;
  };
  openrgb_get_status: {
    args: Record<string, never>;
    result: OpenRgbStatus;
  };
  openrgb_reconnect: {
    args: Record<string, never>;
    result: null;
  };
  openrgb_debug_status: {
    args: Record<string, never>;
    result: OpenRgbDebugStatus;
  };
  openrgb_tuning_get: {
    args: Record<string, never>;
    result: OpenRgbTuningListing;
  };
  /** Rejects (changing nothing) when a name is unknown or a value is not a usable finite number. */
  openrgb_tuning_set: {
    args: { values: Record<string, number> };
    result: OpenRgbTuningListing;
  };
  openrgb_tuning_reset: {
    args: Record<string, never>;
    result: OpenRgbTuningListing;
  };
  milkdrop_online_list: {
    args: Record<string, never>;
    result: MilkdropOnlinePreset[];
  };
  milkdrop_online_fetch: {
    args: { name: string };
    result: string;
  };
  milkdrop_installed: {
    args: Record<string, never>;
    result: MilkdropInstalledPreset[];
  };
  milkdrop_install: {
    args: { name: string; json: string };
    result: void;
  };
  milkdrop_remove: {
    args: { name: string };
    result: void;
  };
  milkdrop_read: {
    args: { name: string };
    result: string;
  };
  /** The now-playing effect is drawing (true) or not (false); Rust only analyses and emits `visualizer-bands` while true. */
  set_visualizer_active: {
    args: { active: boolean };
    result: void;
  };
  settings_get_now_playing_appearance_preferences: {
    args: Record<string, never>;
    result: NowPlayingAppearancePreferences;
  };
  settings_set_now_playing_appearance_preferences: {
    args: { preferences: NowPlayingAppearancePreferences };
    result: NowPlayingAppearancePreferences;
  };
  get_runtime_capabilities: {
    args: Record<string, never>;
    result: RuntimeCapabilities;
  };
  /** Where the track is in the library list as pages see it (0-based), or null when the list does not contain it. */
  library_get_track_position: {
    args: {
      query: string | null;
      fieldFilter: TrackFieldFilter | null;
      sort: LibraryListSort;
      trackId: string;
    };
    result: number | null;
  };
  library_get_page: {
    args: TrackPageRequest;
    result: TrackPage;
  };
  library_create_artist_index_snapshot: {
    args: { sortField: string; direction: 'asc' | 'desc'; groupingEnabled: boolean };
    result: IndexSnapshotInfo;
  };
  library_get_artist_index_snapshot_page: {
    args: { snapshotId: string; offset: number; limit: number };
    result: IndexPage<ArtistIndexEntry>;
  };
  library_resolve_artist_index_entry: {
    args: { identityKey: string };
    result: ArtistIndexEntry | null;
  };
  library_resolve_artist_index_entry_by_name: {
    args: { name: string };
    result: ArtistIndexEntry | null;
  };
  library_create_album_index_snapshot: {
    args: { sortField: string; direction: 'asc' | 'desc'; groupingEnabled: boolean };
    result: IndexSnapshotInfo;
  };
  library_get_album_index_snapshot_page: {
    args: { snapshotId: string; offset: number; limit: number };
    result: IndexPage<AlbumIndexEntry>;
  };
  library_resolve_album_index_entry: {
    args: { identityKey: string };
    result: AlbumIndexEntry | null;
  };
  library_resolve_album_index_entry_by_name: {
    args: { name: string };
    result: AlbumIndexEntry | null;
  };
  library_get_album_page: {
    args: { albumNames: string[]; sort?: LibraryListSort | null; indexSort?: LibrarySortDirection | null; offset: number; limit: number };
    result: TrackPage;
  };
  library_get_album_detail_facets: {
    args: { albumNames: string[] };
    result: AlbumDetailFacets;
  };
  library_get_album_detail_artists: {
    args: { albumNames: string[] };
    result: string[];
  };
  album_artwork_selection_ensure: {
    args: { key: string; albumNames: string[]; trackCount: number; representative: boolean; forceRebuild: boolean };
    result: AlbumArtworkSelection | null;
  };
  /** The covers of the album whose detail page is open: the page's one scan, ended by `album_detail_cover_cancel` (`null` = cancelled). */
  album_detail_cover_ensure: {
    args: { key: string; albumNames: string[]; trackCount: number; representative: boolean; forceRebuild: boolean };
    result: AlbumArtworkSelection | null;
  };
  album_detail_cover_cancel: { args: { keys: string[] }; result: void };
  album_artwork_cache_get_for_track: {
    args: { trackId: string };
    result: ArrayBuffer;
  };
  album_artwork_cache_put_for_track: {
    args: { trackId: string; sha256: string; dataBase64: string };
    result: void;
  };
  album_artwork_cache_mark_missing_for_track: {
    args: { trackId: string; definitive?: boolean };
    result: void;
  };
  library_get_artist_page: {
    args: { query: string | null; sort: LibraryListSort; offset: number; limit: number; artistNames: string[] };
    result: TrackPage;
  };
  settings_get_library_source_scope: {
    args: Record<string, never>;
    result: 'local' | 'all' | 'remote';
  };
  settings_set_library_source_scope: {
    args: { scope: 'local' | 'all' | 'remote' };
    result: 'local' | 'all' | 'remote';
  };
  library_list_sources: {
    args: Record<string, never>;
    result: LibrarySource[];
  };
  library_add_windows_folder: {
    args: { path: string };
    result: LibrarySource;
  };
  library_pick_windows_folder: {
    args: Record<string, never>;
    result: LibrarySource | null;
  };
  library_list_excluded_folders: {
    args: Record<string, never>;
    result: ExcludedFolder[];
  };
  library_pick_excluded_folder: {
    args: Record<string, never>;
    result: ExcludedFolder | null;
  };
  library_remove_excluded_folder: {
    args: { excludedId: string };
    result: ExcludedFolder[];
  };
  library_set_source_enabled: {
    args: { sourceId: string; enabled: boolean };
    result: LibrarySource[];
  };
  library_remove_source: {
    args: { sourceId: string };
    result: LibrarySource[];
  };
  android_pick_folder_source: {
    args: Record<string, never>;
    result: LibrarySource | null;
  };
  library_sync: {
    args: Record<string, never>;
    result: LibrarySyncResult;
  };
  playlist_list: {
    args: Record<string, never>;
    result: PlaylistSummary[];
  };
  playlist_get_page: {
    args: { playlistId: string; sort?: PlaylistListSort; offset: number; limit: number };
    result: PlaylistPage;
  };
  /** Where the track is in the playlist as the sorted pages list it (0-based), or null when the playlist lacks it. */
  playlist_get_track_position: {
    args: { playlistId: string; sort?: PlaylistListSort; trackId: string };
    result: number | null;
  };
  playlist_import_m3u: {
    args: Record<string, never>;
    result: PlaylistImportResult | null;
  };
  playlist_export_m3u: {
    args: { playlistId: string; format: 'm3u' | 'm3u8'; relativePaths: boolean };
    result: PlaylistExportResult | null;
  };
  favorites_get_playlists: {
    args: { trackId: string };
    result: FavoritePlaylists;
  };
  sync_remove_missing_playlist_entry: {
    args: { sourceId: string; itemKey: string };
    result: boolean;
  };
  favorites_set_membership: {
    args: { sourceId: string; trackId: string; selected: boolean };
    result: void;
  };
  favorites_create_my_love: {
    args: Record<string, never>;
    result: void;
  };
  favorites_create_playlist: {
    args: Record<string, never>;
    result: string | null;
  };
  /** Reload the current track's summary, cover and system-media metadata after its tags were saved. */
  playback_refresh_current_track: {
    args: Record<string, never>;
    result: PlaybackSnapshot;
  };
  /** A track started: check its file in the background (returns at once); a changed file is announced with
   * `track-file-refreshed`. */
  playback_check_track_file: {
    args: { trackId: string };
    result: null;
  };
  playback_get_snapshot: {
    args: Record<string, never>;
    result: PlaybackSnapshot;
  };
  playback_get_queue_page: {
    args: { offset: number; limit: number };
    result: PlaybackQueuePage;
  };
  playback_play: {
    args: { trackId: string; queueSource?: PlaybackQueueSource };
    result: PlaybackSnapshot;
  };
  playback_pause: {
    args: Record<string, never>;
    result: PlaybackSnapshot;
  };
  sleep_timer_get: {
    args: Record<string, never>;
    result: SleepTimerSnapshot;
  };
  sleep_timer_set: {
    args: { durationMs: number };
    result: SleepTimerSnapshot;
  };
  playback_next: {
    args: Record<string, never>;
    result: PlaybackSnapshot;
  };
  playback_previous: {
    args: Record<string, never>;
    result: PlaybackSnapshot;
  };
  playback_seek: {
    args: { positionMs: number };
    result: PlaybackSnapshot;
  };
  playback_set_volume: {
    args: { volume: number };
    result: PlaybackSnapshot;
  };
  playback_set_repeat: {
    args: { mode: RepeatMode };
    result: PlaybackSnapshot;
  };
  playback_set_shuffle: {
    args: { enabled: boolean };
    result: PlaybackSnapshot;
  };
  playback_reorder_queue: {
    args: { from: number; to: number };
    result: PlaybackSnapshot;
  };
  playback_sort_queue: {
    args: { sort: LibraryListSort };
    result: PlaybackSnapshot;
  };
  lyrics_get_track: {
    args: { trackId: string };
    result: LyricsTrackResult;
  };
  lyrics_search: {
    args: { trackId: string; requestId: string; manual?: boolean; query?: string };
    result: LyricsTrackResult;
  };
  lyrics_load_more: {
    args: { trackId: string };
    result: LyricsTrackResult;
  };
  lyrics_select_candidate: {
    args: { trackId: string; candidateId: string };
    result: TrackLyrics;
  };
  lyrics_cancel_search: {
    args: { requestId: string };
    result: void;
  };
  lyrics_clear_track: {
    args: { trackId: string };
    result: LyricsTrackResult;
  };
}

export type IpcCommand = keyof IpcContract;

export type RemoteTlsMode = { mode: 'verify' } | { mode: 'pinned'; sha256: string } | { mode: 'off' };

/** A remote account as the page sees it: never the password, only whether one is stored (ADR 0026). */
export type RemoteAccountView = {
  id: string;
  name: string;
  /** `unsupported`: written by a newer version (for example SFTP); kept and listed, but it cannot connect. */
  protocol: 'webdav' | 'smb' | 'unsupported';
  host: string;
  port: number | null;
  path: string;
  username: string;
  hasPassword: boolean;
  tls: RemoteTlsMode;
  onlyOnWifi: boolean;
};

export type RemoteAccountInput = {
  /** Null creates a new account. */
  id: string | null;
  name: string;
  protocol: 'webdav' | 'smb' | 'unsupported';
  host: string;
  port: number | null;
  path: string;
  username: string;
  /** Null keeps the stored password, an empty string removes it, anything else replaces it. */
  password: string | null;
  tls: RemoteTlsMode;
  onlyOnWifi: boolean;
};

export type RemoteAccountsImportResult = { added: number; updated: number };

/** The disk cache of played remote files: its limit (MB, 100 to 5,000 in steps of 100) and what it holds now. */
export type RemoteCacheView = { limitMb: number; usedBytes: number };

/** A folder of a remote server that library scans skip. */
export type RemoteExcludedView = { id: string; accountId: string; accountName: string; path: string };

/** A folder on a remote server; `path` is relative to the account's root, `/`-separated. */
export type RemoteFolderView = { name: string; path: string };

/** The folders and the playlist files (.m3u, .m3u8) of one folder of a server. */
export type RemotePlaylistBrowseView = { folders: RemoteFolderView[]; files: RemoteFolderView[] };

/** What a connection test reached: the folders at the top of the account. */
export type RemoteTestView = { folders: string[] };

/** The sub-folders of a folder, for the Android folder dialog. */
export type DirectoryListing = {
  path: string;
  /** Null at the top of a storage volume. */
  parent: string | null;
  roots: { label: string; path: string }[];
  entries: { name: string; path: string }[];
};

/** Android MANAGE_EXTERNAL_STORAGE ("All files access") state (ADR 0014). */
export type AndroidMediaImagesPermission = {
  granted: boolean;
  /** The system's prompt could not be shown, so the app's settings page was opened. */
  openedSettings?: boolean;
};

export type AndroidAllFilesAccessStatus = {
  supported: boolean;
  /** Android 10 or older: legacy READ/WRITE_EXTERNAL_STORAGE runtime permission. */
  legacy?: boolean;
  granted: boolean;
};

/** Android FLAG_SHOW_WALLPAPER backdrop state reported by the native plugin. */
export type AndroidWallpaperBackdropStatus = {
  active: boolean;
  blurApplied: boolean;
  blurSupported: boolean;
};

export function invokeCommand<Command extends IpcCommand>(
  command: Command,
  args: IpcContract[Command]['args'],
): Promise<IpcContract[Command]['result']> {
  if (!isTauri()) {
    return Promise.reject(
      new Error(tr('目前是瀏覽器預覽；請從 MoeMusicPlayer 桌面程式開啟本機曲庫。')),
    );
  }

  return invoke<IpcContract[Command]['result']>(
    command,
    args as Record<string, unknown>,
  );
}

/**
 * Every `playback_seek` goes through here: the position is rounded to whole milliseconds and kept inside 0..duration
 * (`normalizeSeekPositionMs`), so a clock estimate with a fraction can never be rejected by the command.
 */
export function seekPlayback(positionMs: number, durationMs?: number | null): Promise<PlaybackSnapshot> {
  return invokeCommand('playback_seek', { positionMs: normalizeSeekPositionMs(positionMs, durationMs) });
}

/** Fetch one active track's raw binary cover payload without JSON/base64 conversion. */
/** `accent`: also keep the bytes for `appearance_image_accent` (the Now Playing cover, ADR 0057). */
export function getTrackArtworkBytes(trackId: string, options: { accent?: boolean } = {}): Promise<ArrayBuffer> {
  if (!isTauri()) {
    return Promise.reject(
      new Error(tr('目前是瀏覽器預覽；請從 MoeMusicPlayer 桌面程式開啟本機曲庫。')),
    );
  }
  return invoke<ArrayBuffer>('library_get_track_artwork', options.accent ? { trackId, accent: true } : { trackId });
}

/** The automatic accent of the image a slot last loaded; `null` on no usable colour or any failure (ADR 0057). */
export function getImageAccent(slot: 'cover' | 'mainBackground', tag = ''): Promise<string | null> {
  if (!isTauri()) return Promise.resolve(null);
  return invokeCommand('appearance_image_accent', { slot, tag }).catch(() => null);
}

/** Retrieve a previously generated square album-card thumbnail by source-artwork SHA-256. */
export function getAlbumThumbnailBytes(sha256: string): Promise<ArrayBuffer> {
  if (!isTauri()) return Promise.reject(new Error(tr('專輯縮圖快取需要 MoeMusicPlayer 桌面程式。')));
  return invoke<ArrayBuffer>('album_artwork_cache_get', { sha256 });
}

/** Save a generated JPEG thumbnail to the rebuildable platform cache. */
export function putAlbumThumbnailBytes(sha256: string, bytes: ArrayBuffer): Promise<void> {
  if (!isTauri()) return Promise.reject(new Error(tr('專輯縮圖快取需要 MoeMusicPlayer 桌面程式。')));
  const binary = new Uint8Array(bytes);
  let binaryText = '';
  for (let offset = 0; offset < binary.length; offset += 0x8000) {
    binaryText += String.fromCharCode(...binary.subarray(offset, offset + 0x8000));
  }
  const data = btoa(binaryText);
  return invoke<void>('album_artwork_cache_put', { sha256, dataBase64: data });
}

/** Save thumbnail bytes already base64-encoded by the background artwork worker. */
export function putAlbumThumbnailBase64(sha256: string, dataBase64: string): Promise<void> {
  if (!isTauri()) return Promise.reject(new Error(tr('專輯縮圖快取需要 MoeMusicPlayer 桌面程式。')));
  return invoke<void>('album_artwork_cache_put', { sha256, dataBase64 });
}

/** Retrieve an album card thumbnail using the current track file fingerprint. */
export function getAlbumThumbnailBytesForTrack(trackId: string): Promise<ArrayBuffer> {
  return invokeCommand('album_artwork_cache_get_for_track', { trackId });
}

/** Save the content-addressed thumbnail and associate it with the track fingerprint. */
export function putAlbumThumbnailBytesForTrack(trackId: string, sha256: string, bytes: ArrayBuffer): Promise<void> {
  const binary = new Uint8Array(bytes);
  let binaryText = '';
  for (let offset = 0; offset < binary.length; offset += 0x8000) {
    binaryText += String.fromCharCode(...binary.subarray(offset, offset + 0x8000));
  }
  return invokeCommand('album_artwork_cache_put_for_track', { trackId, sha256, dataBase64: btoa(binaryText) });
}

/** Save thumbnail bytes already base64-encoded by the background artwork worker. */
export function putAlbumThumbnailBase64ForTrack(trackId: string, sha256: string, dataBase64: string): Promise<void> {
  return invokeCommand('album_artwork_cache_put_for_track', { trackId, sha256, dataBase64 });
}

/**
 * Remember that a track has no usable cover. `definitive` says the cover bytes were read and cannot be used (an unknown image
 * format, a picture that cannot be decoded): that is remembered for every track. Without it ("nothing came back") a track on a
 * server is remembered only when the server was reachable, because an empty answer may be a server that did not respond.
 */
export function markAlbumArtworkMissing(trackId: string, definitive = false): Promise<void> {
  return invokeCommand('album_artwork_cache_mark_missing_for_track', { trackId, definitive });
}

export function getMainBackgroundBytes(): Promise<ArrayBuffer> {
  if (!isTauri()) {
    return Promise.reject(
      new Error(tr('目前是瀏覽器預覽；請從 MoeMusicPlayer 桌面程式開啟本機曲庫。')),
    );
  }
  return invoke<ArrayBuffer>('appearance_get_main_background', {});
}

export function nextSlideshowBackgroundBytes(): Promise<ArrayBuffer> {
  if (!isTauri()) {
    return Promise.reject(
      new Error(tr('目前是瀏覽器預覽；請從 MoeMusicPlayer 桌面程式開啟本機曲庫。')),
    );
  }
  return invoke<ArrayBuffer>('appearance_next_slideshow_background', {});
}

export function getNowPlayingAppearancePreferences(): Promise<NowPlayingAppearancePreferences> {
  return invokeCommand('settings_get_now_playing_appearance_preferences', {});
}

export function setNowPlayingAppearancePreferences(
  preferences: NowPlayingAppearancePreferences,
): Promise<NowPlayingAppearancePreferences> {
  return invokeCommand('settings_set_now_playing_appearance_preferences', { preferences });
}

export function getVisualizerSettings(): Promise<VisualizerSettings> {
  return invokeCommand('get_visualizer_settings', {});
}

export function setVisualizerSettings(settings: VisualizerSettings): Promise<VisualizerSettings> {
  return invokeCommand('set_visualizer_settings', { settings });
}

export function getOpenRgbSettings(): Promise<OpenRgbSettings> {
  return invokeCommand('openrgb_get_settings', {});
}

/** Saves and applies at once (another host reconnects; an unchecked device fades out and gets its own mode back). */
export function setOpenRgbSettings(settings: OpenRgbSettings): Promise<OpenRgbSettings> {
  return invokeCommand('openrgb_set_settings', { settings });
}

/** Connection state and devices (a device list the server announced as changed is read first). */
export function getOpenRgbStatus(): Promise<OpenRgbStatus> {
  return invokeCommand('openrgb_get_status', {});
}

/** Try connecting again now. */
export function reconnectOpenRgb(): Promise<null> {
  return invokeCommand('openrgb_reconnect', {});
}

/** The newest waveform frame (3072 bytes, see the contract above); call once per frame while the MilkDrop effect is active. */
export function getVisualizerWaveform(): Promise<ArrayBuffer> {
  return invokeCommand('visualizer_waveform', {});
}

export function getMilkdropOnlineList(): Promise<MilkdropOnlinePreset[]> {
  return invokeCommand('milkdrop_online_list', {});
}

export function fetchMilkdropOnlinePreset(name: string): Promise<string> {
  return invokeCommand('milkdrop_online_fetch', { name });
}

export function getMilkdropInstalled(): Promise<MilkdropInstalledPreset[]> {
  return invokeCommand('milkdrop_installed', {});
}

export function installMilkdropPreset(name: string, json: string): Promise<void> {
  return invokeCommand('milkdrop_install', { name, json });
}

export function removeMilkdropPreset(name: string): Promise<void> {
  return invokeCommand('milkdrop_remove', { name });
}

export function readMilkdropPreset(name: string): Promise<string> {
  return invokeCommand('milkdrop_read', { name });
}

/** Browser preview: nothing to start, resolves without a call. */
export function setVisualizerActive(active: boolean): Promise<void> {
  if (!isTauri()) return Promise.resolve();
  return invokeCommand('set_visualizer_active', { active });
}

export function isReady(capability: FeatureCapability | undefined): boolean {
  return capability?.state === 'ready';
}

export function getErrorText(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error;
  if (error instanceof Error && error.message.trim()) return error.message;
  return tr('桌面服務目前無法回應。');
}
