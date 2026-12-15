//! Background-thread Windows audio playback for local files.
//!
//! The handle exposes a small, backend-independent command surface. Native
//! device access, file opening, decoding, and seeking run on a dedicated worker
//! thread. Callers poll a bounded snapshot and may drain state/error events.

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub mod device_notify;
#[cfg(windows)]
mod dsd;
#[cfg(windows)]
mod dsee;
#[cfg(windows)]
mod exclusive;
#[cfg(windows)]
mod mirror;
#[cfg(windows)]
mod opus;
pub mod output_devices;
mod pcm_tap;
#[cfg(windows)]
mod remote_guard;
#[cfg(windows)]
pub mod remote_input;
#[cfg(windows)]
mod resample;
#[cfg(windows)]
mod rodio_backend;
#[cfg(windows)]
mod wavpack;

#[cfg(windows)]
pub mod system_media;

pub use pcm_tap::{set_pcm_tap, PcmTap};

/// Query a Windows process creation time as UTC milliseconds since the Unix
/// epoch. This identity is used with a PID to distinguish a reused PID from
/// the process that registered a playback-statistics runtime.
#[cfg(windows)]
pub fn process_started_utc_ms(pid: u32) -> Result<Option<i64>, String> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(process) => process,
        Err(error) if error.code().0 as u32 == 0x8007_0057 => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let result =
        unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
    let _ = unsafe { CloseHandle(process) };
    result.map_err(|error| error.to_string())?;

    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    let filetime = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    let Some(unix_100ns) = filetime.checked_sub(WINDOWS_TO_UNIX_EPOCH_100NS) else {
        return Ok(None);
    };
    Ok(i64::try_from(unix_100ns / 10_000).ok())
}

const COMMAND_CAPACITY: usize = 64;
const EVENT_CAPACITY: usize = 128;
const POSITION_POLL_INTERVAL: Duration = Duration::from_millis(40);
/// A lost stream that was playing resumes playing only if the outage was
/// shorter than this; longer outages come back paused.
const OUTPUT_RESUME_PLAYBACK_GRACE: Duration = Duration::from_secs(10);
/// Dropping the last handle waits at most this long for the worker to exit.
#[cfg(not(test))]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(test)]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(300);

/// The coarse playback lifecycle exposed to application code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    Initializing,
    Empty,
    Loading,
    Ready,
    Playing,
    Paused,
    Stopped,
    Ended,
    Error,
}

/// A point-in-time view of the active playback session.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackSnapshot {
    pub state: PlaybackState,
    pub position: Duration,
    pub duration: Option<Duration>,
    /// Linear gain in the range `0.0..=1.0`.
    pub volume: f32,
    pub last_error: Option<AudioError>,
    /// Sample-rate path of the current output; `None` without a backend.
    pub resampling: Option<ResamplingInfo>,
    /// When `position` was true: the time the audio thread measured it when the backend knows it
    /// ([`position_measured`](Self::position_measured)), otherwise when the worker last wrote a new position. A reader
    /// can extrapolate the audio position to any instant from it (the native lyrics clock, ADR 0034).
    pub position_at: Option<Instant>,
    /// The audio thread's own measurement of `position` (ADR 0028): `None` when the position was set by the worker (a
    /// seek, a load, a pause, the end of a track) or the backend has no fresh measurement, and after every change of
    /// state. Only a measured position is advanced by [`position_now`](Self::position_now).
    pub position_measured: Option<PositionMeasurement>,
    /// With `Ended`: the track was ended by a seek to its end while it was not playing (ADR 0036), so the track the
    /// natural-end walk starts next stays paused. `false` after a track played out.
    pub ended_while_paused: bool,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            state: PlaybackState::Initializing,
            position: Duration::ZERO,
            duration: None,
            volume: 1.0,
            last_error: None,
            resampling: None,
            position_at: None,
            position_measured: None,
            ended_while_paused: false,
        }
    }
}

impl PlaybackSnapshot {
    /// The position at `now`: a position the audio thread measured, while `Playing`, advanced by the time since it was
    /// measured (the shared rule `player_output_rules::position`, capped at two reading intervals, the pull interval
    /// plus the worker's copy interval `POSITION_POLL_INTERVAL`, and at the track length); any other position as it is.
    pub fn position_now(&self, now: Instant) -> Duration {
        let Some(measured) = self.position_measured else {
            return self.position;
        };
        let reported_ms = u64::try_from(self.position.as_millis()).unwrap_or(u64::MAX);
        let age_nanos = u64::try_from(now.saturating_duration_since(measured.at).as_nanos())
            .unwrap_or(u64::MAX);
        let advanced = player_output_rules::position::extrapolate_position_ms(
            reported_ms,
            0,
            age_nanos,
            1.0,
            self.duration
                .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
            self.state == PlaybackState::Playing,
            player_output_rules::position::reading_interval_ms(
                u64::try_from(measured.interval.as_millis()).unwrap_or(u64::MAX),
                POSITION_POLL_INTERVAL.as_millis() as u64,
            ),
        );
        if advanced == reported_ms {
            self.position
        } else {
            Duration::from_millis(advanced)
        }
    }
}

/// When the audio thread measured a position: where the output callback or render thread took the audio, not when
/// the worker happened to poll it (ADR 0028).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PositionMeasurement {
    pub at: Instant,
    /// How often the audio thread takes audio (the measured pull interval). With the worker's copy interval it is the
    /// reading's interval: a measurement older than two of those means the pulls stopped (a stall), so the position is
    /// not advanced further (`player_output_rules::position`).
    pub interval: Duration,
}

/// A backend's position together with when the audio thread measured it (see [`AudioBackend::position_reading`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PositionReading {
    pub position: Duration,
    pub measured: Option<PositionMeasurement>,
}

/// The pull interval to keep after the audio thread pulled again `candidate` nanoseconds after its previous pull, given
/// the interval `known` so far (0: none); both Windows backends. A gap far longer than the known interval is a stall (a
/// server read that blocked the callback, a device that stopped asking), not the stream's cadence, and is not taken; if
/// it repeats, the cadence itself has changed.
pub(crate) fn accepted_pull_interval(known: u64, candidate: u64, outliers: &mut u8) -> Option<u64> {
    const OUTLIER_FACTOR: u64 = 4;
    const OUTLIERS_TO_ACCEPT: u8 = 3;
    if known == 0 || candidate <= known.saturating_mul(OUTLIER_FACTOR) {
        *outliers = 0;
        return Some(candidate);
    }
    *outliers += 1;
    if *outliers >= OUTLIERS_TO_ACCEPT {
        *outliers = 0;
        return Some(candidate);
    }
    None
}

/// How tracks whose sample rate differs from the output are converted. Both
/// modes use WASAPI shared mode; neither is bit-perfect.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ResamplingMode {
    /// Open the stream at the track's rate and let the Windows audio engine
    /// convert to the mix format. The stream reopens when the rate changes.
    WindowsBuiltin,
    /// Keep the stream at the mix rate and convert in-app with a 2048-frame
    /// FFT resampler.
    #[default]
    HighQuality,
}

/// Whether Sony DSEE HX is processing the loaded track.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DseeHxState {
    #[default]
    Off,
    /// The 32-bit helper is streaming this track through the installed filter.
    Active,
    /// The switch is on, but this track is above 48 kHz or is not stereo.
    Bypassed,
    /// The switch is on, but Music Center or the helper is unavailable.
    Unavailable,
}

/// Who converts the current track's sample rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResamplingConversion {
    /// The track already runs at the endpoint's mix rate, or nothing is loaded.
    None,
    /// The in-app high-quality resampler.
    HighQuality,
    /// The Windows audio engine (stream opened at the track's rate).
    Windows,
    /// Rodio's basic converter; only if the high-quality resampler could not
    /// be built for this format.
    Basic,
}

/// Snapshot of the output's sample-rate path for status display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResamplingInfo {
    pub mode: ResamplingMode,
    /// Rate of the loaded track, if any.
    pub source_rate: Option<u32>,
    /// Rate of the opened shared-mode stream.
    pub output_rate: u32,
    /// The endpoint's shared-mode mix rate.
    pub device_rate: u32,
    pub conversion: ResamplingConversion,
    /// Windows-builtin only: why the stream could not run at the track's rate
    /// and the track is converted in-app instead.
    pub fallback_reason: Option<String>,
    pub dsee_hx: DseeHxState,
    pub dsee_notice: Option<String>,
    /// Sample rate leaving the DSEE HX filter when it is active.
    pub dsee_output_rate: Option<u32>,
    /// Set when the output is WASAPI exclusive mode: what the opened stream looks like.
    pub exclusive: Option<ExclusiveInfo>,
    /// Exclusive mode is on but could not play this track (the device is in use, does not allow exclusive control,
    /// takes no usable format); it plays in shared mode instead, and this says why.
    pub exclusive_fallback: Option<String>,
    /// Set with `exclusive_fallback`: when exclusive mode is tried again (the shared retry rule, `player_output_rules`).
    pub exclusive_retry: Option<ExclusiveRetryState>,
}

/// Whether a track playing in the shared fallback will be moved back to exclusive mode by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExclusiveRetryState {
    /// The reason may go away (device in use, not allowed, unplugged): the next device notification, resume, new track
    /// or setting change tries again.
    Waiting,
    /// Three tries caused by device notifications failed in a row: only a resume, a new track or a setting change tries
    /// again.
    Exhausted,
    /// The device cannot take this track (no usable format): only a new track or a setting change tries again.
    Permanent,
}

impl ExclusiveRetryState {
    /// The wire name (camelCase, like the neighbouring status fields).
    pub fn as_str(self) -> &'static str {
        match self {
            ExclusiveRetryState::Waiting => "waiting",
            ExclusiveRetryState::Exhausted => "exhausted",
            ExclusiveRetryState::Permanent => "permanent",
        }
    }
}

/// The exclusive-mode stream as opened for the current track (ADR 0020).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExclusiveInfo {
    /// Valid bits per sample of the format the device was opened with.
    pub bits: u16,
    /// Channels of the opened stream (and of the track).
    pub channels: u16,
    pub source_channels: u16,
    /// Nothing between the file and the device changed the samples: no rate conversion, no channel change and
    /// the volume is at 100 %.
    pub bit_perfect: bool,
    /// A software volume below 100 % is applied.
    pub volume_applied: bool,
    /// Times the device asked for audio the player did not have ready.
    pub underruns: u64,
    /// The 1-bit rate of the DSD file when the stream carries it as DoP (the PCM rate is that divided by 16).
    pub dop_dsd_rate: Option<u32>,
    /// DoP is switched on but this track plays as converted PCM instead, and why (the device does not accept the DoP
    /// format, the file's rate or channel count has no DoP form).
    pub dop_fallback: Option<String>,
    /// Timing numbers of the running stream, for finding why playback is slow or stuttering (not shown in any UI).
    pub diagnostics: ExclusiveDiagnostics,
}

/// Timing of an open exclusive stream; 0 means not measured yet. Intervals are microseconds, periods are in 100 ns units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExclusiveDiagnostics {
    /// Frames the endpoint buffer holds.
    pub buffer_frames: u64,
    /// The period the stream was opened with.
    pub period_hns: u64,
    /// The default and the minimum period the device reports.
    pub default_period_hns: u64,
    pub min_period_hns: u64,
    /// Time between the device's buffer events: moving average, and smallest and largest of the last 128 to 256 events.
    pub event_interval_avg_us: u64,
    pub event_interval_min_us: u64,
    pub event_interval_max_us: u64,
    /// Frames handed to the device per second of wall-clock time (should equal the sample rate).
    pub written_frames_per_second: u64,
    /// Events that found the whole buffer free, and events that found less than that.
    pub events_buffer_free: u64,
    pub events_buffer_partial: u64,
    /// Times the stream was reopened at the current position because the device consumed frames far below the nominal
    /// rate (`exclusive/slowdown.rs`); counted over the life of the backend, 0 normally.
    pub slowdown_restarts: u64,
}

/// DSD→PCM playback settings (settings → output, ADR 0016).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DsdSettings {
    /// Digital gain in dB (the settings page offers +1 to +6). Changes follow smoothly while a track plays.
    pub gain_db: f32,
    /// PCM rate the DSD is converted to: 176 400 or 352 800 Hz. A change reloads the playing track.
    pub output_rate: u32,
    /// Send DSD to the device as DoP in exclusive mode (no conversion; the gain and rate above do not apply). A change
    /// reloads the playing DSD track.
    pub dop: bool,
    /// Never send DSD256 as DoP: it plays as converted PCM (`player_dsd::native_policy`). A change reloads the
    /// playing DSD track.
    pub no_native_dsd256: bool,
}

/// DSD output rates the converter offers.
pub const DSD_OUTPUT_RATES: [u32; 2] = [176_400, 352_800];
/// Range of the manual DSD gain in dB.
pub const DSD_GAIN_RANGE_DB: (f32, f32) = (0.0, 6.0);
/// The gain DSD plays at unless set: DSD's nominal level sits near −6 dBFS, and +3 dB lifted the loudest of 25 of the
/// owner's files to −0.5 dBFS at 176.4 kHz.
pub const DSD_DEFAULT_GAIN_DB: f32 = 3.0;

impl Default for DsdSettings {
    fn default() -> Self {
        Self {
            gain_db: DSD_DEFAULT_GAIN_DB,
            output_rate: DSD_OUTPUT_RATES[0],
            dop: false,
            no_native_dsd256: false,
        }
    }
}

impl DsdSettings {
    /// The settings with an out-of-range gain clamped and an unsupported rate replaced by 176.4 kHz.
    pub fn normalized(self) -> Self {
        let gain_db = if self.gain_db.is_finite() {
            self.gain_db.clamp(DSD_GAIN_RANGE_DB.0, DSD_GAIN_RANGE_DB.1)
        } else {
            DSD_DEFAULT_GAIN_DB
        };
        let output_rate = if DSD_OUTPUT_RATES.contains(&self.output_rate) {
            self.output_rate
        } else {
            DSD_OUTPUT_RATES[0]
        };
        Self {
            gain_db,
            output_rate,
            dop: self.dop,
            no_native_dsd256: self.no_native_dsd256,
        }
    }
}

/// DSD settings shared with the backend. The gain is a shared atomic so sources that are already playing follow it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct DsdOptions {
    output_rate: AtomicU32,
    dop: AtomicBool,
    no_native_dsd256: AtomicBool,
    /// Gain in dB as `f32` bits.
    gain_db_bits: Arc<AtomicU32>,
}

impl Default for DsdOptions {
    fn default() -> Self {
        let defaults = DsdSettings::default();
        Self {
            output_rate: AtomicU32::new(defaults.output_rate),
            dop: AtomicBool::new(defaults.dop),
            no_native_dsd256: AtomicBool::new(defaults.no_native_dsd256),
            gain_db_bits: Arc::new(AtomicU32::new(defaults.gain_db.to_bits())),
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
impl DsdOptions {
    pub(crate) fn settings(&self) -> DsdSettings {
        DsdSettings {
            gain_db: f32::from_bits(self.gain_db_bits.load(AtomicOrdering::Relaxed)),
            output_rate: self.output_rate.load(AtomicOrdering::Relaxed),
            dop: self.dop.load(AtomicOrdering::Relaxed),
            no_native_dsd256: self.no_native_dsd256.load(AtomicOrdering::Relaxed),
        }
    }

    pub(crate) fn set(&self, settings: DsdSettings) {
        let settings = settings.normalized();
        self.output_rate
            .store(settings.output_rate, AtomicOrdering::Relaxed);
        self.dop.store(settings.dop, AtomicOrdering::Relaxed);
        self.no_native_dsd256
            .store(settings.no_native_dsd256, AtomicOrdering::Relaxed);
        self.gain_db_bits
            .store(settings.gain_db.to_bits(), AtomicOrdering::Relaxed);
    }

    /// The shared gain every DSD source follows.
    pub(crate) fn gain_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.gain_db_bits)
    }
}

/// Resampling preferences shared with the backend factory, so an output that
/// is rebuilt after a device change opens in the current mode and, in
/// Windows-builtin mode, directly at the current track's rate.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct ResamplingConfig {
    mode: AtomicU8,
    /// Rate of the most recently loaded track; 0 when unknown.
    track_rate_hint: AtomicU32,
    dsee_hx: AtomicBool,
    /// WASAPI exclusive output (one device, bit-perfect) instead of the shared-mode mixer.
    exclusive: AtomicBool,
    pub(crate) dsd: Arc<DsdOptions>,
    /// The output devices the user chose (empty: the system default). Shared so a rebuilt backend opens the same ones.
    devices: RwLock<Vec<output_devices::OutputDeviceSetting>>,
    /// What every chosen device is doing right now, for the settings page.
    device_status: Mutex<Vec<output_devices::OutputDeviceStatus>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl ResamplingConfig {
    pub(crate) fn new(mode: ResamplingMode, dsee_hx: bool) -> Self {
        Self {
            mode: AtomicU8::new(Self::encode(mode)),
            track_rate_hint: AtomicU32::new(0),
            dsee_hx: AtomicBool::new(dsee_hx),
            exclusive: AtomicBool::new(false),
            dsd: Arc::new(DsdOptions::default()),
            devices: RwLock::new(Vec::new()),
            device_status: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn devices(&self) -> Vec<output_devices::OutputDeviceSetting> {
        self.devices
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_devices(&self, devices: Vec<output_devices::OutputDeviceSetting>) {
        *self
            .devices
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = devices;
    }

    /// The device the main output opens: the first enabled one (`None`: the system default).
    pub(crate) fn primary_device(&self) -> Option<String> {
        output_devices::active_devices(&self.devices())
            .into_iter()
            .next()
            .and_then(|device| device.id)
    }

    pub(crate) fn set_device_status(&self, status: Vec<output_devices::OutputDeviceStatus>) {
        *self
            .device_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = status;
    }

    fn encode(mode: ResamplingMode) -> u8 {
        match mode {
            ResamplingMode::WindowsBuiltin => 0,
            ResamplingMode::HighQuality => 1,
        }
    }

    pub(crate) fn mode(&self) -> ResamplingMode {
        match self.mode.load(AtomicOrdering::Relaxed) {
            0 => ResamplingMode::WindowsBuiltin,
            _ => ResamplingMode::HighQuality,
        }
    }

    pub(crate) fn set_mode(&self, mode: ResamplingMode) {
        self.mode.store(Self::encode(mode), AtomicOrdering::Relaxed);
    }

    pub(crate) fn track_rate_hint(&self) -> Option<u32> {
        match self.track_rate_hint.load(AtomicOrdering::Relaxed) {
            0 => None,
            rate => Some(rate),
        }
    }

    pub(crate) fn set_track_rate_hint(&self, rate: u32) {
        self.track_rate_hint.store(rate, AtomicOrdering::Relaxed);
    }

    pub(crate) fn dsee_hx(&self) -> bool {
        self.dsee_hx.load(AtomicOrdering::Relaxed)
    }

    pub(crate) fn exclusive(&self) -> bool {
        self.exclusive.load(AtomicOrdering::Relaxed)
    }

    pub(crate) fn set_exclusive(&self, enabled: bool) {
        self.exclusive.store(enabled, AtomicOrdering::Relaxed);
    }

    pub(crate) fn set_dsee_hx(&self, enabled: bool) {
        self.dsee_hx.store(enabled, AtomicOrdering::Relaxed);
    }
}

/// State changes and failures are bounded notifications; the snapshot remains
/// authoritative when an event consumer is temporarily behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    StateChanged(PlaybackState),
    Error(AudioError),
}

/// Called on the audio worker right after the snapshot's state changed, with the new state (the snapshot already holds
/// it; no lock is held during the call). Keep it short and never block: it runs between audio commands. A panic in it
/// is caught and logged, the worker goes on. For readers that must follow the state without polling (the native
/// lyrics' 「暫停時隱藏」, ADR 0034).
pub type StateListener = Arc<dyn Fn(PlaybackState) + Send + Sync>;

/// The worker's side of the notifications: the bounded event queue and the state listener.
#[derive(Clone)]
struct EventSink {
    tx: SyncSender<AudioEvent>,
    listener: Arc<RwLock<Option<StateListener>>>,
}

impl EventSink {
    fn try_send(&self, event: AudioEvent) -> Result<(), TrySendError<AudioEvent>> {
        self.tx.try_send(event)
    }

    /// Tells the listener (cloned out first, so the lock is not held while it runs).
    fn state_changed(&self, state: PlaybackState) {
        let listener = self
            .listener
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(listener) = listener {
            let called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(state)));
            if called.is_err() {
                eprintln!("[audio] the playback state listener panicked; the worker goes on");
            }
        }
    }
}

/// Errors returned by the player command queue or reported asynchronously by
/// the backend worker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AudioError {
    OutputDevice(String),
    WorkerStart(String),
    WorkerStopped,
    CommandQueueFull,
    CommandTimeout,
    UnsupportedPlatform,
    FileOpen {
        path: PathBuf,
        message: String,
    },
    UnsupportedFormat {
        path: PathBuf,
    },
    Decode {
        path: PathBuf,
        message: String,
    },
    Seek(String),
    Backend(String),
    BackendUnavailable,
    NoTrackLoaded,
    InvalidVolume,
    /// A remote track stopped because its server could not be reached for longer than the stream retries (the
    /// message starts with `player_core::REMOTE_LINK_LOST`). Playing again reloads the track where it stopped.
    RemoteLinkLost(String),
}

