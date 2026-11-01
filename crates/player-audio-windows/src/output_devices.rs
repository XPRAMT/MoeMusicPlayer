//! Output devices (ADR 0020, phase 0): the list of available render endpoints, the per-device settings (volume, delay,
//! channel mapping) and the pure channel-mixing rules. Several devices can play the same track at once; the first
//! enabled device is the primary (it keeps the existing playback path), the others are mirrors (`mirror.rs`).

/// Longest delay a device can be given (the user aligns Bluetooth earbuds, a few hundred milliseconds at most).
pub const MAX_DELAY_MS: u32 = 2000;

/// One available output endpoint as the settings page lists it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputDeviceInfo {
    /// Stable endpoint id (CPAL's `wasapi:{…}`), what the settings store.
    pub id: String,
    pub name: String,
    /// The Windows default render endpoint right now.
    pub is_default: bool,
    /// Channels of the endpoint's shared-mode mix format.
    pub channels: u16,
    pub sample_rate: u32,
}

/// What a chosen device is doing right now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceState {
    Playing,
    /// Being opened (or reopened after it dropped out).
    Opening,
    /// Could not be opened or stopped responding; [`OutputDeviceStatus::retry`] says when it is opened again.
    Lost,
}

/// Whether a failed output change (a device that could not be opened, a stream that was lost) is tried again by
/// itself. The timing is the shared retry rule's (`player_output_rules`): no timer, one try per trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputRetryState {
    /// The reason may go away (device unplugged, in use, not ready): the next device notification, resume, new track
    /// or setting change tries again.
    Waiting,
    /// Three tries caused by device notifications failed in a row: only a resume, a new track or a setting change
    /// tries again.
    Exhausted,
    /// Fails the same way until something changes: only a new track or a setting change tries again.
    Permanent,
}

impl OutputRetryState {
    /// The wire name (camelCase, like the neighbouring status fields).
    pub fn as_str(self) -> &'static str {
        match self {
            OutputRetryState::Waiting => "waiting",
            OutputRetryState::Exhausted => "exhausted",
            OutputRetryState::Permanent => "permanent",
        }
    }
}

/// The shared-mode open failure for a chosen device that is not plugged in (also what [`classify_shared_open_failure`]
/// recognises).
pub(crate) const DEVICE_NOT_FOUND_TEXT: &str = "找不到這個裝置";

/// Whether a shared-mode open that failed with `reason` may succeed later without a change on our side:
///
/// | reason                                         | class     | why                                          |
/// |------------------------------------------------|-----------|----------------------------------------------|
/// | device not found / no default device           | transient | it may be plugged in                         |
/// | open timeout, device in use, invalidated       | transient | the driver or the other program may let go   |
/// | stream configuration not supported             | permanent | the same device refuses the same format      |
/// | anything else                                  | transient | unknown: the automatic tries are capped      |
pub(crate) fn classify_shared_open_failure(reason: &str) -> player_output_rules::FailureClass {
    use player_output_rules::FailureClass;
    let lower = reason.to_lowercase();
    if lower.contains("not supported by the device") || lower.contains("unsupported format") {
        return FailureClass::Permanent;
    }
    FailureClass::Transient
}

/// One failed output change and the shared retry rule deciding when to try it again. The caller feeds it the time,
/// the device-notification generation and the user triggers; it never runs a timer of its own.
#[derive(Clone, Debug)]
pub(crate) struct OutputRetry {
    tracker: player_output_rules::RetryTracker,
    /// The device-notification generation last looked at.
    seen_generation: u64,
    failure: player_output_rules::FailureClass,
    reason: Option<String>,
}

