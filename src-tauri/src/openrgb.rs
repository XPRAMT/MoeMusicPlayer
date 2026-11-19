//! OpenRGB music lighting (ADR 0061, effects ADR 0066): what is playing, drawn on the RGB devices that an OpenRGB
//! server manages. One implementation for Windows and Android (Android connects to the OpenRGB of a PC on the LAN;
//! plain TCP).
//!
//! - **Inputs** reach the one worker thread (`moe-openrgb`) through a mutex that is only ever held for a few field
//!   writes: the settings (`settings.json` `openrgb`), whether audio plays ([`set_playing`], fed by each platform's
//!   playback state), the lighting's two colours that go with the accent the page really uses (the
//!   `lyrics-accent-color` event; [`light_colours`]),
//!   and the newest band frame with its beat events, drum hits and voice estimate ([`offer_frame`], from the
//!   visualizer emitter, a one-slot mailbox: an older frame is overwritten, never queued; an unread frame's onsets
//!   and hits move to the frame that replaces it, the voice is the newest). Nothing that feeds it ever waits for the network.
//! - **The worker** owns the TCP client and the one [`EffectEngine`]. While the lighting is on, connected and audio
//!   plays, the visualizer analyses in the background ([`crate::visualizer::set_lights_active`]); each analysis frame
//!   only updates the inputs: it moves the shared follower (the page's smoothing, at [`OPENRGB_SENSITIVITY_PERCENT`]
//!   and the lighting's own smoothing), keeps the newest voice and adds its beat events and drum hits to the ones
//!   waiting for the next drawn frame ([`LightClock`]).
//! - **The lighting's own frame clock** ([`LIGHT_FRAME_INTERVAL`], the owner's 30 frames a second, to keep the OpenRGB
//!   server's CPU low): while any device is driven (lit, fading in or out) a frame is drawn on this clock alone, new
//!   analysis frames or not (a silent or stalled stretch keeps the rate; the flow only slows by the usual loudness
//!   rule), and never sooner than one interval after the last (a changed setting or colour waits for the next one).
//!   Each drawn frame advances the engine once to its time (the follower's levels, every onset and hit since the
//!   last drawn frame, the voice, the effect settings, the live tuning of [`crate::openrgb_tuning`]) and every
//!   checked device gets one `UpdateLEDs` sampled from that one state. The frame is drawn in screen colours and
//!   turned into LED colours (`lighting::frame_to_led`, ADR 0066 D11) right before it is sent; the palette colours in
//!   the status and the debug status stay screen colours. When the last device is released the engine is reset.
//! - **Engage / release**: a checked device is engaged when playing starts: its data is read again, its active mode and
//!   colours are kept, and a mode without per-LED colour gets `SetCustomMode`. It fades in over [`FADE`]. Pause, stop,
//!   unchecking, switching the lighting off, another host and closing the app fade it out over [`FADE`], then
//!   `UpdateMode` puts the kept mode back (and the kept colours, for a per-LED mode, bit for bit and unconverted).
//! - **Failures** never touch playback: a server that is off or gone only leaves the status `disconnected`. A new
//!   connection is tried by the shared retry rule (`player_output_rules`): the first one at once, then one attempt
//!   per trigger (playing starts = `resume`, any lighting setting saved or [`openrgb_reconnect`] = `settingChanged`);
//!   no timer of its own.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use player_openrgb::client::{Client, ClientError};
use player_openrgb::effects::{EffectConfig, EffectEngine, EffectKind, VoiceInput};
use player_openrgb::lighting::{self, ColorMode, Palette, Rgb, Spectrum, ZoneKind};
use player_openrgb::protocol::{Device, Mode};
use player_output_rules::{Action, FailureClass, RetryTracker, Trigger};
use player_visualizer::follower::Follower;
use player_visualizer::melody::MelodyFrame;
use player_visualizer::onset::{BeatFrame, DrumFrame, GROUPS};
use player_visualizer::STEREO_BANDS;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, State};

use crate::settings::{
    lenient_openrgb, OpenRgbColorMode, OpenRgbEffect, OpenRgbEffectKind, OpenRgbSettings,
};
use crate::AppState;

/// Event with the [`OpenRgbStatus`] whenever it changes.
pub const STATUS_EVENT: &str = "openrgb-status";
/// The name the server lists this client under.
const CLIENT_NAME: &str = "MoeMusicPlayer";
/// How long a connection attempt may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// Fade in and out (the owner's choice: about half a second).
pub const FADE: Duration = Duration::from_millis(500);
/// The lighting's own frame clock: every `UpdateLEDs` frame (playing, fading in or out, a changed setting or colour)
/// is at least this far from the one before, and while any device is driven a frame is drawn this often whether or
/// not new analysis frames arrive. The owner chose 30 frames a second (the OpenRGB server's CPU use grows with the
/// update rate); the analysis itself keeps its own rate (`visualizer.rs` `FRAME_INTERVAL`, also the page's effect).
const LIGHT_FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// How late a condition-variable wait with a timeout may wake on Windows (it follows the system timer tick of about
/// 15.6 ms, while `thread::sleep` is precise): the last part before a due frame is slept instead of waited.
const WAIT_TIMEOUT_LATENESS: Duration = Duration::from_millis(16);
/// A fade this close to its target counts as there: rounding of the frame times must not add a whole frame to
/// [`FADE`] (a thousandth of the brightness is not visible).
const FADE_DONE: f32 = 1e-3;
/// The longest gap one follower step covers (after a pause the old levels must not jump).
const MAX_FRAME_STEP: f64 = 0.1;
/// The gain the lighting applies to the bands (100 % = none). The sound sensitivity setting was removed (the owner's
/// decision), like the page effect's (`VISUALIZER_SENSITIVITY_PERCENT`).
const OPENRGB_SENSITIVITY_PERCENT: f64 = 100.0;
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
    /// The colours the lighting draws with now (its primary and secondary colour, [`light_colours`]); `None` while
    /// not connected. A change of either colour is a status change, so the event carries it (once per change).
    pub palette: Option<OpenRgbPalette>,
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
            palette: None,
        }
    }
}

/// [`OpenRgbStatus::palette`]: the two colours while connected, otherwise none.
fn palette_status(connected: bool, accent: Rgb, secondary: Rgb) -> Option<OpenRgbPalette> {
    connected.then(|| OpenRgbPalette {
        primary: hex(accent),
        secondary: hex(secondary),
    })
}

