//! `ExclusiveBackend`: the `AudioBackend` for WASAPI exclusive mode. One track at a time goes from the decoder (rodio,
//! DSD, Opus) through an optional channel remix and rate conversion into a [`Session`]; at 100 % volume with a rate
//! and channel count the device takes, the samples reach it unchanged.
//!
//! Two things keep exclusive mode from getting in the way:
//! - A track the device cannot take (in use, exclusive control not allowed, a Bluetooth endpoint, no usable format)
//!   plays through a shared-mode `RodioBackend` instead, and the reason is reported next to the output status. When
//!   exclusive mode is tried again comes only from the shared retry rule (`player_output_rules`): after a resume, a
//!   new track, a setting change or a device notification (device list, default device, a device freed or plugged
//!   back in; Windows has no notice that another program let an exclusive device go), one try per trigger, device
//!   notifications settled and capped at three failures in a row, no polling. A try keeps the shared fallback
//!   playing while the exclusive stream opens and switches only once it is open (a short silence at the switch is
//!   accepted); a failed try leaves the fallback untouched.
//! - Loading a track while no stream is open does not open one: the device is first taken by `play()`, so a track that
//!   is only loaded (e.g. the session restored at start-up) never holds it. Pausing closes the stream at once; at the
//!   end of the queue the worker asks for [`AudioBackend::release_output`], which closes it as soon as the device has
//!   played the last audio and [`END_TAIL`] of silence (DoP: idle frames). A finished track that the next one follows
//!   keeps the stream open. Playing again reopens it where the track was.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use player_output_rules::{Action, FailureClass, RetryTracker, Trigger, MAX_AUTO_FAILURES};
use rodio::{SampleRate, Source};

use super::dop::{DopOpenError, DopSource, DopTrackInfo};
use super::endpoint::{classify_open_failure, Endpoint};
use super::format::Negotiated;
use super::session::{Route, SampleSource, Session};
use crate::device_notify::DEFAULT_DEVICE_POLL_INTERVAL;
use crate::mirror::MixSource;
use crate::output_devices::ChannelMixer;
use crate::remote_guard::{HeldRebuild, HoldProbe, HOLD_TEXT};
use crate::resample::Resampled;
use crate::rodio_backend::{default_output_device_id, open_decoder_with, AudioDecoder};
use crate::{
    AudioBackend, AudioError, DsdSettings, DseeHxState, ExclusiveDiagnostics, ExclusiveInfo,
    ExclusiveRetryState, OutputStatus, PositionMeasurement, PositionReading, ResamplingConfig,
    ResamplingConversion, ResamplingInfo, ResamplingMode, MEASUREMENT_MAX_AGE_PULLS,
};

/// Milliseconds on a monotonic clock (replaceable in tests).
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
/// Whether an endpoint (`None` = the system default) is there; `None` = unknown.
type TargetProbe = Arc<dyn Fn(Option<&str>) -> Option<bool> + Send + Sync>;

/// Builds the endpoint on the render thread (WASAPI objects must stay on the thread that made them).
pub(crate) type EndpointFactory = Arc<dyn Fn() -> Result<Box<dyn Endpoint>, String> + Send + Sync>;
/// Builds the shared-mode backend that plays a track exclusive mode could not.
pub(crate) type FallbackFactory =
    Arc<dyn Fn() -> Result<Box<dyn AudioBackend>, AudioError> + Send + Sync>;

/// After the device has played the last audio, how long silence (DoP: the idle pattern) still goes out before a
/// stream asked to let go closes, so the DAC leaves DSD mode and the analog output settles without a click.
pub(crate) const END_TAIL: Duration = Duration::from_millis(100);

struct Track {
    path: PathBuf,
    source_rate: u32,
    duration: Option<Duration>,
    /// Where in the track the current source started.
    base: Duration,
    /// Frames the device had played when the current source started.
    played_at_start: u64,
    /// The track plays as DoP (DSD bits straight to the device); `None` is the PCM route.
    dop: Option<DopTrackInfo>,
}

/// The stream was closed while idle; this is where the track was.
struct Released {
    position: Duration,
    /// The track had played to its end.
    finished: bool,
}

/// The device or its format negotiation refused exclusive mode: why (for the user) and whether it may go away by itself
/// (for the retry rule, see `classify_open_failure`).
struct DeviceFailure {
    reason: String,
    class: FailureClass,
}

impl DeviceFailure {
    fn new(reason: String) -> Self {
        let class = classify_open_failure(&reason);
        Self { reason, class }
    }
}

/// Why opening a track in exclusive mode failed.
enum LoadError {
    /// The device or its format negotiation (worth falling back to shared mode).
    Device(DeviceFailure),
    /// The file or the conversion (shared mode would fail the same way).
    Audio(AudioError),
}

pub(crate) struct ExclusiveBackend {
    config: Arc<ResamplingConfig>,
    factory: EndpointFactory,
    fallback_factory: FallbackFactory,
    /// The device the backend was built for; a different chosen device makes the worker rebuild it.
    device: Option<String>,
    session: Option<Session>,
    track: Option<Track>,
    released: Option<Released>,
    /// The shared-mode backend playing the current track, and why exclusive mode could not.
    fallback: Option<Box<dyn AudioBackend>>,
    fallback_reason: Option<String>,
    /// Whether `fallback_reason` may go away by itself (`None` while no fallback plays).
    fallback_class: FailureClass,
    /// The shared retry rule deciding when a track in the fallback tries exclusive mode again.
    retry: RetryTracker,
    /// The device-notification generation the retry rule last saw (separate from `seen_device_generation`, which
    /// belongs to following the system default).
    retry_seen_generation: u64,
    /// Counts device notifications (replaceable in tests).
    device_generation: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Whether the endpoint exclusive mode is aimed at is there right now; `None` = unknown (replaceable in tests).
    target_probe: TargetProbe,
    clock: Clock,
    /// DoP is on but the current DSD track plays as converted PCM, and why.
    dop_fallback: Option<String>,
    /// The end of the queue asked for the device to be let go once the track has finished playing.
    release_requested: bool,
    /// When the stream was first seen finished while a release was asked for.
    finished_since: Option<Instant>,
    /// Asks Windows which endpoint is the default right now (replaceable in tests).
    default_probe: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    /// The default endpoint when the stream was opened; only kept while the backend follows the system default.
    opened_default: Option<String>,
    last_default_check: Instant,
    seen_device_generation: u64,
    /// Only while device notifications are not active (`device_notify::notifications_active`, replaceable in tests)
    /// is the system default polled at this interval.
    default_poll: Duration,
    notifications_active: Arc<dyn Fn() -> bool + Send + Sync>,
    volume: f32,
    paused: bool,
    /// Whether reopening a track would wait on an unreachable server (`remote_guard`; replaceable in tests).
    hold_probe: HoldProbe,
    /// A rebuild of the backend (exclusive mode left, another device chosen, the default moved) that is held back
    /// because of that, and what it was asked under; judged again only after a trigger.
    rebuild_hold: Option<HeldRebuild>,
    /// A change of the DSD route that was not applied to the open stream for the same reason.
    change_held: bool,
    /// Slowdown detector firings of the open session already seen (`RenderControl::slowdown_events`); reset whenever
    /// the session closes.
    slowdown_seen: u64,
    /// A slowdown was seen and the shared retry rule has not yet had its one attempt for it.
    slowdown_pending: bool,
    /// Reopens done because of a slowdown (a diagnostics counter, `ExclusiveDiagnostics::slowdown_restarts`).
    slowdown_restarts: u64,
}

impl ExclusiveBackend {
    /// Nothing is opened until a track loads, so building the backend never takes the device from other programs.
    pub(crate) fn new(config: Arc<ResamplingConfig>) -> Self {
        let device = config.primary_device();
        let endpoint_id = device.clone();
        let factory: EndpointFactory = Arc::new(move || {
            super::endpoint::WasapiEndpoint::new(endpoint_id.as_deref())
                .map(|endpoint| Box::new(endpoint) as Box<dyn Endpoint>)
        });
        let fallback_config = Arc::clone(&config);
        let fallback_factory: FallbackFactory = Arc::new(move || {
            crate::rodio_backend::RodioBackend::new_fallback(Arc::clone(&fallback_config))
                .map(|backend| Box::new(backend) as Box<dyn AudioBackend>)
        });
        let mut backend = Self::with_factories(config, factory, fallback_factory, device);
        backend.target_probe = Arc::new(super::endpoint::endpoint_present);
        backend
    }

    pub(crate) fn with_factories(
        config: Arc<ResamplingConfig>,
        factory: EndpointFactory,
        fallback_factory: FallbackFactory,
        device: Option<String>,
    ) -> Self {
        Self {
            config,
            factory,
            fallback_factory,
            device,
            session: None,
            track: None,
            released: None,
            fallback: None,
            fallback_reason: None,
            fallback_class: FailureClass::None,
            retry: RetryTracker::new(),
            retry_seen_generation: crate::device_notify::device_change_generation(),
            device_generation: Arc::new(crate::device_notify::device_change_generation),
            target_probe: Arc::new(|_| None),
            clock: {
                let epoch = Instant::now();
                Arc::new(move || epoch.elapsed().as_millis() as u64)
            },
            dop_fallback: None,
            release_requested: false,
            finished_since: None,
            default_probe: Arc::new(default_output_device_id),
            opened_default: None,
            last_default_check: Instant::now(),
            seen_device_generation: crate::device_notify::device_change_generation(),
            default_poll: DEFAULT_DEVICE_POLL_INTERVAL,
            notifications_active: Arc::new(crate::device_notify::notifications_active),
            volume: 1.0,
            paused: true,
            hold_probe: crate::remote_guard::default_probe(),
            rebuild_hold: None,
            change_held: false,
            slowdown_seen: 0,
            slowdown_pending: false,
            slowdown_restarts: 0,
        }
    }

    /// The track's samples as the stream wants them: remixed to the device's channel count, then converted to its rate.
    fn chain(decoder: AudioDecoder, negotiated: &Negotiated) -> Result<SampleSource, AudioError> {
        let remix = negotiated.remixed().then(|| {
            ChannelMixer::new(
                None,
                usize::from(negotiated.source_channels),
                usize::from(negotiated.format.channels),
            )
        });
        let target = SampleRate::new(negotiated.format.rate).unwrap_or(SampleRate::MIN);
        let convert = |error: &dyn std::fmt::Display| {
            AudioError::Backend(format!(
                "無法把取樣率轉換為 {} Hz：{error}",
                negotiated.format.rate
            ))
        };
        Ok(match (remix, negotiated.resampled()) {
            (None, false) => Box::new(decoder),
            (None, true) => Box::new(
                Resampled::new(decoder, target).map_err(|rejected| convert(&rejected.error))?,
            ),
            (Some(mixer), false) => Box::new(MixSource::new(decoder, mixer)),
            (Some(mixer), true) => Box::new(
                Resampled::new(MixSource::new(decoder, mixer), target)
                    .map_err(|rejected| convert(&rejected.error))?,
            ),
        })
    }