impl OutputRetry {
    pub(crate) fn new(generation: u64) -> Self {
        Self {
            tracker: player_output_rules::RetryTracker::new(),
            seen_generation: generation,
            failure: player_output_rules::FailureClass::None,
            reason: None,
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.failure != player_output_rules::FailureClass::None
    }

    pub(crate) fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// The change failed outside a try the rule allowed (the change itself): remember why and wait for a trigger.
    pub(crate) fn record_failure(
        &mut self,
        reason: String,
        class: player_output_rules::FailureClass,
    ) {
        self.failure = class;
        self.reason = Some(reason);
    }

    /// The change is in place: nothing to retry, and the rule starts over for the next failure.
    pub(crate) fn clear(&mut self) {
        self.tracker = player_output_rules::RetryTracker::new();
        self.failure = player_output_rules::FailureClass::None;
        self.reason = None;
    }

    /// Device notifications seen so far no longer count as triggers (the change was just made).
    pub(crate) fn sync_generation(&mut self, generation: u64) {
        self.seen_generation = generation;
    }

    /// A trigger of the rule (resume, new track, setting change, ...). Ignored while nothing failed.
    pub(crate) fn trigger(
        &mut self,
        trigger: player_output_rules::Trigger,
        now_ms: u64,
        target_present: Option<bool>,
    ) {
        if self.failed() {
            self.tracker
                .on_trigger(trigger, now_ms, self.failure, target_present, false);
        }
    }

    /// Called from the existing status check: a new device-notification generation is the `devicesChanged` trigger,
    /// with whether the target is there now (`probe` is only asked then, never on every check).
    pub(crate) fn observe_devices(
        &mut self,
        generation: u64,
        now_ms: u64,
        probe: impl FnOnce() -> Option<bool>,
    ) {
        if generation == self.seen_generation {
            return;
        }
        self.seen_generation = generation;
        if self.failed() {
            let present = probe();
            self.trigger(
                player_output_rules::Trigger::DevicesChanged,
                now_ms,
                present,
            );
        }
    }

    /// Whether the rule allows a try now.
    pub(crate) fn due(&self, now_ms: u64) -> bool {
        self.failed() && self.tracker.poll(now_ms) == player_output_rules::Action::RetryNow
    }

    /// The try that [`due`](Self::due) allowed has finished.
    pub(crate) fn attempted(
        &mut self,
        now_ms: u64,
        outcome: Result<(), (String, player_output_rules::FailureClass)>,
    ) {
        match outcome {
            Ok(()) => {
                self.tracker.on_attempt(true, now_ms);
                self.clear();
            }
            Err((reason, class)) => {
                self.tracker.on_attempt(false, now_ms);
                self.record_failure(reason, class);
            }
        }
    }

    /// What the settings page is told (`None` while nothing failed).
    pub(crate) fn state(&self) -> Option<OutputRetryState> {
        use player_output_rules::FailureClass;
        match self.failure {
            FailureClass::None => None,
            FailureClass::Permanent => Some(OutputRetryState::Permanent),
            FailureClass::Transient
                if self.tracker.auto_failures_in_row()
                    >= player_output_rules::MAX_AUTO_FAILURES =>
            {
                Some(OutputRetryState::Exhausted)
            }
            FailureClass::Transient => Some(OutputRetryState::Waiting),
        }
    }
}

/// The settings page's view of one chosen device (`id: None` is the system default).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputDeviceStatus {
    pub id: Option<String>,
    pub state: DeviceState,
    /// Why the device is not playing, or a note about it.
    pub message: Option<String>,
    /// The rate and channel count the device's stream runs at.
    pub device_rate: Option<u32>,
    pub channels: Option<u16>,
    /// A mirror device whose rate differs from the track's (the rate is converted for it).
    pub converted: bool,
    /// Set while the device could not be opened (a lost mirror, or the chosen main device while another one plays):
    /// when it is tried again.
    pub retry: Option<OutputRetryState>,
}

/// Where one output channel of a device takes its sound from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelRoute {
    /// The source channel (0 = first channel of the track), or `None` for silence.
    pub source: Option<u8>,
    /// Gain of that channel, 0 to 100 percent.
    pub gain_percent: u8,
}

/// One device's settings. A device that is not in the list plays nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputDeviceSetting {
    /// `None` is "the system default": it follows whichever endpoint Windows has as default.
    pub id: Option<String>,
    pub enabled: bool,
    pub delay_ms: u32,
    /// `None` is automatic (a sensible downmix or upmix); otherwise one route per output channel of the device.
    pub channel_map: Option<Vec<ChannelRoute>>,
}

impl Default for OutputDeviceSetting {
    fn default() -> Self {
        Self {
            id: None,
            enabled: true,
            delay_ms: 0,
            channel_map: None,
        }
    }
}

