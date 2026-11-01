//! Windows tells us when playback devices come, go, change state or when the default device moves
//! (`IMMNotificationClient`), so nothing has to poll for it. Every notification bumps a generation counter that the
//! audio backends compare with the value they last saw, and calls the sink the app installed (the settings panel
//! re-reads its device list from that).
//!
//! Only when the registration failed (`notifications_active()` is `false`) do the backends look at the system default
//! on a slow poll ([`DEFAULT_DEVICE_POLL_INTERVAL`]); with notifications there is no timer at all.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use windows::core::{implement, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

type Sink = Arc<dyn Fn() + Send + Sync>;

static GENERATION: AtomicU64 = AtomicU64::new(0);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static START: Once = Once::new();
/// Set once the notification callback is registered with Windows.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// How often a backend that follows the system default compares the opened endpoint with it while device notifications
/// are not working ([`notifications_active`] is `false`: `start_device_watch` could not create the enumerator or
/// register the callback, so the generation never moves and a moved default would otherwise go unnoticed). It is not a
/// retry of a failed change (those follow only the shared retry rule's triggers). With notifications registered nothing
/// polls: a moved default bumps the generation.
pub(crate) const DEFAULT_DEVICE_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Whether Windows reports device changes to us (the registration succeeded). `false` before the watch started too.
pub fn notifications_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Whether a backend following the system default is to compare its endpoint with the default now: at once after a
/// device notification; on the slow poll only while notifications are not active.
pub(crate) fn default_check_due(
    notifications_active: bool,
    generation_changed: bool,
    since_last_check: Duration,
    poll_interval: Duration,
) -> bool {
    generation_changed || (!notifications_active && since_last_check >= poll_interval)
}

/// Counts the device notifications so far; a changed value means "look at the devices again".
pub fn device_change_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Called (on a Windows thread) after every device notification. Replaces an earlier sink.
pub fn set_device_change_sink(sink: impl Fn() + Send + Sync + 'static) {
    *SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(sink));
}

fn notify() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let sink = SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(sink) = sink {
        sink();
    }
}

#[implement(IMMNotificationClient)]
struct Client;

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        notify();
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        notify();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        notify();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        // Only playback matters here.
        if flow == eRender {
            notify();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        // Fires for every property write (volume meters, names); the generation is for real changes only.
        Ok(())
    }
}

/// Start listening (once per process). The registration lives on its own thread for the rest of the process.
pub fn start_device_watch() {
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("moe-device-notify".to_owned())
            .spawn(|| {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let enumerator = match unsafe {
                    CoCreateInstance::<_, IMMDeviceEnumerator>(
                        &MMDeviceEnumerator,
                        None,
                        CLSCTX_ALL,
                    )
                } {
                    Ok(enumerator) => enumerator,
                    Err(error) => {
                        log_poll_fallback(&error.to_string());
                        return;
                    }
                };
                let client: IMMNotificationClient = Client.into();
                if let Err(error) =
                    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
                {
                    log_poll_fallback(&error.to_string());
                    return;
                }
                ACTIVE.store(true, Ordering::Release);
                // Keep the enumerator and the client alive; Windows calls the client from its own threads.
                loop {
                    std::thread::park();
                }
            });
    });
}

/// Said once per process (`start_device_watch` runs once).
fn log_poll_fallback(error: &str) {
    eprintln!(
        "[audio] device notifications could not be registered ({error}); the system default output device is checked every {} s instead",
        DEFAULT_DEVICE_POLL_INTERVAL.as_secs()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_notification_bumps_the_generation_and_calls_the_sink() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        set_device_change_sink(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let before = device_change_generation();
        notify();
        notify();
        assert!(device_change_generation() >= before + 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn with_notifications_the_default_is_only_checked_after_a_notification() {
        let long = DEFAULT_DEVICE_POLL_INTERVAL * 100;
        assert!(!default_check_due(
            true,
            false,
            long,
            DEFAULT_DEVICE_POLL_INTERVAL
        ));
        assert!(default_check_due(
            true,
            true,
            Duration::ZERO,
            DEFAULT_DEVICE_POLL_INTERVAL
        ));
    }

    #[test]
    fn without_notifications_the_default_is_polled_at_the_interval() {
        let interval = DEFAULT_DEVICE_POLL_INTERVAL;
        assert!(!default_check_due(false, false, interval / 2, interval));
        assert!(default_check_due(false, false, interval, interval));
        assert!(default_check_due(false, true, Duration::ZERO, interval));
    }
}
