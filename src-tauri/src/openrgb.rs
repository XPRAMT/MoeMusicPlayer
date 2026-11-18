//! OpenRGB music lighting (ADR 0061): the spectrum of what is playing, drawn on the RGB devices that an OpenRGB server
//! manages. One implementation for Windows and Android (Android connects to the OpenRGB of a PC on the LAN; plain TCP).
//!
//! - **Inputs** reach the one worker thread (`moe-openrgb`) through a mutex that is only ever held for a few field
//!   writes: the settings (`settings.json` `openrgb`), whether audio plays ([`set_playing`], fed by each platform's
//!   playback state), the accent and text colours the page really uses (the `lyrics-accent-color` / `theme-text-rgb`
//!   events) and the newest band frame with its beat events ([`offer_frame`], from the visualizer emitter, a one-slot
//!   mailbox: an older frame is overwritten, never queued; an unread frame's onsets move to the frame that replaces
//!   it). Nothing that feeds it ever waits for the network.
//! - **The worker** owns the TCP client. While the lighting is on, connected and audio plays, the visualizer analyses
//!   in the background ([`crate::visualizer::set_lights_active`]); each frame moves the shared follower (the page's
//!   smoothing, with the lighting's own sensitivity and smoothing) and every checked device gets one `UpdateLEDs`.
//! - **Engage / release**: a checked device is engaged when playing starts: its data is read again, its active mode and
//!   colours are kept, and a mode without per-LED colour gets `SetCustomMode`. It fades in over [`FADE`]. Pause, stop,
//!   unchecking, switching the lighting off, another host and closing the app fade it out over [`FADE`], then
//!   `UpdateMode` puts the kept mode back (and the kept colours, for a per-LED mode).
//! - **Failures** never touch playback: a server that is off or gone only leaves the status `disconnected`. A new
//!   connection is tried by the shared retry rule (`player_output_rules`): the first one at once, then one attempt
//!   per trigger (playing starts = `resume`, any lighting setting saved or [`openrgb_reconnect`] = `settingChanged`);
//!   no timer of its own.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use player_openrgb::client::{Client, ClientError};
use player_openrgb::lighting::{self, ColorMode, Palette, Rgb, Spectrum, ZoneKind};
use player_openrgb::protocol::{Device, Mode};
use player_output_rules::{Action, FailureClass, RetryTracker, Trigger};
use player_visualizer::follower::Follower;
use player_visualizer::onset::BeatFrame;
use player_visualizer::STEREO_BANDS;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, State};

use crate::settings::{lenient_openrgb, OpenRgbColorMode, OpenRgbSettings};
use crate::AppState;

/// Event with the [`OpenRgbStatus`] whenever it changes.
pub const STATUS_EVENT: &str = "openrgb-status";
/// The name the server lists this client under.
const CLIENT_NAME: &str = "MoeMusicPlayer";
/// How long a connection attempt may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// Fade in and out (the owner's choice: about half a second).
pub const FADE: Duration = Duration::from_millis(500);
/// Frame time while fading without new audio frames.
const FADE_FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// The longest gap one follower step covers (after a pause the old levels must not jump).
const MAX_FRAME_STEP: f64 = 0.1;
/// How long the status command waits for the worker to read a changed device list.
const STATUS_REFRESH_WAIT: Duration = Duration::from_millis(500);
/// The most the app's exit waits for the lights to be put back.
pub const SHUTDOWN_LIMIT: Duration = Duration::from_millis(1000);