impl OutputDeviceSetting {
    pub fn normalized(mut self) -> Self {
        self.delay_ms = self.delay_ms.min(MAX_DELAY_MS);
        if let Some(routes) = self.channel_map.as_mut() {
            routes.truncate(32);
            for route in routes.iter_mut() {
                route.gain_percent = route.gain_percent.min(100);
            }
        }
        self
    }
}

/// The devices that play, in order: the first is the primary. Disabled entries are dropped, and so is the system
/// default when a specific device is enabled. With no entry at all the
/// system default plays, as before this feature existed.
pub fn active_devices(settings: &[OutputDeviceSetting]) -> Vec<OutputDeviceSetting> {
    let mut active: Vec<OutputDeviceSetting> = Vec::new();
    for setting in settings.iter().filter(|setting| setting.enabled) {
        if !active.iter().any(|existing| existing.id == setting.id) {
            active.push(setting.clone().normalized());
        }
    }
    // A chosen device replaces the system default: with both, the same endpoint would play the music twice.
    if active.iter().any(|setting| setting.id.is_some()) {
        active.retain(|setting| setting.id.is_some());
    }
    if active.is_empty() {
        active.push(OutputDeviceSetting::default());
    }
    active
}

/// Names of the channels of a standard layout with `count` channels (what a shared-mode mix format uses).
pub fn channel_labels(count: usize) -> Vec<&'static str> {
    match count {
        0 => Vec::new(),
        1 => vec!["C"],
        2 => vec!["FL", "FR"],
        3 => vec!["FL", "FR", "C"],
        4 => vec!["FL", "FR", "BL", "BR"],
        5 => vec!["FL", "FR", "C", "BL", "BR"],
        6 => vec!["FL", "FR", "C", "LFE", "BL", "BR"],
        7 => vec!["FL", "FR", "C", "LFE", "BC", "SL", "SR"],
        8 => vec!["FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"],
        _ => (0..count).map(|_| "").collect(),
    }
}

/// For every output channel, the `(source channel, gain)` terms that are summed into it.
pub type MixTerms = Vec<Vec<(usize, f32)>>;

const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The automatic mapping from `source` channels to a device with `device` channels.
pub fn auto_terms(source: usize, device: usize) -> MixTerms {
    if device == 0 {
        return Vec::new();
    }
    if source == 0 {
        return vec![Vec::new(); device];
    }
    let mut terms: MixTerms = vec![Vec::new(); device];
    match (source, device) {
        (s, d) if s == d => {
            for (channel, slot) in terms.iter_mut().enumerate() {
                slot.push((channel, 1.0));
            }
        }
        // Mono goes to the two front channels (a mono track on 5.1 is not sent to the subwoofer).
        (1, d) => {
            terms[0].push((0, 1.0));
            if d >= 2 {
                terms[1].push((0, 1.0));
            }
        }
        // Anything to a mono device: the front pair summed at equal power.
        (s, 1) => {
            terms[0].push((0, SQRT_HALF));
            terms[0].push((1.min(s - 1), SQRT_HALF));
        }
        // 5.1 and 7.1 to stereo: the usual ITU downmix, the low-frequency channel left out.
        (6, 2) | (8, 2) => {
            terms[0] = vec![(0, 1.0), (2, SQRT_HALF), (4, SQRT_HALF)];
            terms[1] = vec![(1, 1.0), (2, SQRT_HALF), (5, SQRT_HALF)];
            if source == 8 {
                terms[0].push((6, SQRT_HALF));
                terms[1].push((7, SQRT_HALF));
            }
        }
        // Everything else: channel for channel as far as both go.
        (s, d) => {
            for (channel, term) in terms.iter_mut().enumerate().take(s.min(d)) {
                term.push((channel, 1.0));
            }
        }
    }
    terms
}

/// The terms of a custom channel map: one route per output channel; a missing or out-of-range route is silent.
pub fn route_terms(routes: &[ChannelRoute], source: usize, device: usize) -> MixTerms {
    (0..device)
        .map(|channel| match routes.get(channel) {
            Some(ChannelRoute {
                source: Some(index),
                gain_percent,
            }) if usize::from(*index) < source && *gain_percent > 0 => {
                vec![(usize::from(*index), f32::from(*gain_percent) / 100.0)]
            }
            _ => Vec::new(),
        })
        .collect()
}