    fn close_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.close();
        }
        self.slowdown_seen = 0;
        self.slowdown_pending = false;
    }

    /// Try to open `path` as DoP at `position`, paused. `Ok(None)` means DoP cannot carry this track on this device
    /// (the reason is kept in `dop_fallback`) and the PCM route should be tried.
    fn open_dop(
        &mut self,
        path: &Path,
        position: Duration,
    ) -> Result<Option<Option<Duration>>, LoadError> {
        let (mut source, info) = match DopSource::open(path, 0) {
            Ok(opened) => opened,
            Err(DopOpenError::Unsupported(reason)) => {
                self.dop_fallback = Some(reason);
                return Ok(None);
            }
            Err(DopOpenError::Audio(error)) => return Err(LoadError::Audio(error)),
        };
        if let Some(reason) = player_dsd::native_policy::native_output_blocked(
            self.config.dsd.settings().no_native_dsd256,
            info.dsd_rate,
        ) {
            self.dop_fallback = Some(reason.to_owned());
            return Ok(None);
        }
        let frame = info.frame_at(position);
        if frame > 0 {
            source.seek_to_frame(frame).map_err(LoadError::Audio)?;
        }
        let reusable = self.session.as_ref().is_some_and(|session| {
            session.negotiated.dop
                && session.negotiated.format.rate == info.transport_rate
                && session.control.failure().is_none()
        });
        if !reusable {
            self.close_session();
            self.opened_default = if self.device.is_none() {
                (self.default_probe)()
            } else {
                None
            };
            let factory = Arc::clone(&self.factory);
            match Session::start_route(
                move || factory(),
                Route::Dop {
                    rate: info.transport_rate,
                },
                self.volume,
                true,
            ) {
                Ok(session) => self.session = Some(session),
                Err(reason) => {
                    self.dop_fallback = Some(reason);
                    return Ok(None);
                }
            }
        }
        let session = self.session.as_ref().expect("session was just opened");
        session.control.paused.store(true, Ordering::Release);
        let played_at_start = session.play_source(Box::new(source));
        self.track = Some(Track {
            path: path.to_path_buf(),
            source_rate: info.transport_rate,
            duration: Some(info.duration()),
            base: info.time_of(frame),
            played_at_start,
            dop: Some(info),
        });
        Ok(Some(Some(info.duration())))
    }

    /// Open `path` in exclusive mode at `position`, paused.
    fn open_exclusive(
        &mut self,
        path: &Path,
        position: Duration,
    ) -> Result<Option<Duration>, LoadError> {
        self.dop_fallback = None;
        if self.config.dsd.settings().dop && crate::dsd::is_dsd_path(path) {
            if let Some(duration) = self.open_dop(path, position)? {
                return Ok(duration);
            }
        }
        let mut decoder = open_decoder_with(path, &self.config.dsd).map_err(LoadError::Audio)?;
        let source_rate = decoder.sample_rate().get();
        let source_channels = decoder.channels().get();
        let duration = decoder.total_duration();
        let target = duration.map_or(position, |duration| position.min(duration));
        // The same format as the last track keeps the stream open (no re-open click); anything else reopens it.
        let reusable = self.session.as_ref().is_some_and(|session| {
            !session.negotiated.dop
                && session.negotiated.source_rate == source_rate
                && session.negotiated.source_channels == source_channels
                && session.control.failure().is_none()
        });
        if !reusable {
            self.close_session();
            // Following the system default: remember which endpoint it is now, to notice when Windows moves it.
            self.opened_default = if self.device.is_none() {
                (self.default_probe)()
            } else {
                None
            };
            let factory = Arc::clone(&self.factory);
            let session = Session::start(
                move || factory(),
                source_rate,
                source_channels,
                self.volume,
                true,
            )
            .map_err(|reason| LoadError::Device(DeviceFailure::new(reason)))?;
            self.session = Some(session);
        }
        let session = self.session.as_ref().expect("session was just opened");
        session.control.paused.store(true, Ordering::Release);
        if !target.is_zero() {
            decoder
                .try_seek(target)
                .map_err(|error| LoadError::Audio(AudioError::Seek(error.to_string())))?;
        }
        let chain = Self::chain(decoder, &session.negotiated).map_err(LoadError::Audio)?;
        let played_at_start = session.play_source(chain);
        self.track = Some(Track {
            path: path.to_path_buf(),
            source_rate,
            duration,
            base: target,
            played_at_start,
            dop: None,
        });
        Ok(duration)
    }

    /// Play the track through the shared-mode backend because exclusive mode could not.
    fn use_fallback(
        &mut self,
        path: &Path,
        position: Duration,
        failure: DeviceFailure,
    ) -> Result<Option<Duration>, AudioError> {
        let DeviceFailure { reason, class } = failure;
        self.close_session();
        // If the shared fallback fails too, the message carries both reasons.
        let both = |error: AudioError| {
            AudioError::Backend(format!(
                "獨佔模式無法使用：{reason}；改用共享模式也失敗：{error}"
            ))
        };
        let mut backend = (self.fallback_factory)().map_err(both)?;
        backend.set_volume(self.volume).map_err(both)?;
        let duration = if position.is_zero() {
            backend.load(path).map_err(both)?
        } else {
            backend.load_at(path, position).map_err(both)?.0
        };
        self.fallback = Some(backend);
        self.fallback_reason = Some(reason);
        self.fallback_class = class;
        // Only device notifications from now on are triggers for this fallback.
        self.retry_seen_generation = (self.device_generation)();
        Ok(duration)
    }

    /// A trigger of the shared retry rule arrived while the track plays in the shared fallback.
    fn retry_trigger(&mut self, trigger: Trigger, target_present: Option<bool>) {
        if self.fallback.is_none() {
            return;
        }
        let now = (self.clock)();
        self.retry
            .on_trigger(trigger, now, self.fallback_class, target_present, false);
        self.poll_retry();
    }

    /// Ask the retry rule whether to try exclusive mode now, and do it (called from the worker's periodic status check
    /// and right after a trigger; a `Defer` is simply asked again at the next check).
    fn poll_retry(&mut self) {
        // A track that has played to its end is left alone: the next track is the trigger that counts.
        if self
            .fallback
            .as_ref()
            .is_none_or(|fallback| fallback.is_empty())
            || self.retry.poll((self.clock)()) != Action::RetryNow
        {
            return;
        }
        let ok = self.retry_exclusive();
        self.retry.on_attempt(ok, (self.clock)());
    }

    /// Build before switching: open the exclusive stream while the shared fallback keeps playing; only once it is open
    /// stop the fallback and continue where it had got to, playing or paused as it was. A failed open leaves the
    /// fallback alone and updates the reason.
    fn retry_exclusive(&mut self) -> bool {
        let (Some(path), Some(fallback)) = (
            self.track.as_ref().map(|track| track.path.clone()),
            self.fallback.as_ref(),
        ) else {
            return false;
        };
        // The exclusive stream is opened from the file again; a remote track whose server is unreachable would wait on
        // the network here. The fallback keeps playing as it is, and the next trigger of the retry rule asks again.
        if (self.hold_probe)(&path) {
            self.fallback_reason = Some(HOLD_TEXT.to_owned());
            return false;
        }
        let opened_at = fallback.position();
        let dop_fallback = self.dop_fallback.take();
        match self.open_exclusive(&path, opened_at) {
            Ok(_) => {}
            Err(error) => {
                // A file or conversion error after the stream opened would leave it open: the fallback plays on.
                self.close_session();
                self.dop_fallback = dop_fallback;
                match error {
                    LoadError::Device(DeviceFailure { reason, class }) => {
                        self.fallback_reason = Some(reason);
                        self.fallback_class = class;
                    }
                    LoadError::Audio(error) => {
                        eprintln!("[audio] exclusive retry could not open the track: {error}");
                    }
                }
                return false;
            }
        }
        let mut fallback = self
            .fallback
            .take()
            .expect("the fallback was checked above");
        let reached = fallback.position();
        let _ = fallback.stop();
        drop(fallback);
        self.fallback_reason = None;
        self.fallback_class = FailureClass::None;
        self.released = None;
        self.release_requested = false;
        self.finished_since = None;
        if reached > opened_at {
            // The fallback played on while the stream opened: continue from where it got to.
            if let Err(error) = self.seek(reached) {
                eprintln!("[audio] exclusive retry could not move to {reached:?}: {error}");
            }
        }
        if self.paused {
            // Paused: the device is not held; `play()` opens it again where the track is.
            self.release();
        } else if let Some(session) = self.session.as_ref() {
            session.control.paused.store(false, Ordering::Release);
        }
        true
    }

    /// The device of an open stream consumes frames far below the nominal rate (`slowdown.rs`): reopen it where it is,
    /// exactly as a pause and a play would. The slowdown is a trigger (`streamSlowed`) of the shared retry rule: one
    /// attempt per trigger, settled and spaced by the rule, no timer or cool-down of its own. Called from the worker's
    /// periodic status check; a `Defer` is asked again at the next one.
    fn check_slowdown(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let events = session.control.slowdown_events.load(Ordering::Acquire);
        if events > self.slowdown_seen {
            self.slowdown_seen = events;
            self.slowdown_pending = true;
            self.log_slowdown(session);
            let now = (self.clock)();
            self.retry.on_trigger(
                Trigger::StreamSlowed,
                now,
                FailureClass::Transient,
                None,
                false,
            );
        }
        // Only a stream that is playing (not paused, not finished, not letting go at the end of the queue) is
        // reopened; the next trigger judges the others.
        if !self.slowdown_pending
            || self.paused
            || self.release_requested
            || self.track.is_none()
            || session.ring.finished()
            || self.retry.poll((self.clock)()) != Action::RetryNow
        {
            return;
        }
        self.slowdown_pending = false;
        let ok = self.restart_stream();
        self.retry.on_attempt(ok, (self.clock)());
    }

    /// One line in the log, in the style of the open-time timing line, saying what was measured.
    fn log_slowdown(&self, session: &Session) {
        let stats = session.control.stats.snapshot();
        let nominal = session.negotiated.format.rate;
        let expected_us = if nominal == 0 {
            0
        } else {
            stats.buffer_frames * 1_000_000 / u64::from(nominal)
        };
        let device = self
            .device
            .as_deref()
            .or(self.opened_default.as_deref())
            .map_or_else(
                || "default".to_owned(),
                |id| {
                    let chars: Vec<char> = id.chars().collect();
                    chars[chars.len().saturating_sub(12)..].iter().collect()
                },
            );
        eprintln!(
            "[audio] exclusive slowdown: interval_avg_us={} expected_interval_us={} nominal_rate={} consumed_frames_per_second={} device=...{}",
            stats.interval_avg_us,
            expected_us,
            nominal,
            session.control.slowdown_rate.load(Ordering::Acquire),
            device
        );
    }

    /// Release the device and open the stream again at the current position, still playing: what a user's pause and
    /// play do (`release`, then `open` where the track was, then unpause). The queue, the seek state and the position
    /// are untouched. `false` when it could not be done (the stream is left as it was, or closed with the track kept
    /// where it was when only the file failed).
    fn restart_stream(&mut self) -> bool {
        let Some(path) = self.track.as_ref().map(|track| track.path.clone()) else {
            return false;
        };
        // Reopening reads the file again; a remote track whose server is unreachable would wait on the network here.
        if (self.hold_probe)(&path) {
            return false;
        }
        let position = self.position();
        self.release();
        self.released = None;
        if let Err(error) = self.open(&path, position) {
            eprintln!("[audio] exclusive slowdown restart could not reopen the track: {error}");
            self.released = Some(Released {
                position,
                finished: false,
            });
            return false;
        }
        self.slowdown_restarts += 1;
        if let Err(error) = self.play() {
            eprintln!("[audio] exclusive slowdown restart could not resume playing: {error}");
            return false;
        }
        true
    }

    /// Whether the rebuild of the backend that was asked for must wait because the loaded track is a remote one whose
    /// server is unreachable (`remote_guard`): the old output stays, and the rebuild is judged again only after a
    /// trigger (a device notification, a changed choice, a new track, a resume). The rebuild after a lost stream does
    /// not come through here: nothing is left to keep.
    fn rebuild_held(&mut self) -> bool {
        let track = self.track.as_ref().map(|track| track.path.clone());
        HeldRebuild::wait(
            &mut self.rebuild_hold,
            &self.hold_probe,
            track.as_deref(),
            (self.device_generation)(),
            (self.config.exclusive(), self.config.primary_device()),
        )
    }

    /// What the UI is told about trying exclusive mode again (only while the fallback plays).
    fn retry_state(&self) -> Option<ExclusiveRetryState> {
        self.fallback.as_ref()?;
        Some(match self.fallback_class {
            FailureClass::Permanent => ExclusiveRetryState::Permanent,
            _ if self.retry.auto_failures_in_row() >= MAX_AUTO_FAILURES => {
                ExclusiveRetryState::Exhausted
            }
            _ => ExclusiveRetryState::Waiting,
        })
    }

    /// Load (or reopen) a track: exclusive mode first, the shared fallback when the device cannot take it.
    fn open(&mut self, path: &Path, position: Duration) -> Result<Option<Duration>, AudioError> {
        match self.open_exclusive(path, position) {
            Ok(duration) => Ok(duration),
            Err(LoadError::Audio(error)) => Err(error),
            Err(LoadError::Device(failure)) => self.use_fallback(path, position, failure),
        }
    }

    /// Load a track: through the open stream when there is one (same format keeps it open, no click between tracks),
    /// otherwise only remember it, so the device is first taken by `play()` (ADR 0020).
    fn load_track(
        &mut self,
        path: &Path,
        position: Duration,
    ) -> Result<Option<Duration>, AudioError> {
        let stream_open = self
            .session
            .as_ref()
            .is_some_and(|session| session.control.failure().is_none());
        if stream_open {
            return self.open(path, position);
        }
        self.close_session();
        let decoder = open_decoder_with(path, &self.config.dsd)?;
        let duration = decoder.total_duration();
        let target = duration.map_or(position, |duration| position.min(duration));
        self.track = Some(Track {
            path: path.to_path_buf(),
            source_rate: decoder.sample_rate().get(),
            duration,
            base: target,
            played_at_start: 0,
            dop: None,
        });
        self.released = Some(Released {
            position: target,
            finished: false,
        });
        Ok(duration)
    }

    /// Let the device go; the track stays where it is.
    fn release(&mut self) {
        let position = self.position();
        let finished = self
            .session
            .as_ref()
            .is_some_and(|session| session.ring.finished());
        self.close_session();
        self.released = Some(Released { position, finished });
        self.release_requested = false;
        self.finished_since = None;
    }

    fn reset_for_load(&mut self) {
        // A new track is a trigger: nothing stays held for the old one.
        self.rebuild_hold = None;
        self.change_held = false;
        self.fallback = None;
        self.fallback_reason = None;
        self.fallback_class = FailureClass::None;
        // A new track is the retry rule's `newTrack` trigger: its first open (on load through an open stream, or on
        // the first `play()`) is that trigger's one try, so the rule starts over for it.
        self.retry = RetryTracker::new();
        self.dop_fallback = None;
        self.released = None;
        self.release_requested = false;
        self.finished_since = None;
        self.track = None;
        self.paused = true;
    }
}

/// `noNativeDsd256` flipped while DoP is on and the current track is, or may be, a DSD256 one carried as DoP or
/// refused for the setting: the track is opened again. A track that already plays as DoP at another rate stays.
fn dsd256_route_changed(track: Option<&Track>, before: DsdSettings, after: DsdSettings) -> bool {
    before.no_native_dsd256 != after.no_native_dsd256
        && after.dop
        && track.is_none_or(|track| {
            track
                .dop
                .is_none_or(|info| info.dsd_rate == player_dsd::native_policy::DSD256_RATE_HZ)
        })
}

impl AudioBackend for ExclusiveBackend {
    fn probe(&self) -> Option<crate::TrackProbe> {
        Some(crate::rodio_backend::decoder_probe(Arc::clone(
            &self.config.dsd,
        )))
    }

    fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
        // Opening a track gives up the one that is loaded, so the new file is checked first: a file that cannot be
        // opened leaves the playing track alone (ADR 0036).
        open_decoder_with(path, &self.config.dsd)?;
        self.reset_for_load();
        self.load_track(path, Duration::ZERO)
    }

    fn load_at(
        &mut self,
        path: &Path,
        position: Duration,
    ) -> Result<(Option<Duration>, Duration), AudioError> {
        self.reset_for_load();
        let duration = self.load_track(path, position)?;
        let target = duration.map_or(position, |duration| position.min(duration));
        Ok((duration, target))
    }

    fn play(&mut self) -> Result<(), AudioError> {
        if self.paused {
            // Resuming is a trigger: a change held for an unreachable server is judged again. (A stream that was
            // released by the pause is opened again below with whatever is chosen now.)
            self.rebuild_hold = None;
            self.change_held = false;
        }
        if self.fallback.is_some() {
            // Continuing from the shared fallback is the retry rule's `resume` trigger. `paused` is cleared first so a
            // successful try starts the exclusive stream playing instead of letting the device go again.
            let resuming = self.paused;
            self.paused = false;
            if resuming {
                self.retry_trigger(Trigger::Resume, None);
            }
            if let Some(backend) = self.fallback.as_mut() {
                if let Err(error) = backend.play() {
                    self.paused = resuming;
                    return Err(error);
                }
                return Ok(());
            }
            // Back in exclusive mode, already playing.
            return Ok(());
        }
        if let Some(released) = self.released.take() {
            let Some(path) = self.track.as_ref().map(|track| track.path.clone()) else {
                return Err(AudioError::NoTrackLoaded);
            };
            if let Err(error) = self.open(&path, released.position) {
                // Still not open: a later `play()` tries again from the same place.
                self.released = Some(released);
                return Err(error);
            }
            if let Some(backend) = self.fallback.as_mut() {
                backend.play()?;
                self.paused = false;
                return Ok(());
            }
        }
        let (Some(session), Some(_)) = (self.session.as_ref(), self.track.as_ref()) else {
            return Err(AudioError::NoTrackLoaded);
        };
        self.paused = false;
        self.release_requested = false;
        self.finished_since = None;
        // Paused, the ring was not asked: its last request dates the position from before the pause.
        session.ring.forget_pull();
        session.control.paused.store(false, Ordering::Release);
        Ok(())
    }

    fn pause(&mut self) -> Result<(), AudioError> {
        if let Some(backend) = self.fallback.as_mut() {
            self.paused = true;
            return backend.pause();
        }
        self.paused = true;
        if let Some(session) = self.session.as_ref() {
            session.control.paused.store(true, Ordering::Release);
            session.ring.forget_pull();
        }
        // Pausing gives the device back at once; `play()` opens it again where the track was.
        if self.session.is_some() && self.track.is_some() {
            self.release();
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        if let Some(mut backend) = self.fallback.take() {
            let _ = backend.stop();
        }
        // Stopping gives the device back to other programs.
        self.fallback_reason = None;
        self.fallback_class = FailureClass::None;
        self.retry = RetryTracker::new();
        self.rebuild_hold = None;
        self.change_held = false;
        self.released = None;
        self.track = None;
        self.paused = true;
        self.close_session();
        Ok(())
    }

    fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
        if let Some(backend) = self.fallback.as_mut() {
            return backend.seek(position);
        }
        let Some(track) = self.track.as_mut() else {
            return Err(AudioError::NoTrackLoaded);
        };
        let target = track
            .duration
            .map_or(position, |duration| position.min(duration));
        if let Some(released) = self.released.as_mut() {
            // The stream is closed: the new position is used when it opens again.
            released.position = target;
            released.finished = false;
            return Ok(target);
        }
        let Some(session) = self.session.as_ref() else {
            return Err(AudioError::NoTrackLoaded);
        };
        if let Some(info) = track.dop {
            // DSD has no filter state: the new source starts at exactly this frame.
            let frame = info.frame_at(target);
            let (source, _) = DopSource::open(&track.path, frame).map_err(|error| match error {
                DopOpenError::Audio(error) => error,
                DopOpenError::Unsupported(reason) => AudioError::Backend(reason),
            })?;
            track.played_at_start = session.play_source(Box::new(source));
            track.base = info.time_of(frame);
            return Ok(track.base);
        }
        let decoder = {
            let mut decoder = open_decoder_with(&track.path, &self.config.dsd)?;
            if !target.is_zero() {
                decoder
                    .try_seek(target)
                    .map_err(|error| AudioError::Seek(error.to_string()))?;
            }
            decoder
        };
        let chain = Self::chain(decoder, &session.negotiated)?;
        track.played_at_start = session.play_source(chain);
        track.base = target;
        Ok(target)
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), AudioError> {
        self.volume = volume;
        if let Some(session) = self.session.as_ref() {
            session
                .control
                .volume
                .store(volume.to_bits(), Ordering::Relaxed);
        }
        if let Some(backend) = self.fallback.as_mut() {
            backend.set_volume(volume)?;
        }
        Ok(())
    }

    fn set_resampling_mode(&mut self, mode: ResamplingMode) -> Result<(), AudioError> {
        match self.fallback.as_mut() {
            Some(backend) => backend.set_resampling_mode(mode),
            None => Ok(()),
        }
    }

    fn set_dsee_hx(&mut self, enabled: bool) -> Result<(), AudioError> {
        match self.fallback.as_mut() {
            Some(backend) => backend.set_dsee_hx(enabled),
            None => Ok(()),
        }
    }

    fn set_dsd_settings(&mut self, settings: DsdSettings) -> Result<(), AudioError> {
        let before = self.config.dsd.settings();
        self.config.dsd.set(settings);
        let after = self.config.dsd.settings();
        let is_dsd_track = self
            .track
            .as_ref()
            .is_some_and(|track| crate::dsd::is_dsd_path(&track.path));
        if let Some(backend) = self.fallback.as_mut() {
            backend.set_dsd_settings(settings)?;
            // DoP on or off, or another PCM rate, changes what a DSD track asks of the device: the retry rule's
            // `settingChanged` trigger (the gain does not, so dragging it opens nothing).
            if is_dsd_track
                && (before.dop != after.dop
                    || before.output_rate != after.output_rate
                    || dsd256_route_changed(self.track.as_ref(), before, after))
            {
                self.retry_trigger(Trigger::SettingChanged, None);
            }
            return Ok(());
        }
        // The gain is followed live by the PCM sources. DoP on or off needs the current DSD track opened again (where
        // it is, in the state it is in); so does another PCM output rate whenever the track plays as PCM: DoP off, or
        // DoP on but the device refused it and the track fell back to converted PCM (a track playing as DoP does not
        // use the rate).
        let route_changed = before.dop != after.dop
            || dsd256_route_changed(self.track.as_ref(), before, after)
            || (before.output_rate != after.output_rate
                && self.track.as_ref().is_some_and(|track| track.dop.is_none()));
        if !route_changed || self.released.is_some() {
            return Ok(());
        }
        let Some(path) = self
            .track
            .as_ref()
            .map(|track| track.path.clone())
            .filter(|path| crate::dsd::is_dsd_path(path))
        else {
            return Ok(());
        };
        // Opening the track again would wait on an unreachable server: the stream keeps playing as it is, and the
        // new route is used when the track is opened next (a new track, or a pause and resume).
        self.change_held = (self.hold_probe)(&path);
        if self.change_held {
            return Ok(());
        }
        let position = self.position();
        let was_playing = !self.paused;
        self.open(&path, position)?;
        if was_playing {
            self.play()?;
        }
        Ok(())
    }

    fn position(&self) -> Duration {
        self.position_reading().position
    }

    fn position_reading(&self) -> PositionReading {
        if let Some(backend) = self.fallback.as_ref() {
            return backend.position_reading();
        }
        if let Some(released) = self.released.as_ref() {
            return PositionReading {
                position: released.position,
                measured: None,
            };
        }
        let (Some(session), Some(track)) = (self.session.as_ref(), self.track.as_ref()) else {
            return PositionReading {
                position: Duration::ZERO,
                measured: None,
            };
        };
        let rate = u64::from(session.negotiated.format.rate).max(1);
        // The frames taken from the ring and when the render thread took them, read together (ADR 0028).
        let (played_frames, pulled_at, pull_interval) = session.ring.played_frames_reading();
        let played = played_frames.saturating_sub(track.played_at_start);
        // The endpoint buffer holds about one period that has been taken from the ring but is not audible yet.
        let latency = session.control.latency_frames.load(Ordering::Relaxed);
        let audible = played.saturating_sub(latency);
        let position = track.base + Duration::from_secs_f64(audible as f64 / rate as f64);
        let position = track
            .duration
            .map_or(position, |duration| position.min(duration));
        // Before the track's first frame is audible the position stands at its start: nothing to advance yet.
        let measured = match (pulled_at, pull_interval) {
            (Some(at), Some(interval)) if !self.paused && played > latency => {
                Some(PositionMeasurement {
                    at,
                    max_age: Some(interval * MEASUREMENT_MAX_AGE_PULLS),
                })
            }
            _ => None,
        };
        PositionReading { position, measured }
    }

    fn is_empty(&self) -> bool {
        if let Some(backend) = self.fallback.as_ref() {
            return backend.is_empty();
        }
        if let Some(released) = self.released.as_ref() {
            return released.finished;
        }
        match (self.session.as_ref(), self.track.as_ref()) {
            (Some(session), Some(_)) => session.ring.finished(),
            _ => true,
        }
    }

    fn resampling_info(&self) -> Option<ResamplingInfo> {
        if let Some(backend) = self.fallback.as_ref() {
            let mut info = backend.resampling_info()?;
            info.exclusive_fallback = self.fallback_reason.clone();
            info.exclusive_retry = self.retry_state();
            return Some(info);
        }
        let session = self.session.as_ref()?;
        let negotiated = &session.negotiated;
        let format = negotiated.format;
        let dop = self.track.as_ref().and_then(|track| track.dop);
        // A change that waits for an unreachable server says so where the fallback reason would be.
        let held = self.rebuild_hold.is_some() || self.change_held;
        // DoP is the file's own bits: the player's volume does not touch them.
        let volume_applied = dop.is_none() && self.volume < 0.9999;
        Some(ResamplingInfo {
            mode: ResamplingMode::HighQuality,
            source_rate: self.track.as_ref().map(|track| track.source_rate),
            output_rate: format.rate,
            device_rate: format.rate,
            conversion: if negotiated.resampled() {
                ResamplingConversion::HighQuality
            } else {
                ResamplingConversion::None
            },
            fallback_reason: None,
            dsee_hx: DseeHxState::Off,
            dsee_notice: None,
            dsee_output_rate: None,
            exclusive: Some(ExclusiveInfo {
                bits: format.container.valid_bits(),
                channels: format.channels,
                source_channels: negotiated.source_channels,
                bit_perfect: !negotiated.resampled() && !negotiated.remixed() && !volume_applied,
                volume_applied,
                underruns: session.control.underruns.load(Ordering::Relaxed),
                dop_dsd_rate: dop.map(|info| info.dsd_rate),
                dop_fallback: self.dop_fallback.clone(),
                diagnostics: {
                    let stats = session.control.stats.snapshot();
                    ExclusiveDiagnostics {
                        buffer_frames: stats.buffer_frames,
                        period_hns: stats.period_hns,
                        default_period_hns: stats.default_period_hns,
                        min_period_hns: stats.min_period_hns,
                        event_interval_avg_us: stats.interval_avg_us,
                        event_interval_min_us: stats.interval_min_us,
                        event_interval_max_us: stats.interval_max_us,
                        written_frames_per_second: stats.written_frames_per_second,
                        events_buffer_free: stats.events_full,
                        events_buffer_partial: stats.events_partial,
                        slowdown_restarts: self.slowdown_restarts,
                    }
                },
            }),
            exclusive_fallback: held.then(|| HOLD_TEXT.to_owned()),
            exclusive_retry: held.then_some(ExclusiveRetryState::Waiting),
        })
    }

    fn output_status(&mut self) -> OutputStatus {
        // Leaving exclusive mode, or choosing another device, rebuilds the backend (the worker restores the track).
        if !self.config.exclusive() || self.config.primary_device() != self.device {
            if !self.rebuild_held() {
                return OutputStatus::DefaultDeviceChanged;
            }
        } else if self
            .rebuild_hold
            .as_ref()
            .is_some_and(|held| held.asked_under() != (true, self.device.clone()))
        {
            // The choice is back as it was: nothing is waiting any more.
            self.rebuild_hold = None;
        }
        if self.fallback.is_some() {
            // The worker's periodic status check is where the retry rule is asked (no timer of its own): a device
            // notification since the last look is the `devicesChanged` trigger (re-plug, default moved, device freed),
            // with whether the target endpoint is there now; otherwise a deferred try may have come due.
            let generation = (self.device_generation)();
            if generation != self.retry_seen_generation {
                self.retry_seen_generation = generation;
                let present = (self.target_probe)(self.device.as_deref());
                self.retry_trigger(Trigger::DevicesChanged, present);
            } else {
                self.poll_retry();
            }
            if let Some(backend) = self.fallback.as_mut() {
                return backend.output_status();
            }
            // Back in exclusive mode: the checks below apply to the new stream.
        }
        if let Some(reason) = self
            .session
            .as_ref()
            .and_then(|session| session.control.failure())
        {
            return OutputStatus::Lost(reason);
        }
        self.check_slowdown();
        // Following the system default and Windows moved it: the worker rebuilds the backend on the new default (the
        // shared-mode backend does the same; an exclusive stream is bound to the endpoint it opened).
        if self.device.is_none() && self.session.is_some() {
            let now = Instant::now();
            let generation = (self.device_generation)();
            if crate::device_notify::default_check_due(
                (self.notifications_active)(),
                generation != self.seen_device_generation,
                now.duration_since(self.last_default_check),
                self.default_poll,
            ) {
                self.seen_device_generation = generation;
                self.last_default_check = now;
                let moved = match (self.opened_default.as_ref(), (self.default_probe)()) {
                    (Some(opened), Some(current)) => *opened != current,
                    _ => false,
                };
                if moved && !self.rebuild_held() {
                    return OutputStatus::DefaultDeviceChanged;
                }
            }
        }
        // The end of the queue: let the device go once it has played the last audio and the tail of silence.
        if self.release_requested && self.track.is_some() {
            if let Some(session) = self.session.as_ref() {
                if session.ring.finished() {
                    let now = Instant::now();
                    let since = *self.finished_since.get_or_insert(now);
                    let rate = session.negotiated.format.rate.max(1);
                    let buffered = Duration::from_secs_f64(
                        session.control.latency_frames.load(Ordering::Relaxed) as f64
                            / f64::from(rate),
                    );
                    if now.duration_since(since) >= buffered + END_TAIL {
                        self.release();
                    }
                }
            }
        }
        OutputStatus::Healthy
    }

    fn release_output(&mut self) {
        if let Some(backend) = self.fallback.as_mut() {
            backend.release_output();
            return;
        }
        if self.session.is_some() && self.track.is_some() {
            if self.paused {
                self.release();
            } else {
                // Still draining the last audio: `output_status` closes the stream once it is out.
                self.release_requested = true;
            }
        }
    }
}