/// A zone as the status lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbZoneStatus {
    pub name: String,
    /// `single` | `linear` | `matrix`: how the lighting draws it.
    pub kind: &'static str,
    pub led_count: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbDeviceStatus {
    pub name: String,
    pub location: String,
    pub led_count: usize,
    pub zones: Vec<OpenRgbZoneStatus>,
    /// Checked in the settings (a device that is not listed there is).
    pub selected: bool,
    /// The lighting drives it now.
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbStatus {
    /// `disabled` | `connecting` | `connected` | `disconnected`.
    pub state: &'static str,
    pub host: String,
    pub port: u16,
    pub protocol_version: Option<u32>,
    /// Why the last connection failed or ended (`None` while connected).
    pub error: Option<String>,
    /// The lighting is drawing now (connected, playing, at least one device engaged).
    pub lights_active: bool,
    pub devices: Vec<OpenRgbDeviceStatus>,
}

impl OpenRgbStatus {
    fn initial(settings: &OpenRgbSettings) -> Self {
        Self {
            state: if settings.enabled {
                "connecting"
            } else {
                "disabled"
            },
            host: settings.host.clone(),
            port: settings.port,
            protocol_version: None,
            error: None,
            lights_active: false,
            devices: Vec::new(),
        }
    }
}

/// One analysis frame for the lighting: the 96 band bytes, the beat events of the same frame and when it arrived.
struct LightFrame {
    bands: [u8; STEREO_BANDS],
    /// Not drawn yet (the effects read only the bands for now).
    beat: BeatFrame,
    at: Instant,
}

/// What the worker is told.
struct Inputs {
    settings: OpenRgbSettings,
    settings_rev: u64,
    playing: bool,
    /// Counts the starts of playing (each one is a `resume` trigger).
    resumes: u64,
    accent: Rgb,
    /// The secondary colour that goes with `accent` ([`accent_pair`]).
    secondary: Rgb,
    text: Rgb,
    frame: Option<LightFrame>,
    /// Counts the requests to try connecting again ([`openrgb_reconnect`]).
    reconnects: u64,
    /// Counts the status refresh requests.
    refreshes: u64,
    shutdown: bool,
}

struct Outputs {
    status: OpenRgbStatus,
    /// Bumped by every status update and by every handled refresh.
    generation: u64,
    finished: bool,
}

struct Shared {
    inputs: Mutex<Inputs>,
    wake: Condvar,
    outputs: Mutex<Outputs>,
    outputs_changed: Condvar,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The accent in use (`#RRGGBB`, whatever chose it: an image pick, the fixed accent or the fallback) and the secondary
/// colour that goes with it: the second hue of the image the accent was picked from, otherwise the accent's
/// complement (`AccentService::secondary_for`). The page's published accent stays the one source of truth.
fn accent_pair(hex: &str) -> Option<(Rgb, Rgb)> {
    let accent = player_accent::parse_hex(hex)?;
    let secondary = crate::accent_service().secondary_for(accent);
    let rgb = |[r, g, b]: [u8; 3]| Rgb::from_bytes(r, g, b);
    Some((rgb(accent), rgb(secondary)))
}

/// Starts the worker (once) with the stored settings and the stored accent; listens for the page's colours.
pub fn start(app: &AppHandle, settings: OpenRgbSettings, accent_hex: &str) {
    if SHARED.get().is_some() {
        return;
    }
    let (accent, secondary) = accent_pair(accent_hex)
        .or_else(|| accent_pair("#A9C3FE"))
        .unwrap_or_default();
    let shared = Arc::new(Shared {
        inputs: Mutex::new(Inputs {
            settings: settings.clone(),
            settings_rev: 1,
            playing: false,
            resumes: 0,
            accent,
            secondary,
            text: Rgb::from_bytes(255, 255, 255),
            frame: None,
            reconnects: 0,
            refreshes: 0,
            shutdown: false,
        }),
        wake: Condvar::new(),
        outputs: Mutex::new(Outputs {
            status: OpenRgbStatus::initial(&settings),
            generation: 0,
            finished: false,
        }),
        outputs_changed: Condvar::new(),
    });
    if SHARED.set(Arc::clone(&shared)).is_err() {
        return;
    }
    app.listen_any("lyrics-accent-color", |event| {
        if let Some((accent, secondary)) = serde_json::from_str::<String>(event.payload())
            .ok()
            .and_then(|hex| accent_pair(&hex))
        {
            with_inputs(|inputs| {
                inputs.accent = accent;
                inputs.secondary = secondary;
            });
        }
    });
    app.listen_any("theme-text-rgb", |event| {
        if let Some(rgb) = serde_json::from_str::<String>(event.payload())
            .ok()
            .and_then(|token| parse_rgb_token(&token))
        {
            with_inputs(|inputs| inputs.text = rgb);
        }
    });
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("moe-openrgb".into())
        .spawn(move || Worker::new(shared, app).run());
    if let Err(error) = spawned {
        eprintln!("OpenRGB 燈效無法啟動：{error}");
    }
}

/// An `--*-rgb` token (`"245, 251, 255"`) of the page.
fn parse_rgb_token(token: &str) -> Option<Rgb> {
    let parts: Vec<f32> = token
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .ok()?;
    if parts.len() < 3 || parts.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let channel = |v: f32| v.clamp(0.0, 255.0) / 255.0;
    Some(Rgb {
        r: channel(parts[0]),
        g: channel(parts[1]),
        b: channel(parts[2]),
    })
}

fn with_inputs(change: impl FnOnce(&mut Inputs)) {
    if let Some(shared) = SHARED.get() {
        change(&mut lock(&shared.inputs));
        shared.wake.notify_one();
    }
}

/// Every platform tells whether audio plays (Windows: the engine's state listener; Android: the playback actor).
/// Cheap and never blocking on the network (called on the audio worker).
pub fn set_playing(playing: bool) {
    with_inputs(|inputs| {
        if playing && !inputs.playing {
            inputs.resumes += 1;
        }
        inputs.playing = playing;
    });
}

/// The visualizer emitter hands each frame's 96 band bytes (left 48, right 48) and the beat events of the same frame
/// here: one slot, the newest wins. A frame that replaces one the worker has not read yet keeps that frame's onsets,
/// so a beat is never lost to the mailbox.
pub fn offer_frame(bands: &[u8; STEREO_BANDS], mut beat: BeatFrame) {
    with_inputs(|inputs| {
        if let Some(unread) = &inputs.frame {
            beat.keep_onsets_of(&unread.beat);
        }
        inputs.frame = Some(LightFrame {
            bands: *bands,
            beat,
            at: Instant::now(),
        });
    });
}

/// Settings were saved: applied at once (another host reconnects, an unchecked device fades out and is restored).
fn apply_settings(settings: OpenRgbSettings) {
    with_inputs(|inputs| {
        inputs.settings = settings;
        inputs.settings_rev += 1;
    });
}

/// The app is closing: fade out and put the kept modes back, waiting at most `limit`.
pub fn shutdown(limit: Duration) {
    let Some(shared) = SHARED.get() else {
        return;
    };
    {
        lock(&shared.inputs).shutdown = true;
        shared.wake.notify_one();
    }
    let deadline = Instant::now() + limit;
    let mut outputs = lock(&shared.outputs);
    while !outputs.finished {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        outputs = shared
            .outputs_changed
            .wait_timeout(outputs, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
}

/// The device identity kept in the settings.
type Key = (String, String);

fn key_of(device: &Device) -> Key {
    (device.name.clone(), device.location.clone())
}

/// A device the lighting drives.
struct Engaged {
    index: u32,
    device: Device,
    /// The mode and colours to put back.
    mode_index: i32,
    mode: Mode,
    colors: Vec<u32>,
    /// The device's active mode really changed when the lighting started (read back after `SetCustomMode`; some
    /// drivers ignore it). Only then is the kept mode sent back: some drivers reinitialise on every mode change.
    mode_switched: bool,
    /// 0 = dark (released when the target is off), 1 = full.
    fade: f32,
}

fn zone_status(zone: &player_openrgb::protocol::Zone) -> OpenRgbZoneStatus {
    let kind = lighting::zone_kind(zone);
    OpenRgbZoneStatus {
        name: zone.name.clone(),
        kind: match kind {
            ZoneKind::Single => "single",
            ZoneKind::Linear => "linear",
            ZoneKind::Matrix => "matrix",
        },
        led_count: zone.leds_count,
        width: zone
            .matrix
            .as_ref()
            .filter(|_| kind == ZoneKind::Matrix)
            .map(|m| m.width),
        height: zone
            .matrix
            .as_ref()
            .filter(|_| kind == ZoneKind::Matrix)
            .map(|m| m.height),
    }
}

fn color_mode(mode: OpenRgbColorMode) -> ColorMode {
    match mode {
        OpenRgbColorMode::Accent => ColorMode::Accent,
        // Wired in the next step (ADR 0066): until the new effects are drawn, the palette keeps the old gradient.
        OpenRgbColorMode::Palette => ColorMode::Gradient,
        OpenRgbColorMode::Rainbow => ColorMode::Rainbow,
    }
}

/// Whether the device read back after `SetCustomMode` is in a different mode than `before`.
fn mode_changed(before: i32, after: &Device) -> bool {
    after.active_mode != before
}

/// What [`Worker::restore`] sends for a device being released.
#[derive(Debug, PartialEq, Eq)]
struct RestorePlan {
    /// `UpdateMode` with the kept mode: only when starting switched the mode (a mode change reinitialises some
    /// drivers, so an unchanged mode is never sent again).
    mode: bool,
    /// `UpdateLEDs` with the kept colours: when the kept mode takes per-LED colours. A device with neither stays as
    /// the fade-out's last (dark) frame left it.
    colors: bool,
}

fn restore_plan(engaged: &Engaged) -> RestorePlan {
    RestorePlan {
        mode: engaged.mode_switched,
        colors: engaged.mode.has_per_led_color()
            && engaged.colors.len() == engaged.device.led_count,
    }
}

struct Worker {
    shared: Arc<Shared>,
    app: AppHandle,
    settings: OpenRgbSettings,
    seen_settings_rev: u64,
    seen_resumes: u64,
    seen_reconnects: u64,
    seen_refreshes: u64,
    playing: bool,
    accent: Rgb,
    secondary: Rgb,
    text: Rgb,
    client: Option<Client>,
    /// The host and port `client` (or the last attempt) belongs to.
    target: Option<(String, u16)>,
    devices: Vec<Device>,
    engaged: HashMap<Key, Engaged>,
    follower: Follower,
    last_frame_at: Option<Instant>,
    last_tick: Option<Instant>,
    /// Failure of the last connection attempt (or of the connection), for the shared retry rule.
    failure: FailureClass,
    tracker: RetryTracker,
    started: Instant,
    error: Option<String>,
    lights_active: bool,
    shutdown: bool,
}

impl Worker {
    fn new(shared: Arc<Shared>, app: AppHandle) -> Self {
        let settings = lock(&shared.inputs).settings.clone();
        Self {
            shared,
            app,
            settings,
            seen_settings_rev: 0,
            seen_resumes: 0,
            seen_reconnects: 0,
            seen_refreshes: 0,
            playing: false,
            accent: Rgb::BLACK,
            secondary: Rgb::BLACK,
            text: Rgb::BLACK,
            client: None,
            target: None,
            devices: Vec::new(),
            engaged: HashMap::new(),
            follower: Follower::default(),
            last_frame_at: None,
            last_tick: None,
            failure: FailureClass::None,
            tracker: RetryTracker::new(),
            started: Instant::now(),
            error: None,
            lights_active: false,
            shutdown: false,
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Whether some engaged device still moves toward its fade target without audio frames.
    fn animating(&self) -> bool {
        self.engaged.iter().any(|(key, engaged)| {
            let target = if self.wants(key) { 1.0 } else { 0.0 };
            engaged.fade != target
        })
    }

    /// Whether `key` should be lit now.
    fn wants(&self, key: &Key) -> bool {
        self.settings.enabled
            && self.playing
            && !self.shutdown
            && self.target_is_current()
            && self.settings.device_enabled(&key.0, &key.1)
    }

    fn target_is_current(&self) -> bool {
        self.target.as_ref() == Some(&(self.settings.host.clone(), self.settings.port))
    }

    fn run(mut self) {
        loop {
            let (frame, refresh) = self.wait_for_inputs();
            if self.shutdown {
                self.finish();
                return;
            }
            self.step(frame);
            if refresh {
                self.refresh_devices_if_changed();
                let mut outputs = lock(&self.shared.outputs);
                outputs.generation += 1;
                drop(outputs);
                self.shared.outputs_changed.notify_all();
            }
        }
    }

    /// Blocks until something changed (or the next fade frame / deferred retry is due), then copies the inputs.
    fn wait_for_inputs(&mut self) -> (Option<LightFrame>, bool) {
        let shared = Arc::clone(&self.shared);
        let mut inputs = lock(&shared.inputs);
        loop {
            let changed = inputs.settings_rev != self.seen_settings_rev
                || inputs.resumes != self.seen_resumes
                || inputs.reconnects != self.seen_reconnects
                || inputs.refreshes != self.seen_refreshes
                || inputs.playing != self.playing
                || inputs.frame.is_some()
                || inputs.shutdown;
            let colours_changed = inputs.accent != self.accent
                || inputs.secondary != self.secondary
                || inputs.text != self.text;
            let deadline = if self.animating() {
                Some(self.last_tick.unwrap_or_else(Instant::now) + FADE_FRAME)
            } else {
                self.tracker
                    .poll(self.now_ms())
                    .delay_ms()
                    .filter(|_| self.client.is_none())
                    .map(|ms| Instant::now() + Duration::from_millis(ms))
            };
            let due = deadline.is_some_and(|at| at <= Instant::now());
            if changed || colours_changed || due {
                break;
            }
            inputs = match deadline {
                Some(at) => {
                    shared
                        .wake
                        .wait_timeout(inputs, at.saturating_duration_since(Instant::now()))
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0
                }
                None => shared
                    .wake
                    .wait(inputs)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            };
        }
        let mut triggers = Vec::new();
        if inputs.settings_rev != self.seen_settings_rev {
            if self.seen_settings_rev != 0 {
                triggers.push(Trigger::SettingChanged);
            }
            self.seen_settings_rev = inputs.settings_rev;
            self.settings = inputs.settings.clone();
        }
        if inputs.reconnects != self.seen_reconnects {
            self.seen_reconnects = inputs.reconnects;
            triggers.push(Trigger::SettingChanged);
        }
        if inputs.resumes != self.seen_resumes {
            self.seen_resumes = inputs.resumes;
            triggers.push(Trigger::Resume);
        }
        if inputs.playing != self.playing {
            self.playing = inputs.playing;
            self.last_frame_at = None;
        }
        self.accent = inputs.accent;
        self.secondary = inputs.secondary;
        self.text = inputs.text;
        let refresh = inputs.refreshes != self.seen_refreshes;
        self.seen_refreshes = inputs.refreshes;
        self.shutdown = inputs.shutdown;
        let frame = inputs.frame.take();
        drop(inputs);
        let now = self.now_ms();
        for trigger in triggers {
            if self.failure != FailureClass::None {
                self.tracker
                    .on_trigger(trigger, now, self.failure, None, false);
            }
        }
        (frame, refresh)
    }

    fn step(&mut self, frame: Option<LightFrame>) {
        self.manage_connection();
        if self.client.is_some() {
            self.refresh_devices_if_changed();
        }
        if let Some(LightFrame { bands, at, .. }) = frame {
            if self.playing {
                let dt = self
                    .last_frame_at
                    .map_or(0.0, |last| at.saturating_duration_since(last).as_secs_f64())
                    .min(MAX_FRAME_STEP);
                self.last_frame_at = Some(at);
                let effect = self.settings.effect;
                self.follower.step(
                    &bands,
                    dt,
                    f64::from(effect.sensitivity_percent),
                    f64::from(effect.smoothing_percent),
                );
            }
        }
        self.engage_wanted();
        self.draw();
        if self.client.is_some()
            && self.engaged.is_empty()
            && (!self.settings.enabled || !self.target_is_current())
        {
            // The devices are back to their modes: let go of the old host (or of a switched-off lighting) now.
            self.manage_connection();
            self.manage_connection();
            self.engage_wanted();
        }
        self.update_lights_active();
        self.publish_status();
    }

    /// Connects when wanted (first attempt at once, later ones by the shared retry rule); lets go of a connection
    /// whose host is no longer the chosen one once its devices are restored.
    fn manage_connection(&mut self) {
        let wanted_target = (self.settings.host.clone(), self.settings.port);
        if self.client.is_some() && (!self.settings.enabled || !self.target_is_current()) {
            if self.engaged.is_empty() {
                self.disconnect(None);
            }
            return;
        }
        if self.client.is_some() || !self.settings.enabled {
            if !self.settings.enabled {
                self.failure = FailureClass::None;
                self.error = None;
            }
            return;
        }
        let first =
            self.target.as_ref() != Some(&wanted_target) || self.failure == FailureClass::None;
        let attempt = if first {
            // A new target: its first connection is not a retry.
            self.tracker = RetryTracker::new();
            true
        } else {
            matches!(self.tracker.poll(self.now_ms()), Action::RetryNow)
        };
        if !attempt {
            return;
        }
        self.target = Some(wanted_target.clone());
        self.set_state("connecting");
        let result = Client::connect(
            &wanted_target.0,
            wanted_target.1,
            CONNECT_TIMEOUT,
            CLIENT_NAME,
        )
        .and_then(|mut client| client.devices().map(|devices| (client, devices)));
        let now = self.now_ms();
        if !first {
            self.tracker.on_attempt(result.is_ok(), now);
        }
        match result {
            Ok((client, devices)) => {
                self.client = Some(client);
                self.devices = devices;
                self.failure = FailureClass::None;
                self.error = None;
            }
            Err(error) => {
                self.failure = FailureClass::Transient;
                self.error = Some(error.to_string());
            }
        }
    }

    /// Drops the connection (the server is gone or another host is chosen); engaged devices cannot be restored.
    fn disconnect(&mut self, error: Option<ClientError>) {
        self.client = None;
        self.engaged.clear();
        self.devices.clear();
        if let Some(error) = error {
            self.failure = FailureClass::Transient;
            self.error = Some(error.to_string());
        } else {
            self.failure = FailureClass::None;
            self.target = None;
        }
    }

    fn refresh_devices_if_changed(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let changed = match client.take_list_changed() {
            Ok(changed) => changed,
            Err(error) => return self.disconnect(Some(error)),
        };
        if !changed {
            return;
        }
        match client.devices() {
            Ok(devices) => {
                // Engaged devices follow their identity to their new index; a vanished one is forgotten.
                self.engaged.retain(|key, engaged| {
                    match devices.iter().position(|device| &key_of(device) == key) {
                        Some(index) => {
                            engaged.index = index as u32;
                            engaged.device = devices[index].clone();
                            true
                        }
                        None => false,
                    }
                });
                self.devices = devices;
            }
            Err(error) => self.disconnect(Some(error)),
        }
    }

    fn engage_wanted(&mut self) {
        if self.client.is_none() {
            return;
        }
        let candidates: Vec<(u32, Key)> = self
            .devices
            .iter()
            .enumerate()
            .map(|(index, device)| (index as u32, key_of(device)))
            .filter(|(_, key)| !self.engaged.contains_key(key) && self.wants(key))
            .collect();
        for (index, key) in candidates {
            let Some(client) = self.client.as_mut() else {
                return;
            };
            // Read it again now: the kept mode and colours are the ones from just before the lighting starts.
            let device = match client.device(index) {
                Ok(device) if key_of(&device) == key => device,
                Ok(_) => continue,
                Err(error) => return self.disconnect(Some(error)),
            };
            let Some((mode_index, mode)) = device.active().map(|(i, m)| (i, m.clone())) else {
                continue;
            };
            let mut mode_switched = false;
            if !mode.has_per_led_color() {
                if let Err(error) = client.set_custom_mode(index) {
                    return self.disconnect(Some(error));
                }
                // Read it back: only a mode that really changed is put back later.
                match client.device(index) {
                    Ok(after) => mode_switched = mode_changed(mode_index, &after),
                    Err(error) => return self.disconnect(Some(error)),
                }
            }
            let colors = device.colors.clone();
            self.engaged.insert(
                key,
                Engaged {
                    index,
                    device,
                    mode_index,
                    mode,
                    colors,
                    mode_switched,
                    fade: 0.0,
                },
            );
        }
    }

    fn palette(&self) -> Palette {
        let effect = self.settings.effect;
        Palette {
            mode: color_mode(effect.color_mode),
            accent: self.accent,
            secondary: self.secondary,
            text: self.text,
            brightness: f32::from(effect.brightness_percent) / 100.0,
            floor: f32::from(effect.floor_percent) / 100.0,
        }
    }

    /// Advances the fades, sends one frame to each engaged device and restores the ones that finished fading out.
    fn draw(&mut self) {
        let now = Instant::now();
        let dt = self.last_tick.map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32()
        });
        self.last_tick = if self.engaged.is_empty() {
            None
        } else {
            Some(now)
        };
        if self.engaged.is_empty() {
            return;
        }
        let step = (dt / FADE.as_secs_f32()).min(1.0);
        let palette = self.palette();
        let spectrum = Spectrum {
            bands: &self.follower.shown,
            mean: self.follower.mean,
            bass: self.follower.bass,
        };
        let keys: Vec<Key> = self.engaged.keys().cloned().collect();
        let mut released = Vec::new();
        for key in keys {
            let target = if self.wants(&key) { 1.0f32 } else { 0.0 };
            let Some(engaged) = self.engaged.get_mut(&key) else {
                continue;
            };
            engaged.fade = if engaged.fade < target {
                (engaged.fade + step).min(target)
            } else {
                (engaged.fade - step).max(target)
            };
            let colors =
                lighting::render_device(&engaged.device, &spectrum, &palette, engaged.fade);
            let Some(client) = self.client.as_mut() else {
                return;
            };
            if let Err(error) = client.update_leds(engaged.index, &colors) {
                return self.disconnect(Some(error));
            }
            if target == 0.0 && engaged.fade <= 0.0 {
                released.push(key);
            }
        }
        for key in released {
            if let Some(engaged) = self.engaged.remove(&key) {
                if let Err(error) = self.restore(&engaged) {
                    return self.disconnect(Some(error));
                }
            }
        }
        if self.engaged.is_empty() {
            self.last_tick = None;
        }
    }

    /// Puts back what the lighting changed (see [`restore_plan`]): the kept mode only when starting really switched
    /// it, and the kept colours of a per-LED mode.
    fn restore(&mut self, engaged: &Engaged) -> Result<(), ClientError> {
        let Some(client) = self.client.as_mut() else {
            return Ok(());
        };
        let plan = restore_plan(engaged);
        if plan.mode {
            client.update_mode(engaged.index, engaged.mode_index, &engaged.mode)?;
        }
        if plan.colors {
            client.update_leds(engaged.index, &engaged.colors)?;
        }
        Ok(())
    }

    fn update_lights_active(&mut self) {
        let active =
            self.client.is_some() && self.playing && self.engaged.keys().any(|key| self.wants(key));
        if active != self.lights_active {
            self.lights_active = active;
            crate::visualizer::set_lights_active(&self.app, active);
        }
    }

    /// The closing app: fade out (at most [`FADE`]), restore every device, then report done.
    fn finish(&mut self) {
        if self.client.is_some() && !self.engaged.is_empty() {
            let end = Instant::now() + FADE;
            self.last_tick = Some(Instant::now());
            while !self.engaged.is_empty() && Instant::now() < end + FADE_FRAME {
                std::thread::sleep(FADE_FRAME);
                self.draw();
            }
            let left: Vec<Key> = self.engaged.keys().cloned().collect();
            for key in left {
                if let Some(engaged) = self.engaged.remove(&key) {
                    if self.restore(&engaged).is_err() {
                        break;
                    }
                }
            }
        }
        if self.lights_active {
            self.lights_active = false;
            crate::visualizer::set_lights_active(&self.app, false);
        }
        let mut outputs = lock(&self.shared.outputs);
        outputs.finished = true;
        drop(outputs);
        self.shared.outputs_changed.notify_all();
    }

    fn set_state(&mut self, state: &'static str) {
        let mut status = self.status();
        status.state = state;
        self.store_status(status);
    }

    fn status(&self) -> OpenRgbStatus {
        let state = if !self.settings.enabled {
            "disabled"
        } else if self.client.is_some() && self.target_is_current() {
            "connected"
        } else if self.failure == FailureClass::None {
            "connecting"
        } else {
            "disconnected"
        };
        OpenRgbStatus {
            state,
            host: self.settings.host.clone(),
            port: self.settings.port,
            protocol_version: self.client.as_ref().map(Client::protocol),
            error: if state == "connected" {
                None
            } else {
                self.error.clone()
            },
            lights_active: self.lights_active,
            devices: self
                .devices
                .iter()
                .map(|device| {
                    let key = key_of(device);
                    OpenRgbDeviceStatus {
                        name: device.name.clone(),
                        location: device.location.clone(),
                        led_count: device.led_count,
                        zones: device.zones.iter().map(zone_status).collect(),
                        selected: self.settings.device_enabled(&key.0, &key.1),
                        active: self.engaged.contains_key(&key),
                    }
                })
                .collect(),
        }
    }

    fn publish_status(&mut self) {
        let status = self.status();
        self.store_status(status);
    }

    fn store_status(&mut self, status: OpenRgbStatus) {
        let mut outputs = lock(&self.shared.outputs);
        if outputs.status == status {
            return;
        }
        outputs.status = status.clone();
        outputs.generation += 1;
        drop(outputs);
        self.shared.outputs_changed.notify_all();
        let _ = self.app.emit(STATUS_EVENT, status);
    }
}

#[tauri::command]
pub(crate) fn openrgb_get_settings(state: State<'_, AppState>) -> Result<OpenRgbSettings, String> {
    state
        .settings
        .snapshot()
        .map(|settings| settings.openrgb)
        .map_err(|error| error.to_string())
}

/// Saves the lighting settings (malformed fields take their defaults, numbers are clamped) and applies them at once.
/// Returns what was saved.
#[tauri::command]
pub(crate) fn openrgb_set_settings(
    state: State<'_, AppState>,
    settings: serde_json::Value,
) -> Result<OpenRgbSettings, String> {
    let requested = lenient_openrgb(Some(&settings));
    let saved = state
        .settings
        .update(|stored| {
            stored.openrgb = requested;
            Ok(())
        })
        .map(|stored| stored.openrgb)
        .map_err(|error| error.to_string())?;
    apply_settings(saved.clone());
    Ok(saved)
}

/// The connection state and the devices. A device list the server announced as changed is read first (waiting at
/// most half a second for the worker).
#[tauri::command]
pub(crate) async fn openrgb_get_status() -> Result<OpenRgbStatus, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let shared = SHARED
            .get()
            .ok_or_else(|| "OpenRGB 燈效尚未啟動。".to_owned())?;
        let generation = lock(&shared.outputs).generation;
        {
            lock(&shared.inputs).refreshes += 1;
            shared.wake.notify_one();
        }
        let deadline = Instant::now() + STATUS_REFRESH_WAIT;
        let mut outputs = lock(&shared.outputs);
        while outputs.generation == generation {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            outputs = shared
                .outputs_changed
                .wait_timeout(outputs, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        Ok(outputs.status.clone())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Try connecting again now (a user action: the shared retry rule's `settingChanged`).
#[tauri::command]
pub(crate) fn openrgb_reconnect() {
    with_inputs(|inputs| inputs.reconnects += 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_rgb_token_parses_like_the_page() {
        assert_eq!(
            parse_rgb_token("255, 0, 51"),
            Some(Rgb {
                r: 1.0,
                g: 0.0,
                b: 0.2
            })
        );
        assert_eq!(parse_rgb_token("x"), None);
        assert_eq!(parse_rgb_token("1, 2"), None);
    }

    fn engaged(flags: u32, mode_switched: bool) -> Engaged {
        let mode = Mode {
            name: "Mode".into(),
            flags,
            ..Mode::default()
        };
        let device = Device {
            device_type: 0,
            name: "Board".into(),
            vendor: String::new(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: "loc".into(),
            active_mode: 0,
            modes: vec![mode.clone()],
            zones: Vec::new(),
            led_count: 2,
            colors: vec![1, 2],
            flags: 0,
        };
        Engaged {
            index: 0,
            colors: device.colors.clone(),
            device,
            mode_index: 0,
            mode,
            mode_switched,
            fade: 0.0,
        }
    }

    #[test]
    fn a_mode_counts_as_switched_only_when_the_read_back_differs() {
        let mut after = engaged(0, false).device;
        assert!(
            !mode_changed(0, &after),
            "SetCustomMode ignored by the driver"
        );
        after.active_mode = 3;
        assert!(mode_changed(0, &after));
    }

    #[test]
    fn restore_sends_the_mode_only_when_it_was_switched() {
        use player_openrgb::protocol::MODE_FLAG_HAS_PER_LED_COLOR;
        assert_eq!(
            restore_plan(&engaged(0, true)),
            RestorePlan {
                mode: true,
                colors: false
            }
        );
        assert_eq!(
            restore_plan(&engaged(0, false)),
            RestorePlan {
                mode: false,
                colors: false
            }
        );
        assert_eq!(
            restore_plan(&engaged(MODE_FLAG_HAS_PER_LED_COLOR, false)),
            RestorePlan {
                mode: false,
                colors: true
            }
        );
    }

    #[test]
    fn the_status_serializes_camel_case() {
        let status = OpenRgbStatus::initial(&OpenRgbSettings::default());
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["state"], "disabled");
        assert_eq!(json["port"], 6742);
        assert!(json.get("lightsActive").is_some());
        assert!(json.get("protocolVersion").is_some());
    }
}