/// One analysis frame for the lighting: the 96 band bytes, the beat events, drum hits and voice estimate of the same
/// frame and when it arrived.
struct LightFrame {
    bands: [u8; STEREO_BANDS],
    beat: BeatFrame,
    drums: DrumFrame,
    melody: MelodyFrame,
    at: Instant,
}

/// The beat events and drum hits a drawn frame shows: those of every analysis frame since the frame before.
#[derive(Clone, Copy)]
struct FrameEvents {
    beat: BeatFrame,
    drums: DrumFrame,
}

/// The lighting's own frame clock ([`LIGHT_FRAME_INTERVAL`]) and the events waiting for its next frame. Analysis frames
/// only update the inputs (the follower, the voice, these events); the drawing is paced by this clock alone.
#[derive(Default)]
struct LightClock {
    /// When the last frame was drawn (`None` = nothing is driven; the next draw is at once).
    last_draw: Option<Instant>,
    /// The onsets and hits of the analysis frames since the last draw, merged (no beat is lost between two draws).
    pending: Option<FrameEvents>,
}

impl LightClock {
    /// One analysis frame's beat events and drum hits, kept until the next draw.
    fn offer(&mut self, mut beat: BeatFrame, mut drums: DrumFrame) {
        if let Some(older) = &self.pending {
            beat.keep_onsets_of(&older.beat);
            drums.keep_onsets_of(&older.drums);
        }
        self.pending = Some(FrameEvents { beat, drums });
    }

    /// Whether a frame may be drawn at `now`.
    fn due(&self, now: Instant) -> bool {
        self.last_draw
            .is_none_or(|last| now.saturating_duration_since(last) >= LIGHT_FRAME_INTERVAL)
    }

    /// When the next frame is due.
    fn next_draw(&self, now: Instant) -> Instant {
        self.last_draw
            .map_or(now, |last| last + LIGHT_FRAME_INTERVAL)
    }

    /// A frame drawn at `now`: the seconds since the frame before (0 for the first) and the events it shows.
    fn draw(&mut self, now: Instant) -> (f32, Option<FrameEvents>) {
        let dt = self.last_draw.map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32()
        });
        self.last_draw = Some(now);
        (dt, self.pending.take())
    }

    /// Nothing is driven any more.
    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// A device's fade after `dt` seconds of moving toward `target` (0 or 1) at one whole fade per [`FADE`].
fn fade_toward(fade: f32, target: f32, dt: f32) -> f32 {
    let step = (dt / FADE.as_secs_f32()).min(1.0);
    let next = if fade < target {
        (fade + step).min(target)
    } else {
        (fade - step).max(target)
    };
    if (next - target).abs() <= FADE_DONE {
        target
    } else {
        next
    }
}

/// The engine's view of the voice estimate.
fn voice_input(melody: &MelodyFrame) -> VoiceInput {
    VoiceInput {
        level: melody.level,
        position: melody.position,
        confidence: melody.confidence,
    }
}

/// What the worker is told.
struct Inputs {
    settings: OpenRgbSettings,
    settings_rev: u64,
    playing: bool,
    /// Counts the starts of playing (each one is a `resume` trigger).
    resumes: u64,
    /// The lighting's primary colour ([`light_colours`]).
    accent: Rgb,
    /// The interface accent as the page published it (the key of the lighting's two colours).
    accent_bytes: [u8; 3],
    /// The lighting's secondary colour ([`light_colours`]).
    secondary: Rgb,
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

/// Counted per bucket: the low, mid and high onsets, then the kicks and the snares.
const COUNTED: usize = GROUPS + 2;
/// How many one-second buckets the beat counts keep.
const BEAT_SECONDS: usize = 10;
/// A frame rate older than this reads as 0 (nothing is drawn any more).
const FRAME_RATE_STALE: Duration = Duration::from_secs(2);

/// A device's counters for [`openrgb_debug_status`], kept since the app started.
struct DebugDevice {
    key: Key,
    leds: usize,
    reversed: bool,
    active: bool,
    frames_sent: u64,
    /// When the last `UpdateLEDs` was written and how long the write took.
    last_send: Option<(Instant, Duration)>,
}

/// What the worker counts for [`openrgb_debug_status`]: a few field writes per frame, nothing logged.
struct Debug {
    started: Instant,
    connected: bool,
    playing: bool,
    lights_active: bool,
    kind: OpenRgbEffectKind,
    color_mode: OpenRgbColorMode,
    accent: Rgb,
    secondary: Rgb,
    loudness: f32,
    live_events: usize,
    /// The engine's smoothed voice level and glow place.
    voice: (f32, f32),
    /// The newest voice estimate the worker got.
    melody: MelodyFrame,
    devices: Vec<DebugDevice>,
    /// Frames drawn in the running one-second window and when it started.
    window: Option<(Instant, u32)>,
    /// Frames per second of the last full window and when it ended.
    rate: Option<(Instant, f32)>,
    /// Onsets per group and drum hits ([`COUNTED`]) in one-second buckets: the second (since `started`) a bucket
    /// holds and its counts.
    beats: [(u64, [u32; COUNTED]); BEAT_SECONDS],
}

impl Debug {
    fn new(settings: &OpenRgbSettings) -> Self {
        Self {
            started: Instant::now(),
            connected: false,
            playing: false,
            lights_active: false,
            kind: settings.effect.kind,
            color_mode: settings.effect.color_mode,
            accent: Rgb::BLACK,
            secondary: Rgb::BLACK,
            loudness: 0.0,
            live_events: 0,
            voice: (0.0, 0.0),
            melody: MelodyFrame::default(),
            devices: Vec::new(),
            window: None,
            rate: None,
            beats: [(u64::MAX, [0; COUNTED]); BEAT_SECONDS],
        }
    }