impl Drop for ExclusiveBackend {
    fn drop(&mut self) {
        self.close_session();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exclusive::endpoint::fake::{Capture, FakeEndpoint};
    use crate::exclusive::format::{Container, StreamFormat};
    use std::time::Instant;

    fn format(rate: u32, channels: u16, container: Container) -> StreamFormat {
        StreamFormat {
            rate,
            channels,
            container,
        }
    }

    /// What the fake shared-mode fallback was asked to do.
    #[derive(Default)]
    struct SharedLog {
        calls: std::sync::Mutex<Vec<String>>,
    }

    struct FakeShared {
        log: Arc<SharedLog>,
    }

    impl AudioBackend for FakeShared {
        fn load(&mut self, path: &Path) -> Result<Option<Duration>, AudioError> {
            self.log
                .calls
                .lock()
                .unwrap()
                .push(format!("load {}", path.display()));
            Ok(Some(Duration::from_secs(1)))
        }
        fn play(&mut self) -> Result<(), AudioError> {
            self.log.calls.lock().unwrap().push("play".to_owned());
            Ok(())
        }
        fn pause(&mut self) -> Result<(), AudioError> {
            self.log.calls.lock().unwrap().push("pause".to_owned());
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioError> {
            self.log.calls.lock().unwrap().push("stop".to_owned());
            Ok(())
        }
        fn seek(&mut self, position: Duration) -> Result<Duration, AudioError> {
            self.log.calls.lock().unwrap().push("seek".to_owned());
            Ok(position)
        }
        fn set_volume(&mut self, _volume: f32) -> Result<(), AudioError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::from_secs(5)
        }
        fn is_empty(&self) -> bool {
            false
        }
        fn resampling_info(&self) -> Option<ResamplingInfo> {
            Some(ResamplingInfo {
                mode: ResamplingMode::HighQuality,
                source_rate: Some(44_100),
                output_rate: 96_000,
                device_rate: 96_000,
                conversion: ResamplingConversion::HighQuality,
                fallback_reason: None,
                dsee_hx: DseeHxState::Off,
                dsee_notice: None,
                dsee_output_rate: None,
                exclusive: None,
                exclusive_fallback: None,
                exclusive_retry: None,
            })
        }
    }

    struct Rig {
        backend: ExclusiveBackend,
        capture: Arc<Capture>,
        /// The formats the fake device takes right now (change it to make the device refuse or accept).
        accepts: Arc<std::sync::Mutex<Vec<StreamFormat>>>,
        shared: Arc<SharedLog>,
        /// When set, opening the endpoint fails with this reason (the device in use, unplugged, ...).
        refuse: Arc<std::sync::Mutex<Option<String>>>,
        /// Times an exclusive open was tried (the endpoint factory was called).
        opens: Arc<std::sync::atomic::AtomicUsize>,
        /// The fake device-notification generation, clock (ms) and target presence.
        generation: Arc<std::sync::atomic::AtomicU64>,
        clock: Arc<std::sync::atomic::AtomicU64>,
        present: Arc<std::sync::Mutex<Option<bool>>>,
    }

    impl Rig {
        /// Windows sent a device notification.
        fn device_event(&self) {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }

        fn at(&self, ms: u64) {
            self.clock.store(ms, Ordering::Release);
        }

        fn opens(&self) -> usize {
            self.opens.load(Ordering::Acquire)
        }

        fn retry_state(&self) -> Option<ExclusiveRetryState> {
            self.backend
                .resampling_info()
                .and_then(|info| info.exclusive_retry)
        }
    }

    fn rig(accepts: Vec<StreamFormat>) -> Rig {
        let capture = Arc::new(Capture::default());
        let accepts = Arc::new(std::sync::Mutex::new(accepts));
        let shared = Arc::new(SharedLog::default());
        let refuse = Arc::new(std::sync::Mutex::new(None::<String>));
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let device_capture = Arc::clone(&capture);
        let device_accepts = Arc::clone(&accepts);
        let device_refuse = Arc::clone(&refuse);
        let device_opens = Arc::clone(&opens);
        let factory: EndpointFactory = Arc::new(move || {
            device_opens.fetch_add(1, Ordering::AcqRel);
            if let Some(reason) = device_refuse.lock().unwrap().clone() {
                return Err(reason);
            }
            Ok(Box::new(FakeEndpoint {
                accepts: device_accepts.lock().unwrap().clone(),
                capture: Arc::clone(&device_capture),
                period_frames: 256,
                tick: Duration::from_micros(300),
            }) as Box<dyn Endpoint>)
        });
        let shared_log = Arc::clone(&shared);
        let fallback: FallbackFactory = Arc::new(move || {
            Ok(Box::new(FakeShared {
                log: Arc::clone(&shared_log),
            }) as Box<dyn AudioBackend>)
        });
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        let mut backend = ExclusiveBackend::with_factories(config, factory, fallback, None);
        // No real device lookups in unit tests (the tests run in parallel threads).
        backend.default_probe = Arc::new(|| None);
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let present = Arc::new(std::sync::Mutex::new(None::<bool>));
        let fake_generation = Arc::clone(&generation);
        backend.device_generation = Arc::new(move || fake_generation.load(Ordering::Acquire));
        backend.seen_device_generation = 0;
        backend.retry_seen_generation = 0;
        let fake_clock = Arc::clone(&clock);
        backend.clock = Arc::new(move || fake_clock.load(Ordering::Acquire));
        let fake_present = Arc::clone(&present);
        backend.target_probe = Arc::new(move |_| *fake_present.lock().unwrap());
        Rig {
            backend,
            capture,
            accepts,
            shared,
            refuse,
            opens,
            generation,
            clock,
            present,
        }
    }

    fn fake_backend(accepts: Vec<StreamFormat>) -> (ExclusiveBackend, Arc<Capture>) {
        let rig = rig(accepts);
        (rig.backend, rig.capture)
    }

    /// A 16-bit stereo WAV whose samples are known (left rises, right falls), so the bytes the device receives can be
    /// compared with the file's own.
    fn write_wav(name: &str, rate: u32, frames: usize) -> (PathBuf, Vec<i16>) {
        let samples: Vec<i16> = (0..frames)
            .flat_map(|index| {
                let value = ((index * 7 + 13) % 30_000) as i16 + 1;
                [value, -value]
            })
            .collect();
        let data_len = (samples.len() * 2) as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for sample in &samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let path =
            std::env::temp_dir().join(format!("moe-exclusive-{}-{name}.wav", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        (path, samples)
    }

    fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A stereo DSD64 DSF of `bytes` bytes per channel with a deterministic bit pattern; returns the file and the
    /// per-channel bytes (MSB-first, as the stream hands them out).
    fn write_dsf(name: &str, bytes: usize) -> (PathBuf, Vec<u8>, Vec<u8>) {
        write_dsf_at(name, bytes, 2_822_400)
    }

    fn write_dsf_at(name: &str, bytes: usize, rate: u32) -> (PathBuf, Vec<u8>, Vec<u8>) {
        let left: Vec<u8> = (0..bytes).map(|i| (i * 37 + 11) as u8).collect();
        let right: Vec<u8> = (0..bytes).map(|i| (i * 91 + 5) as u8).collect();
        let image = player_dsd::testing::build_dsf(
            rate,
            bytes as u64 * 8,
            4096,
            false,
            &[left.clone(), right.clone()],
        );
        let path =
            std::env::temp_dir().join(format!("moe-exclusive-{}-{name}.dsf", std::process::id()));
        std::fs::write(&path, image).unwrap();
        (path, left, right)
    }

    /// The 24-in-32 words the fake device received, as (marker, left bits, right bits) per frame.
    fn dop_frames(bytes: &[u8]) -> Vec<(u8, u16, u16)> {
        let words: Vec<i32> = bytes
            .chunks(4)
            .filter(|chunk| chunk.len() == 4)
            .map(|chunk| i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) >> 8)
            .collect();
        words
            .chunks(2)
            .filter(|frame| frame.len() == 2)
            .map(|frame| ((frame[0] >> 16) as u8, frame[0] as u16, frame[1] as u16))
            .collect()
    }

    fn dop_on(rig: &Rig) {
        rig.backend.config.dsd.set(crate::DsdSettings {
            dop: true,
            no_native_dsd256: false,
            ..Default::default()
        });
    }

    #[test]
    fn dop_reaches_the_device_as_the_dsd_bits_under_unbroken_alternating_markers() {
        let (path, left, right) = write_dsf("dop-bits", 8000);
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        // Idle frames keep flowing after the last audio.
        std::thread::sleep(Duration::from_millis(40));
        let info = rig.backend.resampling_info().expect("info");
        let exclusive = info.exclusive.expect("exclusive info");
        assert_eq!(exclusive.dop_dsd_rate, Some(2_822_400));
        assert_eq!(exclusive.bits, 24);
        assert!(exclusive.bit_perfect && !exclusive.volume_applied);
        assert_eq!(exclusive.dop_fallback, None);
        assert_eq!(
            rig.capture.opened.lock().unwrap().as_slice(),
            [format(176_400, 2, Container::Int24In32)]
        );

        let frames = dop_frames(&rig.capture.bytes.lock().unwrap());
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(
                frame.0,
                player_dsd::dop::DOP_MARKERS[index & 1],
                "the marker breaks at frame {index} (idle fill included)"
            );
        }
        let first = u16::from_be_bytes([left[0], left[1]]);
        let start = frames
            .iter()
            .position(|frame| frame.1 == first)
            .expect("the first audio frame");
        assert!(start > 0, "idle frames come before the audio");
        assert!(frames[..start]
            .iter()
            .all(|frame| frame.1 == 0x6969 && frame.2 == 0x6969));
        for index in 0..4000 {
            let expected_left = u16::from_be_bytes([left[index * 2], left[index * 2 + 1]]);
            let expected_right = u16::from_be_bytes([right[index * 2], right[index * 2 + 1]]);
            assert_eq!(
                (frames[start + index].1, frames[start + index].2),
                (expected_left, expected_right),
                "DSD bits at frame {index}"
            );
        }
        assert!(
            frames[start + 4000..]
                .iter()
                .rev()
                .take(20)
                .all(|frame| frame.1 == 0x6969),
            "idle pattern after the last audio"
        );
    }

    /// DSD inside WavPack (ADR 0025) reaches the device as DoP with exactly the bits of the DSF it was made from.
    #[test]
    fn dsd_inside_wavpack_reaches_the_device_as_dop_with_the_same_bits() {
        use player_dsd::testing::{modulate, tone};
        let rate = 2_822_400_u32;
        let samples = rate as usize / 5 / 16 * 16;
        let left = modulate(samples, tone(rate, 1_000.0, 0.25));
        let right = modulate(samples, tone(rate, 2_000.0, 0.25));
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../player-wavpack/tests/fixtures/dsd64.wv");
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        std::thread::sleep(Duration::from_millis(40));
        let exclusive = rig
            .backend
            .resampling_info()
            .expect("info")
            .exclusive
            .expect("exclusive info");
        assert_eq!(exclusive.dop_dsd_rate, Some(2_822_400));
        assert_eq!(exclusive.dop_fallback, None);
        assert!(exclusive.bit_perfect && !exclusive.volume_applied);

        let frames = dop_frames(&rig.capture.bytes.lock().unwrap());
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(
                frame.0,
                player_dsd::dop::DOP_MARKERS[index & 1],
                "the marker breaks at frame {index}"
            );
        }
        let first = u16::from_be_bytes([left[0], left[1]]);
        let start = frames
            .iter()
            .position(|frame| frame.1 == first)
            .expect("the first audio frame");
        let audio_frames = left.len() / 2;
        for index in 0..audio_frames {
            let expected_left = u16::from_be_bytes([left[index * 2], left[index * 2 + 1]]);
            let expected_right = u16::from_be_bytes([right[index * 2], right[index * 2 + 1]]);
            assert_eq!(
                (frames[start + index].1, frames[start + index].2),
                (expected_left, expected_right),
                "DSD bits at frame {index}"
            );
        }
    }

