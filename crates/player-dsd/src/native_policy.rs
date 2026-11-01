//! Whether a DSD track may be sent to the device natively (DoP on Windows, raw slots on Android) or must be converted
//! to PCM because of the user's settings. One decision for both platforms.

/// The 1-bit sample rate of DSD256 (256 times 44.1 kHz).
pub const DSD256_RATE_HZ: u32 = 256 * 44_100;

/// The reason shown on the output card when `dsd.noNativeDsd256` sends a DSD256 track through the PCM converter.
pub const NO_NATIVE_DSD256_REASON: &str = "DSD256 不使用原生輸出（依設定）";

/// `Some(reason)` when the track must not be sent natively: `no_native_dsd256` is on and the 1-bit rate is DSD256's.
/// DSD64, DSD128 and every other rate are never blocked by this setting.
pub fn native_output_blocked(no_native_dsd256: bool, dsd_rate_hz: u32) -> Option<&'static str> {
    (no_native_dsd256 && dsd_rate_hz == DSD256_RATE_HZ).then_some(NO_NATIVE_DSD256_REASON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dsd256_is_blocked_and_only_when_the_setting_is_on() {
        for (setting, rate, blocked) in [
            (true, 2_822_400, false),
            (true, 5_644_800, false),
            (true, 11_289_600, true),
            (true, 22_579_200, false),
            (false, 11_289_600, false),
            (false, 2_822_400, false),
        ] {
            assert_eq!(
                native_output_blocked(setting, rate).is_some(),
                blocked,
                "setting={setting} rate={rate}"
            );
        }
        assert_eq!(
            native_output_blocked(true, DSD256_RATE_HZ),
            Some("DSD256 不使用原生輸出（依設定）")
        );
    }
}
