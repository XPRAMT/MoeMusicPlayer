//! The endpoint behind exclusive mode. Everything above this file talks to the two small traits, so negotiation,
//! buffering, seek and pause are tested with a fake endpoint; `WasapiEndpoint` is the real thing (the `wasapi` crate,
//! event-driven exclusive mode).

use std::time::Duration;

use player_output_rules::FailureClass;

use super::format::{FormatProbe, StreamFormat};

/// The reasons an exclusive open can fail with, as the user reads them. They are also what [`classify_open_failure`]
/// recognises, so each text is written in one place only.
pub(crate) const DEVICE_IN_USE_TEXT: &str = "這個裝置正被其他程式使用，請關閉占用它的程式後再試。";
pub(crate) const EXCLUSIVE_NOT_ALLOWED_TEXT: &str =
    "這個裝置沒有允許應用程式取得獨佔控制：請在 Windows 音效設定的裝置內容 → 進階，勾選「允許應用程式取得這個裝置的獨佔控制權」。";
pub(crate) const UNSUPPORTED_FORMAT_TEXT: &str = "這個裝置不接受這個格式。";
pub(crate) const DEVICE_INVALIDATED_TEXT: &str = "裝置已中斷連線。";
pub(crate) const DEVICE_NOT_FOUND_PREFIX: &str = "找不到播放裝置";
pub(crate) const UNALIGNED_BUFFER_TEXT: &str = "無法以對齊的緩衝區開啟裝置。";
/// Written by `Session::start_route` (session.rs) when the render thread does not report back in time.
const OPEN_TIMEOUT_FRAGMENT: &str = "開啟裝置逾時";
/// Every "the device does not take this format" text (session.rs: no usable PCM format, no 24-bit DoP format) says
/// this.
const REFUSES_FORMAT_FRAGMENT: &str = "不接受";

/// Whether an exclusive open that failed with `reason` may succeed later without a change on our side (the shared
/// retry rule, `player_output_rules`):
///
/// | reason                                   | class     | why                                                  |
/// |------------------------------------------|-----------|------------------------------------------------------|
/// | device in use (AUDCLNT_E_DEVICE_IN_USE)  | transient | the other program may let it go                      |
/// | exclusive control not allowed            | transient | the user may tick the box in the Windows settings    |
/// | device invalidated / endpoint not found  | transient | it may be plugged back in                            |
/// | open timeout                             | transient | the driver may answer next time                      |
/// | no usable format, DoP format refused     | permanent | the same track on the same device fails the same way |
/// | buffer cannot be aligned                 | permanent | a driver property                                    |
/// | anything else                            | transient | unknown: the automatic tries are capped anyway       |
///
/// Bluetooth endpoints would be permanent, but nothing tells an exclusive open apart as Bluetooth today; they end up
/// in one of the rows above by the error Windows gives.
pub(crate) fn classify_open_failure(reason: &str) -> FailureClass {
    let transient = [
        DEVICE_IN_USE_TEXT,
        EXCLUSIVE_NOT_ALLOWED_TEXT,
        DEVICE_INVALIDATED_TEXT,
        DEVICE_NOT_FOUND_PREFIX,
        OPEN_TIMEOUT_FRAGMENT,
    ];
    if transient.iter().any(|text| reason.contains(text)) {
        return FailureClass::Transient;
    }
    if reason.contains(REFUSES_FORMAT_FRAGMENT) || reason.contains(UNALIGNED_BUFFER_TEXT) {
        return FailureClass::Permanent;
    }
    FailureClass::Transient
}

/// The periods an exclusive stream was opened with, in 100 ns units (0: not known).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StreamTiming {
    /// The period passed to Initialize (after a NOT_ALIGNED retry).
    pub(crate) period_hns: u64,
    /// The device's reported default and minimum periods.
    pub(crate) default_period_hns: u64,
    pub(crate) min_period_hns: u64,
}

/// An opened exclusive stream, driven by the render thread.
pub(crate) trait RenderStream {
    /// Frames the endpoint buffer holds (one period in event-driven exclusive mode).
    fn buffer_frames(&self) -> usize;
    /// The periods this stream was opened with (diagnostics).
    fn timing(&self) -> StreamTiming {
        StreamTiming::default()
    }
    /// Wait until the device wants more audio (`true`) or the timeout passes (`false`).
    fn wait(&mut self, timeout: Duration) -> Result<bool, String>;
    /// Frames that can be written now.
    fn free_frames(&mut self) -> Result<usize, String>;
    /// Write `frames` frames; `bytes` holds exactly that many.
    fn write(&mut self, frames: usize, bytes: &[u8]) -> Result<(), String>;
    fn start(&mut self) -> Result<(), String>;
}