    /// One drawn frame at `now`, with the beat events and drum hits it showed (if it had a new analysis frame).
    fn count_frame(&mut self, now: Instant, events: Option<(&BeatFrame, &DrumFrame)>) {
        // The frame that opens a window is the edge of the count, not part of it.
        match &mut self.window {
            None => self.window = Some((now, 0)),
            Some((since, count)) => {
                *count += 1;
                let elapsed = now.saturating_duration_since(*since);
                if elapsed >= Duration::from_secs(1) {
                    self.rate = Some((now, *count as f32 / elapsed.as_secs_f32()));
                    self.window = Some((now, 0));
                }
            }
        }
        let Some((beat, drums)) = events else {
            return;
        };
        let second = now.saturating_duration_since(self.started).as_secs();
        let bucket = &mut self.beats[(second % BEAT_SECONDS as u64) as usize];
        if bucket.0 != second {
            *bucket = (second, [0; COUNTED]);
        }
        let [low, mid, high] = beat.groups();
        for (count, hit) in bucket
            .1
            .iter_mut()
            .zip([low, mid, high, drums.kick, drums.snare])
        {
            *count += u32::from(hit.onset);
        }
    }

    /// One `UpdateLEDs` written to the device `key`.
    fn count_send(&mut self, key: &Key, leds: usize, reversed: bool, at: Instant, took: Duration) {
        let index = match self.devices.iter().position(|device| &device.key == key) {
            Some(index) => index,
            None => {
                self.devices.push(DebugDevice {
                    key: key.clone(),
                    leds,
                    reversed,
                    active: true,
                    frames_sent: 0,
                    last_send: None,
                });
                self.devices.len() - 1
            }
        };
        let device = &mut self.devices[index];
        device.leds = leds;
        device.reversed = reversed;
        device.frames_sent += 1;
        device.last_send = Some((at, took));
    }

    fn status(&self, now: Instant) -> OpenRgbDebugStatus {
        let second = now.saturating_duration_since(self.started).as_secs();
        let mut beats = [0u32; COUNTED];
        for (at, counts) in &self.beats {
            if *at <= second && second - *at < BEAT_SECONDS as u64 {
                for (sum, count) in beats.iter_mut().zip(counts) {
                    *sum += count;
                }
            }
        }
        OpenRgbDebugStatus {
            connected: self.connected,
            playing: self.playing,
            lights_active: self.lights_active,
            effect_kind: self.kind,
            color_mode: self.color_mode,
            devices: self
                .devices
                .iter()
                .map(|device| OpenRgbDebugDevice {
                    name: device.key.0.clone(),
                    location: device.key.1.clone(),
                    leds: device.leds,
                    reversed: device.reversed,
                    active: device.active,
                    frames_sent: device.frames_sent,
                    last_send_ms: device
                        .last_send
                        .map(|(_, took)| took.as_micros() as f32 / 1000.0),
                    since_last_send_ms: device
                        .last_send
                        .map(|(at, _)| now.saturating_duration_since(at).as_millis() as u64),
                })
                .collect(),
            frames_per_second: self
                .rate
                .filter(|(at, _)| now.saturating_duration_since(*at) < FRAME_RATE_STALE)
                .map_or(0.0, |(_, rate)| rate),
            beat_counts: OpenRgbDebugBeats {
                low: beats[0],
                mid: beats[1],
                high: beats[2],
            },
            drum_counts: OpenRgbDebugDrums {
                kick: beats[GROUPS],
                snare: beats[GROUPS + 1],
            },
            loudness: self.loudness,
            live_events: self.live_events,
            voice: OpenRgbDebugVoice {
                level: self.voice.0,
                position: self.voice.1,
                confidence: self.melody.confidence,
                pitch_hz: self.melody.pitch_hz,
                raw_level: self.melody.level,
                raw_position: self.melody.position,
            },
            palette: OpenRgbPalette {
                primary: hex(self.accent),
                secondary: hex(self.secondary),
            },
        }
    }
}

/// `#RRGGBB`.
fn hex(color: Rgb) -> String {
    let packed = color.packed();
    format!(
        "#{:02X}{:02X}{:02X}",
        packed & 0xFF,
        (packed >> 8) & 0xFF,
        (packed >> 16) & 0xFF
    )
}

/// A device in [`OpenRgbDebugStatus`]: every device the lighting sent a frame to since the app started.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbDebugDevice {
    pub name: String,
    pub location: String,
    pub leds: usize,
    /// The setting in use when its last frame was drawn.
    pub reversed: bool,
    /// The lighting drives it now.
    pub active: bool,
    /// `UpdateLEDs` packets written to it since the app started.
    pub frames_sent: u64,
    /// How long writing the last `UpdateLEDs` took.
    pub last_send_ms: Option<f32>,
    /// How long ago the last `UpdateLEDs` was written.
    pub since_last_send_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OpenRgbDebugBeats {
    pub low: u32,
    pub mid: u32,
    pub high: u32,
}

/// Drum hits ([`DrumFrame`]) the engine got in the last ten seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OpenRgbDebugDrums {
    pub kick: u32,
    pub snare: u32,
}

/// The voice the engine follows: its smoothed level and glow place ([`EffectEngine::voice`]) and the newest raw
/// estimate ([`MelodyFrame`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbDebugVoice {
    /// Smoothed singing level 0..1 (the glow's brightness before the rhythm and the colours).
    pub level: f32,
    /// Smoothed place 0..1 of the voice glow.
    pub position: f32,
    /// The estimate's confidence 0..1.
    pub confidence: f32,
    /// The estimate's pitch of its last frame, unsmoothed (0 before the first one).
    pub pitch_hz: f32,
    /// The estimate's level 0..1.
    pub raw_level: f32,
    /// The estimate's pitch height 0..1.
    pub raw_position: f32,
}

/// The lighting's colours, in [`OpenRgbStatus`] and [`OpenRgbDebugStatus`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpenRgbPalette {
    /// `#RRGGBB`: the lighting's primary colour.
    pub primary: String,
    /// `#RRGGBB`: the lighting's secondary colour.
    pub secondary: String,
}

/// What the lighting does right now, for checking it without seeing the lights (ADR 0066 D6/D7).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbDebugStatus {
    pub connected: bool,
    pub playing: bool,
    pub lights_active: bool,
    /// The effect and the colour mode the worker draws with.
    pub effect_kind: OpenRgbEffectKind,
    pub color_mode: OpenRgbColorMode,
    pub devices: Vec<OpenRgbDebugDevice>,
    /// Frames drawn per second in the last full second (0 when nothing was drawn for two seconds).
    pub frames_per_second: f32,
    /// Onsets per group the engine got in the last ten seconds.
    pub beat_counts: OpenRgbDebugBeats,
    /// Kicks and snares the engine got in the last ten seconds.
    pub drum_counts: OpenRgbDebugDrums,
    /// The engine's smoothed loudness 0..1.
    pub loudness: f32,
    /// Beat events (light waves, comets, sparkle bursts) alive in the engine.
    pub live_events: usize,
    pub voice: OpenRgbDebugVoice,
    pub palette: OpenRgbPalette,
}

