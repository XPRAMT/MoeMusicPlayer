package com.moemusicplayer.mediaindex

/**
 * Which output settings the playback service must apply again (its self-reconcile). Rust holds the output settings
 * (`src-tauri/src/android_output.rs`) and bumps a generation at every change; the service reads that generation in each
 * round of its command poll and, when it moved, compares what Rust holds ([Desired]) with what it applied ([Applied]).
 * Only the differences are applied again, through the same idempotent `apply*` paths the settings page pushes to, so a
 * push that failed or found no service is applied within one poll. Plain values only (JVM tests).
 */
internal object OutputReconcileRules {
    /** What Rust holds; null (or [PreferenceReading.Unknown]) while the settings have not been read: nothing to compare. */
    data class Desired(
        val preference: PreferenceReading,
        val usbExclusive: Boolean?,
        val dsdPassthrough: Boolean?,
        val bluetoothRateFollow: Boolean?,
        /** The codec priority list prefs as the JSON string Rust holds (`{"enabled","order"}`). */
        val bluetoothCodecPrefs: String?,
        /** `dsd.noNativeDsd256`: a flip decides the playing DSD track again like the passthrough switch. */
        val dsdNoNative256: Boolean? = null,
    )

    /** What the service applied; null: never applied in this service (any known desired value differs). */
    data class Applied(
        val preference: OutputDevicePreference?,
        val usbExclusive: Boolean,
        val dsdPassthrough: Boolean?,
        val bluetoothRateFollow: Boolean?,
        val bluetoothCodecPrefs: String?,
        val dsdNoNative256: Boolean? = null,
    )

    enum class Change {
        OUTPUT_PREFERENCE,
        USB_EXCLUSIVE,
        DSD_PASSTHROUGH,
        BLUETOOTH_RATE_FOLLOW,
        BLUETOOTH_CODEC_PREFS,
    }

    /** The settings to apply again, in this order (the device and the mode first: the DSD decision depends on them). */
    fun diff(desired: Desired, applied: Applied): List<Change> = buildList {
        val preference = desired.preference
        if (preference is PreferenceReading.Known && preference.preference != applied.preference) add(Change.OUTPUT_PREFERENCE)
        if (desired.usbExclusive != null && desired.usbExclusive != applied.usbExclusive) add(Change.USB_EXCLUSIVE)
        if ((desired.dsdPassthrough != null && desired.dsdPassthrough != applied.dsdPassthrough) ||
            (desired.dsdNoNative256 != null && desired.dsdNoNative256 != applied.dsdNoNative256)
        ) {
            add(Change.DSD_PASSTHROUGH)
        }
        if (desired.bluetoothRateFollow != null && desired.bluetoothRateFollow != applied.bluetoothRateFollow) {
            add(Change.BLUETOOTH_RATE_FOLLOW)
        }
        if (desired.bluetoothCodecPrefs != null && desired.bluetoothCodecPrefs != applied.bluetoothCodecPrefs) {
            add(Change.BLUETOOTH_CODEC_PREFS)
        }
    }

    /** The `enabled` of the codec prefs JSON (for the service-less restore of [PlaybackService.applyBluetoothCodecPrefs]). */
    fun codecPrefsEnabled(prefsJson: String?): Boolean =
        prefsJson != null && Regex("\"enabled\"\\s*:\\s*true").containsMatchIn(prefsJson)
}