/// One render endpoint: says which formats it takes and opens streams.
pub(crate) trait Endpoint: FormatProbe {
    fn open(&mut self, format: &StreamFormat) -> Result<Box<dyn RenderStream>, String>;
}

#[cfg(windows)]
pub(crate) use real::{endpoint_present, WasapiEndpoint};

#[cfg(windows)]
mod real {
    use std::collections::HashMap;
    use std::time::Duration;

    use wasapi::{
        AudioClient, AudioRenderClient, DeviceEnumerator, Direction, Handle, SampleType,
        StreamMode, WasapiError, WaveFormat,
    };

    use super::{Endpoint, FormatProbe, RenderStream, StreamFormat, StreamTiming};

    /// HRESULTs the render path can run into (audioclient.h).
    const AUDCLNT_E_UNSUPPORTED_FORMAT: u32 = 0x8889_0008;
    const AUDCLNT_E_DEVICE_IN_USE: u32 = 0x8889_000A;
    const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: u32 = 0x8889_000E;
    const AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED: u32 = 0x8889_0019;
    const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x8889_0004;

    /// A message the user can act on.
    pub(crate) fn error_text(error: &WasapiError) -> String {
        if let WasapiError::Windows(inner) = error {
            let code = inner.code().0 as u32;
            // How each text is classified for the retry rule: `classify_open_failure` above.
            return match code {
                AUDCLNT_E_DEVICE_IN_USE => super::DEVICE_IN_USE_TEXT.to_owned(),
                AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
                    super::EXCLUSIVE_NOT_ALLOWED_TEXT.to_owned()
                }
                AUDCLNT_E_UNSUPPORTED_FORMAT => super::UNSUPPORTED_FORMAT_TEXT.to_owned(),
                AUDCLNT_E_DEVICE_INVALIDATED => super::DEVICE_INVALIDATED_TEXT.to_owned(),
                _ => format!("{error}"),
            };
        }
        format!("{error}")
    }

    /// Whether the endpoint exclusive mode is aimed at (`None` = the system default) is there and active right now;
    /// `None` when Windows cannot be asked. Asked once per device notification while a track plays in the shared
    /// fallback, through the same enumerator `WasapiEndpoint::new` opens it with.
    pub(crate) fn endpoint_present(id: Option<&str>) -> Option<bool> {
        let _ = wasapi::initialize_mta();
        let enumerator = DeviceEnumerator::new().ok()?;
        let device = match id {
            Some(id) => enumerator.get_device(id.strip_prefix("wasapi:").unwrap_or(id)),
            None => enumerator.get_default_device(&Direction::Render),
        };
        Some(
            device
                .is_ok_and(|device| matches!(device.get_state(), Ok(wasapi::DeviceState::Active))),
        )
    }

    fn windows_code(error: &WasapiError) -> Option<u32> {
        match error {
            WasapiError::Windows(inner) => Some(inner.code().0 as u32),
            _ => None,
        }
    }

    fn wave_format(format: &StreamFormat, mask: Option<u32>) -> WaveFormat {
        WaveFormat::new(
            usize::from(format.container.container_bits()),
            usize::from(format.container.valid_bits()),
            &SampleType::Int,
            format.rate as usize,
            usize::from(format.channels),
            mask,
        )
    }

    pub(crate) struct WasapiEndpoint {
        device: wasapi::Device,
        /// Used only to ask which formats the device takes.
        probe_client: AudioClient,
        /// The wave format (channel mask quirks included) each accepted `StreamFormat` was accepted as.
        accepted: HashMap<(u32, u16, u16, u16), WaveFormat>,
    }

    fn key(format: &StreamFormat) -> (u32, u16, u16, u16) {
        (
            format.rate,
            format.channels,
            format.container.container_bits(),
            format.container.valid_bits(),
        )
    }

    impl WasapiEndpoint {
        /// `id` is CPAL's endpoint id ("wasapi:{...}"), or `None` for the default render device.
        pub(crate) fn new(id: Option<&str>) -> Result<Self, String> {
            let _ = wasapi::initialize_mta();
            let enumerator =
                DeviceEnumerator::new().map_err(|error| super::real::error_text(&error))?;
            let device = match id {
                Some(id) => enumerator.get_device(id.strip_prefix("wasapi:").unwrap_or(id)),
                None => enumerator.get_default_device(&Direction::Render),
            }
            .map_err(|error| {
                format!("{}：{}", super::DEVICE_NOT_FOUND_PREFIX, error_text(&error))
            })?;
            let probe_client = device
                .get_iaudioclient()
                .map_err(|error| error_text(&error))?;
            Ok(Self {
                device,
                probe_client,
                accepted: HashMap::new(),
            })
        }
    }

    impl FormatProbe for WasapiEndpoint {
        fn supports(&mut self, format: &StreamFormat) -> bool {
            let wanted = wave_format(format, None);
            match self
                .probe_client
                .is_supported_exclusive_with_quirks(&wanted)
            {
                Ok(accepted) => {
                    self.accepted.insert(key(format), accepted);
                    true
                }
                Err(_) => false,
            }
        }
    }

    impl Endpoint for WasapiEndpoint {
        fn open(&mut self, format: &StreamFormat) -> Result<Box<dyn RenderStream>, String> {
            let wave = match self.accepted.get(&key(format)) {
                Some(accepted) => accepted.clone(),
                None => wave_format(format, None),
            };
            // The period is the device's own default, exactly as it reports it. Do not round it to a "nice" buffer
            // size: some drivers (the Bluetooth one) raise the event every period however many frames the buffer
            // holds, so a buffer shorter than the period makes playback run slow by that ratio (measured: 384 frames
            // for a 10 ms period at 44.1 kHz played at 87 % speed). Drivers that need an aligned buffer (HD Audio)
            // say so with AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED and give the size to use, handled below.
            let (default_period, min_period) = self
                .probe_client
                .get_device_period()
                .map_err(|error| error_text(&error))?;
            let mut period = default_period.max(min_period);
            // A failed Initialize leaves the client unusable, so every attempt takes a fresh one.
            for attempt in 0..2 {
                let mut client = self
                    .device
                    .get_iaudioclient()
                    .map_err(|error| error_text(&error))?;
                match client.initialize_client(
                    &wave,
                    &Direction::Render,
                    &StreamMode::EventsExclusive { period_hns: period },
                ) {
                    Ok(()) => {
                        let timing = StreamTiming {
                            period_hns: u64::try_from(period).unwrap_or(0),
                            default_period_hns: u64::try_from(default_period).unwrap_or(0),
                            min_period_hns: u64::try_from(min_period).unwrap_or(0),
                        };
                        return finish_open(client, format, timing);
                    }
                    Err(error)
                        if attempt == 0
                            && windows_code(&error) == Some(AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED) =>
                    {
                        // The driver tells the buffer size it wants; ask again with a period of exactly that.
                        let frames = i64::from(
                            client
                                .get_buffer_size()
                                .map_err(|error| error_text(&error))?,
                        );
                        period = wasapi::calculate_period_100ns(frames, i64::from(format.rate));
                    }
                    Err(error) => return Err(error_text(&error)),
                }
            }
            Err(super::UNALIGNED_BUFFER_TEXT.to_owned())
        }
    }

    fn finish_open(
        client: AudioClient,
        format: &StreamFormat,
        timing: StreamTiming,
    ) -> Result<Box<dyn RenderStream>, String> {
        let event = client
            .set_get_eventhandle()
            .map_err(|error| error_text(&error))?;
        let render = client
            .get_audiorenderclient()
            .map_err(|error| error_text(&error))?;
        let buffer_frames = client
            .get_buffer_size()
            .map_err(|error| error_text(&error))? as usize;
        eprintln!(
            "[audio] exclusive opened: rate={} buffer_frames={} period_hns={} default_period_hns={} min_period_hns={}",
            format.rate,
            buffer_frames,
            timing.period_hns,
            timing.default_period_hns,
            timing.min_period_hns
        );
        Ok(Box::new(WasapiStream {
            client,
            render,
            event,
            buffer_frames,
            frame_bytes: format.frame_bytes(),
            timing,
        }))
    }

    struct WasapiStream {
        client: AudioClient,
        render: AudioRenderClient,
        event: Handle,
        buffer_frames: usize,
        frame_bytes: usize,
        timing: StreamTiming,
    }

    impl RenderStream for WasapiStream {
        fn buffer_frames(&self) -> usize {
            self.buffer_frames
        }

        fn timing(&self) -> StreamTiming {
            self.timing
        }

        fn wait(&mut self, timeout: Duration) -> Result<bool, String> {
            match self
                .event
                .wait_for_event(timeout.as_millis().min(u128::from(u32::MAX)) as u32)
            {
                Ok(()) => Ok(true),
                Err(WasapiError::EventTimeout) => Ok(false),
                Err(error) => Err(error_text(&error)),
            }
        }

        fn free_frames(&mut self) -> Result<usize, String> {
            self.client
                .get_available_space_in_frames()
                .map(|frames| frames as usize)
                .map_err(|error| error_text(&error))
        }

        fn write(&mut self, frames: usize, bytes: &[u8]) -> Result<(), String> {
            debug_assert_eq!(bytes.len(), frames * self.frame_bytes);
            self.render
                .write_to_device(frames, bytes, None)
                .map_err(|error| error_text(&error))
        }

        fn start(&mut self) -> Result<(), String> {
            self.client
                .start_stream()
                .map_err(|error| error_text(&error))
        }
    }

    impl Drop for WasapiStream {
        fn drop(&mut self) {
            let _ = self.client.stop_stream();
        }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use super::{Endpoint, FormatProbe, RenderStream, StreamFormat};

    /// What the fake device received.
    #[derive(Default)]
    pub(crate) struct Capture {
        pub(crate) bytes: Mutex<Vec<u8>>,
        pub(crate) opened: Mutex<Vec<StreamFormat>>,
        /// Make the stream fail on the next write (a device that disappeared).
        pub(crate) fail: AtomicBool,
    }

    pub(crate) struct FakeEndpoint {
        pub(crate) accepts: Vec<StreamFormat>,
        pub(crate) capture: Arc<Capture>,
        /// Frames the fake device takes per tick.
        pub(crate) period_frames: usize,
        /// Time one tick takes (the fake device plays much faster than real time to keep tests short).
        pub(crate) tick: Duration,
    }

    impl FormatProbe for FakeEndpoint {
        fn supports(&mut self, format: &StreamFormat) -> bool {
            self.accepts.contains(format)
        }
    }

    impl Endpoint for FakeEndpoint {
        fn open(&mut self, format: &StreamFormat) -> Result<Box<dyn RenderStream>, String> {
            if !self.accepts.contains(format) {
                return Err("unsupported format".to_owned());
            }
            self.capture.opened.lock().unwrap().push(*format);
            Ok(Box::new(FakeStream {
                capture: Arc::clone(&self.capture),
                period_frames: self.period_frames,
                tick: self.tick,
                frame_bytes: format.frame_bytes(),
            }))
        }
    }

    struct FakeStream {
        capture: Arc<Capture>,
        period_frames: usize,
        tick: Duration,
        frame_bytes: usize,
    }

    impl RenderStream for FakeStream {
        fn buffer_frames(&self) -> usize {
            self.period_frames
        }

        fn wait(&mut self, _timeout: Duration) -> Result<bool, String> {
            thread::sleep(self.tick);
            Ok(true)
        }

        fn free_frames(&mut self) -> Result<usize, String> {
            if self.capture.fail.load(Ordering::Relaxed) {
                return Err("裝置已中斷連線。".to_owned());
            }
            Ok(self.period_frames)
        }

        fn write(&mut self, frames: usize, bytes: &[u8]) -> Result<(), String> {
            assert_eq!(bytes.len(), frames * self.frame_bytes);
            self.capture.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        }

        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod classify_tests {
    use player_output_rules::FailureClass;

    use super::*;

    #[test]
    fn open_failures_are_classified_for_the_retry_rule() {
        let transient = [
            DEVICE_IN_USE_TEXT.to_owned(),
            EXCLUSIVE_NOT_ALLOWED_TEXT.to_owned(),
            DEVICE_INVALIDATED_TEXT.to_owned(),
            format!("{DEVICE_NOT_FOUND_PREFIX}：元素找不到。"),
            "開啟裝置逾時。".to_owned(),
            "something Windows said".to_owned(),
        ];
        for reason in &transient {
            assert_eq!(
                classify_open_failure(reason),
                FailureClass::Transient,
                "{reason}"
            );
        }
        let permanent = [
            UNSUPPORTED_FORMAT_TEXT,
            UNALIGNED_BUFFER_TEXT,
            // The texts session.rs writes when negotiation finds nothing.
            "這個裝置不接受任何可用的格式。",
            "這個裝置不接受 24-bit 176400 Hz 的 DoP 格式。",
        ];
        for reason in permanent {
            assert_eq!(
                classify_open_failure(reason),
                FailureClass::Permanent,
                "{reason}"
            );
        }
    }
}
