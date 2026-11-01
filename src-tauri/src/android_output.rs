//! The Android output device choice as the playback service reads it (ADR 0044).
//!
//! `settings.json` keeps the choice (`androidOutputDevice`); this module holds a copy for the Media3 service, which
//! reads it over JNI when it is created and before every load, so the choice applies with no Activity or WebView. A
//! change made on the settings page is also pushed to a running service through the plugin (`setAudioOutputPreference`).
//! The USB exclusive switch (`androidUsbExclusive`, ADR 0047) travels the same way (`setUsbExclusive`), and so does the
//! DSD native passthrough switch (`dsd.nativePassthrough`, ADR 0049, `setDsdPassthrough`) when it flips; the
//! `dsd.noNativeDsd256` switch (DSD256 plays as PCM) flips through the same push.
//!
//! Every output setter whose value changed also bumps [`OUTPUT_SETTINGS_GENERATION`] (a save that stores the same
//! value again, such as the DSD gain slider saving the whole DSD settings, leaves it alone). The service reads the generation in each round of its
//! command poll and, when it moved, compares what it applied with what is held here and re-applies only the
//! differences (`PlaybackService.reconcileOutput`): a push that failed or found no service is applied within one poll.

use std::sync::atomic::{AtomicI8, AtomicU64, Ordering};
use std::sync::RwLock;

use crate::settings::AndroidOutputDevice;

/// Counts the changes of the output settings held here (device preference, USB exclusive, DSD passthrough, Bluetooth
/// rate follow, Bluetooth codec prefs). Bumped after the value is stored (`Release`), read by the service before the
/// values (`Acquire`): a generation it sees always comes with values at least that new.
static OUTPUT_SETTINGS_GENERATION: AtomicU64 = AtomicU64::new(0);

fn bump_generation() {
    OUTPUT_SETTINGS_GENERATION.fetch_add(1, Ordering::Release);
}

/// The generation the service compares with the one it last reconciled.
pub(crate) fn output_settings_generation() -> u64 {
    OUTPUT_SETTINGS_GENERATION.load(Ordering::Acquire)
}

/// The choice as JSON (`null`: the system default); `None` until the settings have been read in this process.
static PREFERENCE: RwLock<Option<String>> = RwLock::new(None);

/// The JSON the service reads: the device, or `null` for the system default.
pub(crate) fn preference_json(device: Option<&AndroidOutputDevice>) -> String {
    serde_json::to_string(&device).unwrap_or_else(|_| "null".to_owned())
}

/// Remember the choice for the service (at startup and whenever the user changes it).
pub(crate) fn set_preference(device: Option<&AndroidOutputDevice>) {
    let json = preference_json(device);
    let mut stored = PREFERENCE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = stored.as_deref() != Some(json.as_str());
    *stored = Some(json);
    drop(stored);
    if changed {
        bump_generation();
    }
}