impl AudioError {
    /// The error of a load that a newer choice of track replaced (nothing is reported for it).
    pub fn superseded() -> Self {
        Self::FileOpen {
            path: PathBuf::new(),
            message: player_core::LOAD_SUPERSEDED.to_owned(),
        }
    }

    /// Whether this is [`superseded`](Self::superseded).
    pub fn is_superseded(&self) -> bool {
        matches!(self, Self::FileOpen { message, .. } if message == player_core::LOAD_SUPERSEDED)
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutputDevice(message) => {
                write!(f, "could not open the default output device: {message}")
            }
            Self::WorkerStart(message) => write!(f, "could not start the audio worker: {message}"),
            Self::WorkerStopped => f.write_str("the audio worker has stopped"),
            Self::CommandQueueFull => f.write_str("the audio command queue is full"),
            Self::CommandTimeout => {
                f.write_str("the audio worker did not acknowledge the command in time")
            }
            Self::UnsupportedPlatform => {
                f.write_str("the Windows audio backend is only available on Windows")
            }
            Self::FileOpen { path, message } => write!(f, "could not open {path:?}: {message}"),
            Self::UnsupportedFormat { path } => write!(f, "unsupported audio format: {path:?}"),
            Self::Decode { path, message } => write!(f, "could not decode {path:?}: {message}"),
            Self::Seek(message) => write!(f, "could not seek in the current track: {message}"),
            Self::Backend(message) => f.write_str(message),
            Self::BackendUnavailable => f.write_str("the audio backend is unavailable"),
            Self::NoTrackLoaded => f.write_str("no track is loaded"),
            Self::InvalidVolume => f.write_str("volume must be a finite value between 0.0 and 1.0"),
            Self::RemoteLinkLost(message) => f.write_str(message),
        }
    }
}

impl Error for AudioError {}

/// Health of the native output stream owned by a backend. The worker polls it
/// on every tick and rebuilds the backend when the stream is gone or the
/// system default output endpoint has moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputStatus {
    Healthy,
    /// The stream failed (device invalidated or removed, or it stopped
    /// requesting audio) and must be rebuilt.
    Lost(String),
    /// The stream still works but the system default output device changed.
    DefaultDeviceChanged,
}

/// Synchronous backend operations. Implementations are created and called only
/// by the worker thread, so an application can replace Rodio without changing
/// the IPC-facing handle.
/// Checks, on a helper thread, that a file can be opened the way [`AudioBackend::load`] will open it. It must not touch
/// the track that is loaded.
pub type TrackProbe = Arc<dyn Fn(&Path) -> Result<(), AudioError> + Send + Sync>;

pub trait AudioBackend: 'static {
    /// Load a file and leave it ready but paused. Return its duration if known. When the file cannot be opened the
    /// track that was loaded before stays as it was (a track is switched only after the new one is open, ADR 0036).
    fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError>;
    /// The check the worker runs on a helper thread before it asks this backend to [`load`](Self::load) a file, so the
    /// current track keeps playing and the worker keeps answering while a file on a server is opened. `None`: the
    /// worker loads directly.
    fn probe(&self) -> Option<TrackProbe> {
        None
    }
    fn play(&mut self) -> Result<(), AudioError>;
    fn pause(&mut self) -> Result<(), AudioError>;
    fn stop(&mut self) -> Result<(), AudioError>;
    /// Seek and return the actual position reached by the backend.
    fn seek(&mut self, position: Duration) -> Result<Duration, AudioError>;
    fn set_volume(&mut self, volume: f32) -> Result<(), AudioError>;
    fn position(&self) -> Duration;
    /// [`position`](Self::position) with when the audio thread measured it (where it took the audio), so a snapshot
    /// can advance it to the moment it is read (ADR 0028). The measurement is dropped whenever the position jumps
    /// (load, seek, play, pause, stop, a rebuilt output) until the audio thread has taken audio again. Default: no
    /// measurement.
    fn position_reading(&self) -> PositionReading {
        PositionReading {
            position: self.position(),
            measured: None,
        }
    }
    fn is_empty(&self) -> bool;
    /// Return a runtime output failure, if the backend has observed one.
    fn take_error(&mut self) -> Option<AudioError> {
        None
    }
    /// Load a file paused at `position`; used when rebuilding the output.
    /// Returns the duration and the position actually reached.
    fn load_at(
        &mut self,
        path: &Path,
        position: Duration,
    ) -> Result<(Option<Duration>, Duration), AudioError> {
        let duration = self.load(path)?;
        let target = duration.map_or(position, |duration| position.min(duration));
        if target.is_zero() {
            return Ok((duration, Duration::ZERO));
        }
        let actual = self.seek(target).unwrap_or(Duration::ZERO);
        Ok((duration, actual))
    }
    /// Switch the resampling mode. A live track continues from its current
    /// position with its play/pause state and volume.
    fn set_resampling_mode(&mut self, _mode: ResamplingMode) -> Result<(), AudioError> {
        Ok(())
    }
    /// Turn Sony DSEE HX streaming on or off. A loaded track restarts at its
    /// current position. Stereo at or below 48 kHz enters. Higher rates do not.
    fn set_dsee_hx(&mut self, _enabled: bool) -> Result<(), AudioError> {
        Ok(())
    }
    /// Apply new DSD settings. A change of output rate restarts a loaded DSD track at its current position; the gain
    /// is followed live.
    fn set_dsd_settings(&mut self, _settings: DsdSettings) -> Result<(), AudioError> {
        Ok(())
    }
    /// Apply the chosen output devices (the first enabled one is the main output, the others mirror it). A live
    /// track keeps playing; only a change of the main device or its channel map restarts it at its position.
    fn set_output_devices(
        &mut self,
        _devices: Vec<output_devices::OutputDeviceSetting>,
    ) -> Result<(), AudioError> {
        Ok(())
    }
    /// Current sample-rate path, for status display.
    fn resampling_info(&self) -> Option<ResamplingInfo> {
        None
    }
    /// The queue has ended: give the output device back to other programs once the last audio is out (exclusive
    /// mode; a shared stream holds nothing). The track stays ended where it is. A track that is followed by the
    /// next one never gets here, so its open stream carries on.
    fn release_output(&mut self) {}
    /// Report whether the output stream must be rebuilt. Must not block.
    fn output_status(&mut self) -> OutputStatus {
        match self.take_error() {
            Some(error) => OutputStatus::Lost(error.to_string()),
            None => OutputStatus::Healthy,
        }
    }
}

/// Cloneable, non-blocking control surface for one playback worker.
#[derive(Clone)]
pub struct PlayerHandle {
    inner: Arc<PlayerInner>,
}

struct PlayerInner {
    commands: SyncSender<QueuedCommand>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    events: Mutex<Receiver<AudioEvent>>,
    /// Told every state change at once (see [`PlayerHandle::set_state_listener`]).
    state_listener: Arc<RwLock<Option<StateListener>>>,
    accounting: Arc<PlaybackAccountingShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// Disconnects when the worker thread finishes, so shutdown can wait
    /// with a deadline instead of joining a stuck thread forever.
    worker_exited: Mutex<Receiver<()>>,
    /// Shared with the native backend factory; `None` for injected backends.
    resampling: Option<Arc<ResamplingConfig>>,
    /// While the output is being rebuilt after a failed rebuild: when it is tried again (written by the worker).
    output_retry: Arc<Mutex<Option<output_devices::OutputRetryState>>>,
    /// Numbers the loads asked for, so the worker can drop one that a newer choice replaced.
    loads: player_core::LoadCounter,
}

/// Opaque identity assigned by the application to one TrackId for this
/// process. The audio worker never interprets it as a path or database key.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PlaybackAccountingId(u128);

impl PlaybackAccountingId {
    pub const fn new(value: u128) -> Self {
        Self(value)
    }

    pub const fn value(self) -> u128 {
        self.0
    }
}

/// Cumulative, retry-safe audio-thread listening checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackAccountingCheckpoint {
    pub id: PlaybackAccountingId,
    pub played_ms: u64,
    pub duration_ms: Option<u64>,
}

#[derive(Default)]
struct PlaybackAccountingState {
    counters: std::collections::HashMap<PlaybackAccountingId, PlaybackCounter>,
    dirty: std::collections::HashSet<PlaybackAccountingId>,
    flush_requested: bool,
}

#[derive(Default)]
struct PlaybackCounter {
    played_nanos: u128,
    acknowledged_ms: u64,
    duration_ms: Option<u64>,
    acknowledged_duration_ms: Option<u64>,
}

#[derive(Default)]
struct PlaybackAccountingShared {
    state: Mutex<PlaybackAccountingState>,
    changed: Condvar,
}

enum Command {
    Load(PathBuf, Option<PlaybackAccountingId>),
    LoadAndPlay(PathBuf, Option<PlaybackAccountingId>),
    LoadPreservingPlayback(PathBuf, Option<PlaybackAccountingId>),
    Play,
    Pause,
    Stop,
    Seek(Duration),
    SetVolume(f32),
    SetResampling(ResamplingMode),
    SetDseeHx(bool),
    SetDsdSettings(DsdSettings),
    SetOutputDevices(Vec<output_devices::OutputDeviceSetting>),
    SetOutputMode,
    CheckpointAccounting,
    ReleaseOutput,
    Shutdown,
}

/// A queued command acknowledgement. Submitting a request is non-blocking;
/// callers choose where to wait for the worker's authoritative post-command
/// snapshot.
pub struct CommandTicket {
    response: Receiver<Result<PlaybackSnapshot, AudioError>>,
}

impl CommandTicket {
    pub fn wait(self, timeout: Duration) -> Result<PlaybackSnapshot, AudioError> {
        match self.response.recv_timeout(timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(AudioError::CommandTimeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(AudioError::WorkerStopped),
        }
    }
}

impl PlayerHandle {
    /// Create the Windows Rodio/CPAL backend on a worker thread.
    pub fn new() -> Result<Self, AudioError> {
        Self::with_resampling(ResamplingMode::default())
    }

    /// Create the Windows Rodio/CPAL backend with an initial resampling mode.
    pub fn with_resampling(mode: ResamplingMode) -> Result<Self, AudioError> {
        Self::with_output(mode, false)
    }

    /// Create the backend with the saved resampling mode and DSEE HX switch.
    pub fn with_output(mode: ResamplingMode, dsee_hx: bool) -> Result<Self, AudioError> {
        Self::with_output_devices(mode, dsee_hx, Vec::new())
    }

    /// Like [`with_output`](Self::with_output), opening the chosen output devices from the start (empty: the system
    /// default).
    pub fn with_output_devices(
        mode: ResamplingMode,
        dsee_hx: bool,
        devices: Vec<output_devices::OutputDeviceSetting>,
    ) -> Result<Self, AudioError> {
        Self::with_output_options(mode, dsee_hx, devices, false)
    }

    /// Like [`with_output_devices`](Self::with_output_devices), starting in WASAPI exclusive mode when `exclusive`.
    pub fn with_output_options(
        mode: ResamplingMode,
        dsee_hx: bool,
        devices: Vec<output_devices::OutputDeviceSetting>,
        exclusive: bool,
    ) -> Result<Self, AudioError> {
        #[cfg(windows)]
        {
            let config = Arc::new(ResamplingConfig::new(mode, dsee_hx));
            config.set_devices(devices);
            config.set_exclusive(exclusive);
            let factory_config = Arc::clone(&config);
            Self::spawn(
                BackendSource::recoverable(move || {
                    // Exclusive mode (one device, bit-perfect) or the shared-mode mixer, as the setting says now.
                    if factory_config.exclusive() {
                        return Ok(
                            Box::new(exclusive::backend::ExclusiveBackend::new(Arc::clone(
                                &factory_config,
                            ))) as Box<dyn AudioBackend>,
                        );
                    }
                    Ok(Box::new(rodio_backend::RodioBackend::new(Arc::clone(
                        &factory_config,
                    ))?) as Box<dyn AudioBackend>)
                }),
                Some(config),
            )
        }

        #[cfg(not(windows))]
        {
            let _ = (mode, dsee_hx, devices, exclusive);
            Err(AudioError::UnsupportedPlatform)
        }
    }

    /// Spawn a worker with an injected backend factory. This is also useful for
    /// deterministic tests and for replacing the native backend later.
    pub fn with_backend_factory<F>(factory: F) -> Result<Self, AudioError>
    where
        F: FnOnce() -> Result<Box<dyn AudioBackend>, AudioError> + Send + 'static,
    {
        Self::spawn(BackendSource::once(factory), None)
    }

    /// Spawn a worker whose factory can be called again. When the backend
    /// reports a lost output stream or a default-device change, the worker
    /// drops it, creates a new one, and restores the current track, position,
    /// volume, and play/pause intent. While creation fails (no output device)
    /// the snapshot shows a recoverable `OutputDevice` error and the worker
    /// tries again by the shared retry rule (`player_output_rules`): on a device
    /// notification while an output device is there, and on every play/load
    /// command; never on a timer ([`output_retry_state`](Self::output_retry_state)).
    pub fn with_recoverable_backend_factory<F>(factory: F) -> Result<Self, AudioError>
    where
        F: FnMut() -> Result<Box<dyn AudioBackend>, AudioError> + Send + 'static,
    {
        Self::spawn(BackendSource::recoverable(factory), None)
    }

    fn spawn(
        source: BackendSource,
        resampling: Option<Arc<ResamplingConfig>>,
    ) -> Result<Self, AudioError> {
        let snapshot = Arc::new(RwLock::new(PlaybackSnapshot::default()));
        let worker_snapshot = Arc::clone(&snapshot);
        let (command_tx, command_rx) = mpsc::sync_channel(COMMAND_CAPACITY);
        let (event_tx, event_rx) = mpsc::sync_channel(EVENT_CAPACITY);
        let state_listener: Arc<RwLock<Option<StateListener>>> = Arc::new(RwLock::new(None));
        let event_tx = EventSink {
            tx: event_tx,
            listener: Arc::clone(&state_listener),
        };
        let accounting = Arc::new(PlaybackAccountingShared::default());
        let worker_accounting = Arc::clone(&accounting);
        let loads = player_core::LoadCounter::new();
        let worker_loads = loads.clone();
        let (exit_tx, exit_rx) = mpsc::sync_channel::<()>(0);
        let output_retry = Arc::clone(&source.retry_state);
        let worker = thread::Builder::new()
            .name("moe-audio-player".to_owned())
            .spawn(move || {
                // Dropped when the thread ends, including on panic.
                let _exit_signal = exit_tx;
                worker_loop(
                    source,
                    command_rx,
                    worker_snapshot,
                    event_tx,
                    worker_accounting,
                    worker_loads,
                )
            })
            .map_err(|error| AudioError::WorkerStart(error.to_string()))?;

        Ok(Self {
            inner: Arc::new(PlayerInner {
                commands: command_tx,
                snapshot,
                events: Mutex::new(event_rx),
                state_listener,
                accounting,
                worker: Mutex::new(Some(worker)),
                worker_exited: Mutex::new(exit_rx),
                resampling,
                output_retry,
                loads,
            }),
        })
    }

    /// Queue a local file for playback. The path is preserved as an OS path;
    /// it is not converted to a lossy UTF-8 string.
    pub fn load(&self, path: impl Into<PathBuf>) -> Result<(), AudioError> {
        self.enqueue(Command::Load(path.into(), None))
    }

    pub fn play(&self) -> Result<(), AudioError> {
        self.enqueue(Command::Play)
    }

    pub fn pause(&self) -> Result<(), AudioError> {
        self.enqueue(Command::Pause)
    }

    pub fn stop(&self) -> Result<(), AudioError> {
        self.enqueue(Command::Stop)
    }

    /// The queue has ended: let the output device go once the last audio has played (see
    /// [`AudioBackend::release_output`]). The snapshot is not touched.
    pub fn release_output(&self) -> Result<(), AudioError> {
        self.enqueue(Command::ReleaseOutput)
    }

    /// Queue a seek request. The worker clamps it to the known duration.
    pub fn seek(&self, position: Duration) -> Result<(), AudioError> {
        self.enqueue(Command::Seek(position))
    }