struct Shared {
    inputs: Mutex<Inputs>,
    wake: Condvar,
    outputs: Mutex<Outputs>,
    outputs_changed: Condvar,
    debug: Mutex<Debug>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The interface accent in use (`#RRGGBB`, whatever chose it: an image pick, the fixed accent or the fallback) and
/// the lighting's two colours that go with it (`AccentService::light_colours_for`): when the accent is an image's pick,
/// that image's own primary and secondary colours (raised to the minimum value when too dark); otherwise the accent
/// itself and its complement, unchanged. The page's published accent stays the one key.
fn light_colours(hex: &str) -> Option<([u8; 3], Rgb, Rgb)> {
    light_colours_with(crate::accent_service(), hex)
}

fn light_colours_with(
    service: &player_accent::AccentService,
    hex: &str,
) -> Option<([u8; 3], Rgb, Rgb)> {
    let accent = player_accent::parse_hex(hex)?;
    let (primary, secondary) = light_pair(service, accent);
    Some((accent, primary, secondary))
}

fn light_pair(service: &player_accent::AccentService, accent: [u8; 3]) -> (Rgb, Rgb) {
    let lights = service.light_colours_for(accent);
    (rgb_of(lights.primary), rgb_of(lights.secondary))
}

fn rgb_of([r, g, b]: [u8; 3]) -> Rgb {
    Rgb::from_bytes(r, g, b)
}

/// The rule for the lighting's colours changed (the live tuning's minimum hue distance or minimum value): take both
/// colours of the accent in use again. The accent service is asked outside the inputs' lock.
pub fn refresh_light_colours() {
    let Some(shared) = SHARED.get() else {
        return;
    };
    let accent_bytes = lock(&shared.inputs).accent_bytes;
    let (accent, secondary) = light_pair(crate::accent_service(), accent_bytes);
    with_inputs(|inputs| {
        if inputs.accent_bytes == accent_bytes {
            inputs.accent = accent;
            inputs.secondary = secondary;
        }
    });
}

/// Starts the worker (once) with the stored settings and the stored accent; listens for the page's colours.
pub fn start(app: &AppHandle, settings: OpenRgbSettings, accent_hex: &str) {
    if SHARED.get().is_some() {
        return;
    }
    let (accent_bytes, accent, secondary) = light_colours(accent_hex)
        .or_else(|| light_colours("#A9C3FE"))
        .unwrap_or_default();
    let shared = Arc::new(Shared {
        inputs: Mutex::new(Inputs {
            settings: settings.clone(),
            settings_rev: 1,
            playing: false,
            resumes: 0,
            accent,
            accent_bytes,
            secondary,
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
        debug: Mutex::new(Debug::new(&settings)),
    });
    if SHARED.set(Arc::clone(&shared)).is_err() {
        return;
    }
    app.listen_any("lyrics-accent-color", |event| {
        if let Some((accent_bytes, accent, secondary)) =
            serde_json::from_str::<String>(event.payload())
                .ok()
                .and_then(|hex| light_colours(&hex))
        {
            with_inputs(|inputs| {
                inputs.accent = accent;
                inputs.accent_bytes = accent_bytes;
                inputs.secondary = secondary;
            });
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

/// The visualizer emitter hands each frame's 96 band bytes (left 48, right 48), the beat events and drum hits of the
/// same frame and its voice estimate here: one slot, the newest wins. A frame that replaces one the worker has not
/// read yet keeps that frame's onsets and hits, so a beat is never lost to the mailbox; the voice is the newest.
pub fn offer_frame(
    bands: &[u8; STEREO_BANDS],
    mut beat: BeatFrame,
    mut drums: DrumFrame,
    melody: MelodyFrame,
) {
    with_inputs(|inputs| {
        if let Some(unread) = &inputs.frame {
            beat.keep_onsets_of(&unread.beat);
            drums.keep_onsets_of(&unread.drums);
        }
        inputs.frame = Some(LightFrame {
            bands: *bands,
            beat,
            drums,
            melody,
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
    /// The frame being sent, one colour per LED (the buffer is kept between frames): drawn in screen colours, then
    /// turned into LED colours by `lighting::frame_to_led` just before `UpdateLEDs` (ADR 0066 D11), so after a send
    /// it holds the LED values that were sent.
    frame: Vec<u32>,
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

/// The engine's accent-only colouring (`ColorMode::Accent`) stays in the engine, but no setting chooses it any more
/// (removed from the settings, the owner's decision; a stored `accent` reads as the palette).
fn color_mode(mode: OpenRgbColorMode) -> ColorMode {
    match mode {
        OpenRgbColorMode::Palette => ColorMode::Palette,
        OpenRgbColorMode::Rainbow => ColorMode::Rainbow,
    }
}

fn effect_kind(kind: OpenRgbEffectKind) -> EffectKind {
    match kind {
        OpenRgbEffectKind::Performance => EffectKind::Performance,
        OpenRgbEffectKind::Flow => EffectKind::Flow,
        OpenRgbEffectKind::Pulse => EffectKind::Pulse,
        OpenRgbEffectKind::Comet => EffectKind::Comet,
        OpenRgbEffectKind::Spectrum => EffectKind::Spectrum,
    }
}

/// The engine's view of the effect settings.
fn effect_config(effect: &OpenRgbEffect) -> EffectConfig {
    EffectConfig {
        kind: effect_kind(effect.kind),
        color_mode: color_mode(effect.color_mode),
        rhythm: f32::from(effect.rhythm_percent) / 100.0,
        flow_speed: f32::from(effect.flow_speed_percent) / 100.0,
    }
}

/// Whether the device read back after `SetCustomMode` is in a different mode than `before`.
fn mode_changed(before: i32, after: &Device) -> bool {
    after.active_mode != before
}

/// What [`Worker::restore`] sends for a device being released.
#[derive(Debug, PartialEq, Eq)]
struct RestorePlan<'a> {
    /// `UpdateMode` with the kept mode: only when starting switched the mode (a mode change reinitialises some
    /// drivers, so an unchanged mode is never sent again).
    mode: bool,
    /// `UpdateLEDs` with the kept colours: when the kept mode takes per-LED colours. A device with neither stays as
    /// the fade-out's last (dark) frame left it. These are the device's own LED values as read back, written back
    /// bit for bit: never through the screen-to-LED conversion of the effect frames (ADR 0061, ADR 0066 D11).
    colors: Option<&'a [u32]>,
}

fn restore_plan(engaged: &Engaged) -> RestorePlan<'_> {
    RestorePlan {
        mode: engaged.mode_switched,
        colors: (engaged.mode.has_per_led_color()
            && engaged.colors.len() == engaged.device.led_count)
            .then_some(engaged.colors.as_slice()),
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
    client: Option<Client>,
    /// The host and port `client` (or the last attempt) belongs to.
    target: Option<(String, u16)>,
    devices: Vec<Device>,
    engaged: HashMap<Key, Engaged>,
    follower: Follower,
    /// The one effect state every device's frame is sampled from.
    engine: EffectEngine,
    /// The time the engine was advanced to (`None` = it is reset and its next step is its first).
    engine_at: Option<Instant>,
    /// The newest voice estimate (a draw without a new frame keeps it, like the follower's last levels).
    melody: MelodyFrame,
    last_frame_at: Option<Instant>,
    /// The lighting's frame clock and the events waiting for its next frame.
    clock: LightClock,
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
            client: None,
            target: None,
            devices: Vec::new(),
            engaged: HashMap::new(),
            follower: Follower::default(),
            engine: EffectEngine::new(),
            engine_at: None,
            melody: MelodyFrame::default(),
            last_frame_at: None,
            clock: LightClock::default(),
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

    /// Whether the checked devices should be lit now.
    fn lit(&self) -> bool {
        self.settings.enabled && self.playing && !self.shutdown && self.target_is_current()
    }

    /// Whether `key` should be lit now.
    fn wants(&self, key: &Key) -> bool {
        self.lit() && self.settings.device_enabled(&key.0, &key.1)
    }

    fn target_is_current(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|(host, port)| *host == self.settings.host && *port == self.settings.port)
    }

    /// The lighting stopped (no device is driven any more): the next start begins a fresh effect.
    fn stop_engine(&mut self) {
        if self.engine_at.take().is_some() {
            self.engine.reset();
        }
        self.melody = MelodyFrame::default();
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
            let colours_changed =
                inputs.accent != self.accent || inputs.secondary != self.secondary;
            // While any device is driven (lit, fading in or out) the lighting's own clock draws the frames, new
            // analysis frames or not (a stalled or silent stretch keeps the frame rate; ADR 0066).
            let deadline = if !self.engaged.is_empty() {
                Some(self.clock.next_draw(Instant::now()))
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
                    let left = at.saturating_duration_since(Instant::now());
                    if left > WAIT_TIMEOUT_LATENESS {
                        shared
                            .wake
                            .wait_timeout(inputs, left - WAIT_TIMEOUT_LATENESS)
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .0
                    } else {
                        // A late wake-up would cost the frame rate: sleep the rest (inputs that arrive meanwhile
                        // wait in the mailbox, which keeps their onsets).
                        drop(inputs);
                        std::thread::sleep(left);
                        lock(&shared.inputs)
                    }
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
        if let Some(LightFrame {
            bands,
            beat,
            drums,
            melody,
            at,
        }) = frame
        {
            if self.playing {
                self.clock.offer(beat, drums);
                self.melody = melody;
                let dt = self
                    .last_frame_at
                    .map_or(0.0, |last| at.saturating_duration_since(last).as_secs_f64())
                    .min(MAX_FRAME_STEP);
                self.last_frame_at = Some(at);
                let effect = self.settings.effect;
                self.follower.step(
                    &bands,
                    dt,
                    OPENRGB_SENSITIVITY_PERCENT,
                    f64::from(effect.smoothing_percent),
                );
            }
        }
        self.engage_wanted();
        if self.clock.due(Instant::now()) {
            self.draw();
        }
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
        self.publish_debug();
    }

    /// The scalar part of [`openrgb_debug_status`] (the per-frame counters are written by [`Self::draw`]).
    fn publish_debug(&self) {
        let mut debug = lock(&self.shared.debug);
        debug.connected = self.client.is_some();
        debug.playing = self.playing;
        debug.lights_active = self.lights_active;
        debug.kind = self.settings.effect.kind;
        debug.color_mode = self.settings.effect.color_mode;
        debug.accent = self.accent;
        debug.secondary = self.secondary;
        debug.loudness = self.engine.loudness();
        debug.live_events = self.engine.live_events();
        debug.voice = self.engine.voice();
        debug.melody = self.melody;
        for device in &mut debug.devices {
            device.active = self.engaged.contains_key(&device.key);
        }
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
        self.stop_engine();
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
                            engaged.frame.resize(engaged.device.led_count, 0);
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
            let frame = vec![0; device.led_count];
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
                    frame,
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
            brightness: f32::from(effect.brightness_percent) / 100.0,
            floor: f32::from(effect.floor_percent) / 100.0,
        }
    }

    /// One frame of the lighting's clock ([`LightClock`]): advances the fades and the effect engine to now, sends one
    /// frame to each engaged device and restores the ones that finished fading out. The engine gets the beat events
    /// and drum hits of every analysis frame since the last draw; with none (a silent or stalled stretch, a fade after
    /// pause, a changed setting or colour) it moves on with the follower's last levels, the last voice and no beat.
    fn draw(&mut self) {
        let now = Instant::now();
        if self.engaged.is_empty() {
            self.clock.reset();
            self.stop_engine();
            return;
        }
        let (dt, frame) = self.clock.draw(now);

        let (beat, drums) = match &frame {
            Some(events) => (events.beat, events.drums),
            None => (BeatFrame::default(), DrumFrame::default()),
        };
        let engine_dt = self.engine_at.map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32()
        });
        self.engine_at = Some(now);
        let tuning = crate::openrgb_tuning::effect();
        let config = effect_config(&self.settings.effect);
        let palette = self.palette();
        let spectrum = Spectrum {
            bands: &self.follower.shown,
            mean: self.follower.mean,
            bass: self.follower.bass,
        };
        let voice = voice_input(&self.melody);
        self.engine.advance_with_voice(
            engine_dt, &spectrum, &beat, &drums, &voice, &config, &tuning,
        );

        let lit = self.lit();
        let mut released: Vec<Key> = Vec::new();
        let mut failed = None;
        {
            let Self {
                engaged,
                settings,
                client,
                engine,
                shared,
                ..
            } = self;
            let Some(client) = client.as_mut() else {
                return;
            };
            for (key, engaged) in engaged.iter_mut() {
                let target = if lit && settings.device_enabled(&key.0, &key.1) {
                    1.0f32
                } else {
                    0.0
                };
                engaged.fade = fade_toward(engaged.fade, target, dt);
                let reversed = settings.device_reversed(&key.0, &key.1);
                engine.render_device(
                    &engaged.device,
                    &palette,
                    &config,
                    &tuning,
                    reversed,
                    engaged.fade,
                    &mut engaged.frame,
                );
                // The one exit of every effect frame: screen colours become LED colours (ADR 0066 D11).
                lighting::frame_to_led(&mut engaged.frame);
                let began = Instant::now();
                if let Err(error) = client.update_leds(engaged.index, &engaged.frame) {
                    failed = Some(error);
                    break;
                }
                lock(&shared.debug).count_send(
                    key,
                    engaged.frame.len(),
                    reversed,
                    began,
                    began.elapsed(),
                );
                if target == 0.0 && engaged.fade <= 0.0 {
                    released.push(key.clone());
                }
            }
        }
        if let Some(error) = failed {
            return self.disconnect(Some(error));
        }
        lock(&self.shared.debug).count_frame(
            now,
            frame.as_ref().map(|events| (&events.beat, &events.drums)),
        );
        for key in released {
            if let Some(engaged) = self.engaged.remove(&key) {
                if let Err(error) = self.restore(&engaged) {
                    return self.disconnect(Some(error));
                }
            }
        }
        if self.engaged.is_empty() {
            self.clock.reset();
            self.stop_engine();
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
        if let Some(colors) = plan.colors {
            client.update_leds(engaged.index, colors)?;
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
            self.clock.last_draw = Some(Instant::now());
            while !self.engaged.is_empty() && Instant::now() < end + LIGHT_FRAME_INTERVAL {
                std::thread::sleep(LIGHT_FRAME_INTERVAL);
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
        self.stop_engine();
        self.publish_debug();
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
            palette: palette_status(state == "connected", self.accent, self.secondary),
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

/// What the lighting does right now (counters the worker keeps; reading them never waits for the worker or the
/// network): for checking the effects without seeing the lights.
#[tauri::command]
pub(crate) fn openrgb_debug_status() -> Result<OpenRgbDebugStatus, String> {
    let shared = SHARED
        .get()
        .ok_or_else(|| "OpenRGB 燈效尚未啟動。".to_owned())?;
    let status = lock(&shared.debug).status(Instant::now());
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_effect_settings_become_the_engine_config() {
        let effect = OpenRgbEffect {
            kind: OpenRgbEffectKind::Comet,
            color_mode: OpenRgbColorMode::Palette,
            rhythm_percent: 40,
            flow_speed_percent: 100,
            ..OpenRgbEffect::default()
        };
        assert_eq!(
            effect_config(&effect),
            EffectConfig {
                kind: EffectKind::Comet,
                color_mode: ColorMode::Palette,
                rhythm: 0.4,
                flow_speed: 1.0,
            }
        );
        let kinds = [
            (OpenRgbEffectKind::Performance, EffectKind::Performance),
            (OpenRgbEffectKind::Flow, EffectKind::Flow),
            (OpenRgbEffectKind::Pulse, EffectKind::Pulse),
            (OpenRgbEffectKind::Comet, EffectKind::Comet),
            (OpenRgbEffectKind::Spectrum, EffectKind::Spectrum),
        ];
        for (setting, kind) in kinds {
            assert_eq!(effect_kind(setting), kind);
        }
        assert_eq!(color_mode(OpenRgbColorMode::Palette), ColorMode::Palette);
        assert_eq!(color_mode(OpenRgbColorMode::Rainbow), ColorMode::Rainbow);
    }

    #[test]
    fn the_debug_counters_give_the_rate_the_beats_and_the_devices() {
        let mut debug = Debug::new(&OpenRgbSettings::default());
        let start = debug.started;
        let at = |ms: u64| start + Duration::from_millis(ms);
        let low = BeatFrame {
            low: player_visualizer::onset::GroupBeat {
                onset: true,
                strength: 1.0,
                energy: 0.5,
            },
            ..BeatFrame::default()
        };
        let snare = DrumFrame {
            snare: player_visualizer::onset::GroupBeat {
                onset: true,
                strength: 1.0,
                energy: 0.5,
            },
            ..DrumFrame::default()
        };
        let no_drums = DrumFrame::default();
        let key: Key = ("Strip".into(), "HID: 1".into());
        // 30 drawn frames a second for 2.5 seconds; a low onset every half second, a snare every second.
        for frame in 0..=75u64 {
            let now = at(frame * 1000 / 30);
            let drums = if frame % 30 == 0 { &snare } else { &no_drums };
            let events = (frame % 15 == 0).then_some((&low, drums));
            debug.count_frame(now, events);
            debug.count_send(&key, 20, frame >= 50, now, Duration::from_micros(250));
        }
        let status = debug.status(at(2500));
        assert!(
            (status.frames_per_second - 30.0).abs() < 0.01,
            "{}",
            status.frames_per_second
        );
        assert_eq!(
            status.beat_counts,
            OpenRgbDebugBeats {
                low: 6,
                mid: 0,
                high: 0
            }
        );
        assert_eq!(status.drum_counts, OpenRgbDebugDrums { kick: 0, snare: 3 });
        assert_eq!(status.devices.len(), 1);
        let device = &status.devices[0];
        assert_eq!((device.name.as_str(), device.leds), ("Strip", 20));
        assert!(device.reversed);
        assert_eq!(device.frames_sent, 76);
        assert_eq!(device.last_send_ms, Some(0.25));
        assert_eq!(device.since_last_send_ms, Some(0));
        // Nothing drawn for a while: the rate reads 0 and the old beats leave the ten-second window.
        let later = debug.status(at(2500 + 12_000));
        assert_eq!(later.frames_per_second, 0.0);
        assert_eq!(later.beat_counts.low, 0);
        assert_eq!(later.drum_counts.snare, 0);
        assert_eq!(later.devices[0].frames_sent, 76);
        let json = serde_json::to_value(&status).unwrap();
        for key in [
            "connected",
            "playing",
            "lightsActive",
            "effectKind",
            "colorMode",
            "devices",
            "framesPerSecond",
            "beatCounts",
            "loudness",
            "liveEvents",
            "drumCounts",
            "voice",
            "palette",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }
        assert_eq!(json["effectKind"], "performance");
        for key in [
            "level",
            "position",
            "confidence",
            "pitchHz",
            "rawLevel",
            "rawPosition",
        ] {
            assert!(json["voice"].get(key).is_some(), "voice.{key}");
        }
        assert!(json["drumCounts"].get("kick").is_some());
        assert!(json["drumCounts"].get("snare").is_some());
        assert_eq!(json["palette"]["primary"], "#000000");
        assert!(json["devices"][0].get("framesSent").is_some());
        assert!(json["devices"][0].get("lastSendMs").is_some());
        assert_eq!(hex(Rgb::from_bytes(0xA9, 0xC3, 0xFE)), "#A9C3FE");
    }

    fn onset() -> player_visualizer::onset::GroupBeat {
        player_visualizer::onset::GroupBeat {
            onset: true,
            strength: 0.8,
            energy: 0.5,
        }
    }

    /// The worker's wake-ups as a timeline: an analysis frame about every 1/60 s (with some jitter) for `seconds`,
    /// `frame` deciding which ones arrive and with which events, and the clock's own deadline (a precise sleep,
    /// slightly late). Returns the drawn frames: their time and their events.
    fn run_clock(
        seconds: f64,
        mut frame: impl FnMut(u64) -> Option<(BeatFrame, DrumFrame)>,
    ) -> Vec<(Duration, Option<FrameEvents>)> {
        let start = Instant::now();
        let end = Duration::from_secs_f64(seconds);
        let mut clock = LightClock::default();
        let mut drawn = Vec::new();
        let mut index = 0u64;
        let frame_time =
            |index: u64| Duration::from_micros(index * 1_000_000 / 60 + (index * 7 % 5) * 300);
        loop {
            let next_frame = frame_time(index);
            let deadline = clock.next_draw(start).saturating_duration_since(start)
                + Duration::from_micros(300);
            let now = next_frame.min(deadline);
            if now > end && clock.pending.is_none() {
                return drawn;
            }
            // The frames stop at `end`; the clock still draws what they left waiting.
            let next_frame = if next_frame > end {
                Duration::MAX
            } else {
                next_frame
            };
            let now = next_frame.min(deadline);
            if now == next_frame {
                if let Some((beat, drums)) = frame(index) {
                    clock.offer(beat, drums);
                }
                index += 1;
            }
            if clock.due(start + now) {
                let (_, events) = clock.draw(start + now);
                drawn.push((now, events));
            }
        }
    }

    fn hits(beat: &BeatFrame, drums: &DrumFrame) -> [player_visualizer::onset::GroupBeat; COUNTED] {
        let [low, mid, high] = beat.groups();
        [low, mid, high, drums.kick, drums.snare]
    }

    #[test]
    fn the_lights_draw_30_frames_a_second_and_keep_every_onset_in_between() {
        let none = player_visualizer::onset::GroupBeat::default();
        let mut offered = [0u32; COUNTED];
        let drawn = run_clock(3.0, |index| {
            // Onsets per group no closer than the detector's refractory time (`DEFAULT_REFRACTORY_SECONDS`).
            let pick = |hit: bool| if hit { onset() } else { none };
            let beat = BeatFrame {
                low: pick(index % 6 == 0),
                mid: pick(index % 7 == 3),
                high: pick(index % 5 == 1),
            };
            let drums = DrumFrame {
                kick: beat.low,
                snare: pick(index % 9 == 4),
            };
            for (count, hit) in offered.iter_mut().zip(hits(&beat, &drums)) {
                *count += u32::from(hit.onset);
            }
            Some((beat, drums))
        });
        for pair in drawn.windows(2) {
            assert!(
                pair[1].0 - pair[0].0 >= LIGHT_FRAME_INTERVAL,
                "{:?}",
                pair[1].0
            );
        }
        let span = (drawn.last().unwrap().0 - drawn[0].0).as_secs_f64();
        let rate = (drawn.len() - 1) as f64 / span;
        assert!((29.0..=30.0).contains(&rate), "{rate}");
        let mut shown = [0u32; COUNTED];
        for events in drawn.iter().filter_map(|(_, events)| events.as_ref()) {
            for (count, hit) in shown.iter_mut().zip(hits(&events.beat, &events.drums)) {
                *count += u32::from(hit.onset);
            }
        }
        assert!(offered.iter().all(|&count| count > 0), "{offered:?}");
        assert_eq!(shown, offered);
    }

    #[test]
    fn a_stretch_without_analysis_frames_keeps_30_frames_a_second_and_the_flow_moving() {
        // Two seconds of frames, then five without any (a silent or stalled stretch while playing).
        let drawn = run_clock(7.0, |index| {
            (index < 120).then(|| (BeatFrame::default(), DrumFrame::default()))
        });
        let quiet: Vec<Duration> = drawn
            .iter()
            .map(|(at, _)| *at)
            .filter(|at| *at > Duration::from_secs(2))
            .collect();
        assert!((148..=150).contains(&quiet.len()), "{}", quiet.len());
        for pair in quiet.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(gap >= LIGHT_FRAME_INTERVAL, "{gap:?}");
            assert!(
                gap < LIGHT_FRAME_INTERVAL + Duration::from_millis(1),
                "{gap:?}"
            );
        }
        // The engine moves on at every drawn frame with the last (silent) levels: the phases keep growing at the
        // quiet speed, and as far as stepping at the analysis rate would move them (only sampled less often).
        let bands = [0.0f32; player_visualizer::BANDS];
        let spectrum = Spectrum {
            bands: &bands,
            mean: 0.0,
            bass: 0.0,
        };
        let voice = VoiceInput {
            level: 0.0,
            position: 0.5,
            confidence: 0.0,
        };
        let config = EffectConfig::default();
        let tuning = player_openrgb::effects::EffectTuning::default();
        let step = |engine: &mut EffectEngine, dt: f32| {
            let (beat, drums) = (BeatFrame::default(), DrumFrame::default());
            engine.advance_with_voice(dt, &spectrum, &beat, &drums, &voice, &config, &tuning);
        };
        let mut engine = EffectEngine::new();
        step(&mut engine, 0.0);
        let mut last = engine.phases();
        for pair in quiet.windows(2) {
            step(&mut engine, (pair[1] - pair[0]).as_secs_f32());
            let phases = engine.phases();
            assert!(
                phases.0 > last.0 && phases.1 > last.1,
                "{phases:?} after {last:?}"
            );
            last = phases;
        }
        let mut sparse = EffectEngine::new();
        let mut dense = EffectEngine::new();
        step(&mut sparse, 0.0);
        step(&mut dense, 0.0);
        for _ in 0..30 {
            step(&mut sparse, 1.0 / 30.0);
        }
        for _ in 0..60 {
            step(&mut dense, 1.0 / 60.0);
        }
        let (a, b) = (sparse.phases(), dense.phases());
        assert!(a.0 > 0.0 && a.1 > 0.0, "{a:?}");
        assert!(
            (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4,
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn a_fade_at_30_frames_a_second_ends_within_the_fade_time() {
        let dt = LIGHT_FRAME_INTERVAL.as_secs_f32();
        for (from, to) in [(1.0, 0.0), (0.0, 1.0)] {
            let mut fade = from;
            let mut frames = 0u32;
            while fade != to {
                fade = fade_toward(fade, to, dt);
                frames += 1;
                assert!(frames < 100);
            }
            assert!(
                LIGHT_FRAME_INTERVAL * frames <= FADE + Duration::from_micros(1),
                "{frames}"
            );
        }
        // A late frame moves it further, never past the target.
        assert_eq!(fade_toward(0.9, 1.0, 0.2), 1.0);
        assert!((fade_toward(0.5, 0.0, 0.1) - 0.3).abs() < 1e-6);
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
            frame: Vec::new(),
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
                colors: None
            }
        );
        assert_eq!(
            restore_plan(&engaged(0, false)),
            RestorePlan {
                mode: false,
                colors: None
            }
        );
        assert_eq!(
            restore_plan(&engaged(MODE_FLAG_HAS_PER_LED_COLOR, false)),
            RestorePlan {
                mode: false,
                colors: Some(&[1, 2][..])
            }
        );
    }

    #[test]
    fn restore_writes_the_devices_own_colours_back_unconverted() {
        use player_openrgb::protocol::MODE_FLAG_HAS_PER_LED_COLOR;
        let mut engaged = engaged(MODE_FLAG_HAS_PER_LED_COLOR, false);
        // A colour the screen-to-LED conversion changes: the restore must not.
        let own = Rgb::from_bytes(0x80, 0x5D, 0x75).packed();
        assert_ne!(lighting::screen_to_led_packed(own), own);
        engaged.colors = vec![own, 0x00FF_FFFF];
        engaged.frame = vec![own, own];
        lighting::frame_to_led(&mut engaged.frame);
        assert_eq!(restore_plan(&engaged).colors, Some(&[own, 0x00FF_FFFF][..]));
    }

    #[test]
    fn the_status_serializes_camel_case() {
        let status = OpenRgbStatus::initial(&OpenRgbSettings::default());
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["state"], "disabled");
        assert_eq!(json["port"], 6742);
        assert!(json.get("lightsActive").is_some());
        assert!(json.get("protocolVersion").is_some());
        assert!(json["palette"].is_null(), "no colours before connecting");
    }

    fn test_png(parts: &[([u8; 4], f64)]) -> Vec<u8> {
        let side = player_accent::SAMPLE_SIZE;
        let total = (side * side) as usize;
        let mut pixels = Vec::with_capacity(total * 4);
        for (colour, share) in parts {
            for _ in 0..(total as f64 * share).round() as usize {
                pixels.extend_from_slice(colour);
            }
        }
        pixels.resize(total * 4, 255);
        let buffer = image::RgbaImage::from_raw(side, side, pixels).unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        buffer.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn the_lights_use_the_picked_images_own_colours_and_a_fixed_accent_with_its_complement() {
        let service = player_accent::AccentService::new();
        // A fixed (or fallback) accent: the accent itself and its complement, not raised.
        let fixed = [0x20, 0x18, 0x40];
        let (key, primary, secondary) = light_colours_with(&service, "#201840").unwrap();
        assert_eq!(key, fixed);
        assert_eq!(primary, rgb_of(fixed));
        assert_eq!(secondary, rgb_of(player_accent::complement_accent(fixed)));
        assert_eq!(light_colours_with(&service, "not a colour"), None);
        // An image's pick: the interface accent stays the accent rule's colour, the lights get the image's colours.
        service.stash(
            "cover",
            "t",
            test_png(&[([255, 0, 0, 255], 0.6), ([0, 0, 120, 255], 0.3)]),
        );
        let accent = service.accent("cover", "t").unwrap();
        assert_eq!(accent, "#FF8A78");
        let (key, primary, secondary) = light_colours_with(&service, &accent).unwrap();
        assert_eq!(key, [0xFF, 0x8A, 0x78]);
        assert_eq!(primary, Rgb::from_bytes(255, 0, 0));
        // The dark blue (HSV value 120/255) is raised to the minimum value, keeping its hue and saturation.
        assert_eq!(secondary, Rgb::from_bytes(0, 0, 128));
        // The status shows the lights' two colours.
        let palette = palette_status(true, primary, secondary).unwrap();
        assert_eq!(palette.primary, "#FF0000");
        assert_eq!(palette.secondary, "#000080");
    }

    #[test]
    fn the_status_carries_the_colours_only_while_connected() {
        let accent = Rgb::from_bytes(0xA9, 0xC3, 0xFE);
        let secondary = Rgb::from_bytes(0x12, 0x34, 0x56);
        assert_eq!(palette_status(false, accent, secondary), None);
        let palette = palette_status(true, accent, secondary).unwrap();
        assert_eq!(
            serde_json::to_value(&palette).unwrap(),
            serde_json::json!({ "primary": "#A9C3FE", "secondary": "#123456" })
        );
        // A changed colour makes a different status, so `store_status` sends it (an unchanged one is not sent again).
        let mut status = OpenRgbStatus::initial(&OpenRgbSettings::default());
        status.palette = Some(palette.clone());
        let mut changed = status.clone();
        changed.palette = palette_status(true, secondary, accent);
        assert_ne!(status, changed);
        let mut same = status.clone();
        same.palette = Some(palette);
        assert_eq!(status, same);
        assert_eq!(
            serde_json::to_value(&changed).unwrap()["palette"]["primary"],
            "#123456"
        );
    }
}