/// Mixes one source frame into one device frame.
#[derive(Clone, Debug)]
pub struct ChannelMixer {
    terms: MixTerms,
    source_channels: usize,
}

impl ChannelMixer {
    pub fn new(map: Option<&[ChannelRoute]>, source: usize, device: usize) -> Self {
        let terms = match map {
            Some(routes) => route_terms(routes, source, device),
            None => auto_terms(source, device),
        };
        Self {
            terms,
            source_channels: source,
        }
    }

    pub fn device_channels(&self) -> usize {
        self.terms.len()
    }

    pub fn source_channels(&self) -> usize {
        self.source_channels
    }

    /// True when every output channel is the same source channel at full gain (nothing to mix).
    pub fn is_identity(&self) -> bool {
        self.terms.len() == self.source_channels
            && self.terms.iter().enumerate().all(|(channel, slot)| {
                slot.len() == 1 && slot[0].0 == channel && (slot[0].1 - 1.0).abs() < f32::EPSILON
            })
    }

    pub fn mix(&self, source: &[f32], out: &mut [f32]) {
        for (slot, terms) in out.iter_mut().zip(&self.terms) {
            *slot = terms
                .iter()
                .map(|&(channel, gain)| source.get(channel).copied().unwrap_or(0.0) * gain)
                .sum();
        }
    }
}