    #[test]
    fn dop_ignores_the_player_volume() {
        let (path, left, _) = write_dsf("dop-volume", 4000);
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        rig.backend.set_volume(0.3).unwrap();
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        let frames = dop_frames(&rig.capture.bytes.lock().unwrap());
        let first = u16::from_be_bytes([left[0], left[1]]);
        assert!(
            frames.iter().any(|frame| frame.1 == first),
            "the bits are untouched at volume 30 %"
        );
        let exclusive = rig.backend.resampling_info().unwrap().exclusive.unwrap();
        assert!(exclusive.bit_perfect && !exclusive.volume_applied);
    }

    #[test]
    fn a_device_that_refuses_dop_plays_the_track_as_converted_pcm_and_says_why() {
        let (path, _, _) = write_dsf("dop-refused", 30_000);
        // Only 16-bit PCM at 176.4 kHz: DoP needs 24 bits, the converted PCM route takes 16.
        let mut rig = rig(vec![format(176_400, 2, Container::Int16)]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        let exclusive = rig.backend.resampling_info().unwrap().exclusive.unwrap();
        assert_eq!(exclusive.dop_dsd_rate, None);
        assert!(exclusive.dop_fallback.is_some(), "the reason is reported");
        assert_eq!(
            rig.capture.opened.lock().unwrap().as_slice(),
            [format(176_400, 2, Container::Int16)]
        );
    }

    #[test]
    fn dsd256_is_converted_to_pcm_when_native_output_is_switched_off_for_it() {
        let (path, _, _) = write_dsf_at("dop-256-off", 30_000, 11_289_600);
        let formats = vec![
            format(705_600, 2, Container::Int24In32),
            format(176_400, 2, Container::Int16),
        ];
        // Allowed: DSD256 goes out as DoP at 705.6 kHz.
        let mut allowed = rig(formats.clone());
        dop_on(&allowed);
        allowed.backend.load(&path).unwrap();
        allowed.backend.play().unwrap();
        let exclusive = allowed
            .backend
            .resampling_info()
            .unwrap()
            .exclusive
            .unwrap();
        assert_eq!(exclusive.dop_dsd_rate, Some(11_289_600));
        // Switched off for DSD256: the shared policy sends it through the PCM converter and says why.
        let mut blocked = rig(formats);
        blocked.backend.config.dsd.set(crate::DsdSettings {
            dop: true,
            no_native_dsd256: true,
            ..Default::default()
        });
        blocked.backend.load(&path).unwrap();
        blocked.backend.play().unwrap();
        let exclusive = blocked
            .backend
            .resampling_info()
            .unwrap()
            .exclusive
            .unwrap();
        assert_eq!(exclusive.dop_dsd_rate, None);
        assert_eq!(
            exclusive.dop_fallback.as_deref(),
            Some("DSD256 不使用原生輸出（依設定）")
        );
        // DSD64 is not affected by the setting.
        let (path64, _, _) = write_dsf("dop-64-unaffected", 30_000);
        let mut small = rig(vec![format(176_400, 2, Container::Int24In32)]);
        small.backend.config.dsd.set(crate::DsdSettings {
            dop: true,
            no_native_dsd256: true,
            ..Default::default()
        });
        small.backend.load(&path64).unwrap();
        small.backend.play().unwrap();
        let exclusive = small.backend.resampling_info().unwrap().exclusive.unwrap();
        assert_eq!(exclusive.dop_dsd_rate, Some(2_822_400));
    }

    #[test]
    fn dop_is_not_used_when_the_setting_is_off() {
        let (path, _, _) = write_dsf("dop-off", 30_000);
        let mut rig = rig(vec![
            format(176_400, 2, Container::Int24In32),
            format(176_400, 2, Container::Int16),
        ]);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        let exclusive = rig.backend.resampling_info().unwrap().exclusive.unwrap();
        assert_eq!(exclusive.dop_dsd_rate, None);
        assert_eq!(exclusive.dop_fallback, None);
    }

    #[test]
    fn seeking_a_dop_track_lands_on_a_frame_and_keeps_the_markers_unbroken() {
        let (path, left, _) = write_dsf("dop-seek", 40_000);
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        let landed = rig.backend.seek(Duration::from_millis(50)).unwrap();
        let frame = (0.050_f64 * 176_400.0) as u64;
        assert_eq!(landed, Duration::from_secs_f64(frame as f64 / 176_400.0));
        wait_until("the track to end", || rig.backend.is_empty());
        let frames = dop_frames(&rig.capture.bytes.lock().unwrap());
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(
                frame.0,
                player_dsd::dop::DOP_MARKERS[index & 1],
                "frame {index}"
            );
        }
        let at_seek = u16::from_be_bytes([left[frame as usize * 2], left[frame as usize * 2 + 1]]);
        assert!(
            frames.iter().any(|f| f.1 == at_seek),
            "the seek target's bits reach the device"
        );
    }