    /// Queue a linear volume change in the range `0.0..=1.0`.
    pub fn set_volume(&self, volume: f32) -> Result<(), AudioError> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(AudioError::InvalidVolume);
        }
        self.enqueue(Command::SetVolume(volume))
    }

    /// How many loads have been asked for so far. A walk over the queue compares it before each entry, so it stops
    /// once the user has chosen a track of their own.
    pub fn loads_requested(&self) -> u64 {
        self.inner.loads.requested()
    }

    /// Whether a load has been asked for that the worker has not dealt with yet.
    pub fn load_in_flight(&self) -> bool {
        self.inner.loads.in_flight()
    }

    pub fn request_play(&self) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::Play)
    }

    /// Atomically load and start a track as one bounded worker command.
    pub fn request_load_and_play(
        &self,
        path: impl Into<PathBuf>,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::LoadAndPlay(path.into(), None))
    }

    /// Load a track paused while associating all subsequent audio accounting
    /// with the caller's opaque per-track identity.
    pub fn request_load_accounted(
        &self,
        path: impl Into<PathBuf>,
        accounting_id: PlaybackAccountingId,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::Load(path.into(), Some(accounting_id)))
    }

    pub fn request_load_and_play_accounted(
        &self,
        path: impl Into<PathBuf>,
        accounting_id: PlaybackAccountingId,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::LoadAndPlay(path.into(), Some(accounting_id)))
    }

    /// Load a selected track while preserving the playback intent observed by
    /// the worker when this command executes. An empty player starts the first
    /// selected track; a paused/ready/restored player stays nonplaying.
    pub fn request_load_preserving_playback(
        &self,
        path: impl Into<PathBuf>,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::LoadPreservingPlayback(path.into(), None))
    }

    pub fn request_load_preserving_playback_accounted(
        &self,
        path: impl Into<PathBuf>,
        accounting_id: PlaybackAccountingId,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::LoadPreservingPlayback(
            path.into(),
            Some(accounting_id),
        ))
    }

    pub fn request_pause(&self) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::Pause)
    }

    pub fn request_seek(&self, position: Duration) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::Seek(position))
    }

    pub fn request_set_volume(&self, volume: f32) -> Result<CommandTicket, AudioError> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(AudioError::InvalidVolume);
        }
        self.enqueue_with_ack(Command::SetVolume(volume))
    }

    /// Switch the resampling mode. A loaded track continues from its current
    /// position with its play/pause state; an output rebuilt later (device
    /// change) keeps the new mode.
    pub fn request_set_resampling(
        &self,
        mode: ResamplingMode,
    ) -> Result<CommandTicket, AudioError> {
        let ticket = self.enqueue_with_ack(Command::SetResampling(mode))?;
        if let Some(config) = self.inner.resampling.as_ref() {
            config.set_mode(mode);
        }
        Ok(ticket)
    }

    /// Enable or disable DSEE HX. A loaded track continues from its position.
    /// Stereo at or below 48 kHz enters. Rates above 48 kHz do not.
    pub fn request_set_dsee_hx(&self, enabled: bool) -> Result<CommandTicket, AudioError> {
        if let Some(config) = self.inner.resampling.as_ref() {
            config.set_dsee_hx(enabled);
        }
        self.enqueue_with_ack(Command::SetDseeHx(enabled))
    }

    /// Set the DSD settings right away, without touching the loaded track (for start-up).
    pub fn configure_dsd(&self, settings: DsdSettings) {
        if let Some(config) = self.inner.resampling.as_ref() {
            config.dsd.set(settings);
        }
    }

    /// Change the DSD settings. The gain follows smoothly while a track plays; a new output rate restarts a loaded
    /// DSD track from its position.
    pub fn request_set_dsd_settings(
        &self,
        settings: DsdSettings,
    ) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::SetDsdSettings(settings))
    }

    /// Set the chosen output devices right away, without touching the loaded track (for start-up).
    pub fn configure_output_devices(&self, devices: Vec<output_devices::OutputDeviceSetting>) {
        if let Some(config) = self.inner.resampling.as_ref() {
            config.set_devices(devices);
        }
    }

    /// Change the output devices; mirrors open in the background and the main output is rebuilt when its device
    /// changed.
    pub fn request_set_output_devices(
        &self,
        devices: Vec<output_devices::OutputDeviceSetting>,
    ) -> Result<CommandTicket, AudioError> {
        if let Some(config) = self.inner.resampling.as_ref() {
            config.set_devices(devices.clone());
        }
        self.enqueue_with_ack(Command::SetOutputDevices(devices))
    }

    /// Switch between WASAPI exclusive mode and the shared-mode mixer. The worker rebuilds its backend, and the
    /// current track, position, volume and play state carry over.
    pub fn request_set_exclusive(&self, exclusive: bool) -> Result<CommandTicket, AudioError> {
        if let Some(config) = self.inner.resampling.as_ref() {
            config.set_exclusive(exclusive);
        }
        self.enqueue_with_ack(Command::SetOutputMode)
    }

    /// While no output could be rebuilt (no device, the device failed to open): when the rebuild is tried again, by
    /// the shared retry rule. `None` while an output plays.
    pub fn output_retry_state(&self) -> Option<output_devices::OutputRetryState> {
        *self
            .inner
            .output_retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What every chosen device is doing right now (playing, opening, lost and why).
    pub fn output_device_status(&self) -> Vec<output_devices::OutputDeviceStatus> {
        self.inner
            .resampling
            .as_ref()
            .map_or_else(Vec::new, |config| {
                config
                    .device_status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            })
    }

    /// Sample and request persistence of the final active playback interval
    /// without changing its state.
    pub fn request_playback_accounting_checkpoint(&self) -> Result<CommandTicket, AudioError> {
        self.enqueue_with_ack(Command::CheckpointAccounting)
    }

    /// Return the most recent playback snapshot. Audio operations never hold
    /// this lock while opening files, decoding, or talking to the device.
    pub fn snapshot(&self) -> PlaybackSnapshot {
        read_snapshot(&self.inner.snapshot)
    }

    /// Read all counters whose cumulative value or duration has not yet been
    /// acknowledged by the persistence worker. Reading never clears data.
    pub fn playback_accounting_checkpoints(&self) -> Vec<PlaybackAccountingCheckpoint> {
        accounting_checkpoints(&self.inner.accounting)
    }

    /// Acknowledge only the exact checkpoint accepted by the database. Newer
    /// audio-thread progress remains pending for the next batch.
    pub fn acknowledge_playback_accounting(
        &self,
        id: PlaybackAccountingId,
        played_ms: u64,
        duration_ms: Option<u64>,
    ) {
        acknowledge_accounting(&self.inner.accounting, id, played_ms, duration_ms);
    }

    /// Wait until an audio boundary requests an immediate persistence pass or
    /// until the caller's bounded periodic interval expires.
    pub fn wait_for_playback_accounting_flush(&self, timeout: Duration) -> bool {
        let mut state = self
            .inner
            .accounting
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.flush_requested {
            let (next, _) = self
                .inner
                .accounting
                .changed
                .wait_timeout(state, timeout)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
        let requested = state.flush_requested;
        state.flush_requested = false;
        requested
    }

    pub fn request_playback_accounting_flush(&self) {
        let mut state = self
            .inner
            .accounting
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.flush_requested = true;
        self.inner.accounting.changed.notify_one();
    }

    /// Tells `listener` every later state change as it happens (on the audio worker; `None` stops it). The state at
    /// the time of the call is in [`Self::snapshot`]: read it after setting the listener, so no change is missed.
    pub fn set_state_listener(&self, listener: Option<StateListener>) {
        *self
            .inner
            .state_listener
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = listener;
    }

    /// Drain one pending state/error notification without waiting.
    pub fn try_recv_event(&self) -> Option<AudioEvent> {
        self.inner
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv()
            .ok()
    }

    fn enqueue(&self, command: Command) -> Result<(), AudioError> {
        self.enqueue_message(command, None)
    }

    fn enqueue_with_ack(&self, command: Command) -> Result<CommandTicket, AudioError> {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.enqueue_message(command, Some(response_tx))?;
        Ok(CommandTicket {
            response: response_rx,
        })
    }

    fn enqueue_message(
        &self,
        command: Command,
        acknowledgement: Option<SyncSender<Result<PlaybackSnapshot, AudioError>>>,
    ) -> Result<(), AudioError> {
        let load_number = if matches!(
            command,
            Command::Load(..) | Command::LoadAndPlay(..) | Command::LoadPreservingPlayback(..)
        ) {
            self.inner.loads.note_requested()
        } else {
            0
        };
        match self.inner.commands.try_send(QueuedCommand {
            command,
            acknowledgement,
            load_number,
        }) {
            Ok(()) => Ok(()),
            Err(error) => {
                // A load that never reached the worker is not waiting for anything.
                if load_number != 0 {
                    self.inner.loads.note_finished();
                }
                Err(match error {
                    TrySendError::Full(_) => AudioError::CommandQueueFull,
                    TrySendError::Disconnected(_) => AudioError::WorkerStopped,
                })
            }
        }
    }
}

struct QueuedCommand {
    command: Command,
    acknowledgement: Option<SyncSender<Result<PlaybackSnapshot, AudioError>>>,
    /// The number of a load command (`LoadCounter::note_requested`), 0 for any other.
    load_number: u64,
}

impl Drop for PlayerInner {
    fn drop(&mut self) {
        // Shutdown is bounded: a worker stuck inside a backend call must not
        // keep the application from closing.
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        let mut shutdown = QueuedCommand {
            command: Command::Shutdown,
            acknowledgement: None,
            load_number: 0,
        };
        loop {
            match self.commands.try_send(shutdown) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(message)) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    shutdown = message;
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        let Some(worker) = self
            .worker
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        let exited = self
            .worker_exited
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .recv_timeout(remaining);
        match exited {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = worker.join();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Detach; the worker exits on its own once the backend call
                // returns and it observes the closed command channel.
                eprintln!("audio worker did not stop within {SHUTDOWN_TIMEOUT:?}; detaching it");
            }
        }
    }
}

type BackendFactory = Box<dyn FnMut() -> Result<Box<dyn AudioBackend>, AudioError> + Send>;

/// Counts device notifications (replaceable in tests).
type DeviceGeneration = Arc<dyn Fn() -> u64 + Send + Sync>;
/// Whether there is an output device to rebuild on right now; `None` = unknown (replaceable in tests).
type OutputPresence = Arc<dyn Fn() -> Option<bool> + Send + Sync>;
/// Milliseconds on a monotonic clock for the retry rule (replaceable in tests).
type RetryClock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct BackendSource {
    factory: BackendFactory,
    /// Only factories that can be called again support output recovery.
    recoverable: bool,
    device_generation: DeviceGeneration,
    output_presence: OutputPresence,
    clock: RetryClock,
    /// Where the worker publishes the rebuild's retry state (read by [`PlayerHandle::output_retry_state`]).
    retry_state: Arc<Mutex<Option<output_devices::OutputRetryState>>>,
}

fn real_device_generation() -> DeviceGeneration {
    #[cfg(windows)]
    {
        Arc::new(device_notify::device_change_generation)
    }
    #[cfg(not(windows))]
    {
        Arc::new(|| 0)
    }
}

fn real_output_presence() -> OutputPresence {
    #[cfg(windows)]
    {
        Arc::new(|| Some(rodio_backend::default_output_device_id().is_some()))
    }
    #[cfg(not(windows))]
    {
        Arc::new(|| None)
    }
}

fn real_retry_clock() -> RetryClock {
    let epoch = Instant::now();
    Arc::new(move || epoch.elapsed().as_millis() as u64)
}

impl BackendSource {
    fn once<F>(factory: F) -> Self
    where
        F: FnOnce() -> Result<Box<dyn AudioBackend>, AudioError> + Send + 'static,
    {
        let mut factory = Some(factory);
        Self {
            factory: Box::new(move || match factory.take() {
                Some(factory) => factory(),
                None => Err(AudioError::BackendUnavailable),
            }),
            recoverable: false,
            device_generation: real_device_generation(),
            output_presence: real_output_presence(),
            clock: real_retry_clock(),
            retry_state: Arc::new(Mutex::new(None)),
        }
    }

    fn recoverable<F>(factory: F) -> Self
    where
        F: FnMut() -> Result<Box<dyn AudioBackend>, AudioError> + Send + 'static,
    {
        Self {
            factory: Box::new(factory),
            recoverable: true,
            device_generation: real_device_generation(),
            output_presence: real_output_presence(),
            clock: real_retry_clock(),
            retry_state: Arc::new(Mutex::new(None)),
        }
    }

    /// Replace the device-notification counter, the presence probe and the clock (tests).
    #[cfg(test)]
    fn watching(
        mut self,
        device_generation: DeviceGeneration,
        output_presence: OutputPresence,
        clock: RetryClock,
    ) -> Self {
        self.device_generation = device_generation;
        self.output_presence = output_presence;
        self.clock = clock;
        self
    }

    fn create(&mut self) -> Result<Box<dyn AudioBackend>, AudioError> {
        (self.factory)()
    }
}

/// Resume point captured when the output stream was lost.
struct OutputRecovery {
    prior_state: PlaybackState,
    position: Duration,
    volume: f32,
    lost_at: Instant,
}

