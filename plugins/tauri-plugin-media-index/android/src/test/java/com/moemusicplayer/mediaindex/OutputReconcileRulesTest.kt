package com.moemusicplayer.mediaindex

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OutputReconcileRulesTest {
    private val dac = OutputDevicePreference("usb", "DAC", null)
    private val prefs = """{"enabled":true,"order":["t4","t1"]}"""

    private val applied = OutputReconcileRules.Applied(
        preference = dac,
        usbExclusive = true,
        dsdPassthrough = false,
        bluetoothRateFollow = true,
        bluetoothCodecPrefs = prefs,
    )

    private val same = OutputReconcileRules.Desired(
        preference = PreferenceReading.Known(dac),
        usbExclusive = true,
        dsdPassthrough = false,
        bluetoothRateFollow = true,
        bluetoothCodecPrefs = prefs,
    )

    @Test
    fun nothingDiffersNothingIsAppliedAgain() {
        assertEquals(emptyList<OutputReconcileRules.Change>(), OutputReconcileRules.diff(same, applied))
    }

    @Test
    fun onlyTheDifferencesAreAppliedInOrder() {
        val desired = same.copy(
            preference = PreferenceReading.Known(null),
            dsdPassthrough = true,
            bluetoothCodecPrefs = """{"enabled":false,"order":[]}""",
        )
        assertEquals(
            listOf(
                OutputReconcileRules.Change.OUTPUT_PREFERENCE,
                OutputReconcileRules.Change.DSD_PASSTHROUGH,
                OutputReconcileRules.Change.BLUETOOTH_CODEC_PREFS,
            ),
            OutputReconcileRules.diff(desired, applied),
        )
        assertEquals(
            listOf(OutputReconcileRules.Change.USB_EXCLUSIVE, OutputReconcileRules.Change.BLUETOOTH_RATE_FOLLOW),
            OutputReconcileRules.diff(same.copy(usbExclusive = false, bluetoothRateFollow = false), applied),
        )
    }

    @Test
    fun settingsNotReadYetKeepWhatIsApplied() {
        val unknown = OutputReconcileRules.Desired(PreferenceReading.Unknown, null, null, null, null)
        assertEquals(emptyList<OutputReconcileRules.Change>(), OutputReconcileRules.diff(unknown, applied))
    }

    @Test
    fun aValueNeverAppliedInThisServiceIsApplied() {
        val fresh = OutputReconcileRules.Applied(null, false, null, null, null)
        assertEquals(
            listOf(
                OutputReconcileRules.Change.OUTPUT_PREFERENCE,
                OutputReconcileRules.Change.USB_EXCLUSIVE,
                OutputReconcileRules.Change.DSD_PASSTHROUGH,
                OutputReconcileRules.Change.BLUETOOTH_RATE_FOLLOW,
                OutputReconcileRules.Change.BLUETOOTH_CODEC_PREFS,
            ),
            OutputReconcileRules.diff(same, fresh),
        )
        // The system default (Known(null)) matches a service that applied nothing yet (null).
        assertEquals(
            emptyList<OutputReconcileRules.Change>(),
            OutputReconcileRules.diff(
                OutputReconcileRules.Desired(PreferenceReading.Known(null), false, null, null, null),
                fresh,
            ),
        )
    }

    @Test
    fun theCodecSwitchIsReadFromThePrefs() {
        assertTrue(OutputReconcileRules.codecPrefsEnabled(prefs))
        assertFalse(OutputReconcileRules.codecPrefsEnabled("""{"enabled":false,"order":[]}"""))
        assertFalse(OutputReconcileRules.codecPrefsEnabled(null))
    }
}