/// Every active render endpoint (Windows enumerates only the ones that are plugged in and enabled).
#[cfg(windows)]
pub fn list_output_devices() -> Vec<OutputDeviceInfo> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};

    let host = rodio::cpal::default_host();
    let default_id = host
        .default_output_device()
        .and_then(|device| device.id().ok())
        .map(|id| id.to_string());
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut list: Vec<OutputDeviceInfo> = devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device
                .description()
                // The name Windows shows in its sound settings ("耳機 (WF-1000XM6)"); CPAL keeps it as the first
                // extended line when it differs from the short device description ("耳機").
                .map(|description| {
                    description
                        .extended()
                        .first()
                        .cloned()
                        .unwrap_or_else(|| description.name().to_owned())
                })
                .unwrap_or_else(|_| id.clone());
            let config = device.default_output_config().ok();
            Some(OutputDeviceInfo {
                is_default: default_id.as_deref() == Some(id.as_str()),
                channels: config.as_ref().map_or(2, |config| config.channels()),
                sample_rate: config.as_ref().map_or(0, |config| config.sample_rate()),
                id,
                name,
            })
        })
        .collect();
    list.sort_by(|left, right| {
        right
            .is_default
            .cmp(&left.is_default)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    list
}

/// The CPAL device with this id, if it is plugged in.
#[cfg(windows)]
pub(crate) fn find_output_device(id: &str) -> Option<rodio::cpal::Device> {
    use rodio::cpal::traits::HostTrait;
    use std::str::FromStr;

    let device_id = rodio::cpal::DeviceId::from_str(id).ok()?;
    rodio::cpal::default_host().device_by_id(&device_id)
}

/// The rates the settings page asks every device about (ADR 0020 "Supported rates").
pub const PROBED_RATES: [u32; 8] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

/// The rates a device can be opened at by this player: the shared-mode mix rate (what shared mode always plays at)
/// and every probed rate exclusive mode accepts at the device's channel count in any of its containers. Sorted, without
/// duplicates; only the mix rate when the device accepts none of them (or could not be asked).
#[cfg(windows)]
pub(crate) fn supported_rates(
    probe: &mut impl crate::exclusive::format::FormatProbe,
    channels: u16,
    mix_rate: u32,
) -> Vec<u32> {
    use crate::exclusive::format::{Container, StreamFormat};
    let mut rates: Vec<u32> = PROBED_RATES
        .iter()
        .copied()
        .filter(|&rate| {
            Container::PREFERENCE.iter().any(|&container| {
                probe.supports(&StreamFormat {
                    rate,
                    channels: channels.max(1),
                    container,
                })
            })
        })
        .collect();
    if mix_rate > 0 {
        rates.push(mix_rate);
    }
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// Probed rates per device, kept until a device notification (`device_notify`) or until the device's mix format
/// changes, so the settings page's device-list polls never ask the hardware again.
#[cfg(windows)]
#[derive(Debug, Default)]
pub(crate) struct RateCache {
    generation: u64,
    by_id: std::collections::HashMap<String, (u32, u16, Vec<u32>)>,
}

#[cfg(windows)]
impl RateCache {
    /// The cached rates of `id`, when they were probed in this device generation with the same mix format.
    pub(crate) fn get(
        &mut self,
        id: &str,
        generation: u64,
        mix_rate: u32,
        channels: u16,
    ) -> Option<Vec<u32>> {
        if generation != self.generation {
            self.by_id.clear();
            self.generation = generation;
            return None;
        }
        self.by_id
            .get(id)
            .filter(|(rate, count, _)| *rate == mix_rate && *count == channels)
            .map(|(_, _, rates)| rates.clone())
    }

    pub(crate) fn insert(
        &mut self,
        id: &str,
        generation: u64,
        mix_rate: u32,
        channels: u16,
        rates: Vec<u32>,
    ) {
        if generation != self.generation {
            self.by_id.clear();
            self.generation = generation;
        }
        self.by_id
            .insert(id.to_owned(), (mix_rate, channels, rates));
    }
}

/// The rates a listed device can be opened at (see `supported_rates`), from the cache or probed now. Asks the hardware,
/// so only the settings page's device-list command calls it, on a blocking worker, never the audio thread.
#[cfg(windows)]
pub fn device_supported_rates(device: &OutputDeviceInfo) -> Vec<u32> {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<RateCache>> = Mutex::new(None);

    let generation = crate::device_notify::device_change_generation();
    let lock = || {
        CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(rates) = lock().get_or_insert_with(RateCache::default).get(
        &device.id,
        generation,
        device.sample_rate,
        device.channels,
    ) {
        return rates;
    }
    // Probe without holding the lock (a slow driver must not block another device's lookup).
    let rates = match crate::exclusive::endpoint::WasapiEndpoint::new(Some(&device.id)) {
        Ok(mut endpoint) => supported_rates(&mut endpoint, device.channels, device.sample_rate),
        Err(_) => supported_rates(&mut NoProbe, device.channels, device.sample_rate),
    };
    lock().get_or_insert_with(RateCache::default).insert(
        &device.id,
        generation,
        device.sample_rate,
        device.channels,
        rates.clone(),
    );
    rates
}

/// A device that could not be asked: only its mix rate is known.
#[cfg(windows)]
struct NoProbe;

#[cfg(windows)]
impl crate::exclusive::format::FormatProbe for NoProbe {
    fn supports(&mut self, _format: &crate::exclusive::format::StreamFormat) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    struct ListedRates(Vec<u32>);

    #[cfg(windows)]
    impl crate::exclusive::format::FormatProbe for ListedRates {
        fn supports(&mut self, format: &crate::exclusive::format::StreamFormat) -> bool {
            format.channels == 2
                && format.container == crate::exclusive::format::Container::Int16
                && self.0.contains(&format.rate)
        }
    }

    #[cfg(windows)]
    #[test]
    fn supported_rates_are_the_accepted_probed_rates_and_the_mix_rate_sorted() {
        let mut probe = ListedRates(vec![96_000, 44_100, 192_000, 22_050]);
        assert_eq!(
            supported_rates(&mut probe, 2, 48_000),
            vec![44_100, 48_000, 96_000, 192_000]
        );
        // Accepting the mix rate does not list it twice.
        let mut probe = ListedRates(vec![48_000]);
        assert_eq!(supported_rates(&mut probe, 2, 48_000), vec![48_000]);
    }

    #[cfg(windows)]
    #[test]
    fn a_device_that_accepts_nothing_falls_back_to_its_mix_rate() {
        let mut probe = ListedRates(Vec::new());
        assert_eq!(supported_rates(&mut probe, 2, 44_100), vec![44_100]);
        assert!(supported_rates(&mut probe, 2, 0).is_empty());
        // Wrong channel count: nothing accepted.
        let mut probe = ListedRates(vec![96_000]);
        assert_eq!(supported_rates(&mut probe, 6, 48_000), vec![48_000]);
    }

    #[cfg(windows)]
    #[test]
    fn the_rate_cache_keeps_a_device_until_the_generation_or_its_mix_format_changes() {
        let mut cache = RateCache::default();
        assert_eq!(cache.get("a", 0, 48_000, 2), None);
        cache.insert("a", 0, 48_000, 2, vec![44_100, 48_000]);
        assert_eq!(cache.get("a", 0, 48_000, 2), Some(vec![44_100, 48_000]));
        assert_eq!(cache.get("b", 0, 48_000, 2), None);
        // The user changed the default format in Windows' sound settings.
        assert_eq!(cache.get("a", 0, 96_000, 2), None);
        assert_eq!(cache.get("a", 0, 48_000, 8), None);
        // A device notification drops everything.
        assert_eq!(cache.get("a", 1, 48_000, 2), None);
        cache.insert("a", 1, 48_000, 2, vec![48_000]);
        assert_eq!(cache.get("a", 1, 48_000, 2), Some(vec![48_000]));
        cache.insert("b", 2, 48_000, 2, vec![48_000]);
        assert_eq!(cache.get("a", 2, 48_000, 2), None);
    }

    fn route(source: Option<u8>, gain: u8) -> ChannelRoute {
        ChannelRoute {
            source,
            gain_percent: gain,
        }
    }

    #[test]
    fn a_chosen_device_replaces_the_system_default() {
        let default = OutputDeviceSetting::default();
        let chosen = OutputDeviceSetting {
            id: Some("a".into()),
            ..OutputDeviceSetting::default()
        };
        let active = active_devices(&[default, chosen.clone()]);
        assert_eq!(active, vec![chosen]);
    }

    #[test]
    fn no_entry_means_the_system_default_and_duplicates_and_disabled_entries_drop_out() {
        assert_eq!(active_devices(&[]), vec![OutputDeviceSetting::default()]);
        let disabled = OutputDeviceSetting {
            id: Some("a".into()),
            enabled: false,
            ..OutputDeviceSetting::default()
        };
        assert_eq!(
            active_devices(std::slice::from_ref(&disabled)),
            vec![OutputDeviceSetting::default()]
        );
        let one = OutputDeviceSetting {
            id: Some("a".into()),
            ..OutputDeviceSetting::default()
        };
        let two = OutputDeviceSetting {
            id: Some("b".into()),
            delay_ms: 120,
            ..OutputDeviceSetting::default()
        };
        let active = active_devices(&[one.clone(), disabled, two.clone(), one.clone()]);
        assert_eq!(
            active,
            vec![one, two],
            "order kept, the first is the primary, duplicates dropped"
        );
    }

    #[test]
    fn settings_are_clamped() {
        let setting = OutputDeviceSetting {
            delay_ms: 99_999,
            channel_map: Some(vec![route(Some(0), 200)]),
            ..OutputDeviceSetting::default()
        }
        .normalized();
        assert_eq!(setting.delay_ms, MAX_DELAY_MS);
        assert_eq!(setting.channel_map.unwrap()[0].gain_percent, 100);
    }

    #[test]
    fn standard_layouts_have_their_channel_names() {
        assert_eq!(channel_labels(2), ["FL", "FR"]);
        assert_eq!(channel_labels(6), ["FL", "FR", "C", "LFE", "BL", "BR"]);
        assert_eq!(channel_labels(8).len(), 8);
    }

    #[test]
    fn automatic_mapping_follows_the_usual_rules() {
        let mix = |source: usize, device: usize, frame: &[f32]| {
            let mixer = ChannelMixer::new(None, source, device);
            let mut out = vec![9.0; device];
            mixer.mix(frame, &mut out);
            out
        };
        assert_eq!(mix(2, 2, &[0.5, -0.5]), [0.5, -0.5]);
        assert_eq!(mix(1, 2, &[0.25]), [0.25, 0.25]);
        assert_eq!(mix(1, 4, &[0.25]), [0.25, 0.25, 0.0, 0.0]);
        let mono = mix(2, 1, &[0.5, 0.5]);
        assert!(
            (mono[0] - 2.0 * 0.5 * SQRT_HALF).abs() < 1e-6,
            "equal-power sum of the front pair"
        );
        assert_eq!(mix(2, 6, &[0.5, -0.5]), [0.5, -0.5, 0.0, 0.0, 0.0, 0.0]);
        // 5.1 on stereo: centre and rear channels fold in, the LFE does not.
        let stereo = mix(6, 2, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(stereo, [1.0, 0.0], "LFE alone is dropped");
        let stereo = mix(6, 2, &[0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        assert!((stereo[0] - SQRT_HALF).abs() < 1e-6 && (stereo[1] - SQRT_HALF).abs() < 1e-6);
        assert!(ChannelMixer::new(None, 2, 2).is_identity());
        assert!(!ChannelMixer::new(None, 1, 2).is_identity());
    }

    #[test]
    fn a_custom_map_picks_one_source_channel_per_output_channel_with_a_gain() {
        let routes = [
            route(Some(1), 100),
            route(Some(1), 50),
            route(None, 100),
            route(Some(7), 100),
        ];
        let mixer = ChannelMixer::new(Some(&routes), 2, 4);
        let mut out = [9.0; 4];
        mixer.mix(&[0.8, -0.4], &mut out);
        assert_eq!(
            out,
            [-0.4, -0.2, 0.0, 0.0],
            "right goes to the first two, silent, out-of-range is silent"
        );
        // Routes shorter than the device leave the remaining channels silent.
        let mixer = ChannelMixer::new(Some(&[route(Some(0), 100)]), 2, 2);
        let mut out = [9.0; 2];
        mixer.mix(&[0.3, 0.6], &mut out);
        assert_eq!(out, [0.3, 0.0]);
        assert_eq!(mixer.device_channels(), 2);
        assert_eq!(mixer.source_channels(), 2);
    }

    mod retry {
        use super::super::*;
        use player_output_rules::{FailureClass, Trigger};

        fn transient(reason: &str) -> (String, FailureClass) {
            (reason.to_owned(), FailureClass::Transient)
        }

        /// A fake device list and an opener that succeeds only for a listed device, driven the way the backends drive
        /// [`OutputRetry`]: the status check observes the generation, a due try opens.
        struct FakeEnumerator {
            listed: Vec<&'static str>,
            generation: u64,
            opens: usize,
        }

        impl FakeEnumerator {
            fn plug(&mut self, id: &'static str) {
                self.listed.push(id);
                self.generation += 1;
            }

            /// One status check at `now`: returns whether the wanted device got opened.
            fn check(&mut self, retry: &mut OutputRetry, wanted: &str, now: u64) -> bool {
                let listed = self.listed.contains(&wanted);
                retry.observe_devices(self.generation, now, || Some(listed));
                if !retry.due(now) {
                    return false;
                }
                self.opens += 1;
                let outcome = if listed {
                    Ok(())
                } else {
                    Err(transient(DEVICE_NOT_FOUND_TEXT))
                };
                let ok = outcome.is_ok();
                retry.attempted(now, outcome);
                ok
            }
        }

        #[test]
        fn the_chosen_device_coming_back_switches_to_it_once() {
            let mut devices = FakeEnumerator {
                listed: vec!["speakers"],
                generation: 0,
                opens: 0,
            };
            let mut retry = OutputRetry::new(0);
            retry.record_failure(DEVICE_NOT_FOUND_TEXT.to_owned(), FailureClass::Transient);
            assert_eq!(retry.state(), Some(OutputRetryState::Waiting));
            // Nothing happens without a notification, however long it is checked: no timer.
            for now in (0..20_000).step_by(40) {
                assert!(!devices.check(&mut retry, "dac", now));
            }
            assert_eq!(devices.opens, 0);
            // Another device comes: the chosen one is still absent, so nothing is tried or counted.
            devices.plug("headset");
            for now in (20_000..22_000).step_by(40) {
                assert!(!devices.check(&mut retry, "dac", now));
            }
            assert_eq!(devices.opens, 0);
            // The chosen device is plugged in: one try after the settle time, and it switches.
            devices.plug("dac");
            let switched_at = (22_000..25_000)
                .step_by(40)
                .find(|&now| devices.check(&mut retry, "dac", now))
                .expect("switches back to the chosen device");
            assert!(switched_at >= 22_000 + player_output_rules::SETTLE_MS);
            assert_eq!(devices.opens, 1);
            assert_eq!(retry.state(), None);
            assert!(!retry.due(30_000));
        }

        #[test]
        fn four_notifications_in_100_ms_are_one_try() {
            let mut retry = OutputRetry::new(0);
            retry.record_failure("in use".to_owned(), FailureClass::Transient);
            let mut opens = 0;
            let mut generation = 0;
            let mut now = 10_000;
            for _ in 0..4 {
                generation += 1;
                retry.observe_devices(generation, now, || Some(true));
                now += 25;
            }
            for t in (now..now + 3_000).step_by(40) {
                if retry.due(t) {
                    opens += 1;
                    retry.attempted(t, Err(transient("in use")));
                }
            }
            assert_eq!(opens, 1);
        }

        #[test]
        fn a_failed_open_is_retried_once_on_a_device_event_and_once_on_resume() {
            let mut retry = OutputRetry::new(0);
            retry.record_failure("in use".to_owned(), FailureClass::Transient);
            let mut opens = 0;
            let mut tick = |retry: &mut OutputRetry, from: u64| {
                for t in (from..from + 2_000).step_by(40) {
                    if retry.due(t) {
                        opens += 1;
                        retry.attempted(t, Err(transient("in use")));
                    }
                }
            };
            retry.observe_devices(1, 0, || Some(true));
            tick(&mut retry, 0);
            retry.trigger(Trigger::Resume, 5_000, None);
            assert!(retry.due(5_000), "a resume tries at once");
            tick(&mut retry, 5_000);
            assert_eq!(opens, 2);
        }

        #[test]
        fn three_automatic_failures_stop_until_a_user_trigger() {
            let mut retry = OutputRetry::new(0);
            retry.record_failure("in use".to_owned(), FailureClass::Transient);
            let mut generation = 0;
            let mut opens = 0;
            for round in 0..5u64 {
                generation += 1;
                let at = round * 5_000;
                retry.observe_devices(generation, at, || Some(true));
                for t in (at..at + 3_000).step_by(40) {
                    if retry.due(t) {
                        opens += 1;
                        retry.attempted(t, Err(transient("in use")));
                    }
                }
            }
            assert_eq!(opens, 3);
            assert_eq!(retry.state(), Some(OutputRetryState::Exhausted));
            assert_eq!(retry.reason(), Some("in use"), "the reason stays visible");
            // A user trigger tries again and resets the count: device events count again afterwards.
            retry.trigger(Trigger::NewTrack, 30_000, None);
            assert!(retry.due(30_000));
            retry.attempted(30_000, Err(transient("in use")));
            assert_eq!(retry.state(), Some(OutputRetryState::Waiting));
            retry.observe_devices(generation + 1, 32_000, || Some(true));
            assert!(retry.due(32_500));
        }

        #[test]
        fn a_permanent_failure_waits_for_a_setting_change_or_a_new_track() {
            let reason = "The requested stream configuration is not supported by the device.";
            let mut retry = OutputRetry::new(0);
            retry.record_failure(reason.to_owned(), classify_shared_open_failure(reason));
            assert_eq!(retry.state(), Some(OutputRetryState::Permanent));
            retry.observe_devices(1, 0, || Some(true));
            assert!(!retry.due(5_000));
            retry.trigger(Trigger::Resume, 6_000, None);
            assert!(!retry.due(6_000));
            retry.trigger(Trigger::SettingChanged, 7_000, None);
            assert!(retry.due(7_000));
        }

        #[test]
        fn nothing_failed_means_no_trigger_counts() {
            let mut retry = OutputRetry::new(0);
            retry.trigger(Trigger::Resume, 0, None);
            retry.observe_devices(3, 0, || panic!("not probed while nothing failed"));
            assert!(!retry.due(10_000));
            assert_eq!(retry.state(), None);
        }

        #[test]
        fn shared_open_failures_are_classified() {
            for transient in [
                DEVICE_NOT_FOUND_TEXT,
                "no default output device",
                "opening the output device did not finish within 3000 ms",
                "something nobody expected",
            ] {
                assert_eq!(
                    classify_shared_open_failure(transient),
                    FailureClass::Transient,
                    "{transient}"
                );
            }
            assert_eq!(
                classify_shared_open_failure(
                    "The requested stream configuration is not supported by the device."
                ),
                FailureClass::Permanent
            );
        }

        #[test]
        fn retry_states_have_camel_case_wire_names() {
            assert_eq!(OutputRetryState::Waiting.as_str(), "waiting");
            assert_eq!(OutputRetryState::Exhausted.as_str(), "exhausted");
            assert_eq!(OutputRetryState::Permanent.as_str(), "permanent");
        }
    }
}