impl OutputRecovery {
    fn new(prior_state: PlaybackState, position: Duration, volume: f32, now: Instant) -> Self {
        Self {
            prior_state,
            position,
            volume,
            lost_at: now,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryTrigger {
    Background,
    Command,
}

struct OutputSupervisor {
    source: BackendSource,
    recovery: Option<OutputRecovery>,
    /// The shared retry rule for a rebuild that failed: tried again on a device notification (when an output device
    /// is there), a play or a load, never on a timer.
    retry: output_devices::OutputRetry,
    unrecoverable_failure_reported: bool,
    /// Last mode requested through `SetResampling`; applied to every rebuilt
    /// backend before its track is restored.
    resampling_mode: Option<ResamplingMode>,
}

fn worker_loop(
    mut source: BackendSource,
    commands: Receiver<QueuedCommand>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    events: EventSink,
    accounting: Arc<PlaybackAccountingShared>,
    loads: player_core::LoadCounter,
) {
    let mut retry = output_devices::OutputRetry::new((source.device_generation)());
    let mut backend = match source.create() {
        Ok(mut backend) => {
            if let Err(error) = backend.set_volume(1.0) {
                set_error(&snapshot, &events, error);
                None
            } else {
                set_state(&snapshot, &events, PlaybackState::Empty);
                Some(backend)
            }
        }
        Err(error) => {
            record_rebuild_failure(&mut retry, &error);
            set_error(&snapshot, &events, error);
            None
        }
    };
    let mut current_path: Option<PathBuf> = None;
    let mut meter = PlaybackMeter::new(Arc::clone(&accounting));
    // No output at start: rebuilt on the next device notification (or play / load), by the shared retry rule.
    let initial_recovery = (backend.is_none() && source.recoverable)
        .then(|| OutputRecovery::new(PlaybackState::Empty, Duration::ZERO, 1.0, Instant::now()));
    let mut supervisor = OutputSupervisor {
        source,
        retry,
        recovery: initial_recovery,
        unrecoverable_failure_reported: false,
        resampling_mode: None,
    };

    // A load whose file is being checked on a helper thread while the current track keeps playing (ADR 0036).
    let mut pending: Option<PendingLoad> = None;

    loop {
        match commands.recv_timeout(POSITION_POLL_INTERVAL) {
            Ok(queued) if matches!(queued.command, Command::Shutdown) => {
                sample_before_command(&mut meter, &mut backend, &snapshot);
                meter.request_flush();
                break;
            }
            Ok(queued) => {
                // Sample the old identity before a command can pause, seek,
                // stop, or replace it. AudioEvent delivery is intentionally
                // not involved in the accounting path.
                sample_before_command(&mut meter, &mut backend, &snapshot);
                if let Command::SetResampling(mode) = &queued.command {
                    supervisor.resampling_mode = Some(*mode);
                }
                let queued = if queued.load_number != 0 {
                    // The newest choice of track replaces the one whose file is still being checked.
                    if let Some(older) = pending.take() {
                        older.abandon_with(AudioError::superseded(), &loads);
                    }
                    match start_probe(queued, &backend, &supervisor, &loads) {
                        Ok(started) => {
                            pending = Some(started);
                            None
                        }
                        Err(queued) => Some(queued),
                    }
                } else {
                    if matches!(queued.command, Command::Stop) {
                        // Stopping ends the choice of a track whose file was still being checked.
                        if let Some(older) = pending.take() {
                            older.abandon_with(AudioError::superseded(), &loads);
                        }
                    }
                    Some(queued)
                };
                if let Some(queued) = queued {
                    run_queued(
                        queued,
                        &loads,
                        &mut supervisor,
                        &mut backend,
                        &mut current_path,
                        &mut meter,
                        &snapshot,
                        &events,
                    );
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(waiting) = pending.take() {
            match waiting.poll() {
                PendingPoll::Waiting(still) => pending = Some(still),
                // The file opens: only now does the player switch to it.
                PendingPoll::Opens(queued) => {
                    sample_before_command(&mut meter, &mut backend, &snapshot);
                    run_queued(
                        queued,
                        &loads,
                        &mut supervisor,
                        &mut backend,
                        &mut current_path,
                        &mut meter,
                        &snapshot,
                        &events,
                    );
                }
                // The file does not open: nothing changes, only the caller is told.
                PendingPoll::Failed(queued, error) => {
                    loads.note_finished();
                    if let Some(acknowledgement) = queued.acknowledgement {
                        let _ = acknowledgement.try_send(Err(error));
                    }
                }
            }
        }
        supervise_output(
            &mut supervisor,
            &mut backend,
            &mut current_path,
            &mut meter,
            &snapshot,
            &events,
        );
        update_position(&mut backend, &snapshot, &events, &mut meter);
    }
}

/// Run one queued command on the worker and answer its ticket. A load is numbered (`LoadCounter`).
#[allow(clippy::too_many_arguments)]
fn run_queued(
    queued: QueuedCommand,
    loads: &player_core::LoadCounter,
    supervisor: &mut OutputSupervisor,
    backend: &mut Option<Box<dyn AudioBackend>>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
) {
    // A load that a newer one has already replaced is not started; one that is replaced while it opens a
    // remote file gives up at its next read (`player_core::begin_load`).
    let superseded_before_start =
        queued.load_number != 0 && !player_core::begin_load(loads, queued.load_number);
    let result = if superseded_before_start {
        Err(AudioError::superseded())
    } else if backend.is_none() && supervisor.recovery.is_some() {
        handle_command_during_recovery(
            queued.command,
            supervisor,
            backend,
            current_path,
            meter,
            snapshot,
            events,
        )
    } else {
        handle_command(
            queued.command,
            backend,
            current_path,
            meter,
            snapshot,
            events,
        )
    };
    if queued.load_number != 0 {
        player_core::end_load();
        loads.note_finished();
    }
    update_position(backend, snapshot, events, meter);
    if let Some(acknowledgement) = queued.acknowledgement {
        let response = result.map(|()| read_snapshot(snapshot));
        let _ = acknowledgement.try_send(response);
    }
}

/// The longest a file on a server is given to open before the choice of it is dropped (a server that neither answers
/// nor refuses). The application waits a little longer for the answer.
#[cfg(not(test))]
const LOAD_PREPARE_DEADLINE: Duration = Duration::from_secs(15);
#[cfg(test)]
const LOAD_PREPARE_DEADLINE: Duration = Duration::from_millis(300);

/// A load of a remote file whose check runs on a helper thread: the worker goes on serving the track that plays, and
/// switches only once the file has been opened (ADR 0036).
struct PendingLoad {
    queued: QueuedCommand,
    outcome: Receiver<Result<(), AudioError>>,
    started: Instant,
    /// Ends the reads of the helper thread when the choice is dropped.
    abandoned: Arc<AtomicBool>,
}

enum PendingPoll {
    Waiting(PendingLoad),
    Opens(QueuedCommand),
    Failed(QueuedCommand, AudioError),
}

fn load_path(command: &Command) -> Option<&Path> {
    match command {
        Command::Load(path, _)
        | Command::LoadAndPlay(path, _)
        | Command::LoadPreservingPlayback(path, _) => Some(path),
        _ => None,
    }
}

/// Check a remote file on a helper thread. Gives the command back when it is to be run directly (a local file, no
/// backend to ask, or an output being rebuilt).
fn start_probe(
    queued: QueuedCommand,
    backend: &Option<Box<dyn AudioBackend>>,
    supervisor: &OutputSupervisor,
    loads: &player_core::LoadCounter,
) -> Result<PendingLoad, QueuedCommand> {
    let Some(path) = load_path(&queued.command).filter(|path| remote_input::is_remote(path)) else {
        return Err(queued);
    };
    let probe = match backend.as_ref().map(|backend| backend.probe()) {
        Some(Some(probe)) if supervisor.recovery.is_none() => probe,
        _ => return Err(queued),
    };
    let (outcome_tx, outcome_rx) = mpsc::sync_channel(1);
    let abandoned = Arc::new(AtomicBool::new(false));
    let (path, number, counter, flag) = (
        path.to_path_buf(),
        queued.load_number,
        loads.clone(),
        Arc::clone(&abandoned),
    );
    let spawned = thread::Builder::new()
        .name("moe-audio-probe".to_owned())
        .spawn(move || {
            let result = if player_core::begin_load_abandonable(&counter, number, flag) {
                let result = remote_input::probing(|| probe(&path));
                player_core::end_load();
                result
            } else {
                Err(AudioError::superseded())
            };
            let _ = outcome_tx.send(result);
        });
    match spawned {
        Ok(_) => Ok(PendingLoad {
            queued,
            outcome: outcome_rx,
            started: Instant::now(),
            abandoned,
        }),
        Err(_) => Err(queued),
    }
}

impl PendingLoad {
    /// Answer the load with `error` and drop it; its helper thread stops reading.
    fn abandon_with(self, error: AudioError, loads: &player_core::LoadCounter) {
        self.abandoned.store(true, AtomicOrdering::SeqCst);
        loads.note_finished();
        if let Some(acknowledgement) = self.queued.acknowledgement {
            let _ = acknowledgement.try_send(Err(error));
        }
    }

    fn poll(self) -> PendingPoll {
        match self.outcome.try_recv() {
            Ok(Ok(())) => PendingPoll::Opens(self.queued),
            Ok(Err(error)) => PendingPoll::Failed(self.queued, error),
            Err(mpsc::TryRecvError::Disconnected) => {
                let error = AudioError::FileOpen {
                    path: load_path(&self.queued.command)
                        .map(Path::to_path_buf)
                        .unwrap_or_default(),
                    message: "the file check stopped unexpectedly".to_owned(),
                };
                PendingPoll::Failed(self.queued, error)
            }
            Err(mpsc::TryRecvError::Empty) => {
                if self.started.elapsed() < LOAD_PREPARE_DEADLINE {
                    return PendingPoll::Waiting(self);
                }
                self.abandoned.store(true, AtomicOrdering::SeqCst);
                let error = AudioError::FileOpen {
                    path: load_path(&self.queued.command)
                        .map(Path::to_path_buf)
                        .unwrap_or_default(),
                    message: player_core::REMOTE_UNREACHABLE.to_owned(),
                };
                PendingPoll::Failed(self.queued, error)
            }
        }
    }
}

/// Detect a lost stream or a default-device change and drive the rebuild.
/// Runs on the worker between commands; no lock is held across backend calls.
fn supervise_output(
    supervisor: &mut OutputSupervisor,
    backend: &mut Option<Box<dyn AudioBackend>>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
) {
    if supervisor.recovery.is_none() {
        if supervisor.unrecoverable_failure_reported {
            return;
        }
        let Some(active) = backend.as_mut() else {
            return;
        };
        let reason = match active.output_status() {
            OutputStatus::Healthy => return,
            OutputStatus::Lost(reason) => reason,
            OutputStatus::DefaultDeviceChanged => "the default output device changed".to_owned(),
        };
        if !supervisor.source.recoverable {
            supervisor.unrecoverable_failure_reported = true;
            set_error(
                snapshot,
                events,
                AudioError::Backend(format!("output stream failed: {reason}")),
            );
            return;
        }

        let current = read_snapshot(snapshot);
        let resumable = current_path.is_some()
            && matches!(
                current.state,
                PlaybackState::Playing
                    | PlaybackState::Paused
                    | PlaybackState::Ready
                    | PlaybackState::Error
            );
        let position = if resumable {
            let position = active.position();
            current
                .duration
                .map_or(position, |duration| position.min(duration))
        } else {
            current.position
        };
        let now = Instant::now();
        meter.observe(current.state, position, current.duration, now);
        meter.reset_anchor(PlaybackState::Paused, position);
        // The Rodio backend hands stream teardown to a disposal thread.
        drop(backend.take());
        update_snapshot(snapshot, events, |state| state.position = position);
        eprintln!("audio output lost ({reason}); rebuilding on the default device");
        supervisor.recovery = Some(OutputRecovery::new(
            current.state,
            position,
            current.volume,
            now,
        ));
        // The rebuild itself is the change and runs at once; only after it fails does the shared retry rule decide
        // when to try again. Notifications up to now belong to this loss.
        supervisor.retry.clear();
        supervisor
            .retry
            .sync_generation((supervisor.source.device_generation)());
        let outcome = attempt_output_recovery(
            RecoveryTrigger::Background,
            supervisor,
            backend,
            current_path,
            meter,
            snapshot,
            events,
        );
        if let Err(error) = outcome {
            record_rebuild_failure(&mut supervisor.retry, &error);
        }
        publish_rebuild_retry(supervisor);
        return;
    }

    if supervisor.recovery.is_none() {
        return;
    }
    // Waiting for an output: a device notification since the last look is the rule's `devicesChanged` trigger, with
    // whether an output device is there now (asked only then); otherwise a deferred try may have come due. This check
    // is the worker's existing status poll; there is no timer.
    let now = (supervisor.source.clock)();
    let generation = (supervisor.source.device_generation)();
    let presence = Arc::clone(&supervisor.source.output_presence);
    supervisor
        .retry
        .observe_devices(generation, now, || presence());
    if supervisor.retry.due(now) {
        let outcome = attempt_output_recovery(
            RecoveryTrigger::Background,
            supervisor,
            backend,
            current_path,
            meter,
            snapshot,
            events,
        );
        let now = (supervisor.source.clock)();
        supervisor.retry.attempted(
            now,
            outcome.map_err(|error| {
                let reason = error.to_string();
                let class = output_devices::classify_shared_open_failure(&reason);
                (reason, class)
            }),
        );
        if supervisor.recovery.is_none() {
            supervisor.retry.clear();
        }
        publish_rebuild_retry(supervisor);
    }
}

/// A rebuild failed outside a try the rule allowed (the first rebuild after a loss, the start without a device).
fn record_rebuild_failure(retry: &mut output_devices::OutputRetry, error: &AudioError) {
    let reason = error.to_string();
    let class = output_devices::classify_shared_open_failure(&reason);
    retry.record_failure(reason, class);
}

/// Tell [`PlayerHandle::output_retry_state`] what the rebuild waits for.
fn publish_rebuild_retry(supervisor: &OutputSupervisor) {
    let state = supervisor
        .recovery
        .as_ref()
        .and_then(|_| supervisor.retry.state());
    *supervisor
        .source
        .retry_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = state;
}

/// Create a new backend on the current default device and restore the
/// captured track state. `Err` means no backend could be created; a restore
/// failure (for example a vanished file) still installs the new backend and
/// is reported through the snapshot.
fn attempt_output_recovery(
    trigger: RecoveryTrigger,
    supervisor: &mut OutputSupervisor,
    backend: &mut Option<Box<dyn AudioBackend>>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
) -> Result<(), AudioError> {
    if supervisor.recovery.is_none() {
        return Ok(());
    }
    let mut restored = match supervisor.source.create() {
        Ok(restored) => restored,
        Err(error) => {
            // The caller reports the failure to the retry rule.
            let current = read_snapshot(snapshot);
            if current.last_error.as_ref() != Some(&error) {
                set_error(snapshot, events, error.clone());
            }
            return Err(error);
        }
    };
    let recovery = supervisor
        .recovery
        .take()
        .expect("recovery presence was checked above");
    let resume_playing = recovery.prior_state == PlaybackState::Playing
        && (trigger == RecoveryTrigger::Command
            || recovery.lost_at.elapsed() <= OUTPUT_RESUME_PLAYBACK_GRACE);
    if let Some(mode) = supervisor.resampling_mode {
        if let Err(error) = restored.set_resampling_mode(mode) {
            eprintln!("[audio] could not apply the resampling mode to the rebuilt output: {error}");
        }
    }
    let _ = restored.set_volume(recovery.volume);
    let outcome = restore_track(
        restored.as_mut(),
        current_path.as_deref(),
        &recovery,
        resume_playing,
    );
    *backend = Some(restored);
    match outcome {
        Ok((state, position, duration)) => {
            update_snapshot(snapshot, events, |snapshot| {
                snapshot.state = state;
                snapshot.position = position;
                if duration.is_some() {
                    snapshot.duration = duration;
                }
                snapshot.volume = recovery.volume;
                snapshot.last_error = None;
            });
            meter.reset_anchor(state, position);
        }
        Err(error) => {
            *current_path = None;
            meter.activate(None, None);
            set_error(snapshot, events, error);
        }
    }
    Ok(())
}

fn restore_track(
    backend: &mut dyn AudioBackend,
    path: Option<&Path>,
    recovery: &OutputRecovery,
    resume_playing: bool,
) -> Result<(PlaybackState, Duration, Option<Duration>), AudioError> {
    let Some(path) = path else {
        return Ok((PlaybackState::Empty, Duration::ZERO, None));
    };
    if matches!(
        recovery.prior_state,
        PlaybackState::Stopped | PlaybackState::Ended
    ) {
        // Play/seek from these states reload the file themselves.
        return Ok((recovery.prior_state, recovery.position, None));
    }
    let (duration, position) = backend.load_at(path, recovery.position)?;
    if resume_playing {
        backend.play()?;
        return Ok((PlaybackState::Playing, position, duration));
    }
    let state = if recovery.prior_state == PlaybackState::Ready && position.is_zero() {
        PlaybackState::Ready
    } else {
        PlaybackState::Paused
    };
    Ok((state, position, duration))
}

/// Commands that arrive while no output device is available. Play and load
/// retry the rebuild immediately and fail fast; the rest update the resume
/// point so the eventual rebuild honors them.
fn handle_command_during_recovery(
    command: Command,
    supervisor: &mut OutputSupervisor,
    backend: &mut Option<Box<dyn AudioBackend>>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
) -> Result<(), AudioError> {
    match command {
        Command::Play
        | Command::Load(_, _)
        | Command::LoadAndPlay(_, _)
        | Command::LoadPreservingPlayback(_, _) => {
            // A play is the rule's `resume` trigger, a load its `newTrack`: user triggers try at once, every time,
            // and reset the count of automatic failures.
            let trigger = if matches!(command, Command::Play) {
                player_output_rules::Trigger::Resume
            } else {
                player_output_rules::Trigger::NewTrack
            };
            let now = (supervisor.source.clock)();
            supervisor.retry.trigger(trigger, now, None);
            let outcome = attempt_output_recovery(
                RecoveryTrigger::Command,
                supervisor,
                backend,
                current_path,
                meter,
                snapshot,
                events,
            );
            let now = (supervisor.source.clock)();
            match &outcome {
                Ok(()) => supervisor.retry.clear(),
                Err(error) => {
                    let reason = error.to_string();
                    let class = output_devices::classify_shared_open_failure(&reason);
                    supervisor.retry.attempted(now, Err((reason, class)));
                }
            }
            publish_rebuild_retry(supervisor);
            outcome?;
            handle_command(command, backend, current_path, meter, snapshot, events)
        }
        Command::Pause => {
            if let Some(recovery) = supervisor.recovery.as_mut() {
                if recovery.prior_state == PlaybackState::Playing {
                    recovery.prior_state = PlaybackState::Paused;
                }
            }
            if current_path.is_some() {
                set_state(snapshot, events, PlaybackState::Paused);
            }
            Ok(())
        }
        Command::Stop => {
            if let Some(recovery) = supervisor.recovery.as_mut() {
                recovery.prior_state = if current_path.is_some() {
                    PlaybackState::Stopped
                } else {
                    PlaybackState::Empty
                };
                recovery.position = Duration::ZERO;
            }
            update_snapshot(snapshot, events, |snapshot| {
                snapshot.position = Duration::ZERO
            });
            Ok(())
        }
        Command::Seek(position) => {
            if current_path.is_none() {
                return Err(AudioError::NoTrackLoaded);
            }
            let duration = read_snapshot(snapshot).duration;
            let position = duration.map_or(position, |duration| position.min(duration));
            if let Some(recovery) = supervisor.recovery.as_mut() {
                recovery.position = position;
                if matches!(
                    recovery.prior_state,
                    PlaybackState::Stopped | PlaybackState::Ended
                ) {
                    recovery.prior_state = PlaybackState::Paused;
                }
            }
            update_snapshot(snapshot, events, |snapshot| snapshot.position = position);
            Ok(())
        }
        Command::SetVolume(volume) => {
            if let Some(recovery) = supervisor.recovery.as_mut() {
                recovery.volume = volume;
            }
            update_snapshot(snapshot, events, |snapshot| snapshot.volume = volume);
            Ok(())
        }
        // The worker already recorded the preference; the rebuilt backend gets it.
        Command::SetResampling(_)
        | Command::SetDseeHx(_)
        | Command::SetDsdSettings(_)
        | Command::SetOutputDevices(_)
        | Command::SetOutputMode => Ok(()),
        // A rebuilt backend opens nothing until a track plays.
        Command::ReleaseOutput => Ok(()),
        Command::CheckpointAccounting => {
            meter.request_flush();
            Ok(())
        }
        Command::Shutdown => Ok(()),
    }
}

/// Switch to another track (ADR 0036): the file is opened first, and only a successful open replaces what was loaded.
/// A file that cannot be opened changes nothing: the track that was loaded keeps playing, the snapshot (state, position,
/// duration, last error) stays as it was, and the listening accounting goes on. Only when nothing was loaded does the
/// snapshot say `Loading` while the file opens.
fn load_track(
    backend: &mut Box<dyn AudioBackend>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
    path: PathBuf,
    accounting_id: Option<PlaybackAccountingId>,
) -> Result<(), AudioError> {
    let prior = read_snapshot(snapshot);
    let nothing_loaded = current_path.is_none();
    if nothing_loaded {
        update_snapshot(snapshot, events, |state| {
            state.state = PlaybackState::Loading;
            state.position = Duration::ZERO;
            state.duration = None;
            state.last_error = None;
        });
    }
    match backend.load(&path) {
        Ok(duration) => {
            *current_path = Some(path);
            meter.activate(accounting_id, duration);
            update_snapshot(snapshot, events, |state| {
                state.state = PlaybackState::Ready;
                state.position = Duration::ZERO;
                state.duration = duration;
                state.last_error = None;
                state.ended_while_paused = false;
            });
            Ok(())
        }
        Err(error) => {
            if nothing_loaded {
                update_snapshot(snapshot, events, |state| {
                    state.state = prior.state;
                    state.position = prior.position;
                    state.duration = prior.duration;
                    state.last_error = prior.last_error.clone();
                });
            }
            Err(error)
        }
    }
}

fn handle_command(
    command: Command,
    backend: &mut Option<Box<dyn AudioBackend>>,
    current_path: &mut Option<PathBuf>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
) -> Result<(), AudioError> {
    if matches!(
        &command,
        Command::Load(_, _)
            | Command::LoadAndPlay(_, _)
            | Command::LoadPreservingPlayback(_, _)
            | Command::Pause
            | Command::Stop
            | Command::Seek(_)
            | Command::CheckpointAccounting
            | Command::Shutdown
    ) {
        meter.request_flush();
    }
    let Some(backend) = backend.as_mut() else {
        if matches!(command, Command::ReleaseOutput) {
            return Ok(());
        }
        let error = AudioError::BackendUnavailable;
        set_error(snapshot, events, error.clone());
        return Err(error);
    };

    match command {
        Command::Load(path, accounting_id) => {
            load_track(
                backend,
                current_path,
                meter,
                snapshot,
                events,
                path,
                accounting_id,
            )?;
        }
        Command::LoadAndPlay(path, accounting_id) => {
            load_track(
                backend,
                current_path,
                meter,
                snapshot,
                events,
                path,
                accounting_id,
            )?;
            if let Err(error) = backend.play() {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            set_state(snapshot, events, PlaybackState::Playing);
        }
        Command::LoadPreservingPlayback(path, accounting_id) => {
            // Sample intent on the audio worker, after earlier queued commands
            // (such as Pause) have completed. A Tauri-side snapshot would race
            // with the bounded actor queue.
            let prior = read_snapshot(snapshot);
            let prior_state = prior.state;
            // A track ended by a seek while paused: the next one stays paused (ADR 0036).
            let paused_end = prior_state == PlaybackState::Ended && prior.ended_while_paused;
            load_track(
                backend,
                current_path,
                meter,
                snapshot,
                events,
                path,
                accounting_id,
            )?;
            if matches!(prior_state, PlaybackState::Playing | PlaybackState::Empty) {
                if let Err(error) = backend.play() {
                    set_error(snapshot, events, error.clone());
                    return Err(error);
                }
                set_state(snapshot, events, PlaybackState::Playing);
            } else if prior_state == PlaybackState::Paused || paused_end {
                set_state(snapshot, events, PlaybackState::Paused);
            }
        }
        Command::Play => {
            let Some(path) = current_path.as_deref() else {
                let error = AudioError::NoTrackLoaded;
                set_error(snapshot, events, error.clone());
                return Err(error);
            };
            let current = read_snapshot(snapshot);
            let state = current.state;
            // Stopped because the server was gone: the decoder has ended, so load the track again where it stopped.
            let lost_at = matches!(current.last_error, Some(AudioError::RemoteLinkLost(_)))
                .then_some(current.position);
            if matches!(state, PlaybackState::Stopped | PlaybackState::Ended) || lost_at.is_some() {
                match backend.load(path) {
                    Ok(duration) => update_snapshot(snapshot, events, |state| {
                        state.position = Duration::ZERO;
                        state.duration = duration;
                    }),
                    Err(error) => {
                        set_error(snapshot, events, error.clone());
                        return Err(error);
                    }
                }
                if let Some(position) = lost_at.filter(|position| !position.is_zero()) {
                    match backend.seek(position) {
                        Ok(actual) => {
                            update_snapshot(snapshot, events, |state| state.position = actual)
                        }
                        Err(error) => {
                            set_error(snapshot, events, error.clone());
                            return Err(error);
                        }
                    }
                }
            }
            match backend.play() {
                Ok(()) => update_snapshot(snapshot, events, |state| {
                    state.state = PlaybackState::Playing;
                    state.last_error = None;
                }),
                Err(error) => {
                    set_error(snapshot, events, error.clone());
                    return Err(error);
                }
            }
        }
        Command::Pause => {
            let state = read_snapshot(snapshot).state;
            if state == PlaybackState::Playing {
                match backend.pause() {
                    Ok(()) => {
                        set_state(snapshot, events, PlaybackState::Paused);
                        meter.reset_anchor(PlaybackState::Paused, backend.position());
                    }
                    Err(error) => {
                        meter.reset_anchor(state, backend.position());
                        set_error(snapshot, events, error.clone());
                        return Err(error);
                    }
                }
            }
        }
        Command::Stop => match backend.stop() {
            Ok(()) => {
                let state = if current_path.is_some() {
                    PlaybackState::Stopped
                } else {
                    PlaybackState::Empty
                };
                update_snapshot(snapshot, events, |snapshot| {
                    snapshot.state = state;
                    snapshot.position = Duration::ZERO;
                    snapshot.last_error = None;
                });
                meter.reset_anchor(state, Duration::ZERO);
            }
            Err(error) => {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
        },
        Command::Seek(position) => {
            if current_path.is_none() {
                let error = AudioError::NoTrackLoaded;
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            let current = read_snapshot(snapshot);
            let state = current.state;
            // A seek to the end is the track ending, never an error (ADR 0036).
            if player_core::plan_seek(position, current.duration)
                == player_core::SeekPlan::EndOfTrack
            {
                end_track_by_seek(backend, meter, snapshot, events, current.duration, state);
                return Ok(());
            }
            let lost = matches!(current.last_error, Some(AudioError::RemoteLinkLost(_)));
            if matches!(state, PlaybackState::Stopped | PlaybackState::Ended) || lost {
                let path = current_path.as_deref().expect("checked above");
                match backend.load(path) {
                    Ok(duration) => update_snapshot(snapshot, events, |snapshot| {
                        snapshot.state = PlaybackState::Paused;
                        snapshot.position = Duration::ZERO;
                        snapshot.duration = duration;
                    }),
                    Err(error) => {
                        set_error(snapshot, events, error.clone());
                        return Err(error);
                    }
                }
            }
            let duration = read_snapshot(snapshot).duration;
            let requested = player_core::clamp_seek(position, duration);
            match backend.seek(requested) {
                Ok(actual_position) => {
                    update_snapshot(snapshot, events, |snapshot| {
                        snapshot.position = actual_position;
                        snapshot.last_error = None;
                    });
                    meter.reset_anchor(state, actual_position);
                }
                // The decoder cannot land in the last frames of the file: that is the end of the track.
                Err(AudioError::Seek(_))
                    if player_core::seek_failure_ends_track(requested, duration) =>
                {
                    end_track_by_seek(backend, meter, snapshot, events, duration, state);
                }
                Err(error) => {
                    meter.reset_anchor(state, backend.position());
                    set_error(snapshot, events, error.clone());
                    return Err(error);
                }
            }
        }
        Command::SetVolume(volume) => match backend.set_volume(volume) {
            Ok(()) => update_snapshot(snapshot, events, |snapshot| snapshot.volume = volume),
            Err(error) => {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
        },
        Command::SetResampling(mode) => {
            let state = read_snapshot(snapshot).state;
            if let Err(error) = backend.set_resampling_mode(mode) {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            if current_path.is_some()
                && matches!(
                    state,
                    PlaybackState::Ready | PlaybackState::Playing | PlaybackState::Paused
                )
            {
                // The track restarted from the captured position; report it
                // even while paused, when position polling is idle.
                let position = backend.position();
                update_snapshot(snapshot, events, |snapshot| {
                    snapshot.position = snapshot
                        .duration
                        .map_or(position, |duration| position.min(duration));
                });
                meter.reset_anchor(state, position);
            }
        }
        Command::SetDseeHx(enabled) => {
            let state = read_snapshot(snapshot).state;
            if let Err(error) = backend.set_dsee_hx(enabled) {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            if current_path.is_some()
                && matches!(
                    state,
                    PlaybackState::Ready | PlaybackState::Playing | PlaybackState::Paused
                )
            {
                let position = backend.position();
                update_snapshot(snapshot, events, |snapshot| {
                    snapshot.position = snapshot
                        .duration
                        .map_or(position, |duration| position.min(duration));
                });
                meter.reset_anchor(state, position);
            }
        }
        Command::SetDsdSettings(settings) => {
            let state = read_snapshot(snapshot).state;
            if let Err(error) = backend.set_dsd_settings(settings) {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            if current_path.is_some()
                && matches!(
                    state,
                    PlaybackState::Ready | PlaybackState::Playing | PlaybackState::Paused
                )
            {
                let position = backend.position();
                update_snapshot(snapshot, events, |snapshot| {
                    snapshot.position = snapshot
                        .duration
                        .map_or(position, |duration| position.min(duration));
                });
                meter.reset_anchor(state, position);
            }
        }
        Command::SetOutputDevices(devices) => {
            let state = read_snapshot(snapshot).state;
            if let Err(error) = backend.set_output_devices(devices) {
                set_error(snapshot, events, error.clone());
                return Err(error);
            }
            if current_path.is_some()
                && matches!(
                    state,
                    PlaybackState::Ready | PlaybackState::Playing | PlaybackState::Paused
                )
            {
                let position = backend.position();
                update_snapshot(snapshot, events, |snapshot| {
                    snapshot.position = snapshot
                        .duration
                        .map_or(position, |duration| position.min(duration));
                });
                meter.reset_anchor(state, position);
            }
        }
        // The preference is already in the shared config; the supervisor notices it through `output_status` and
        // rebuilds the backend.
        Command::SetOutputMode => {}
        Command::CheckpointAccounting => meter.request_flush(),
        Command::ReleaseOutput => backend.release_output(),
        Command::Shutdown => {}
    }
    Ok(())
}

/// Mirror the backend's sample-rate path into the snapshot.
fn sync_resampling_info(
    backend: Option<&dyn AudioBackend>,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
) {
    let info = backend.and_then(|backend| backend.resampling_info());
    let changed = snapshot
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .resampling
        != info;
    if changed {
        snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resampling = info;
    }
}

/// A seek reached the end of the track (ADR 0036): end it the way it ends on its own. The output stops, the snapshot
/// says `Ended` at the end with no error, and the host's natural-end walk over the queue takes it from there. When the
/// track was not playing, `ended_while_paused` tells the walk to load the next track paused.
fn end_track_by_seek(
    backend: &mut Box<dyn AudioBackend>,
    meter: &mut PlaybackMeter,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
    duration: Option<Duration>,
    prior_state: PlaybackState,
) {
    // Stopping cannot fail in a way that matters here: the track is over either way.
    let _ = backend.stop();
    let position = duration.unwrap_or_else(|| backend.position());
    update_snapshot(snapshot, events, |state| {
        state.state = PlaybackState::Ended;
        state.position = position;
        state.last_error = None;
        state.ended_while_paused = prior_state != PlaybackState::Playing;
    });
    meter.request_flush();
    meter.reset_anchor(PlaybackState::Ended, position);
}

fn update_position(
    backend: &mut Option<Box<dyn AudioBackend>>,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
    meter: &mut PlaybackMeter,
) {
    sync_resampling_info(backend.as_deref(), snapshot);
    let Some(backend) = backend.as_mut() else {
        return;
    };
    let current = read_snapshot(snapshot);
    if current.state != PlaybackState::Playing {
        meter.reset_anchor(current.state, backend.position());
        return;
    }
    if backend.is_empty() && crate::remote_input::link_lost_pending() {
        // The remote stream gave up because the server could not be reached: stop here (paused, with the message)
        // instead of ending the track, so the queue does not run on through tracks that cannot be read either.
        let message = crate::remote_input::take_link_lost().unwrap_or_default();
        let position = backend.position();
        let _ = backend.pause();
        meter.observe(current.state, position, current.duration, Instant::now());
        eprintln!(
            "[remote] playback paused at {} ms: {message}",
            position.as_millis()
        );
        update_snapshot(snapshot, events, |state| {
            state.position = state
                .duration
                .map_or(position, |duration| position.min(duration));
            state.state = PlaybackState::Paused;
            state.last_error = Some(AudioError::RemoteLinkLost(message.clone()));
        });
        let _ = events.try_send(AudioEvent::Error(AudioError::RemoteLinkLost(message)));
        meter.request_flush();
        meter.reset_anchor(PlaybackState::Paused, position);
    } else if backend.is_empty() {
        let position = current.duration.unwrap_or_else(|| backend.position());
        meter.observe(current.state, position, current.duration, Instant::now());
        update_snapshot(snapshot, events, |state| {
            state.position = position;
            state.state = PlaybackState::Ended;
            state.ended_while_paused = false;
        });
        meter.request_flush();
        meter.reset_anchor(PlaybackState::Ended, position);
    } else {
        let reading = backend.position_reading();
        let position = reading.position;
        meter.observe(current.state, position, current.duration, Instant::now());
        update_snapshot(snapshot, events, |state| {
            state.position = state
                .duration
                .map_or(position, |duration| position.min(duration));
            state.position_measured = reading.measured;
        });
    }
}

fn sample_before_command(
    meter: &mut PlaybackMeter,
    backend: &mut Option<Box<dyn AudioBackend>>,
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
) {
    let Some(backend) = backend.as_mut() else {
        return;
    };
    let current = read_snapshot(snapshot);
    let position = if backend.is_empty() {
        current.duration.unwrap_or_else(|| backend.position())
    } else {
        backend.position()
    };
    meter.observe(current.state, position, current.duration, Instant::now());
}

struct PlaybackMeter {
    shared: Arc<PlaybackAccountingShared>,
    active_id: Option<PlaybackAccountingId>,
    segment: Option<(Instant, Duration, u128)>,
}

impl PlaybackMeter {
    fn new(shared: Arc<PlaybackAccountingShared>) -> Self {
        Self {
            shared,
            active_id: None,
            segment: None,
        }
    }

    fn activate(&mut self, id: Option<PlaybackAccountingId>, duration: Option<Duration>) {
        self.active_id = id;
        self.segment = None;
        if let Some(id) = id {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let counter = state.counters.entry(id).or_default();
            if let Some(duration) = duration {
                let duration_ms = Some(duration.as_millis().min(u128::from(u64::MAX)) as u64);
                if counter.duration_ms != duration_ms {
                    counter.duration_ms = duration_ms;
                    state.dirty.insert(id);
                }
            }
        }
    }

    fn observe(
        &mut self,
        state: PlaybackState,
        position: Duration,
        duration: Option<Duration>,
        now: Instant,
    ) {
        if state != PlaybackState::Playing {
            self.segment = None;
            return;
        }
        let Some(id) = self.active_id else {
            self.segment = None;
            return;
        };
        let Some((started_at, started_position, mut credited_nanos)) = self.segment else {
            self.segment = Some((now, position, 0));
            return;
        };
        if position < started_position {
            // A backend position discontinuity is treated like a seek, never
            // as negative or fabricated listening time.
            self.segment = Some((now, position, 0));
            return;
        }
        let elapsed = now.saturating_duration_since(started_at);
        let natural_advance = position.saturating_sub(started_position);
        let allowed_total = elapsed.min(natural_advance).as_nanos();
        let newly_credited = allowed_total.saturating_sub(credited_nanos);
        if newly_credited > 0 {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let duration_changed = {
                let counter = state.counters.entry(id).or_default();
                counter.played_nanos = counter.played_nanos.saturating_add(newly_credited);
                duration
                    .map(|duration| {
                        let duration_ms =
                            Some(duration.as_millis().min(u128::from(u64::MAX)) as u64);
                        if counter.duration_ms != duration_ms {
                            counter.duration_ms = duration_ms;
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false)
            };
            state.dirty.insert(id);
            if duration_changed {
                state.dirty.insert(id);
            }
        }
        credited_nanos = credited_nanos.max(allowed_total);
        self.segment = Some((started_at, started_position, credited_nanos));
    }

    fn reset_anchor(&mut self, state: PlaybackState, position: Duration) {
        self.reset_anchor_at(state, position, Instant::now());
    }

    fn reset_anchor_at(&mut self, state: PlaybackState, position: Duration, now: Instant) {
        self.segment = (state == PlaybackState::Playing).then_some((now, position, 0));
    }

    fn request_flush(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.flush_requested = true;
        self.shared.changed.notify_one();
    }
}

fn acknowledge_accounting(
    shared: &PlaybackAccountingShared,
    id: PlaybackAccountingId,
    played_ms: u64,
    duration_ms: Option<u64>,
) {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fully_acknowledged = if let Some(counter) = state.counters.get_mut(&id) {
        counter.acknowledged_ms = counter.acknowledged_ms.max(played_ms);
        if counter.duration_ms == duration_ms {
            counter.acknowledged_duration_ms = duration_ms;
        }
        let current_ms = (counter.played_nanos / 1_000_000).min(u128::from(u64::MAX)) as u64;
        current_ms <= counter.acknowledged_ms
            && counter.duration_ms == counter.acknowledged_duration_ms
    } else {
        false
    };
    if fully_acknowledged {
        state.dirty.remove(&id);
    }
}

fn accounting_checkpoints(shared: &PlaybackAccountingShared) -> Vec<PlaybackAccountingCheckpoint> {
    let state = shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state
        .dirty
        .iter()
        .filter_map(|id| {
            state
                .counters
                .get(id)
                .map(|counter| PlaybackAccountingCheckpoint {
                    id: *id,
                    played_ms: (counter.played_nanos / 1_000_000).min(u128::from(u64::MAX)) as u64,
                    duration_ms: counter.duration_ms,
                })
        })
        .collect()
}

fn read_snapshot(snapshot: &RwLock<PlaybackSnapshot>) -> PlaybackSnapshot {
    snapshot
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn set_state(snapshot: &Arc<RwLock<PlaybackSnapshot>>, events: &EventSink, state: PlaybackState) {
    update_snapshot(snapshot, events, |snapshot| snapshot.state = state);
}

fn set_error(snapshot: &Arc<RwLock<PlaybackSnapshot>>, events: &EventSink, error: AudioError) {
    update_snapshot(snapshot, events, |snapshot| {
        snapshot.state = PlaybackState::Error;
        snapshot.last_error = Some(error.clone());
    });
    let _ = events.try_send(AudioEvent::Error(error));
}

fn update_snapshot(
    snapshot: &Arc<RwLock<PlaybackSnapshot>>,
    events: &EventSink,
    update: impl FnOnce(&mut PlaybackSnapshot),
) {
    let (previous_state, current_state) = {
        let mut state = snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous_state = state.state;
        let previous_position = state.position;
        let previous_measured = state.position_measured;
        update(&mut state);
        let moved = state.position != previous_position;
        if state.position_measured != previous_measured {
            // The update carries the audio thread's measurement: the position was true when it was taken.
            if let Some(measured) = state.position_measured {
                state.position_at = Some(measured.at);
            } else if moved || state.position_at.is_none() {
                state.position_at = Some(Instant::now());
            }
        } else {
            if moved || state.state != previous_state {
                // A position the worker set, or a new state: an older measurement no longer describes it.
                state.position_measured = None;
            }
            // Only an update that read a new position stamps it (a volume change keeps the old reading's time).
            if moved || state.position_at.is_none() {
                state.position_at = Some(Instant::now());
            }
        }
        (previous_state, state.state)
    };
    if current_state != previous_state {
        let _ = events.try_send(AudioEvent::StateChanged(current_state));
        events.state_changed(current_state);
    }
}

#[cfg(test)]
mod dsd_settings_tests {
    use super::*;

    #[test]
    fn settings_are_normalised_and_shared_through_the_options() {
        assert_eq!(DsdSettings::default().gain_db, 3.0);
        assert_eq!(DsdSettings::default().output_rate, 176_400);
        assert!(!DsdSettings::default().dop, "DoP is off until chosen");
        let odd = DsdSettings {
            gain_db: 99.0,
            output_rate: 192_000,
            dop: false,
            no_native_dsd256: false,
        }
        .normalized();
        assert_eq!(
            odd,
            DsdSettings {
                gain_db: 6.0,
                output_rate: 176_400,
                dop: false,
                no_native_dsd256: false,
            }
        );
        assert_eq!(
            DsdSettings {
                gain_db: -4.0,
                output_rate: 352_800,
                dop: false,
                no_native_dsd256: false,
            }
            .normalized()
            .gain_db,
            0.0
        );
        assert_eq!(
            DsdSettings {
                gain_db: f32::NAN,
                output_rate: 352_800,
                dop: false,
                no_native_dsd256: false,
            }
            .normalized()
            .gain_db,
            3.0
        );
        assert!(
            DsdSettings {
                dop: true,
                no_native_dsd256: false,
                ..Default::default()
            }
            .normalized()
            .dop,
            "normalising keeps the DoP choice"
        );
        let options = DsdOptions::default();
        let handle = options.gain_handle();
        options.set(DsdSettings {
            gain_db: 5.0,
            output_rate: 352_800,
            dop: false,
            no_native_dsd256: false,
        });
        assert_eq!(
            options.settings(),
            DsdSettings {
                gain_db: 5.0,
                output_rate: 352_800,
                dop: false,
                no_native_dsd256: false,
            }
        );
        assert_eq!(
            f32::from_bits(handle.load(AtomicOrdering::Relaxed)),
            5.0,
            "live sources see the new gain"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    #[derive(Default)]
    struct FakeBackend {
        loaded: bool,
        position: Duration,
    }

    impl AudioBackend for FakeBackend {
        fn load(&mut self, _path: &Path) -> Result<Option<Duration>, AudioError> {
            self.loaded = true;
            self.position = Duration::ZERO;
            Ok(Some(Duration::from_secs(5)))
        }

        fn play(&mut self) -> Result<(), AudioError> {
            if !self.loaded {
                return Err(AudioError::NoTrackLoaded);
            }
            Ok(())
        }

        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }

        fn stop(&mut self) -> Result<(), AudioError> {
            self.position = Duration::ZERO;
            Ok(())
        }

        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            if !self.loaded {
                return Err(AudioError::NoTrackLoaded);
            }
            self.position = position.min(Duration::from_secs(5));
            Ok(self.position)
        }

        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }

        fn position(&self) -> Duration {
            self.position
        }

        fn is_empty(&self) -> bool {
            !self.loaded
        }
    }

    fn player() -> PlayerHandle {
        PlayerHandle::with_backend_factory(|| Ok(Box::<FakeBackend>::default()))
            .expect("worker should start")
    }

    #[test]
    fn process_start_probe_distinguishes_current_and_nonexistent_process() {
        let current = process_started_utc_ms(std::process::id())
            .expect("query current process identity")
            .expect("current process should exist");
        assert!(current > 0);
        assert_eq!(
            process_started_utc_ms(u32::MAX).expect("query nonexistent PID"),
            None
        );
    }

    fn wait_for(player: &PlayerHandle, expected: PlaybackState) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if player.snapshot().state == expected {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for {expected:?}; snapshot: {:?}",
            player.snapshot()
        );
    }

    #[test]
    fn a_pull_interval_far_longer_than_the_known_one_is_a_stall_until_it_repeats() {
        let mut outliers = 0;
        // Unknown: the first interval is taken as it is.
        assert_eq!(accepted_pull_interval(0, 50, &mut outliers), Some(50));
        assert_eq!(accepted_pull_interval(50, 45, &mut outliers), Some(45));
        assert_eq!(accepted_pull_interval(50, 200, &mut outliers), Some(200));
        // A blocked callback: not the cadence.
        assert_eq!(accepted_pull_interval(50, 3_000, &mut outliers), None);
        assert_eq!(accepted_pull_interval(50, 50, &mut outliers), Some(50));
        assert_eq!(outliers, 0, "a normal interval ends the run of outliers");
        // The cadence itself changed: taken on the third long interval in a row.
        assert_eq!(accepted_pull_interval(50, 400, &mut outliers), None);
        assert_eq!(accepted_pull_interval(50, 400, &mut outliers), None);
        assert_eq!(accepted_pull_interval(50, 400, &mut outliers), Some(400));
    }

    fn measured_snapshot(state: PlaybackState, at: Instant) -> PlaybackSnapshot {
        PlaybackSnapshot {
            state,
            position: Duration::from_millis(1_000),
            duration: Some(Duration::from_millis(9_000)),
            position_at: Some(at),
            position_measured: Some(PositionMeasurement {
                at,
                interval: Duration::from_millis(10),
            }),
            ..PlaybackSnapshot::default()
        }
    }

    #[test]
    fn a_measured_playing_position_is_advanced_to_the_moment_it_is_read() {
        let at = Instant::now();
        let playing = measured_snapshot(PlaybackState::Playing, at);
        assert_eq!(
            playing.position_now(at + Duration::from_millis(37)),
            Duration::from_millis(1_037)
        );
        // Read at the moment it was measured, or with a clock before it: exactly as measured.
        assert_eq!(playing.position_now(at), Duration::from_millis(1_000));
        // A measurement older than two reading intervals (pull + copy): the pulls stopped, the position goes no further.
        assert_eq!(
            playing.position_now(at + Duration::from_secs(3)),
            Duration::from_millis(1_100)
        );
        // Never past the track length.
        let near_end = PlaybackSnapshot {
            position: Duration::from_millis(8_980),
            ..playing.clone()
        };
        assert_eq!(
            near_end.position_now(at + Duration::from_millis(50)),
            Duration::from_millis(9_000)
        );
        // Not playing, or not measured: as it is.
        for state in [
            PlaybackState::Paused,
            PlaybackState::Ready,
            PlaybackState::Loading,
            PlaybackState::Stopped,
            PlaybackState::Ended,
        ] {
            assert_eq!(
                measured_snapshot(state, at).position_now(at + Duration::from_millis(50)),
                Duration::from_millis(1_000),
                "{state:?}"
            );
        }
        let unmeasured = PlaybackSnapshot {
            position_measured: None,
            ..playing
        };
        assert_eq!(
            unmeasured.position_now(at + Duration::from_millis(50)),
            Duration::from_millis(1_000)
        );
    }

    #[test]
    fn a_position_the_worker_sets_or_a_new_state_drops_the_measurement() {
        let (tx, _receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        let events = EventSink {
            tx,
            listener: Arc::new(RwLock::new(None)),
        };
        let at = Instant::now() - Duration::from_millis(20);
        let snapshot = Arc::new(RwLock::new(measured_snapshot(PlaybackState::Playing, at)));
        // A volume change keeps it.
        update_snapshot(&snapshot, &events, |state| state.volume = 0.5);
        assert!(read_snapshot(&snapshot).position_measured.is_some());
        assert_eq!(read_snapshot(&snapshot).position_at, Some(at));
        // A new measurement dates the position with its own time, not the worker's.
        let later = at + Duration::from_millis(5);
        update_snapshot(&snapshot, &events, |state| {
            state.position = Duration::from_millis(1_045);
            state.position_measured = Some(PositionMeasurement {
                at: later,
                interval: Duration::from_millis(10),
            });
        });
        assert_eq!(read_snapshot(&snapshot).position_at, Some(later));
        // A seek (the worker sets the position) drops it.
        update_snapshot(&snapshot, &events, |state| {
            state.position = Duration::from_millis(4_000)
        });
        let after_seek = read_snapshot(&snapshot);
        assert_eq!(after_seek.position_measured, None);
        assert!(after_seek.position_at.is_some_and(|time| time > later));
        // A state change with the position unchanged drops it as well.
        update_snapshot(&snapshot, &events, |state| {
            state.position_measured = Some(PositionMeasurement {
                at: later,
                interval: Duration::from_millis(10),
            });
        });
        update_snapshot(&snapshot, &events, |state| {
            state.state = PlaybackState::Paused
        });
        assert_eq!(read_snapshot(&snapshot).position_measured, None);
    }

    /// A backend whose position and measurement the test sets, as the audio thread would.
    struct MeasuredBackend {
        reading: Arc<Mutex<PositionReading>>,
    }

    impl AudioBackend for MeasuredBackend {
        fn load(&mut self, _path: &Path) -> Result<Option<Duration>, AudioError> {
            *self.reading.lock().unwrap() = PositionReading {
                position: Duration::ZERO,
                measured: None,
            };
            Ok(Some(Duration::from_secs(60)))
        }

        fn play(&mut self) -> Result<(), AudioError> {
            self.reading.lock().unwrap().measured = None;
            Ok(())
        }

        fn pause(&mut self) -> Result<(), AudioError> {
            self.reading.lock().unwrap().measured = None;
            Ok(())
        }

        fn stop(&mut self) -> Result<(), AudioError> {
            Ok(())
        }

        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            *self.reading.lock().unwrap() = PositionReading {
                position,
                measured: None,
            };
            Ok(position)
        }

        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }

        fn position(&self) -> Duration {
            self.reading.lock().unwrap().position
        }

        fn position_reading(&self) -> PositionReading {
            *self.reading.lock().unwrap()
        }

        fn is_empty(&self) -> bool {
            false
        }
    }

    fn wait_for_snapshot(
        player: &PlayerHandle,
        what: &str,
        check: impl Fn(&PlaybackSnapshot) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if check(&player.snapshot()) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for {what}; snapshot: {:?}",
            player.snapshot()
        );
    }

    #[test]
    fn the_worker_publishes_the_audio_threads_measurement_and_drops_it_on_a_seek_or_pause() {
        let reading = Arc::new(Mutex::new(PositionReading {
            position: Duration::ZERO,
            measured: None,
        }));
        let shared = Arc::clone(&reading);
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(MeasuredBackend {
                reading: Arc::clone(&shared),
            }) as Box<dyn AudioBackend>)
        })
        .expect("worker should start");
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);

        // The audio thread took audio 30 ms ago (a fake time) up to 2 s.
        let pulled = Instant::now() - Duration::from_millis(30);
        let measurement = PositionMeasurement {
            at: pulled,
            interval: Duration::from_millis(10),
        };
        *reading.lock().unwrap() = PositionReading {
            position: Duration::from_secs(2),
            measured: Some(measurement),
        };
        wait_for_snapshot(&player, "the measurement", |snapshot| {
            snapshot.position_measured == Some(measurement)
        });
        let snapshot = player.snapshot();
        assert_eq!(snapshot.position, Duration::from_secs(2));
        assert_eq!(
            snapshot.position_at,
            Some(pulled),
            "dated by the pull, not by the poll"
        );
        assert_eq!(
            snapshot.position_now(pulled + Duration::from_millis(45)),
            Duration::from_millis(2_045)
        );

        // A seek: the worker writes the target; nothing is advanced until the audio thread measures again.
        player.seek(Duration::from_secs(10)).unwrap();
        wait_for_snapshot(&player, "the seek", |snapshot| {
            snapshot.position == Duration::from_secs(10)
        });
        let snapshot = player.snapshot();
        assert_eq!(snapshot.position_measured, None);
        assert_eq!(
            snapshot.position_now(Instant::now() + Duration::from_millis(500)),
            Duration::from_secs(10)
        );

        // Measured again after the seek, then paused: a paused position is never advanced.
        let measurement = PositionMeasurement {
            at: Instant::now(),
            interval: Duration::from_millis(10),
        };
        *reading.lock().unwrap() = PositionReading {
            position: Duration::from_millis(10_020),
            measured: Some(measurement),
        };
        wait_for_snapshot(&player, "the new measurement", |snapshot| {
            snapshot.position_measured == Some(measurement)
        });
        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
        let snapshot = player.snapshot();
        assert_eq!(snapshot.position_measured, None);
        assert_eq!(
            snapshot.position_now(Instant::now() + Duration::from_secs(1)),
            snapshot.position
        );
    }

    #[test]
    fn listening_meter_requires_playing_state_and_natural_position_advance() {
        let shared = Arc::new(PlaybackAccountingShared::default());
        let mut meter = PlaybackMeter::new(Arc::clone(&shared));
        let id = PlaybackAccountingId::new(7);
        let start = Instant::now();
        meter.activate(Some(id), Some(Duration::from_secs(30)));
        meter.observe(
            PlaybackState::Ready,
            Duration::ZERO,
            Some(Duration::from_secs(30)),
            start,
        );
        meter.observe(
            PlaybackState::Playing,
            Duration::ZERO,
            Some(Duration::from_secs(30)),
            start + Duration::from_secs(1),
        );
        meter.observe(
            PlaybackState::Playing,
            Duration::from_millis(750),
            Some(Duration::from_secs(30)),
            start + Duration::from_secs(2),
        );
        meter.observe(
            PlaybackState::Playing,
            Duration::from_millis(750),
            Some(Duration::from_secs(30)),
            start + Duration::from_secs(3),
        );
        meter.observe(
            PlaybackState::Paused,
            Duration::from_millis(750),
            Some(Duration::from_secs(30)),
            start + Duration::from_secs(4),
        );

        let state = shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(state.counters[&id].played_nanos, 750_000_000);
        assert_eq!(state.counters[&id].duration_ms, Some(30_000));
    }

    #[test]
    fn listening_meter_resets_on_seek_and_keeps_new_progress_dirty_during_ack() {
        let shared = Arc::new(PlaybackAccountingShared::default());
        let mut meter = PlaybackMeter::new(Arc::clone(&shared));
        let id = PlaybackAccountingId::new(9);
        let start = Instant::now();
        meter.activate(Some(id), Some(Duration::from_secs(60)));
        meter.observe(
            PlaybackState::Playing,
            Duration::ZERO,
            Some(Duration::from_secs(60)),
            start,
        );
        meter.observe(
            PlaybackState::Playing,
            Duration::from_millis(100),
            Some(Duration::from_secs(60)),
            start + Duration::from_millis(100),
        );

        let checkpoint = PlaybackAccountingCheckpoint {
            id,
            played_ms: 100,
            duration_ms: Some(60_000),
        };
        meter.reset_anchor_at(
            PlaybackState::Playing,
            Duration::from_secs(20),
            start + Duration::from_millis(100),
        );
        meter.observe(
            PlaybackState::Playing,
            Duration::from_millis(20_050),
            Some(Duration::from_secs(60)),
            start + Duration::from_millis(150),
        );

        let current = shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .counters[&id]
            .played_nanos;
        assert_eq!(current, 150_000_000, "seek jump itself adds no time");

        acknowledge_accounting(&shared, id, checkpoint.played_ms, checkpoint.duration_ms);
        let pending = accounting_checkpoints(&shared);
        assert_eq!(pending.len(), 1);
        assert!(pending[0].played_ms > checkpoint.played_ms);
    }

    #[test]
    fn listening_meter_handles_quantized_positions_and_dense_non_state_commands() {
        let shared = Arc::new(PlaybackAccountingShared::default());
        let mut meter = PlaybackMeter::new(Arc::clone(&shared));
        let id = PlaybackAccountingId::new(11);
        let start = Instant::now();
        meter.activate(Some(id), Some(Duration::from_secs(10)));
        meter.observe(
            PlaybackState::Playing,
            Duration::ZERO,
            Some(Duration::from_secs(10)),
            start,
        );
        // These represent frequent volume/poll samples around a decoder whose
        // reported position advances in coarse 40 ms steps.
        for (elapsed_ms, position_ms) in [(30, 0), (40, 40), (45, 40), (80, 80)] {
            meter.observe(
                PlaybackState::Playing,
                Duration::from_millis(position_ms),
                Some(Duration::from_secs(10)),
                start + Duration::from_millis(elapsed_ms),
            );
        }
        let state = shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(state.counters[&id].played_nanos, 80_000_000);
    }

    #[test]
    fn the_state_listener_hears_every_change_and_reads_a_snapshot_that_already_holds_it() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&heard);
        let reader = player.clone();
        player.set_state_listener(Some(Arc::new(move |state| {
            // No lock is held during the call: reading the snapshot here does not deadlock and already shows it.
            assert_eq!(reader.snapshot().state, state);
            seen.lock().unwrap().push(state);
        })));
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
        // Released output after a pause does not change the state; resuming is heard.
        player.release_output().unwrap();
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.stop().unwrap();
        wait_for(&player, PlaybackState::Stopped);
        assert_eq!(
            *heard.lock().unwrap(),
            vec![
                PlaybackState::Loading,
                PlaybackState::Ready,
                PlaybackState::Playing,
                PlaybackState::Paused,
                PlaybackState::Playing,
                PlaybackState::Stopped,
            ]
        );
        // Removed: nothing more is heard.
        player.set_state_listener(None);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        assert_eq!(heard.lock().unwrap().len(), 6);
    }

    #[test]
    fn a_panicking_state_listener_does_not_stop_the_worker() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        player.set_state_listener(Some(Arc::new(|_| panic!("listener failure"))));
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
    }

    #[test]
    fn lifecycle_commands_update_snapshot_and_clamp_seek() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.seek(Duration::from_secs(9)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && player.snapshot().position != Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(player.snapshot().position, Duration::from_secs(5));
        player.set_volume(0.25).unwrap();
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
        player.stop().unwrap();
        wait_for(&player, PlaybackState::Stopped);
        assert_eq!(player.snapshot().position, Duration::ZERO);
        assert_eq!(player.snapshot().volume, 0.25);
        player.pause().unwrap();
        thread::sleep(Duration::from_millis(20));
        assert_eq!(player.snapshot().state, PlaybackState::Stopped);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
    }

    /// A decoder that cannot seek at all, like Symphonia's FLAC demuxer asked for the last sample of a file.
    #[derive(Default)]
    struct SeeklessBackend(FakeBackend);

    impl AudioBackend for SeeklessBackend {
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            self.0.load(path)
        }
        fn play(&mut self) -> Result<(), AudioError> {
            self.0.play()
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            self.0.pause()
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            self.0.stop()
        }
        fn seek(&mut self, _position: Duration) -> Result<Duration, AudioError> {
            Err(AudioError::Seek("end of stream".to_owned()))
        }
        fn set_volume(&mut self, volume: f32) -> Result<(), AudioError> {
            self.0.set_volume(volume)
        }
        fn position(&self) -> Duration {
            self.0.position()
        }
        fn is_empty(&self) -> bool {
            self.0.is_empty()
        }
    }

    fn acked_seek(player: &PlayerHandle, position: Duration) -> Result<(), AudioError> {
        player
            .request_seek(position)
            .unwrap()
            .wait(Duration::from_secs(2))
            .map(drop)
    }

    #[test]
    fn a_seek_to_or_past_the_end_ends_the_track_without_an_error() {
        for target in [Duration::from_secs(5), Duration::from_secs(9)] {
            let player = player();
            wait_for(&player, PlaybackState::Empty);
            player.load(PathBuf::from("fixture.wav")).unwrap();
            wait_for(&player, PlaybackState::Ready);
            player.play().unwrap();
            wait_for(&player, PlaybackState::Playing);
            acked_seek(&player, target).expect("a seek to the end is not an error");
            let snapshot = player.snapshot();
            assert_eq!(snapshot.state, PlaybackState::Ended, "{target:?}");
            assert_eq!(snapshot.position, Duration::from_secs(5));
            assert_eq!(snapshot.last_error, None);
            assert!(!snapshot.ended_while_paused, "it was playing");
            // The track can be played again from the start.
            player.play().unwrap();
            wait_for(&player, PlaybackState::Playing);
        }
    }

    #[test]
    fn a_seek_to_the_end_while_paused_ends_the_track_and_the_next_load_stays_paused() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
        acked_seek(&player, Duration::from_secs(5)).expect("a seek to the end is not an error");
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlaybackState::Ended);
        assert!(snapshot.ended_while_paused);
        // What the natural-end walk asks for when it does not force playing.
        let loaded = player
            .request_load_preserving_playback(PathBuf::from("next.wav"))
            .unwrap()
            .wait(Duration::from_secs(2))
            .unwrap();
        assert_eq!(loaded.state, PlaybackState::Paused);
        assert_eq!(loaded.position, Duration::ZERO);
        assert!(!loaded.ended_while_paused);
    }

    #[test]
    fn a_failed_seek_in_the_tail_ends_the_track_and_elsewhere_stays_an_error() {
        let player = PlayerHandle::with_backend_factory(|| Ok(Box::<SeeklessBackend>::default()))
            .expect("worker should start");
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.flac")).unwrap();
        wait_for(&player, PlaybackState::Ready);
        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);

        assert!(matches!(
            acked_seek(&player, Duration::from_secs(1)),
            Err(AudioError::Seek(_))
        ));
        assert_eq!(player.snapshot().state, PlaybackState::Error);

        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        acked_seek(&player, Duration::from_millis(4_980)).expect("the tail is the end");
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlaybackState::Ended);
        assert_eq!(snapshot.position, Duration::from_secs(5));
        assert_eq!(snapshot.last_error, None);
    }