/// The remembered choice, or `None` when it is not known yet (the service then keeps what it has).
pub(crate) fn current_preference_json() -> Option<String> {
    PREFERENCE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The USB exclusive switch for the service: -1 until the settings were read, else 0 or 1.
static USB_EXCLUSIVE: AtomicI8 = AtomicI8::new(-1);

/// Remember the USB exclusive switch for the service (at startup and whenever the user changes it).
pub(crate) fn set_usb_exclusive(enabled: bool) {
    if USB_EXCLUSIVE.swap(i8::from(enabled), Ordering::Relaxed) != i8::from(enabled) {
        bump_generation();
    }
}

/// The switch as the service reads it: -1 not known yet (keep what it has), 0 off, 1 on.
pub(crate) fn usb_exclusive_state() -> i8 {
    USB_EXCLUSIVE.load(Ordering::Relaxed)
}

/// The DSD native passthrough switch for the service (`dsd.nativePassthrough`, ADR 0049): -1 until the settings were read.
static DSD_PASSTHROUGH: AtomicI8 = AtomicI8::new(-1);

/// Remember the DSD native passthrough switch for the service (at startup and whenever the user changes it). The
/// service reads it before every load and when it decides the playing DSD track again after a push.
pub(crate) fn set_dsd_passthrough(enabled: bool) {
    if DSD_PASSTHROUGH.swap(i8::from(enabled), Ordering::Relaxed) != i8::from(enabled) {
        bump_generation();
    }
}

/// Whether a save of the DSD settings flipped the passthrough switch, so the playing track is decided again. The gain
/// slider saves the same settings on every step and must not reload the track.
pub(crate) fn dsd_passthrough_changed(before: bool, after: bool) -> bool {
    before != after
}

/// The switch as the service reads it: -1 not known yet (keep what it has), 0 off, 1 on.
pub(crate) fn dsd_passthrough_state() -> i8 {
    DSD_PASSTHROUGH.load(Ordering::Relaxed)
}

/// The `dsd.noNativeDsd256` switch for the service (never send DSD256 natively): -1 until the settings were read.
static NO_NATIVE_DSD256: AtomicI8 = AtomicI8::new(-1);

/// Remember the switch for the service (at startup and whenever the user changes it). A flip bumps the generation, so
/// the service decides the playing DSD track again like for the passthrough switch.
pub(crate) fn set_no_native_dsd256(enabled: bool) {
    if NO_NATIVE_DSD256.swap(i8::from(enabled), Ordering::Relaxed) != i8::from(enabled) {
        bump_generation();
    }
}

/// The switch as the service reads it: -1 not known yet (treated as off), 0 off, 1 on.
pub(crate) fn no_native_dsd256_state() -> i8 {
    NO_NATIVE_DSD256.load(Ordering::Relaxed)
}

/// Why a DSD track of this 1-bit rate must not be sent natively (the shared `player_dsd::native_policy` decision with
/// the current switch), or `None`.
pub(crate) fn native_output_blocked(dsd_rate_hz: u32) -> Option<&'static str> {
    player_dsd::native_policy::native_output_blocked(
        NO_NATIVE_DSD256.load(Ordering::Relaxed) == 1,
        dsd_rate_hz,
    )
}

/// The hidden real-mixer-rate switch for the service (`androidRealMixerRate`, ADR 0048): -1 until the settings were read.
static REAL_MIXER_RATE: AtomicI8 = AtomicI8::new(-1);

/// Remember the switch for the service (at startup; the file is edited by hand, so a change applies after a restart).
pub(crate) fn set_real_mixer_rate(enabled: bool) {
    REAL_MIXER_RATE.store(i8::from(enabled), Ordering::Relaxed);
}

/// The switch as the service reads it: -1 not known yet, 0 off, 1 on.
pub(crate) fn real_mixer_rate_state() -> i8 {
    REAL_MIXER_RATE.load(Ordering::Relaxed)
}

/// The Bluetooth sample-rate follow switch for the service (`androidBluetoothRateFollow`, ADR 0051): -1 until the
/// settings were read.
static BLUETOOTH_RATE_FOLLOW: AtomicI8 = AtomicI8::new(-1);

/// Remember the switch for the service (at startup and whenever the user changes it). The service reads it before
/// every load.
pub(crate) fn set_bluetooth_rate_follow(enabled: bool) {
    if BLUETOOTH_RATE_FOLLOW.swap(i8::from(enabled), Ordering::Relaxed) != i8::from(enabled) {
        bump_generation();
    }
}

/// The switch as the service reads it: -1 not known yet (treated as off), 0 off, 1 on.
pub(crate) fn bluetooth_rate_follow_state() -> i8 {
    BLUETOOTH_RATE_FOLLOW.load(Ordering::Relaxed)
}

/// The Bluetooth codec priority list for the service (ADR 0052): `{"enabled":bool,"order":[key]}` as JSON;
/// `None` until the settings were read.
static BLUETOOTH_CODEC_PREFS: RwLock<Option<String>> = RwLock::new(None);

/// The JSON the service reads.
pub(crate) fn bluetooth_codec_prefs_json(enabled: bool, order: &[String]) -> String {
    serde_json::json!({ "enabled": enabled, "order": order }).to_string()
}

/// Remember the switch and the order for the service (at startup and whenever the user changes either).
pub(crate) fn set_bluetooth_codec_prefs(enabled: bool, order: &[String]) {
    let json = bluetooth_codec_prefs_json(enabled, order);
    let mut stored = BLUETOOTH_CODEC_PREFS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = stored.as_deref() != Some(json.as_str());
    *stored = Some(json);
    drop(stored);
    if changed {
        bump_generation();
    }
}

/// The remembered prefs, or `None` when they are not known yet (the service then keeps the list inert).
pub(crate) fn bluetooth_codec_prefs() -> Option<String> {
    BLUETOOTH_CODEC_PREFS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
mod bluetooth_codec_prefs_tests {
    use super::*;

    #[test]
    fn the_codec_prefs_json_carries_the_switch_and_the_order() {
        let order = vec!["t4".to_owned(), "t1".to_owned()];
        let value: serde_json::Value =
            serde_json::from_str(&bluetooth_codec_prefs_json(true, &order)).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["order"][1], "t1");
    }
}