    #[test]
    fn a_wav_file_reaches_a_16_bit_device_sample_for_sample() {
        let (path, samples) = write_wav("bit-exact", 44_100, 30_000);
        let (mut backend, capture) = fake_backend(vec![format(44_100, 2, Container::Int16)]);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        wait_until("the track to end", || backend.is_empty());
        std::thread::sleep(Duration::from_millis(30));
        let bytes = capture.bytes.lock().unwrap().clone();
        let received: Vec<i16> = bytes
            .chunks(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let start = received.iter().position(|&value| value != 0).unwrap();
        assert_eq!(
            &received[start..start + samples.len()],
            &samples[..],
            "the file's samples, unchanged"
        );
        let info = backend.resampling_info().unwrap();
        let exclusive = info.exclusive.unwrap();
        assert!(exclusive.bit_perfect);
        assert_eq!((exclusive.bits, exclusive.channels), (16, 2));
        assert_eq!(info.conversion, ResamplingConversion::None);
    }

    #[test]
    fn a_24_bit_container_holds_the_16_bit_samples_shifted_up_exactly() {
        let (path, samples) = write_wav("container", 48_000, 10_000);
        let (mut backend, capture) = fake_backend(vec![format(48_000, 2, Container::Int24In32)]);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        wait_until("the track to end", || backend.is_empty());
        std::thread::sleep(Duration::from_millis(30));
        let bytes = capture.bytes.lock().unwrap().clone();
        let received: Vec<i32> = bytes
            .chunks(4)
            .map(|word| i32::from_le_bytes([word[0], word[1], word[2], word[3]]) >> 8)
            .collect();
        let start = received.iter().position(|&value| value != 0).unwrap();
        let expected: Vec<i32> = samples
            .iter()
            .map(|&value| i32::from(value) * 256)
            .collect();
        assert_eq!(&received[start..start + expected.len()], &expected[..]);
    }

    #[test]
    fn a_rate_the_device_refuses_is_converted_and_the_status_says_so() {
        let (path, _) = write_wav("convert", 44_100, 44_100);
        let (mut backend, capture) = fake_backend(vec![format(48_000, 2, Container::Int24In32)]);
        let duration = backend.load(&path).unwrap().unwrap();
        assert!((duration.as_secs_f64() - 1.0).abs() < 0.01);
        backend.play().unwrap();
        wait_until("the track to end", || backend.is_empty());
        std::thread::sleep(Duration::from_millis(30));
        let info = backend.resampling_info().unwrap();
        assert_eq!((info.source_rate, info.output_rate), (Some(44_100), 48_000));
        assert_eq!(info.conversion, ResamplingConversion::HighQuality);
        assert!(!info.exclusive.unwrap().bit_perfect);
        // About one second of 48 kHz stereo 24-in-32 reached the device (plus the silence around it).
        let frames = capture.bytes.lock().unwrap().len() / 8;
        assert!(frames >= 47_000, "{frames} frames");
    }

    #[test]
    fn volume_below_full_marks_the_stream_as_not_bit_perfect() {
        let (path, _) = write_wav("volume", 44_100, 2_000);
        let (mut backend, _capture) = fake_backend(vec![format(44_100, 2, Container::Int24In32)]);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        assert!(
            backend
                .resampling_info()
                .unwrap()
                .exclusive
                .unwrap()
                .bit_perfect
        );
        backend.set_volume(0.5).unwrap();
        assert!(
            !backend
                .resampling_info()
                .unwrap()
                .exclusive
                .unwrap()
                .bit_perfect
        );
    }

    #[test]
    fn seek_continues_from_the_new_position_and_the_position_follows_playback() {
        let (path, samples) = write_wav("seek", 44_100, 88_200);
        let (mut backend, capture) = fake_backend(vec![format(44_100, 2, Container::Int16)]);
        let duration = backend.load(&path).unwrap().unwrap();
        assert!((duration.as_secs_f64() - 2.0).abs() < 0.01);
        backend.play().unwrap();
        let reached = backend.seek(Duration::from_millis(1_500)).unwrap();
        assert_eq!(reached, Duration::from_millis(1_500));
        wait_until("the track to end", || backend.is_empty());
        std::thread::sleep(Duration::from_millis(30));
        // After the seek the device received the tail of the file (0.5 s), not the head.
        let bytes = capture.bytes.lock().unwrap().clone();
        let received: Vec<i16> = bytes
            .chunks(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let tail_start = 66_150 * 2;
        let tail = &samples[tail_start..];
        let found = received
            .windows(64)
            .position(|window| window == &tail[..64])
            .expect("the tail of the file was played after the seek");
        assert_eq!(&received[found..found + tail.len()], tail);
        let position = backend.position();
        assert!(
            position >= Duration::from_millis(1_990) && position <= Duration::from_millis(2_000),
            "{position:?}"
        );
    }

    #[test]
    fn the_position_is_dated_by_the_render_threads_request_and_dropped_on_a_seek_or_pause() {
        let (path, _) = write_wav("measured", 44_100, 441_000);
        let (mut backend, _capture) = fake_backend(vec![format(44_100, 2, Container::Int16)]);
        backend.load(&path).unwrap();
        assert_eq!(backend.position_reading().measured, None, "paused");
        backend.play().unwrap();
        wait_until("a measured position", || {
            backend.position_reading().measured.is_some()
        });
        let reading = backend.position_reading();
        let measured = reading.measured.unwrap();
        assert!(Instant::now().duration_since(measured.at) < Duration::from_secs(1));
        assert!(measured.max_age.is_some_and(|age| age > Duration::ZERO));
        assert!(reading.position > Duration::ZERO);
        // The render thread keeps asking: each request dates the position anew.
        wait_until("a newer measurement", || {
            backend
                .position_reading()
                .measured
                .is_some_and(|newer| newer.at > measured.at)
        });

        // A seek starts a new generation: an older request no longer dates the position.
        let seeked = Instant::now();
        backend.seek(Duration::from_secs(5)).unwrap();
        let after = backend.position_reading();
        assert!(after.position >= Duration::from_secs(5));
        if let Some(measured) = after.measured {
            assert!(
                measured.at >= seeked,
                "only a request after the seek dates it"
            );
        }

        // Paused, the position is not measured.
        backend.pause().unwrap();
        assert_eq!(backend.position_reading().measured, None);
        backend.stop().unwrap();
    }

    #[test]
    fn pause_holds_the_position_and_stop_gives_the_device_back() {
        let (path, _) = write_wav("pause", 44_100, 441_000);
        let (mut backend, capture) = fake_backend(vec![format(44_100, 2, Container::Int24In32)]);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        wait_until("playback to start", || {
            backend.position() > Duration::from_millis(100)
        });
        backend.pause().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let held = backend.position();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(backend.position(), held);
        backend.stop().unwrap();
        assert!(backend.session.is_none(), "the stream is closed");
        assert_eq!(capture.opened.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_next_track_in_the_same_format_keeps_the_stream_open() {
        let (first, _) = write_wav("same-a", 44_100, 2_000);
        let (second, _) = write_wav("same-b", 44_100, 2_000);
        let (other, _) = write_wav("other", 48_000, 2_000);
        let (mut backend, capture) = fake_backend(vec![
            format(44_100, 2, Container::Int24In32),
            format(48_000, 2, Container::Int24In32),
        ]);
        backend.load(&first).unwrap();
        backend.play().unwrap();
        backend.load(&second).unwrap();
        assert_eq!(
            capture.opened.lock().unwrap().len(),
            1,
            "same format: no re-open"
        );
        backend.load(&other).unwrap();
        assert_eq!(
            capture.opened.lock().unwrap().len(),
            2,
            "a new rate re-opens the stream"
        );
    }

    #[test]
    fn leaving_exclusive_mode_or_losing_the_device_asks_for_a_rebuild() {
        let (path, _) = write_wav("status", 44_100, 100_000);
        let (mut backend, capture) = fake_backend(vec![format(44_100, 2, Container::Int24In32)]);
        assert_eq!(backend.output_status(), OutputStatus::Healthy);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        capture.fail.store(true, Ordering::Relaxed);
        wait_until("the failure", || {
            matches!(backend.output_status(), OutputStatus::Lost(_))
        });
        let (mut backend, _) = fake_backend(vec![format(44_100, 2, Container::Int24In32)]);
        backend.config.set_exclusive(false);
        assert_eq!(backend.output_status(), OutputStatus::DefaultDeviceChanged);
    }

    /// Opens a real endpoint in exclusive mode and plays a second of a silent (volume 0) track through it.
    /// `MOE_EXCLUSIVE_DEVICE` is a fragment of the device name (default "Realtek Digital").
    #[test]
    #[ignore = "takes a real output device exclusively for a few seconds (silent); run manually"]
    fn real_device_opens_exclusive_and_plays() {
        use crate::output_devices::{list_output_devices, OutputDeviceSetting};
        let fragment =
            std::env::var("MOE_EXCLUSIVE_DEVICE").unwrap_or_else(|_| "Realtek Digital".to_owned());
        // Rates to play (Hz, comma separated); each plays a one-second tone.
        let rates: Vec<u32> = std::env::var("MOE_EXCLUSIVE_RATES")
            .unwrap_or_else(|_| "44100,96000".to_owned())
            .split(',')
            .filter_map(|rate| rate.trim().parse().ok())
            .collect();
        let seconds: usize = std::env::var("MOE_EXCLUSIVE_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let devices = list_output_devices();
        let device = devices
            .iter()
            .find(|device| device.name.contains(&fragment))
            .unwrap_or_else(|| panic!("no device named like {fragment:?}: {devices:?}"));
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        config.set_devices(vec![OutputDeviceSetting {
            id: Some(device.id.clone()),
            ..OutputDeviceSetting::default()
        }]);
        let mut backend = ExclusiveBackend::new(Arc::clone(&config));
        backend.set_volume(0.0).unwrap();
        println!("device: {}, {seconds} s per rate", device.name);
        for rate in rates {
            let (path, _) = write_wav(&format!("real-{rate}"), rate, rate as usize * seconds);
            let started = Instant::now();
            let duration = backend.load(&path).unwrap();
            if let Some(session) = backend.session.as_ref() {
                let frames = session.control.latency_frames.load(Ordering::Relaxed);
                println!(
                    "    buffer {frames} frames = {:.3} ms at {rate} Hz",
                    frames as f64 * 1000.0 / f64::from(rate)
                );
            }
            let opened = started.elapsed();
            backend.play().unwrap();
            let playing_since = Instant::now();
            let info = backend.resampling_info().unwrap();
            let Some(exclusive) = info.exclusive.clone() else {
                panic!(
                    "{rate} Hz fell back to shared mode: {:?}",
                    info.exclusive_fallback
                );
            };
            let mut next_report = 5;
            while !backend.is_empty() {
                assert!(
                    playing_since.elapsed() < Duration::from_secs(seconds as u64 + 20),
                    "timed out playing {rate} Hz"
                );
                std::thread::sleep(Duration::from_millis(50));
                if playing_since.elapsed().as_secs() >= next_report {
                    println!(
                        "    {:>2} s: position {:>7.3} s, underruns {}",
                        next_report,
                        backend.position().as_secs_f64(),
                        backend
                            .resampling_info()
                            .unwrap()
                            .exclusive
                            .unwrap()
                            .underruns
                    );
                    next_report += 5;
                }
            }
            let played_for = playing_since.elapsed();
            let after = backend.resampling_info().unwrap().exclusive.unwrap();
            println!(
                "{rate:>6} Hz -> opened {} bit {} ch at {} Hz ({}), open {:>4} ms, played {:>5} ms of {:?}, underruns {}",
                exclusive.bits,
                exclusive.channels,
                info.output_rate,
                if info.output_rate == rate { "no conversion" } else { "converted" },
                opened.as_millis(),
                played_for.as_millis(),
                duration,
                after.underruns
            );
            assert_eq!(backend.output_status(), OutputStatus::Healthy);
        }
        backend.stop().unwrap();
    }

    /// Plays WavPack files (`MOE_WV_PLAY`, `;`-separated) through the exclusive WASAPI backend on a real device
    /// (silent): the stream must open exclusively, the position must advance in real time, a seek must land where
    /// asked and the end of the file must be reached without underruns.
    #[test]
    #[ignore = "takes a real output device exclusively (silent); needs MOE_WV_PLAY"]
    fn real_device_plays_wavpack_files_exclusively() {
        use crate::output_devices::{list_output_devices, OutputDeviceSetting};
        let fragment =
            std::env::var("MOE_EXCLUSIVE_DEVICE").unwrap_or_else(|_| "Realtek Digital".to_owned());
        let devices = list_output_devices();
        let device = devices
            .iter()
            .find(|device| device.name.contains(&fragment))
            .unwrap_or_else(|| panic!("no device named like {fragment:?}: {devices:?}"));
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        config.set_devices(vec![OutputDeviceSetting {
            id: Some(device.id.clone()),
            ..OutputDeviceSetting::default()
        }]);
        // `MOE_WV_DOP=1` plays DSD files as DoP (the device may refuse it and the track is then converted to PCM).
        if std::env::var("MOE_WV_DOP").is_ok() {
            let mut settings = config.dsd.settings();
            settings.dop = true;
            config.dsd.set(settings);
        }
        let mut backend = ExclusiveBackend::new(Arc::clone(&config));
        backend.set_volume(0.0).unwrap();
        let files = std::env::var("MOE_WV_PLAY").expect("MOE_WV_PLAY");
        for file in files.split(';').filter(|file| !file.is_empty()) {
            let path = std::path::PathBuf::from(file);
            let duration = backend.load(&path).unwrap().expect("duration");
            backend.play().unwrap();
            let started = Instant::now();
            std::thread::sleep(Duration::from_millis(1_500));
            let info = backend.resampling_info().unwrap();
            let Some(exclusive) = info.exclusive.clone() else {
                panic!(
                    "{path:?} fell back to shared mode: {:?}",
                    info.exclusive_fallback
                );
            };
            let played = backend.position();
            let wall = started.elapsed();
            assert!(
                played + Duration::from_millis(300) > wall
                    && played < wall + Duration::from_millis(100),
                "{path:?}: position {played:?} after {wall:?}"
            );
            let middle = duration / 2;
            let landed = backend.seek(middle).unwrap();
            assert!(
                landed >= middle.saturating_sub(Duration::from_millis(50))
                    && landed <= middle + Duration::from_millis(150),
                "{path:?}: seek to {middle:?} landed at {landed:?}"
            );
            std::thread::sleep(Duration::from_millis(500));
            backend
                .seek(duration.saturating_sub(Duration::from_millis(1_500)))
                .unwrap();
            let waiting = Instant::now();
            while !backend.is_empty() && waiting.elapsed() < Duration::from_secs(6) {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(backend.is_empty(), "{path:?}: playback did not finish");
            let after = backend.resampling_info().unwrap().exclusive.unwrap();
            println!(
                "{path:?}: exclusive {} bit {} ch at {} Hz (source {:?} Hz, {}), DoP {:?} (fallback {:?}), underruns {}",
                exclusive.bits,
                exclusive.channels,
                info.output_rate,
                info.source_rate,
                if info.output_rate == info.source_rate.unwrap_or(0) {
                    "no conversion"
                } else {
                    "converted"
                },
                exclusive.dop_dsd_rate,
                exclusive.dop_fallback,
                after.underruns
            );
            assert_eq!(after.underruns, 0, "{path:?}: underruns");
            assert_eq!(backend.output_status(), OutputStatus::Healthy);
        }
        backend.stop().unwrap();
    }

    /// Follows the real system default endpoint: opens it exclusively, remembers which endpoint that was, and stays
    /// healthy while Windows keeps it as the default (silent; switch the default by hand during the wait to see
    /// `DefaultDeviceChanged`, `MOE_DEFAULT_WAIT_SECONDS` sets the wait).
    #[test]
    #[ignore = "takes the real default output device exclusively for a few seconds (silent); run manually"]
    fn real_default_device_is_followed() {
        let wait: u64 = std::env::var("MOE_DEFAULT_WAIT_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3);
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        let mut backend = ExclusiveBackend::new(Arc::clone(&config));
        backend.set_volume(0.0).unwrap();
        let (path, _) = write_wav("real-default", 44_100, 44_100 * 3);
        backend.load(&path).unwrap();
        backend.play().unwrap();
        println!("opened default: {:?}", backend.opened_default);
        assert!(backend.opened_default.is_some());
        let started = Instant::now();
        let mut status = OutputStatus::Healthy;
        while started.elapsed() < Duration::from_secs(wait) && status == OutputStatus::Healthy {
            std::thread::sleep(Duration::from_millis(200));
            status = backend.output_status();
        }
        println!("after {:?}: {status:?}", started.elapsed());
    }

    /// One backend holds a real device exclusively; a second one asked for the same device must say the device is in
    /// use (through the fallback reason, or in the error when shared mode cannot open the device either).
    #[test]
    #[ignore = "takes a real output device exclusively for a few seconds (silent); run manually"]
    fn real_device_in_use_is_reported_with_its_reason() {
        use crate::output_devices::{list_output_devices, OutputDeviceSetting};
        let fragment =
            std::env::var("MOE_EXCLUSIVE_DEVICE").unwrap_or_else(|_| "Realtek Digital".to_owned());
        let devices = list_output_devices();
        let device = devices
            .iter()
            .find(|device| device.name.contains(&fragment))
            .unwrap_or_else(|| panic!("no device named like {fragment:?}: {devices:?}"));
        let make = || {
            let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
            config.set_exclusive(true);
            config.set_devices(vec![OutputDeviceSetting {
                id: Some(device.id.clone()),
                ..OutputDeviceSetting::default()
            }]);
            ExclusiveBackend::new(config)
        };
        let (path, _) = write_wav("in-use", 44_100, 44_100);
        let mut holder = make();
        holder.set_volume(0.0).unwrap();
        holder.load(&path).unwrap();
        holder.play().unwrap();
        assert!(holder.resampling_info().unwrap().exclusive.is_some());
        let mut second = make();
        second.set_volume(0.0).unwrap();
        match second.load(&path).and_then(|_| second.play()) {
            Ok(_) => {
                let reason = second.resampling_info().unwrap().exclusive_fallback;
                println!("fell back to shared mode: {reason:?}");
                assert!(reason.unwrap().contains("使用"));
            }
            Err(error) => {
                println!("error: {error}");
                assert!(error.to_string().contains("使用"), "{error}");
            }
        }
    }

    #[test]
    fn a_device_that_takes_no_format_plays_the_track_in_shared_mode_and_says_why() {
        let (path, _) = write_wav("refused", 44_100, 1_000);
        let mut rig = rig(Vec::new());
        rig.backend.load(&path).unwrap();
        assert!(
            rig.capture.opened.lock().unwrap().is_empty() && rig.backend.fallback.is_none(),
            "loading tries no device"
        );
        rig.backend.play().unwrap();
        let info = rig.backend.resampling_info().unwrap();
        assert!(info.exclusive.is_none());
        assert!(
            info.exclusive_fallback.as_deref().unwrap().contains("格式"),
            "{:?}",
            info.exclusive_fallback
        );
        rig.backend.pause().unwrap();
        assert_eq!(
            rig.backend.seek(Duration::from_secs(3)).unwrap(),
            Duration::from_secs(3)
        );
        assert_eq!(
            rig.backend.position(),
            Duration::from_secs(5),
            "the shared backend reports the position"
        );
        let calls = rig.shared.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 4);
        assert!(calls[0].starts_with("load"));
        assert_eq!(&calls[1..], ["play", "pause", "seek"]);
    }

    #[test]
    fn the_next_track_tries_exclusive_mode_again_and_drops_the_shared_fallback() {
        let (first, _) = write_wav("again-a", 44_100, 2_000);
        let (second, _) = write_wav("again-b", 44_100, 2_000);
        let mut rig = rig(Vec::new());
        rig.backend.load(&first).unwrap();
        rig.backend.play().unwrap();
        assert!(rig
            .backend
            .resampling_info()
            .unwrap()
            .exclusive_fallback
            .is_some());
        // The device is free now (for example the other program let go of it).
        *rig.accepts.lock().unwrap() = vec![format(44_100, 2, Container::Int24In32)];
        rig.backend.load(&second).unwrap();
        rig.backend.play().unwrap();
        let info = rig.backend.resampling_info().unwrap();
        assert!(info.exclusive.is_some() && info.exclusive_fallback.is_none());
        assert!(rig.backend.fallback.is_none());
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 1);
    }

    /// A 10 s track playing in the shared fallback because the device was in use (a transient reason).
    fn in_use_fallback(name: &str) -> Rig {
        let (path, _) = write_wav(name, 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        *rig.refuse.lock().unwrap() =
            Some(crate::exclusive::endpoint::DEVICE_IN_USE_TEXT.to_owned());
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        assert!(rig.backend.fallback.is_some());
        assert_eq!(rig.opens(), 1);
        assert_eq!(rig.retry_state(), Some(ExclusiveRetryState::Waiting));
        rig
    }

    fn shared_calls(rig: &Rig) -> Vec<String> {
        rig.shared.calls.lock().unwrap().clone()
    }

    #[test]
    fn a_device_event_moves_the_fallback_track_back_to_exclusive_mode() {
        let mut rig = in_use_fallback("retry-event");
        // The other program let go, but the device is unplugged right now: an absent target is not tried.
        *rig.refuse.lock().unwrap() = None;
        *rig.present.lock().unwrap() = Some(false);
        rig.at(0);
        rig.device_event();
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        rig.at(600);
        rig.backend.output_status();
        assert_eq!(rig.opens(), 1, "an absent target is not tried");
        // Plugged back in.
        *rig.present.lock().unwrap() = Some(true);
        rig.at(1_000);
        rig.device_event();
        rig.backend.output_status();
        assert_eq!(rig.opens(), 1, "a device notification settles first");
        rig.at(1_500);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert_eq!(rig.opens(), 2);
        assert!(rig.backend.fallback.is_none());
        let info = rig.backend.resampling_info().unwrap();
        assert!(info.exclusive.is_some());
        assert_eq!(
            (info.exclusive_fallback, info.exclusive_retry),
            (None, None)
        );
        assert_eq!(shared_calls(&rig).last().map(String::as_str), Some("stop"));
        assert!(
            rig.backend.position() >= Duration::from_secs(5),
            "continues where the fallback was"
        );
        wait_until("exclusive playback to continue", || {
            rig.backend.position() > Duration::from_millis(5_100)
        });
    }

    #[test]
    fn a_failed_retry_leaves_the_fallback_playing_without_a_gap() {
        let mut rig = in_use_fallback("retry-fails");
        rig.at(0);
        rig.device_event();
        rig.backend.output_status();
        rig.at(500);
        rig.backend.output_status();
        assert_eq!(rig.opens(), 2, "one try after the settle time");
        assert!(rig.backend.fallback.is_some());
        let calls = shared_calls(&rig);
        assert_eq!(calls.len(), 2, "the fallback was not touched: {calls:?}");
        assert_eq!(calls[1], "play");
        let info = rig.backend.resampling_info().unwrap();
        assert!(info.exclusive_fallback.unwrap().contains("使用"));
        assert_eq!(info.exclusive_retry, Some(ExclusiveRetryState::Waiting));
        assert_eq!(rig.backend.position(), Duration::from_secs(5));
    }

    #[test]
    fn resuming_from_the_fallback_tries_exclusive_mode_once() {
        let mut rig = in_use_fallback("retry-resume");
        rig.backend.pause().unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 2, "the resume is one try");
        rig.backend.play().unwrap();
        for at in [0, 600, 2_000, 5_000] {
            rig.at(at);
            rig.backend.output_status();
        }
        assert_eq!(rig.opens(), 2, "no polling, and playing on is not a resume");
        rig.backend.pause().unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 3, "another resume is another trigger");
        assert_eq!(
            &shared_calls(&rig)[1..],
            ["play", "pause", "play", "play", "pause", "play"]
        );
    }

    #[test]
    fn a_permanent_reason_waits_for_a_setting_or_a_new_track_not_for_device_events() {
        let (path, _, _) = write_dsf("retry-permanent", 30_000);
        let (other, _) = write_wav("retry-permanent-next", 44_100, 2_000);
        let mut rig = rig(Vec::new());
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 1);
        assert_eq!(rig.retry_state(), Some(ExclusiveRetryState::Permanent));
        rig.at(0);
        rig.device_event();
        rig.backend.output_status();
        rig.at(600);
        rig.backend.output_status();
        assert_eq!(
            rig.opens(),
            1,
            "a device event does not retry a format the device refuses"
        );
        rig.backend
            .set_dsd_settings(crate::DsdSettings {
                output_rate: 352_800,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(rig.opens(), 2, "a setting change tries again");
        rig.backend.load(&other).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 3, "a new track tries again");
    }

    /// Makes the rig's backend treat its track as a remote one on an unreachable server while the returned flag is set.
    fn server_down(rig: &mut Rig) -> Arc<std::sync::atomic::AtomicBool> {
        let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let flag = Arc::clone(&down);
        rig.backend.hold_probe = Arc::new(move |_| flag.load(Ordering::Acquire));
        down
    }

    /// Remote guard (ADR 0026): moving the fallback track back to exclusive mode reopens the file; with its server
    /// unreachable that is skipped, the fallback plays on untouched, and the reason is shown.
    #[test]
    fn an_unreachable_server_keeps_the_fallback_and_a_later_trigger_with_the_server_back_applies_the_change(
    ) {
        let mut rig = in_use_fallback("hold-retry");
        let down = server_down(&mut rig);
        // The device is free, but the server is not there.
        *rig.refuse.lock().unwrap() = None;
        *rig.present.lock().unwrap() = Some(true);
        rig.at(0);
        rig.device_event();
        rig.backend.output_status();
        rig.at(500);
        rig.backend.output_status();
        assert_eq!(rig.opens(), 1, "no exclusive open was attempted");
        assert!(rig.backend.fallback.is_some());
        assert_eq!(
            shared_calls(&rig).len(),
            2,
            "the fallback was not touched: {:?}",
            shared_calls(&rig)
        );
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.exclusive_fallback.as_deref(), Some(HOLD_TEXT));
        assert_eq!(info.exclusive_retry, Some(ExclusiveRetryState::Waiting));
        assert_eq!(rig.backend.position(), Duration::from_secs(5));

        // The server comes back, but nothing notices it: no timer, no "recovered" trigger.
        down.store(false, Ordering::Release);
        for at in [2_000, 5_000, 30_000] {
            rig.at(at);
            rig.backend.output_status();
        }
        assert_eq!(rig.opens(), 1);
        assert!(rig.backend.fallback.is_some());

        // A resume is a trigger of the shared rule: the change is applied now.
        rig.backend.pause().unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 2);
        assert!(rig.backend.fallback.is_none());
        let info = rig.backend.resampling_info().unwrap();
        assert!(info.exclusive.is_some());
        assert_eq!(
            (info.exclusive_fallback, info.exclusive_retry),
            (None, None)
        );
    }

    /// Leaving exclusive mode (or another device, or a moved default) rebuilds the backend and reopens the track on the
    /// new one. With the track's server unreachable the old output stays until a trigger.
    #[test]
    fn a_rebuild_for_an_unreachable_server_is_held_until_a_trigger() {
        let (path, _) = write_wav("hold-rebuild", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        let down = server_down(&mut rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 1);
        // Exclusive mode is switched off: the worker would drop this backend and open the track on the shared one.
        rig.backend.config.set_exclusive(false);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert!(rig.backend.session.is_some(), "the old output is untouched");
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.exclusive_fallback.as_deref(), Some(HOLD_TEXT));
        assert_eq!(info.exclusive_retry, Some(ExclusiveRetryState::Waiting));

        // The server is back; looking again changes nothing until something triggers.
        down.store(false, Ordering::Release);
        for _ in 0..3 {
            assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        }
        // A device notification is a trigger: the rebuild goes ahead.
        rig.device_event();
        assert_eq!(
            rig.backend.output_status(),
            OutputStatus::DefaultDeviceChanged
        );
        // Choosing exclusive mode again while the server is down: held once more, and the choice going back to what
        // the backend has leaves nothing waiting.
        down.store(true, Ordering::Release);
        rig.backend.config.set_exclusive(true);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        rig.backend.config.set_exclusive(false);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert!(rig.backend.rebuild_hold.is_some());
        rig.backend.config.set_exclusive(true);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert!(rig
            .backend
            .resampling_info()
            .unwrap()
            .exclusive_fallback
            .is_none());
        // A changed choice is judged again: with the server reachable (or the track local or cached) it goes ahead.
        down.store(false, Ordering::Release);
        rig.backend.config.set_exclusive(false);
        assert_eq!(
            rig.backend.output_status(),
            OutputStatus::DefaultDeviceChanged
        );
    }

    /// A DSD route change reopens the playing track on the open stream; held back for an unreachable server, it
    /// applies when the track is opened next (here a pause and resume).
    #[test]
    fn a_dsd_route_change_waits_for_an_unreachable_server_and_applies_on_the_next_open() {
        let (path, _, _) = write_dsf("hold-dsd", 30_000);
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        let down = server_down(&mut rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 1);
        rig.backend
            .set_dsd_settings(crate::DsdSettings {
                dop: false,
                no_native_dsd256: false,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(rig.opens(), 1, "the stream was not reopened");
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.exclusive_fallback.as_deref(), Some(HOLD_TEXT));

        down.store(false, Ordering::Release);
        rig.backend.pause().unwrap();
        rig.backend.play().unwrap();
        assert!(
            rig.opens() > 1,
            "the resume opened the track with the new route"
        );
        assert!(rig
            .backend
            .resampling_info()
            .is_none_or(|info| info.exclusive_fallback.as_deref() != Some(HOLD_TEXT)));
    }

    #[test]
    fn a_burst_of_four_device_notifications_is_one_try() {
        let mut rig = in_use_fallback("retry-burst");
        for at in [0, 30, 60, 100] {
            rig.at(at);
            rig.device_event();
            rig.backend.output_status();
        }
        rig.at(499);
        rig.backend.output_status();
        assert_eq!(rig.opens(), 1);
        for at in [500, 520, 900, 3_000] {
            rig.at(at);
            rig.backend.output_status();
        }
        assert_eq!(rig.opens(), 2, "one try for the whole burst");
    }

    #[test]
    fn after_three_automatic_failures_only_a_user_trigger_tries_again() {
        let mut rig = in_use_fallback("retry-exhausted");
        for (index, base) in [0_u64, 2_000, 4_000].into_iter().enumerate() {
            rig.at(base);
            rig.device_event();
            rig.backend.output_status();
            rig.at(base + 500);
            rig.backend.output_status();
            assert_eq!(rig.opens(), index + 2);
        }
        assert_eq!(rig.retry_state(), Some(ExclusiveRetryState::Exhausted));
        rig.at(6_000);
        rig.device_event();
        rig.backend.output_status();
        for at in [6_500, 9_000] {
            rig.at(at);
            rig.backend.output_status();
        }
        assert_eq!(
            rig.opens(),
            4,
            "device notifications stop after three failures"
        );
        rig.backend.pause().unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.opens(), 5, "a resume still tries");
        assert_eq!(rig.retry_state(), Some(ExclusiveRetryState::Waiting));
    }

    /// DoP is on but the device refuses it, so the DSD track plays as converted PCM: another PCM rate reopens it.
    #[test]
    fn changing_the_pcm_rate_reopens_a_dop_fallback_track() {
        let (path, _, _) = write_dsf("dop-rate", 400_000);
        let mut rig = rig(vec![
            format(176_400, 2, Container::Int16),
            format(352_800, 2, Container::Int16),
        ]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.output_rate, 176_400);
        assert!(info.exclusive.unwrap().dop_fallback.is_some());
        rig.backend
            .set_dsd_settings(crate::DsdSettings {
                dop: true,
                no_native_dsd256: false,
                output_rate: 352_800,
                ..Default::default()
            })
            .unwrap();
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.output_rate, 352_800);
        assert!(info.exclusive.unwrap().dop_fallback.is_some());
        assert_eq!(
            rig.capture.opened.lock().unwrap().last(),
            Some(&format(352_800, 2, Container::Int16))
        );
        assert!(!rig.backend.paused, "still playing");
    }

    #[test]
    fn when_the_shared_fallback_fails_too_the_error_names_both_reasons() {
        let (path, _) = write_wav("both", 44_100, 1_000);
        let capture = Arc::new(Capture::default());
        let factory: EndpointFactory = Arc::new(move || {
            Ok(Box::new(FakeEndpoint {
                accepts: Vec::new(),
                capture: Arc::clone(&capture),
                period_frames: 256,
                tick: Duration::from_micros(300),
            }) as Box<dyn Endpoint>)
        });
        let fallback: FallbackFactory = Arc::new(|| {
            Err(AudioError::OutputDevice(
                "shared mode is busy too".to_owned(),
            ))
        });
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        let mut backend = ExclusiveBackend::with_factories(config, factory, fallback, None);
        backend.default_probe = Arc::new(|| None);
        backend
            .load(&path)
            .expect("loading opens no device, so nothing can fail yet");
        let message = backend.play().unwrap_err().to_string();
        assert!(message.contains("獨佔模式無法使用"), "{message}");
        assert!(message.contains("格式"), "the exclusive reason: {message}");
        assert!(
            message.contains("shared mode is busy too"),
            "the shared reason: {message}"
        );
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_an_error_not_a_reason_to_fall_back() {
        let mut rig = rig(Vec::new());
        let error = rig
            .backend
            .load(Path::new("Z:/no/such/file.flac"))
            .unwrap_err();
        assert!(rig.backend.fallback.is_none(), "{error}");
        assert!(rig.shared.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn pausing_releases_the_device_at_once_and_playing_reopens_it_where_it_was() {
        let (path, _) = write_wav("idle", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("playback to start", || {
            rig.backend.position() > Duration::from_millis(300)
        });
        // Playing is not idle, however long it takes.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert!(rig.backend.session.is_some());
        rig.backend.pause().unwrap();
        let paused_at = rig.backend.position();
        assert!(rig.backend.session.is_none(), "released at once");
        assert!(rig.backend.resampling_info().is_none());
        assert_eq!(rig.backend.position(), paused_at, "the position is kept");
        assert!(!rig.backend.is_empty(), "the track has not ended");
        // A seek while released only moves the position.
        let target = rig.backend.seek(Duration::from_millis(5_000)).unwrap();
        assert_eq!(target, Duration::from_millis(5_000));
        assert!(rig.backend.session.is_none());
        rig.backend.play().unwrap();
        assert_eq!(
            rig.capture.opened.lock().unwrap().len(),
            2,
            "the device was opened again"
        );
        assert!(rig.backend.position() >= Duration::from_millis(5_000));
        wait_until("playing to continue", || {
            rig.backend.position() > Duration::from_millis(5_300)
        });
    }

    /// The slowdown detector fires on the open stream (the render thread does this when the device consumes too slowly).
    fn slowed(rig: &Rig) {
        let control = &rig.backend.session.as_ref().unwrap().control;
        control.slowdown_rate.store(32_000, Ordering::Release);
        control.slowdown_events.fetch_add(1, Ordering::AcqRel);
    }

    #[test]
    fn a_slowed_stream_is_reopened_where_it_was_through_the_shared_retry_rule() {
        let (path, _) = write_wav("slowed", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.at(10_000);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("playback to start", || {
            rig.backend.position() > Duration::from_millis(300)
        });
        let before = rig.backend.position();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 1);
        slowed(&rig);
        // The streamSlowed trigger is settled like any automatic one: nothing happens at once.
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 1);
        rig.at(10_499);
        rig.backend.output_status();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 1);
        rig.at(10_500);
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert_eq!(
            rig.capture.opened.lock().unwrap().len(),
            2,
            "the device was reopened once"
        );
        // Same track, same place (no restart), still playing, nothing queued or seeked differently.
        assert!(rig.backend.position() >= before);
        assert!(rig.backend.position() < before + Duration::from_secs(2));
        assert!(!rig.backend.paused);
        assert!(!rig.backend.is_empty());
        let info = rig.backend.resampling_info().unwrap();
        assert_eq!(info.exclusive.unwrap().diagnostics.slowdown_restarts, 1);
        wait_until("playing to continue", || {
            rig.backend.position() > before + Duration::from_millis(300)
        });
        // One attempt per trigger: asking again changes nothing.
        for at in [10_600, 12_000, 20_000] {
            rig.at(at);
            rig.backend.output_status();
        }
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_second_slowdown_right_after_the_reopen_waits_for_the_minimum_gap() {
        let (path, _) = write_wav("slowed-twice", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.at(10_000);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        slowed(&rig);
        rig.backend.output_status();
        rig.at(10_500);
        rig.backend.output_status();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 2);
        // The new stream is slow at once (a device that keeps slowing down): settled, and not within the gap.
        rig.at(10_600);
        slowed(&rig);
        rig.backend.output_status();
        rig.at(11_099);
        rig.backend.output_status();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 2);
        rig.at(11_500);
        rig.backend.output_status();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 3);
        assert_eq!(
            rig.backend
                .resampling_info()
                .unwrap()
                .exclusive
                .unwrap()
                .diagnostics
                .slowdown_restarts,
            2
        );
    }

    #[test]
    fn a_slowdown_seen_on_a_stream_that_is_paused_is_left_to_the_pause_and_play() {
        let (path, _) = write_wav("slowed-paused", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.at(10_000);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        slowed(&rig);
        rig.backend.pause().unwrap();
        assert!(rig.backend.session.is_none());
        rig.at(20_000);
        rig.backend.output_status();
        assert_eq!(
            rig.capture.opened.lock().unwrap().len(),
            1,
            "no reopen while paused"
        );
        rig.backend.play().unwrap();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 2);
        assert_eq!(
            rig.backend
                .resampling_info()
                .unwrap()
                .exclusive
                .unwrap()
                .diagnostics
                .slowdown_restarts,
            0
        );
    }

    #[test]
    fn following_the_system_default_a_change_of_the_default_asks_for_a_rebuild() {
        let (path, _) = write_wav("default-follow", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        let default = Arc::new(std::sync::Mutex::new(Some("endpoint-A".to_owned())));
        let probe_default = Arc::clone(&default);
        rig.backend.default_probe = Arc::new(move || probe_default.lock().unwrap().clone());
        rig.backend.default_poll = Duration::from_millis(50);
        // The notification registration failed: the default is polled.
        rig.backend.notifications_active = Arc::new(|| false);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(rig.backend.opened_default.as_deref(), Some("endpoint-A"));
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(
            rig.backend.output_status(),
            OutputStatus::Healthy,
            "the default did not move"
        );
        // Windows makes another device the default.
        *default.lock().unwrap() = Some("endpoint-B".to_owned());
        wait_until("the change to be noticed", || {
            rig.backend.output_status() == OutputStatus::DefaultDeviceChanged
        });
    }

    #[test]
    fn with_device_notifications_the_default_is_not_polled_only_checked_after_a_notification() {
        let (path, _) = write_wav("default-notified", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        let default = Arc::new(std::sync::Mutex::new(Some("endpoint-A".to_owned())));
        let probe_default = Arc::clone(&default);
        rig.backend.default_probe = Arc::new(move || probe_default.lock().unwrap().clone());
        rig.backend.default_poll = Duration::from_millis(20);
        rig.backend.notifications_active = Arc::new(|| true);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        // Windows moves the default but (in this test) the notification has not arrived yet: no timer looks.
        *default.lock().unwrap() = Some("endpoint-B".to_owned());
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        // The notification arrives.
        rig.generation.fetch_add(1, Ordering::AcqRel);
        assert_eq!(
            rig.backend.output_status(),
            OutputStatus::DefaultDeviceChanged
        );
    }

    #[test]
    fn a_chosen_device_does_not_follow_the_system_default() {
        let (path, _) = write_wav("default-chosen", 44_100, 441_000);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.backend.device = Some("chosen-endpoint".to_owned());
        rig.backend
            .config
            .set_devices(vec![crate::output_devices::OutputDeviceSetting {
                id: Some("chosen-endpoint".to_owned()),
                ..Default::default()
            }]);
        let default = Arc::new(std::sync::Mutex::new(Some("endpoint-A".to_owned())));
        let probe_default = Arc::clone(&default);
        rig.backend.default_probe = Arc::new(move || probe_default.lock().unwrap().clone());
        rig.backend.default_poll = Duration::from_millis(20);
        rig.backend.load(&path).unwrap();
        *default.lock().unwrap() = Some("endpoint-B".to_owned());
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
    }

    /// ADR 0020: the end of the queue lets the device go as soon as the last audio and the tail are out.
    #[test]
    fn the_end_of_the_queue_releases_the_device_after_the_tail_and_the_track_still_counts_as_ended()
    {
        let (path, _) = write_wav("queue-end", 44_100, 4_410);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        rig.backend.release_output();
        let asked = Instant::now();
        assert!(rig.backend.session.is_some(), "the tail still plays");
        wait_until("the device to be released", || {
            rig.backend.output_status();
            rig.backend.session.is_none()
        });
        assert!(asked.elapsed() >= END_TAIL);
        assert!(asked.elapsed() < Duration::from_secs(2), "no idle wait");
        assert!(rig.backend.is_empty());
        rig.backend.release_output();
        assert!(rig.backend.session.is_none());
    }

    /// A finished track that the next one follows keeps its stream: no timer lets the device go in between.
    #[test]
    fn a_finished_track_keeps_the_stream_for_the_next_one_without_reopening() {
        let (first, _) = write_wav("advance-a", 44_100, 4_410);
        let (second, _) = write_wav("advance-b", 44_100, 44_100);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        rig.backend.load(&first).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.backend.output_status(), OutputStatus::Healthy);
        assert!(
            rig.backend.session.is_some(),
            "still open after the track ended"
        );
        rig.backend.load(&second).unwrap();
        rig.backend.play().unwrap();
        assert_eq!(
            rig.capture.opened.lock().unwrap().len(),
            1,
            "the next track went through the open stream"
        );
        wait_until("the next track to play", || {
            rig.backend.position() > Duration::from_millis(100)
        });
    }

    /// DoP at the end of the queue: the idle pattern keeps going out for the tail before the stream closes.
    #[test]
    fn dop_ends_with_idle_frames_before_the_device_is_released() {
        let (path, _, _) = write_dsf("dop-end", 8000);
        let mut rig = rig(vec![format(176_400, 2, Container::Int24In32)]);
        dop_on(&rig);
        rig.backend.load(&path).unwrap();
        rig.backend.play().unwrap();
        wait_until("the track to end", || rig.backend.is_empty());
        rig.backend.release_output();
        wait_until("the device to be released", || {
            rig.backend.output_status();
            rig.backend.session.is_none()
        });
        let frames = dop_frames(&rig.capture.bytes.lock().unwrap());
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(
                frame.0,
                player_dsd::dop::DOP_MARKERS[index & 1],
                "the marker breaks at frame {index}"
            );
        }
        let idle_tail = frames
            .iter()
            .rev()
            .take_while(|frame| frame.1 == 0x6969 && frame.2 == 0x6969)
            .count();
        // At least most of END_TAIL (176.4 kHz frames) of idle pattern after the last audio.
        assert!(
            idle_tail >= 176_400 / 10 * 8 / 10,
            "idle frames at the end: {idle_tail}"
        );
    }

    /// ADR 0020: a loaded track does not take the device; the first `play()` does, where the track was put.
    #[test]
    fn loading_takes_no_device_until_the_first_play() {
        let (path, _) = write_wav("deferred", 44_100, 44_100);
        let mut rig = rig(vec![format(44_100, 2, Container::Int24In32)]);
        let (duration, target) = rig
            .backend
            .load_at(&path, Duration::from_millis(200))
            .unwrap();
        assert_eq!(duration, Some(Duration::from_secs(1)));
        assert_eq!(target, Duration::from_millis(200));
        assert!(
            rig.capture.opened.lock().unwrap().is_empty(),
            "no device yet"
        );
        assert!(rig.backend.session.is_none());
        assert_eq!(rig.backend.position(), Duration::from_millis(200));
        assert!(!rig.backend.is_empty(), "a loaded track has not ended");
        assert!(rig.backend.resampling_info().is_none());
        assert!(matches!(rig.backend.output_status(), OutputStatus::Healthy));
        assert_eq!(
            rig.backend.seek(Duration::from_millis(400)).unwrap(),
            Duration::from_millis(400)
        );
        assert!(
            rig.capture.opened.lock().unwrap().is_empty(),
            "seeking opens nothing"
        );
        rig.backend.play().unwrap();
        assert_eq!(rig.capture.opened.lock().unwrap().len(), 1);
        assert!(rig.backend.position() >= Duration::from_millis(400));
        assert!(rig.backend.resampling_info().unwrap().exclusive.is_some());
    }

    /// The device failing at the first play is reported there, and the track stays loaded for another try.
    #[test]
    fn a_failed_first_play_reports_the_error_and_keeps_the_track() {
        let (path, _) = write_wav("play-fails", 44_100, 1_000);
        let factory: EndpointFactory = Arc::new(|| Err("device unplugged".to_owned()));
        let fallback: FallbackFactory =
            Arc::new(|| Err(AudioError::OutputDevice("shared busy".to_owned())));
        let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
        config.set_exclusive(true);
        let mut backend = ExclusiveBackend::with_factories(config, factory, fallback, None);
        backend.default_probe = Arc::new(|| None);
        backend.load(&path).unwrap();
        for _ in 0..2 {
            let message = backend.play().unwrap_err().to_string();
            assert!(message.contains("shared busy"), "{message}");
        }
        assert_eq!(backend.position(), Duration::ZERO);
    }

    /// How long the first `play()` of a loaded track takes to open the real device (the cost of ADR 0020's deferred
    /// open). Silent; `MOE_EXCLUSIVE_DEVICE` picks a device by name, otherwise the system default.
    #[test]
    #[ignore = "takes a real output device exclusively for about a second (silent); run manually"]
    fn real_device_first_play_open_latency() {
        use crate::output_devices::{list_output_devices, OutputDeviceSetting};
        let id = std::env::var("MOE_EXCLUSIVE_DEVICE").ok().map(|fragment| {
            let devices = list_output_devices();
            devices
                .iter()
                .find(|device| device.name.contains(&fragment))
                .unwrap_or_else(|| panic!("no device named like {fragment:?}: {devices:?}"))
                .id
                .clone()
        });
        let (path, _) = write_wav("latency", 44_100, 44_100);
        for run in 0..5 {
            let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
            config.set_exclusive(true);
            if let Some(id) = id.clone() {
                config.set_devices(vec![OutputDeviceSetting {
                    id: Some(id),
                    ..OutputDeviceSetting::default()
                }]);
            }
            let mut backend = ExclusiveBackend::new(config);
            backend.set_volume(0.0).unwrap();
            backend.load(&path).unwrap();
            let started = Instant::now();
            backend.play().unwrap();
            let returned = started.elapsed();
            while backend.position().is_zero() && started.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(1));
            }
            println!(
                "run {run}: play() returned after {returned:?}, position moving after {:?}, fallback {:?}",
                started.elapsed(),
                backend.fallback_reason
            );
            backend.stop().unwrap();
        }
    }