    #[test]
    fn seek_updates_worker_snapshot_while_playing_and_paused() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);

        player.play().unwrap();
        wait_for(&player, PlaybackState::Playing);
        player.seek(Duration::from_secs(2)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let snapshot = player.snapshot();
            if snapshot.state == PlaybackState::Playing
                && snapshot.position == Duration::from_secs(2)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        assert_eq!(player.snapshot().position, Duration::from_secs(2));

        player.pause().unwrap();
        wait_for(&player, PlaybackState::Paused);
        player.seek(Duration::from_secs(4)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let snapshot = player.snapshot();
            if snapshot.state == PlaybackState::Paused
                && snapshot.position == Duration::from_secs(4)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        assert_eq!(player.snapshot().position, Duration::from_secs(4));
    }

    #[test]
    fn acknowledged_commands_return_post_command_snapshots() {
        let player = player();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);

        let playing = player
            .request_play()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(playing.state, PlaybackState::Playing);

        let sought = player
            .request_seek(Duration::from_secs(3))
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(sought.state, PlaybackState::Playing);
        assert_eq!(sought.position, Duration::from_secs(3));

        let paused = player
            .request_pause()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(paused.state, PlaybackState::Paused);

        let volume = player
            .request_set_volume(0.4)
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(volume.volume, 0.4);
        assert_eq!(volume.state, PlaybackState::Paused);
    }

    #[test]
    fn selected_track_load_uses_worker_time_playback_intent() {
        let handle = player();
        wait_for(&handle, PlaybackState::Empty);

        let first = handle
            .request_load_preserving_playback("first.wav")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            first.state,
            PlaybackState::Playing,
            "first selection starts playback"
        );

        // Queue Pause and then selection without reading a Tauri-side snapshot.
        // The second command must observe the completed Pause on the worker.
        let paused = handle.request_pause().unwrap();
        let selected = handle
            .request_load_preserving_playback("second.wav")
            .unwrap();
        assert_eq!(
            paused.wait(Duration::from_secs(1)).unwrap().state,
            PlaybackState::Paused
        );
        assert_eq!(
            selected.wait(Duration::from_secs(1)).unwrap().state,
            PlaybackState::Paused
        );

        handle
            .request_play()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            handle
                .request_load_preserving_playback("third.wav")
                .unwrap()
                .wait(Duration::from_secs(1))
                .unwrap()
                .state,
            PlaybackState::Playing,
            "selection while playing keeps playback active"
        );

        let restored = player();
        wait_for(&restored, PlaybackState::Empty);
        restored.load(PathBuf::from("restored.wav")).unwrap();
        wait_for(&restored, PlaybackState::Ready);
        assert_eq!(
            restored
                .request_load_preserving_playback("replacement.wav")
                .unwrap()
                .wait(Duration::from_secs(1))
                .unwrap()
                .state,
            PlaybackState::Ready,
            "restored Ready state remains nonplaying"
        );
    }

    #[test]
    fn command_ticket_timeout_does_not_block_submission_or_hide_later_state() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(BlockingPlayBackend {
                started: started_tx,
                release: release_rx,
                loaded: false,
            }) as Box<dyn AudioBackend>)
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);

        let started = Instant::now();
        let ticket = player.request_play().unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        let started_result = started_rx.recv_timeout(Duration::from_secs(1));
        let timeout_result = ticket.wait(Duration::from_millis(10));
        release_tx.send(()).unwrap();
        started_result.expect("worker should begin playback");
        assert_eq!(timeout_result, Err(AudioError::CommandTimeout));
        let paused = player
            .request_pause()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(paused.state, PlaybackState::Paused);
    }

    struct BlockingPlayBackend {
        started: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
        loaded: bool,
    }

    impl AudioBackend for BlockingPlayBackend {
        fn load(&mut self, _path: &Path) -> Result<Option<Duration>, AudioError> {
            self.loaded = true;
            Ok(Some(Duration::from_secs(5)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            self.started.send(()).unwrap();
            self.release.recv().unwrap();
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_empty(&self) -> bool {
            !self.loaded
        }
    }

    #[derive(Default)]
    struct OutputScript {
        created: std::sync::atomic::AtomicUsize,
        /// Every call of the factory, including the failed ones.
        opens: std::sync::atomic::AtomicUsize,
        available: AtomicBool,
        /// The presence probe says a device is there although opening it fails (in use, not ready).
        listed: AtomicBool,
        /// Device notifications so far.
        generation: std::sync::atomic::AtomicU64,
        /// Added to the real time on the retry rule's clock, to skip ahead.
        skipped_ms: std::sync::atomic::AtomicU64,
        seek_times_out: AtomicBool,
        inject: Mutex<Option<OutputStatus>>,
        calls: Mutex<Vec<String>>,
    }

    impl OutputScript {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        /// A device notification (plug, unplug, default moved).
        fn notify(&self) {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }

        /// A device appears: it opens from now on, and Windows says so.
        fn plug_in(&self) {
            self.available.store(true, Ordering::SeqCst);
            self.notify();
        }

        fn skip(&self, ms: u64) {
            self.skipped_ms.fetch_add(ms, Ordering::SeqCst);
        }

        fn opens(&self) -> usize {
            self.opens.load(Ordering::SeqCst)
        }

        fn inject(&self, status: OutputStatus) {
            *self.inject.lock().unwrap() = Some(status);
        }
    }

    struct ScriptedBackend {
        id: usize,
        script: Arc<OutputScript>,
        loaded: bool,
        position: Duration,
        resampling: ResamplingMode,
    }

    impl ScriptedBackend {
        fn log(&self, call: String) {
            self.script
                .calls
                .lock()
                .unwrap()
                .push(format!("{}:{call}", self.id));
        }
    }

    impl AudioBackend for ScriptedBackend {
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            self.log(format!("load:{}", path.display()));
            self.loaded = true;
            self.position = Duration::ZERO;
            Ok(Some(Duration::from_secs(10)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            self.log("play".to_owned());
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            self.log("pause".to_owned());
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            self.log("stop".to_owned());
            self.position = Duration::ZERO;
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            self.log(format!("seek:{}", position.as_millis()));
            self.position = position;
            if self.script.seek_times_out.swap(false, Ordering::SeqCst) {
                // Mirrors RodioBackend: a try_seek deadline miss lands the
                // track at the target via a reopened decoder and reports the
                // output as lost.
                self.script
                    .inject(OutputStatus::Lost("seek timed out".to_owned()));
            }
            Ok(position)
        }
        fn set_volume(&mut self, volume: f32) -> Result<(), AudioError> {
            self.log(format!("volume:{volume}"));
            Ok(())
        }
        fn position(&self) -> Duration {
            self.position
        }
        fn is_empty(&self) -> bool {
            !self.loaded
        }
        fn set_resampling_mode(&mut self, mode: ResamplingMode) -> Result<(), AudioError> {
            // Like RodioBackend, the live track restarts from its position.
            self.log(format!("resampling:{mode:?}"));
            self.resampling = mode;
            Ok(())
        }
        fn resampling_info(&self) -> Option<ResamplingInfo> {
            let source_rate = self.loaded.then_some(44_100);
            let (output_rate, conversion) = match (self.resampling, source_rate) {
                (_, None) => (96_000, ResamplingConversion::None),
                (ResamplingMode::HighQuality, Some(_)) => {
                    (96_000, ResamplingConversion::HighQuality)
                }
                (ResamplingMode::WindowsBuiltin, Some(rate)) => {
                    (rate, ResamplingConversion::Windows)
                }
            };
            Some(ResamplingInfo {
                mode: self.resampling,
                source_rate,
                output_rate,
                device_rate: 96_000,
                conversion,
                fallback_reason: None,
                dsee_hx: DseeHxState::Off,
                dsee_notice: None,
                dsee_output_rate: None,
                exclusive: None,
                exclusive_fallback: None,
                exclusive_retry: None,
            })
        }
        fn output_status(&mut self) -> OutputStatus {
            self.script
                .inject
                .lock()
                .unwrap()
                .take()
                .unwrap_or(OutputStatus::Healthy)
        }
    }

    fn scripted_player(script: &Arc<OutputScript>) -> PlayerHandle {
        let factory_script = Arc::clone(script);
        let source = BackendSource::recoverable(move || {
            let script = &factory_script;
            script.opens.fetch_add(1, Ordering::SeqCst);
            if !script.available.load(Ordering::SeqCst) {
                return Err(AudioError::OutputDevice(
                    "no default output device".to_owned(),
                ));
            }
            let id = script.created.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Box::new(ScriptedBackend {
                id,
                script: Arc::clone(script),
                loaded: false,
                position: Duration::ZERO,
                resampling: ResamplingMode::default(),
            }) as Box<dyn AudioBackend>)
        });
        let (generation, presence, clock) =
            (Arc::clone(script), Arc::clone(script), Arc::clone(script));
        let epoch = Instant::now();
        let source = source.watching(
            Arc::new(move || generation.generation.load(Ordering::SeqCst)),
            Arc::new(move || {
                Some(
                    presence.available.load(Ordering::SeqCst)
                        || presence.listed.load(Ordering::SeqCst),
                )
            }),
            Arc::new(move || {
                epoch.elapsed().as_millis() as u64 + clock.skipped_ms.load(Ordering::SeqCst)
            }),
        );
        PlayerHandle::spawn(source, None).expect("worker should start")
    }

    fn available_script() -> Arc<OutputScript> {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        script
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if condition() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    const ACK: Duration = Duration::from_secs(1);

    /// The worker publishes the retry state after it has finished a try, which is later than the factory call the
    /// tests count: wait for the state itself instead of reading it right after the count moved.
    fn wait_retry_state(player: &PlayerHandle, expected: Option<output_devices::OutputRetryState>) {
        wait_until("the published retry state", || {
            player.output_retry_state() == expected
        });
    }

    #[test]
    fn injected_stream_error_rebuilds_output_and_restores_playing_track() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player
            .request_seek(Duration::from_millis(2_500))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player.request_set_volume(0.4).unwrap().wait(ACK).unwrap();

        script.inject(OutputStatus::Lost("device invalidated".to_owned()));
        wait_until("rebuilt playing backend", || {
            // `2:play` is the last call of the restore; the state alone is
            // already Playing while the rebuild is still in progress.
            script.created.load(Ordering::SeqCst) == 2
                && player.snapshot().state == PlaybackState::Playing
                && script.calls().contains(&"2:play".to_owned())
        });
        let calls = script.calls();
        for expected in ["2:volume:0.4", "2:load:song.flac", "2:seek:2500", "2:play"] {
            assert!(
                calls.contains(&expected.to_owned()),
                "missing {expected}: {calls:?}"
            );
        }
        let snapshot = player.snapshot();
        assert_eq!(snapshot.position, Duration::from_millis(2_500));
        assert_eq!(snapshot.volume, 0.4);
        assert_eq!(snapshot.last_error, None);

        // The worker stays responsive after the rebuild.
        let started = Instant::now();
        let paused = player.request_pause().unwrap().wait(ACK).unwrap();
        assert_eq!(paused.state, PlaybackState::Paused);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(script.calls().contains(&"2:pause".to_owned()));
    }

    #[test]
    fn resampling_switch_is_acknowledged_and_keeps_position_and_state() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        wait_until("output status", || player.snapshot().resampling.is_some());
        let idle = player.snapshot().resampling.unwrap();
        assert_eq!(idle.mode, ResamplingMode::HighQuality);
        assert_eq!(idle.conversion, ResamplingConversion::None);

        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player
            .request_seek(Duration::from_millis(3_000))
            .unwrap()
            .wait(ACK)
            .unwrap();
        let playing = player
            .request_set_resampling(ResamplingMode::WindowsBuiltin)
            .unwrap()
            .wait(ACK)
            .unwrap();
        assert_eq!(playing.state, PlaybackState::Playing);
        assert_eq!(playing.position, Duration::from_millis(3_000));
        let info = playing.resampling.expect("status after the switch");
        assert_eq!(info.mode, ResamplingMode::WindowsBuiltin);
        assert_eq!(info.conversion, ResamplingConversion::Windows);
        assert_eq!(info.output_rate, 44_100);

        player.request_pause().unwrap().wait(ACK).unwrap();
        player
            .request_seek(Duration::from_millis(4_200))
            .unwrap()
            .wait(ACK)
            .unwrap();
        let paused = player
            .request_set_resampling(ResamplingMode::HighQuality)
            .unwrap()
            .wait(ACK)
            .unwrap();
        assert_eq!(paused.state, PlaybackState::Paused);
        assert_eq!(paused.position, Duration::from_millis(4_200));
        assert_eq!(
            paused.resampling.map(|info| info.conversion),
            Some(ResamplingConversion::HighQuality)
        );
        let calls = script.calls();
        assert!(
            calls.contains(&"1:resampling:WindowsBuiltin".to_owned()),
            "{calls:?}"
        );
        assert!(
            calls.contains(&"1:resampling:HighQuality".to_owned()),
            "{calls:?}"
        );
        // Switching modes never reloads, replays, or pauses the track itself.
        assert_eq!(
            calls.iter().filter(|call| call.contains("load:")).count(),
            1
        );
        assert_eq!(
            calls.iter().filter(|call| call.ends_with(":play")).count(),
            1
        );
        assert_eq!(script.created.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn rebuilt_output_keeps_the_resampling_mode() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_set_resampling(ResamplingMode::WindowsBuiltin)
            .unwrap()
            .wait(ACK)
            .unwrap();
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player
            .request_seek(Duration::from_millis(2_000))
            .unwrap()
            .wait(ACK)
            .unwrap();

        script.inject(OutputStatus::DefaultDeviceChanged);
        wait_until("rebuilt playing backend", || {
            // `2:play` is the last call of the restore; the state alone is
            // already Playing while the rebuild is still in progress.
            script.created.load(Ordering::SeqCst) == 2
                && player.snapshot().state == PlaybackState::Playing
                && script.calls().contains(&"2:play".to_owned())
        });
        let calls = script.calls();
        let mode = calls
            .iter()
            .position(|call| call == "2:resampling:WindowsBuiltin")
            .unwrap_or_else(|| panic!("mode not reapplied: {calls:?}"));
        let load = calls
            .iter()
            .position(|call| call == "2:load:song.flac")
            .unwrap();
        assert!(
            mode < load,
            "the mode must be set before the track is restored: {calls:?}"
        );
        wait_until("status from the rebuilt output", || {
            player
                .snapshot()
                .resampling
                .is_some_and(|info| info.mode == ResamplingMode::WindowsBuiltin)
        });
        assert_eq!(player.snapshot().position, Duration::from_millis(2_000));
    }

    #[test]
    fn resampling_change_during_an_outage_applies_to_the_rebuilt_output() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        script.available.store(false, Ordering::SeqCst);
        script.inject(OutputStatus::Lost("device removed".to_owned()));
        wait_for(&player, PlaybackState::Error);
        wait_until("the lost output clears its status", || {
            player.snapshot().resampling.is_none()
        });

        let started = Instant::now();
        player
            .request_set_resampling(ResamplingMode::WindowsBuiltin)
            .unwrap()
            .wait(ACK)
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));

        script.plug_in();
        wait_until("background recovery", || {
            // `2:play` is the last call of the restore; the state alone is
            // already Playing while the rebuild is still in progress.
            script.created.load(Ordering::SeqCst) == 2
                && player.snapshot().state == PlaybackState::Playing
                && script.calls().contains(&"2:play".to_owned())
        });
        assert!(script
            .calls()
            .contains(&"2:resampling:WindowsBuiltin".to_owned()));
    }

    #[test]
    fn default_device_change_while_paused_rebuilds_and_stays_paused() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player.request_pause().unwrap().wait(ACK).unwrap();
        player
            .request_seek(Duration::from_millis(1_200))
            .unwrap()
            .wait(ACK)
            .unwrap();

        script.inject(OutputStatus::DefaultDeviceChanged);
        wait_until("rebuilt backend", || {
            script.created.load(Ordering::SeqCst) == 2
        });
        wait_for(&player, PlaybackState::Paused);
        let calls = script.calls();
        assert!(calls.contains(&"2:seek:1200".to_owned()), "{calls:?}");
        assert!(!calls.contains(&"2:play".to_owned()), "{calls:?}");
        assert_eq!(player.snapshot().position, Duration::from_millis(1_200));
    }

    #[test]
    fn seek_timeout_fallback_rebuilds_output_at_the_requested_position() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        script.seek_times_out.store(true, Ordering::SeqCst);
        let started = Instant::now();
        let seeked = player
            .request_seek(Duration::from_millis(4_000))
            .unwrap()
            .wait(ACK)
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(seeked.position, Duration::from_millis(4_000));
        wait_until("rebuild after seek timeout", || {
            // `2:play` is the last call of the restore; the state alone is
            // already Playing while the rebuild is still in progress.
            script.created.load(Ordering::SeqCst) == 2
                && player.snapshot().state == PlaybackState::Playing
                && script.calls().contains(&"2:play".to_owned())
        });
        let calls = script.calls();
        assert!(calls.contains(&"2:seek:4000".to_owned()), "{calls:?}");
        assert!(calls.contains(&"2:play".to_owned()), "{calls:?}");
    }

    #[test]
    fn missing_device_is_a_recoverable_error_with_fast_failures() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        player
            .request_seek(Duration::from_millis(3_000))
            .unwrap()
            .wait(ACK)
            .unwrap();

        script.available.store(false, Ordering::SeqCst);
        script.inject(OutputStatus::Lost("device removed".to_owned()));
        wait_for(&player, PlaybackState::Error);
        assert!(matches!(
            player.snapshot().last_error,
            Some(AudioError::OutputDevice(_))
        ));

        let started = Instant::now();
        let play = player.request_play().unwrap().wait(ACK);
        assert!(matches!(play, Err(AudioError::OutputDevice(_))), "{play:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        player.request_set_volume(0.3).unwrap().wait(ACK).unwrap();
        assert_eq!(player.snapshot().volume, 0.3);
        wait_retry_state(&player, Some(output_devices::OutputRetryState::Waiting));

        script.plug_in();
        wait_until("background recovery", || {
            // `2:play` is the last call of the restore; the state alone is
            // already Playing while the rebuild is still in progress.
            script.created.load(Ordering::SeqCst) == 2
                && player.snapshot().state == PlaybackState::Playing
                && script.calls().contains(&"2:play".to_owned())
        });
        let calls = script.calls();
        for expected in ["2:volume:0.3", "2:seek:3000", "2:play"] {
            assert!(
                calls.contains(&expected.to_owned()),
                "missing {expected}: {calls:?}"
            );
        }
        assert_eq!(player.snapshot().last_error, None);
        wait_retry_state(&player, None);
    }

    /// Lose the output of a playing track while opening fails: the rebuild right at the loss fails too.
    fn lose_output_while_opening_fails(script: &Arc<OutputScript>) -> PlayerHandle {
        let player = scripted_player(script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        script.available.store(false, Ordering::SeqCst);
        script.listed.store(true, Ordering::SeqCst);
        script.inject(OutputStatus::Lost("device removed".to_owned()));
        wait_for(&player, PlaybackState::Error);
        wait_until("the rebuild at the loss", || script.opens() == 2);
        player
    }

    /// Let the worker's status checks run for `ms` of real time.
    fn settle(ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }

    #[test]
    fn a_failed_rebuild_is_not_retried_on_a_timer() {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        let player = lose_output_while_opening_fails(&script);
        // Far past the old 2 s retry delays, without any notification: nothing is tried.
        script.skip(60_000);
        settle(300);
        assert_eq!(script.opens(), 2);
        wait_retry_state(&player, Some(output_devices::OutputRetryState::Waiting));
        // The device comes back and Windows says so: one rebuild, and the track plays on.
        script.plug_in();
        wait_until("rebuild on the notification", || {
            script.created.load(Ordering::SeqCst) == 2
                && script.calls().contains(&"2:play".to_owned())
        });
        assert_eq!(script.opens(), 3);
        wait_retry_state(&player, None);
    }

    #[test]
    fn four_notifications_in_100_ms_rebuild_once() {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        let _player = lose_output_while_opening_fails(&script);
        for _ in 0..4 {
            script.notify();
            settle(25);
        }
        wait_until("one try after the burst", || script.opens() == 3);
        script.skip(5_000);
        settle(300);
        assert_eq!(script.opens(), 3, "the burst is one try");
    }

    #[test]
    fn a_failed_rebuild_is_retried_once_per_device_event_and_once_per_play() {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        let player = lose_output_while_opening_fails(&script);
        script.notify();
        script.skip(1_000);
        wait_until("try on the notification", || script.opens() == 3);
        script.skip(5_000);
        settle(200);
        assert_eq!(script.opens(), 3);
        let play = player.request_play().unwrap().wait(ACK);
        assert!(matches!(play, Err(AudioError::OutputDevice(_))), "{play:?}");
        assert_eq!(script.opens(), 4, "a play tries at once");
        script.skip(5_000);
        settle(200);
        assert_eq!(script.opens(), 4, "and only once");
    }

    #[test]
    fn three_automatic_rebuild_failures_stop_until_a_play() {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        let player = lose_output_while_opening_fails(&script);
        for expected in 3..=5 {
            script.notify();
            script.skip(2_000);
            wait_until("automatic try", || script.opens() == expected);
        }
        wait_retry_state(&player, Some(output_devices::OutputRetryState::Exhausted));
        script.notify();
        script.skip(2_000);
        settle(300);
        assert_eq!(script.opens(), 5, "the fourth notification tries nothing");
        // A play is a user trigger: it tries, and device events count again afterwards.
        let _ = player.request_play().unwrap().wait(ACK);
        assert_eq!(script.opens(), 6);
        wait_retry_state(&player, Some(output_devices::OutputRetryState::Waiting));
        script.notify();
        script.skip(2_000);
        wait_until("automatic try after the reset", || script.opens() == 7);
    }

    #[test]
    fn no_device_listed_means_a_notification_tries_nothing() {
        let script = Arc::new(OutputScript::default());
        script.available.store(true, Ordering::SeqCst);
        let _player = lose_output_while_opening_fails(&script);
        script.listed.store(false, Ordering::SeqCst);
        script.notify();
        script.skip(2_000);
        settle(300);
        assert_eq!(script.opens(), 2, "no output device: nothing to open");
    }

    #[test]
    fn pause_during_outage_and_play_command_retry_immediately() {
        let script = available_script();
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        script.available.store(false, Ordering::SeqCst);
        script.inject(OutputStatus::Lost("device removed".to_owned()));
        wait_for(&player, PlaybackState::Error);
        let paused = player.request_pause().unwrap().wait(ACK).unwrap();
        assert_eq!(paused.state, PlaybackState::Paused);

        script.available.store(true, Ordering::SeqCst);
        let playing = player.request_play().unwrap().wait(ACK).unwrap();
        assert_eq!(playing.state, PlaybackState::Playing);
        assert_eq!(script.created.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn startup_without_output_device_recovers_when_one_appears() {
        let script = Arc::new(OutputScript::default());
        let player = scripted_player(&script);
        wait_for(&player, PlaybackState::Error);
        script.plug_in();
        wait_for(&player, PlaybackState::Empty);
        player
            .request_load_and_play(PathBuf::from("song.flac"))
            .unwrap()
            .wait(ACK)
            .unwrap();
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
    }

    #[test]
    fn stuck_backend_times_out_commands_and_shutdown_is_bounded() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(BlockingPlayBackend {
                started: started_tx,
                release: release_rx,
                loaded: false,
            }) as Box<dyn AudioBackend>)
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        player.load(PathBuf::from("fixture.wav")).unwrap();
        wait_for(&player, PlaybackState::Ready);

        let started = Instant::now();
        let ticket = player.request_play().unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("worker should enter the stuck backend call");
        assert_eq!(
            ticket.wait(Duration::from_millis(50)),
            Err(AudioError::CommandTimeout)
        );
        assert!(started.elapsed() < Duration::from_millis(500));

        for _ in 0..COMMAND_CAPACITY {
            let submitted = Instant::now();
            player.pause().unwrap();
            assert!(submitted.elapsed() < Duration::from_millis(50));
        }
        assert_eq!(player.pause(), Err(AudioError::CommandQueueFull));

        let dropping = Instant::now();
        drop(player);
        assert!(
            dropping.elapsed() < SHUTDOWN_TIMEOUT + Duration::from_millis(500),
            "dropping the handle must not join a stuck worker"
        );
        release_tx.send(()).unwrap();
    }

    #[test]
    fn invalid_volume_is_rejected_before_queueing() {
        let player = player();
        assert_eq!(player.set_volume(f32::NAN), Err(AudioError::InvalidVolume));
        assert_eq!(player.set_volume(-0.1), Err(AudioError::InvalidVolume));
        assert_eq!(player.set_volume(1.1), Err(AudioError::InvalidVolume));
    }

    #[test]
    fn command_queue_is_bounded_and_reports_full_without_waiting() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(BlockingLoadBackend {
                started: started_tx,
                release: release_rx,
            }) as Box<dyn AudioBackend>)
        })
        .unwrap();
        player.load(PathBuf::from("fixture.wav")).unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker should begin loading");

        for _ in 0..COMMAND_CAPACITY {
            player.pause().unwrap();
        }
        assert_eq!(player.play(), Err(AudioError::CommandQueueFull));

        release_tx.send(()).unwrap();
        wait_for(&player, PlaybackState::Ready);
    }

    #[test]
    fn player_handle_is_safe_for_tauri_managed_state() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PlayerHandle>();
    }

    #[test]
    fn failed_backend_initialization_is_visible_in_snapshot_and_events() {
        let player = PlayerHandle::with_backend_factory(|| {
            Err(AudioError::OutputDevice("test failure".to_owned()))
        })
        .unwrap();
        wait_for(&player, PlaybackState::Error);
        assert_eq!(
            player.snapshot().last_error,
            Some(AudioError::OutputDevice("test failure".to_owned()))
        );
        assert!(matches!(
            player.try_recv_event(),
            Some(AudioEvent::StateChanged(_))
        ));
        assert_eq!(
            player.try_recv_event(),
            Some(AudioEvent::Error(AudioError::OutputDevice(
                "test failure".to_owned()
            )))
        );
    }

    #[test]
    fn a_load_that_fails_with_nothing_loaded_changes_nothing_and_is_not_playable() {
        let player = PlayerHandle::with_backend_factory(|| {
            Ok(Box::new(FailingLoadBackend) as Box<dyn AudioBackend>)
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        let failed = player
            .request_load_preserving_playback(PathBuf::from("unsupported.file"))
            .unwrap()
            .wait(Duration::from_secs(1));
        assert!(matches!(failed, Err(AudioError::UnsupportedFormat { .. })));
        // The failed choice changed nothing: no error state, no error standing in the snapshot.
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlaybackState::Empty);
        assert!(snapshot.last_error.is_none(), "{:?}", snapshot.last_error);
        assert_eq!(
            player.request_play().unwrap().wait(Duration::from_secs(1)),
            Err(AudioError::NoTrackLoaded)
        );
    }

    struct FailingLoadBackend;

    struct BlockingLoadBackend {
        started: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    impl AudioBackend for BlockingLoadBackend {
        fn load(&mut self, _path: &Path) -> Result<Option<Duration>, AudioError> {
            self.started.send(()).unwrap();
            self.release.recv().unwrap();
            Ok(Some(Duration::from_secs(1)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_empty(&self) -> bool {
            false
        }
    }

    impl AudioBackend for FailingLoadBackend {
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            Err(AudioError::UnsupportedFormat {
                path: path.to_path_buf(),
            })
        }
        fn play(&mut self) -> Result<(), AudioError> {
            Err(AudioError::NoTrackLoaded)
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_empty(&self) -> bool {
            true
        }
    }

    /// A backend that loads `slow.*` like a remote file on a server that does not answer: it waits for the network until
    /// the load is replaced (as a `PrefetchReader` with the load's cancel does), then fails.
    struct SlowRemoteBackend {
        loaded: bool,
    }

    impl AudioBackend for SlowRemoteBackend {
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            self.loaded = false;
            if path.to_string_lossy().starts_with("slow") {
                let cancel = player_core::load_cancel().expect("a numbered load is running");
                let started = Instant::now();
                while !cancel() {
                    assert!(started.elapsed() < Duration::from_secs(5), "never replaced");
                    thread::sleep(Duration::from_millis(5));
                }
                return Err(AudioError::FileOpen {
                    path: path.to_path_buf(),
                    message: player_core::LOAD_SUPERSEDED.to_owned(),
                });
            }
            self.loaded = true;
            Ok(Some(Duration::from_secs(1)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            self.loaded = false;
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_empty(&self) -> bool {
            !self.loaded
        }
    }

    #[test]
    fn a_newer_load_replaces_one_that_waits_for_a_server_and_reports_nothing_for_it() {
        let player = PlayerHandle::with_backend_factory(|| {
            Ok(Box::new(SlowRemoteBackend { loaded: false }))
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);

        let slow = player.request_load_and_play("slow-remote").unwrap();
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        let local = player.request_load_and_play("local").unwrap();

        // The replaced load answers at once, with an error nobody shows; the newer one plays.
        assert!(slow.wait(Duration::from_secs(2)).is_err());
        assert!(local.wait(Duration::from_secs(2)).is_ok());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlaybackState::Playing);
        assert!(snapshot.last_error.is_none(), "{:?}", snapshot.last_error);
    }

    /// A backend whose `bad*` files cannot be opened (leaving what is loaded alone, as every backend must), and whose
    /// remote files are checked by a probe: `moeremote://*/slow*` waits for the network until the choice is dropped,
    /// `moeremote://*/dead*` fails like an unreachable server, any other remote file opens.
    struct ProbedBackend {
        loaded: Option<(String, Instant)>,
        loads: Arc<Mutex<Vec<String>>>,
    }

    impl AudioBackend for ProbedBackend {
        fn probe(&self) -> Option<TrackProbe> {
            Some(Arc::new(|path: &Path| {
                let name = path.to_string_lossy().into_owned();
                if name.contains("/slow") {
                    let cancel =
                        player_core::load_cancel().expect("a probe runs as a numbered load");
                    let started = Instant::now();
                    while !cancel() {
                        assert!(started.elapsed() < Duration::from_secs(5), "never given up");
                        thread::sleep(Duration::from_millis(5));
                    }
                    return Err(AudioError::superseded());
                }
                if name.contains("/dead") {
                    return Err(AudioError::FileOpen {
                        path: path.to_path_buf(),
                        message: player_core::REMOTE_UNREACHABLE.to_owned(),
                    });
                }
                Ok(())
            }))
        }
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            let name = path.to_string_lossy().into_owned();
            self.loads.lock().unwrap().push(name.clone());
            if name.contains("bad") {
                return Err(AudioError::FileOpen {
                    path: path.to_path_buf(),
                    message: "no such file".to_owned(),
                });
            }
            self.loaded = Some((name, Instant::now()));
            Ok(Some(Duration::from_secs(60)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            self.loaded = None;
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            self.loaded
                .as_ref()
                .map_or(Duration::ZERO, |(_, started)| started.elapsed())
        }
        fn is_empty(&self) -> bool {
            self.loaded.is_none()
        }
    }

    fn probed_player() -> (PlayerHandle, Arc<Mutex<Vec<String>>>) {
        let loads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&loads);
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(ProbedBackend {
                loaded: None,
                loads: Arc::clone(&seen),
            }) as Box<dyn AudioBackend>)
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        (player, loads)
    }

    const SLOW_REMOTE: &str = "moeremote://00000000-0000-4000-8000-000000000001/slow.flac";
    const DEAD_REMOTE: &str = "moeremote://00000000-0000-4000-8000-000000000001/dead.flac";

    #[test]
    fn a_load_that_fails_leaves_the_playing_track_playing_and_the_snapshot_alone() {
        let (player, _loads) = probed_player();
        player
            .request_load_and_play("good.flac")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        thread::sleep(Duration::from_millis(120));
        let before = player.snapshot();
        assert_eq!(before.state, PlaybackState::Playing);
        assert!(before.position > Duration::ZERO);

        // A local file that cannot be opened.
        let failed = player
            .request_load_and_play("bad.flac")
            .unwrap()
            .wait(Duration::from_secs(1));
        assert!(matches!(failed, Err(AudioError::FileOpen { .. })));
        let after = player.snapshot();
        assert_eq!(after.state, PlaybackState::Playing);
        assert_eq!(after.duration, before.duration);
        assert!(after.last_error.is_none(), "{:?}", after.last_error);
        assert!(after.position >= before.position, "the position goes on");
        thread::sleep(Duration::from_millis(120));
        assert!(
            player.snapshot().position > after.position,
            "the music keeps running"
        );
    }

    #[test]
    fn a_remote_file_that_cannot_be_reached_is_never_loaded_and_the_music_goes_on() {
        let (player, loads) = probed_player();
        player
            .request_load_and_play("good.flac")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        let failed = player
            .request_load_and_play(DEAD_REMOTE)
            .unwrap()
            .wait(Duration::from_secs(2));
        match failed {
            Err(AudioError::FileOpen { message, .. }) => {
                assert!(player_core::is_remote_unreachable(&message), "{message}")
            }
            other => panic!("expected an unreachable-server error, got {other:?}"),
        }
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlaybackState::Playing);
        assert!(snapshot.last_error.is_none(), "{:?}", snapshot.last_error);
        assert_eq!(
            loads.lock().unwrap().as_slice(),
            ["good.flac"],
            "the dead file never reached the backend"
        );
    }

    #[test]
    fn while_a_server_is_asked_the_worker_answers_other_commands_and_the_position_keeps_running() {
        let (player, loads) = probed_player();
        player
            .request_load_and_play("good.flac")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        let slow = player.request_load_and_play(SLOW_REMOTE).unwrap();
        thread::sleep(Duration::from_millis(100));
        let during = player.snapshot();
        assert_eq!(
            during.state,
            PlaybackState::Playing,
            "state stays playing while the file is opened"
        );
        thread::sleep(Duration::from_millis(100));
        assert!(
            player.snapshot().position > during.position,
            "the position keeps running"
        );
        // A pause is answered at once, not after the server.
        let started = Instant::now();
        player
            .request_pause()
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(player.snapshot().state, PlaybackState::Paused);

        // The next choice replaces the one waiting for the server; the replaced one is answered with "superseded".
        let local = player.request_load_and_play("good2.flac").unwrap();
        assert!(local.wait(Duration::from_secs(1)).is_ok());
        assert!(slow
            .wait(Duration::from_secs(1))
            .unwrap_err()
            .is_superseded());
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        assert_eq!(
            loads.lock().unwrap().as_slice(),
            ["good.flac", "good2.flac"]
        );
    }

    #[test]
    fn a_server_that_never_answers_is_given_up_after_the_deadline() {
        let (player, loads) = probed_player();
        player
            .request_load_and_play("good.flac")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        let slow = player.request_load_and_play(SLOW_REMOTE).unwrap();
        let error = slow.wait(Duration::from_secs(2)).unwrap_err();
        match error {
            AudioError::FileOpen { message, .. } => {
                assert!(player_core::is_remote_unreachable(&message), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        assert_eq!(loads.lock().unwrap().as_slice(), ["good.flac"]);
    }

    #[test]
    fn stop_drops_a_choice_that_is_still_waiting_for_its_server() {
        let (player, loads) = probed_player();
        player
            .request_load_and_play("good.flac")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        let slow = player.request_load_and_play(SLOW_REMOTE).unwrap();
        thread::sleep(Duration::from_millis(50));
        player.stop().unwrap();
        assert!(slow
            .wait(Duration::from_secs(1))
            .unwrap_err()
            .is_superseded());
        thread::sleep(Duration::from_millis(100));
        assert_eq!(loads.lock().unwrap().as_slice(), ["good.flac"]);
        assert_ne!(player.snapshot().state, PlaybackState::Playing);
    }

    #[test]
    fn a_load_replaced_before_it_starts_is_skipped() {
        let (started, release) = (mpsc::channel(), mpsc::channel());
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(BlockingLoadBackend {
                started: started.0,
                release: release.1,
            }))
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        let first = player.request_load_and_play("first").unwrap();
        started.1.recv_timeout(Duration::from_secs(2)).unwrap();
        // Two more are asked for while the first one is being opened: only the newest is started.
        let skipped = player.request_load_and_play("second").unwrap();
        let newest = player.request_load_and_play("third").unwrap();
        release.0.send(()).unwrap();
        assert!(first.wait(Duration::from_secs(2)).is_ok());
        assert!(skipped.wait(Duration::from_secs(2)).is_err());
        started.1.recv_timeout(Duration::from_secs(2)).unwrap();
        release.0.send(()).unwrap();
        assert!(newest.wait(Duration::from_secs(2)).is_ok());
        assert!(
            started.1.try_recv().is_err(),
            "the skipped load never reached the backend"
        );
    }

    #[test]
    fn final_handle_drop_joins_worker() {
        let worker_exited = Arc::new(AtomicBool::new(false));
        let exited_from_worker = Arc::clone(&worker_exited);
        let player = PlayerHandle::with_backend_factory(move || {
            Ok(Box::new(DropObservedBackend {
                exited: exited_from_worker,
            }))
        })
        .unwrap();
        wait_for(&player, PlaybackState::Empty);
        drop(player);
        assert!(worker_exited.load(Ordering::SeqCst));
    }

    struct DropObservedBackend {
        exited: Arc<AtomicBool>,
    }

    impl Drop for DropObservedBackend {
        fn drop(&mut self) {
            self.exited.store(true, Ordering::SeqCst);
        }
    }

    impl AudioBackend for DropObservedBackend {
        fn load(&mut self, _path: &Path) -> Result<Option<Duration>, AudioError> {
            Ok(None)
        }
        fn play(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_empty(&self) -> bool {
            true
        }
    }
}