#[cfg(target_os = "android")]
mod jni_exports {
    use jni::{objects::JObject, sys::jstring, JNIEnv};

    /// `PlaybackService.nativeOutputDevicePreference()`: the chosen device as JSON (`"null"` for the system default),
    /// or a Java null while the settings have not been read yet.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeOutputDevicePreference(
        env: JNIEnv,
        _service: JObject,
    ) -> jstring {
        match super::current_preference_json().and_then(|json| env.new_string(json).ok()) {
            Some(value) => value.into_raw(),
            None => std::ptr::null_mut(),
        }
    }

    /// `PlaybackService.nativeUsbExclusiveEnabled()`: -1 while the settings have not been read, else 0 or 1.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeUsbExclusiveEnabled(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jint {
        jni::sys::jint::from(super::usb_exclusive_state())
    }

    /// `PlaybackService.nativeRealMixerRateEnabled()`: -1 while the settings have not been read, else 0 or 1.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeRealMixerRateEnabled(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jint {
        jni::sys::jint::from(super::real_mixer_rate_state())
    }

    /// `PlaybackService.nativeBluetoothRateFollowEnabled()`: -1 while the settings have not been read, else 0 or 1.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeBluetoothRateFollowEnabled(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jint {
        jni::sys::jint::from(super::bluetooth_rate_follow_state())
    }

    /// `PlaybackService.nativeBluetoothCodecPrefs()`: the codec priority list prefs as JSON, or a Java null while the
    /// settings have not been read yet.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeBluetoothCodecPrefs(
        env: JNIEnv,
        _service: JObject,
    ) -> jstring {
        match super::bluetooth_codec_prefs().and_then(|json| env.new_string(json).ok()) {
            Some(value) => value.into_raw(),
            None => std::ptr::null_mut(),
        }
    }

    /// `PlaybackService.nativeOutputSettingsGeneration()`: the generation of the output settings held here; the
    /// service reads it before the values in every command poll round.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeOutputSettingsGeneration(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jlong {
        // A wrap would take longer than any process lives; the service only compares for inequality.
        super::output_settings_generation() as jni::sys::jlong
    }

    /// `PlaybackService.nativeDsdNoNative256Enabled()`: -1 while the settings have not been read, else 0 or 1.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeDsdNoNative256Enabled(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jint {
        jni::sys::jint::from(super::no_native_dsd256_state())
    }

    /// `PlaybackService.nativeDsdPassthroughEnabled()`: -1 while the settings have not been read, else 0 or 1.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_PlaybackService_nativeDsdPassthroughEnabled(
        _env: JNIEnv,
        _service: JObject,
    ) -> jni::sys::jint {
        jni::sys::jint::from(super::dsd_passthrough_state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The statics are process-wide: the tests that set them run one at a time.
    fn state_guard() -> std::sync::MutexGuard<'static, ()> {
        static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        GUARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn bumps(change: impl FnOnce()) -> u64 {
        let before = output_settings_generation();
        change();
        output_settings_generation() - before
    }

    #[test]
    fn a_setter_bumps_the_generation_only_when_the_value_changes() {
        let _guard = state_guard();
        let order = vec!["t4".to_owned(), "t1".to_owned()];
        let other = vec!["t1".to_owned()];
        let device = AndroidOutputDevice {
            kind: "usb".to_owned(),
            product_name: "DAC".to_owned(),
            address: None,
        };

        set_preference(None);
        assert_eq!(bumps(|| set_preference(None)), 0);
        assert_eq!(bumps(|| set_preference(Some(&device))), 1);
        assert_eq!(bumps(|| set_preference(Some(&device))), 0);

        set_usb_exclusive(false);
        assert_eq!(bumps(|| set_usb_exclusive(false)), 0);
        assert_eq!(bumps(|| set_usb_exclusive(true)), 1);
        assert_eq!(bumps(|| set_usb_exclusive(true)), 0);

        set_dsd_passthrough(false);
        assert_eq!(bumps(|| set_dsd_passthrough(false)), 0);
        assert_eq!(bumps(|| set_dsd_passthrough(true)), 1);
        assert_eq!(bumps(|| set_dsd_passthrough(true)), 0);

        set_no_native_dsd256(false);
        assert_eq!(bumps(|| set_no_native_dsd256(false)), 0);
        assert_eq!(bumps(|| set_no_native_dsd256(true)), 1);
        assert_eq!(bumps(|| set_no_native_dsd256(true)), 0);
        assert_eq!(
            native_output_blocked(11_289_600),
            Some("DSD256 不使用原生輸出（依設定）")
        );
        assert_eq!(native_output_blocked(5_644_800), None);
        set_no_native_dsd256(false);
        assert_eq!(native_output_blocked(11_289_600), None);

        set_bluetooth_rate_follow(false);
        assert_eq!(bumps(|| set_bluetooth_rate_follow(false)), 0);
        assert_eq!(bumps(|| set_bluetooth_rate_follow(true)), 1);
        assert_eq!(bumps(|| set_bluetooth_rate_follow(true)), 0);

        set_bluetooth_codec_prefs(true, &order);
        assert_eq!(bumps(|| set_bluetooth_codec_prefs(true, &order)), 0);
        assert_eq!(bumps(|| set_bluetooth_codec_prefs(false, &order)), 1);
        assert_eq!(bumps(|| set_bluetooth_codec_prefs(false, &other)), 1);
        assert_eq!(bumps(|| set_bluetooth_codec_prefs(false, &other)), 0);

        // Back to "not read yet" for the tests that check the sentinels.
        USB_EXCLUSIVE.store(-1, Ordering::Relaxed);
        DSD_PASSTHROUGH.store(-1, Ordering::Relaxed);
        NO_NATIVE_DSD256.store(-1, Ordering::Relaxed);
        BLUETOOTH_RATE_FOLLOW.store(-1, Ordering::Relaxed);
    }

    #[test]
    fn the_service_reads_null_for_the_system_default_and_the_identity_otherwise() {
        let _guard = state_guard();
        assert_eq!(preference_json(None), "null");
        let device = AndroidOutputDevice {
            kind: "bluetooth".into(),
            product_name: "WH-1000XM5".into(),
            address: Some("AA:BB:CC:DD:EE:FF".into()),
        };
        let value: serde_json::Value =
            serde_json::from_str(&preference_json(Some(&device))).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "bluetooth",
                "productName": "WH-1000XM5",
                "address": "AA:BB:CC:DD:EE:FF"
            })
        );
        let before = output_settings_generation();
        set_preference(Some(&device));
        assert!(
            output_settings_generation() > before,
            "a device choice bumps the generation"
        );
        assert_eq!(
            current_preference_json(),
            Some(preference_json(Some(&device)))
        );
        set_preference(None);
        assert_eq!(current_preference_json().as_deref(), Some("null"));
    }

    #[test]
    fn the_usb_exclusive_switch_is_unknown_until_read() {
        let _guard = state_guard();
        assert_eq!(usb_exclusive_state(), -1);
        let before = output_settings_generation();
        set_usb_exclusive(true);
        assert!(
            output_settings_generation() > before,
            "the switch bumps the generation"
        );
        assert_eq!(usb_exclusive_state(), 1);
        set_usb_exclusive(false);
        assert_eq!(usb_exclusive_state(), 0);
    }

    #[test]
    fn the_real_mixer_rate_switch_is_unknown_until_read() {
        let _guard = state_guard();
        assert_eq!(real_mixer_rate_state(), -1);
        set_real_mixer_rate(false);
        assert_eq!(real_mixer_rate_state(), 0);
        set_real_mixer_rate(true);
        assert_eq!(real_mixer_rate_state(), 1);
    }

    #[test]
    fn the_dsd_passthrough_switch_is_unknown_until_read() {
        let _guard = state_guard();
        assert_eq!(dsd_passthrough_state(), -1);
        let before = output_settings_generation();
        set_dsd_passthrough(true);
        assert!(
            output_settings_generation() > before,
            "the switch bumps the generation"
        );
        assert_eq!(dsd_passthrough_state(), 1);
        set_dsd_passthrough(false);
        assert_eq!(dsd_passthrough_state(), 0);
    }

    #[test]
    fn only_a_flip_of_the_passthrough_switch_decides_the_playing_track_again() {
        // A gain or output-rate change saves the switch unchanged.
        assert!(!dsd_passthrough_changed(true, true));
        assert!(!dsd_passthrough_changed(false, false));
        assert!(dsd_passthrough_changed(false, true));
        assert!(dsd_passthrough_changed(true, false));
    }
}