    /// The end of the queue on the real default device: the stream closes right after the last audio and the tail, and
    /// another exclusive stream can take the device at once. Silent.
    #[test]
    #[ignore = "takes the default output device exclusively for about a second (silent); run manually"]
    fn real_device_is_free_right_after_the_queue_ends() {
        let (path, _) = write_wav("queue-end-real", 44_100, 22_050);
        let open = || {
            let config = Arc::new(ResamplingConfig::new(ResamplingMode::HighQuality, false));
            config.set_exclusive(true);
            let mut backend = ExclusiveBackend::new(config);
            backend.set_volume(0.0).unwrap();
            backend
        };
        let mut backend = open();
        backend.load(&path).unwrap();
        backend.play().unwrap();
        assert!(
            backend.fallback_reason.is_none(),
            "{:?}",
            backend.fallback_reason
        );
        let started = Instant::now();
        while !backend.is_empty() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ended = Instant::now();
        backend.release_output();
        while backend.session.is_some() && ended.elapsed() < Duration::from_secs(3) {
            backend.output_status();
            std::thread::sleep(Duration::from_millis(5));
        }
        let released = ended.elapsed();
        assert!(backend.session.is_none(), "still held after {released:?}");
        let mut other = open();
        other.load(&path).unwrap();
        let reopened = Instant::now();
        other.play().unwrap();
        println!(
            "ended -> released after {released:?}; another exclusive stream opened in {:?}, fallback {:?}",
            reopened.elapsed(),
            other.fallback_reason
        );
        assert!(other.fallback_reason.is_none(), "the device was not free");
        other.stop().unwrap();
    }
}
