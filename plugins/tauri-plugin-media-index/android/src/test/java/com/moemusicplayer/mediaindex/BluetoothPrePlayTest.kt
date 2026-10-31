package com.moemusicplayer.mediaindex

import com.moemusicplayer.mediaindex.BluetoothPauseGuard.Key
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BluetoothPrePlayTest {
    // Prediction (ADR 0051): the exact output rate when one exists, else the highest (owner's observation, unproven).
    private val nx809j = setOf(44100, 48000, 88200, 96000)

    @Test fun predictsExactRate() {
        assertEquals(44100, BluetoothPrePlayRules.predict(44100, nx809j))
        assertEquals(96000, BluetoothPrePlayRules.predict(96000, nx809j))
    }

    @Test fun predictsHighestWhenNoOutputHasTheRate() {
        assertEquals(96000, BluetoothPrePlayRules.predict(192000, nx809j))
        assertEquals(96000, BluetoothPrePlayRules.predict(176400, nx809j))
        assertEquals(96000, BluetoothPrePlayRules.predict(32000, nx809j))
    }

    @Test fun noPredictionWithoutTheList() {
        assertNull(BluetoothPrePlayRules.predict(44100, null))
        assertNull(BluetoothPrePlayRules.predict(44100, emptySet()))
        assertNull(BluetoothPrePlayRules.predict(0, nx809j))
    }

    @Test fun parsesA2dpOutputsOfARealDump() {
        val found = BluetoothPrePlayRules.a2dpOutputRates(FIXTURE)
        // 176k does not list A2DP; direct and the dynamic "a2dp output" are left out; the Outputs section is not read.
        assertEquals(mapOf("deep_buffer_rate_44k_out" to setOf(44100)), found)
    }

    @Test fun emptyDumpGivesNothing() {
        assertTrue(BluetoothPrePlayRules.a2dpOutputRates("").isEmpty())
        assertTrue(BluetoothPrePlayRules.a2dpOutputRates("Can't find service: media.audio_policy").isEmpty())
    }

    // Pause guard: window = [sent, max(sent, settled) + 1 s]; while pending, at most WAIT + 1 s.
    @Test fun windowRunsOneSecondAfterTheConfirmation() {
        val guard = BluetoothPauseGuard(1_000, 3_000)
        assertFalse(guard.open(0))
        guard.switchSent(10_000)
        assertTrue(guard.open(10_500))
        assertTrue(guard.open(12_000)) // still pending
        guard.switchSettled(10_300)
        assertTrue(guard.open(11_300))
        assertFalse(guard.open(11_301))
    }

    @Test fun pendingSwitchIsBounded() {
        val guard = BluetoothPauseGuard(1_000, 3_000)
        guard.switchSent(0)
        assertTrue(guard.open(4_000))
        assertFalse(guard.open(4_001))
    }

    @Test fun onlyBluetoothPauseKeysAreIgnored() {
        val guard = BluetoothPauseGuard(1_000, 3_000)
        guard.switchSent(0)
        guard.switchSettled(100)
        assertTrue(guard.shouldIgnore(500, Key.PAUSE, fromBluetooth = true, playingOrStarting = false))
        assertTrue(guard.shouldIgnore(500, Key.TOGGLE, fromBluetooth = true, playingOrStarting = true))
        assertFalse(guard.shouldIgnore(500, Key.TOGGLE, fromBluetooth = true, playingOrStarting = false))
        assertFalse(guard.shouldIgnore(500, Key.PAUSE, fromBluetooth = false, playingOrStarting = true))
        assertFalse(guard.shouldIgnore(500, Key.OTHER, fromBluetooth = true, playingOrStarting = true))
        assertFalse(guard.shouldIgnore(1_200, Key.PAUSE, fromBluetooth = true, playingOrStarting = true))
    }

    @Test fun keysAndSources() {
        assertEquals(Key.PAUSE, BluetoothPauseGuard.keyOf(127))
        assertEquals(Key.TOGGLE, BluetoothPauseGuard.keyOf(85))
        assertEquals(Key.TOGGLE, BluetoothPauseGuard.keyOf(79))
        assertEquals(Key.OTHER, BluetoothPauseGuard.keyOf(126))
        assertTrue(BluetoothPauseGuard.fromBluetooth("com.android.bluetooth", 10_123))
        assertTrue(BluetoothPauseGuard.fromBluetooth(null, 1002))
        assertFalse(BluetoothPauseGuard.fromBluetooth("com.moemusicplayer", 10_200))
    }

    private companion object {
        /** Trimmed from an NX809J `dumpsys media.audio_policy` (addresses masked). */
        val FIXTURE = """
         Hardware modules (4):
          1. Handle: 10; "primary"
           - Output MixPorts (19):
              6. "deep_buffer_rate_44k_out"; 0x0008 (AUDIO_OUTPUT_FLAG_DEEP_BUFFER)
                 Port Hal ID: 6
               - Profiles (4):
                  1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                     sampling rates: 44100
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  2. ""; AUDIO_FORMAT_PCM_8_24_BIT (0x4)
                     sampling rates: 44100
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  3. ""; AUDIO_FORMAT_PCM_24_BIT_PACKED (0x6)
                     sampling rates: 44100
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  4. ""; AUDIO_FORMAT_PCM_32_BIT (0x3)
                     sampling rates: 44100
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
               - Supported devices (7):
                1. "wired_headset"; {AUDIO_DEVICE_OUT_WIRED_HEADSET, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 31
                2. "wired_headphones"; {AUDIO_DEVICE_OUT_WIRED_HEADPHONE, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 32
                3. Port ID: 418; "bt_a2dp_out"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP, @:00:11:22:33:44:55}
                   Encapsulation modes: 0, metadata types: 0
                   Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                   "WF-1000XM6"
                   Port Hal ID: 42
                4. "bt_a2dp_headphones"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_HEADPHONES, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                   Port Hal ID: 43
                5. "bt_a2dp_speaker"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_SPEAKER, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                   Port Hal ID: 44
                6. "usb_device_out"; {AUDIO_DEVICE_OUT_USB_DEVICE, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 48
                7. "usb_headset"; {AUDIO_DEVICE_OUT_USB_HEADSET, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 49
               - maxOpenCount: 1; curOpenCount: 1
               - maxActiveCount: 1; curActiveCount: 0
               - recommendedMuteDurationMs: 0 ms
              9. "deep_buffer_rate_176k_out"; 0x0008 (AUDIO_OUTPUT_FLAG_DEEP_BUFFER)
                 Port Hal ID: 9
               - Profiles (4):
                  1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                     sampling rates: 176400
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  2. ""; AUDIO_FORMAT_PCM_8_24_BIT (0x4)
                     sampling rates: 176400
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  3. ""; AUDIO_FORMAT_PCM_24_BIT_PACKED (0x6)
                     sampling rates: 176400
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
                  4. ""; AUDIO_FORMAT_PCM_32_BIT (0x3)
                     sampling rates: 176400
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
               - Supported devices (4):
                1. "wired_headset"; {AUDIO_DEVICE_OUT_WIRED_HEADSET, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 31
                2. "wired_headphones"; {AUDIO_DEVICE_OUT_WIRED_HEADPHONE, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 32
                3. "usb_device_out"; {AUDIO_DEVICE_OUT_USB_DEVICE, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 48
                4. "usb_headset"; {AUDIO_DEVICE_OUT_USB_HEADSET, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 49
               - maxOpenCount: 1; curOpenCount: 0
               - maxActiveCount: 1; curActiveCount: 0
               - recommendedMuteDurationMs: 0 ms
              15. "direct_pcm_out"; 0x0001 (AUDIO_OUTPUT_FLAG_DIRECT)
                  Port Hal ID: 15
                - Profiles (5):
                   1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                      sampling rates: 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000
                      channel masks: 0x0001, 0x0003, 0x000b, 0x0033, 0x0037, 0x003f, 0x013f, 0x063f
                      AUDIO_ENCAPSULATION_TYPE_NONE
                   2. ""; AUDIO_FORMAT_PCM_8_24_BIT (0x4)
                      sampling rates: 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000, 352800, 384000
                      channel masks: 0x0001, 0x0003, 0x000b, 0x0033, 0x0037, 0x003f, 0x013f, 0x063f
                      AUDIO_ENCAPSULATION_TYPE_NONE
                   3. ""; AUDIO_FORMAT_PCM_24_BIT_PACKED (0x6)
                      sampling rates: 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000, 352800, 384000
                      channel masks: 0x0001, 0x0003, 0x000b, 0x0033, 0x0037, 0x003f, 0x013f, 0x063f
                      AUDIO_ENCAPSULATION_TYPE_NONE
                   4. ""; AUDIO_FORMAT_PCM_32_BIT (0x3)
                      sampling rates: 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000, 352800, 384000
                      channel masks: 0x0001, 0x0003, 0x000b, 0x0033, 0x0037, 0x003f, 0x013f, 0x063f
                      AUDIO_ENCAPSULATION_TYPE_NONE
                   5. ""; AUDIO_FORMAT_PCM_FLOAT (0x5)
                      sampling rates: 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000, 352800, 384000
                      channel masks: 0x0001, 0x0003, 0x000b, 0x0033, 0x0037, 0x003f, 0x013f, 0x063f
                      AUDIO_ENCAPSULATION_TYPE_NONE
                - Supported devices (20):
                 1. Port ID: 2; "earpiece"; {AUDIO_DEVICE_OUT_EARPIECE, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 29
                 2. Port ID: 3; "speaker"; {AUDIO_DEVICE_OUT_SPEAKER, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 30
                 3. "wired_headset"; {AUDIO_DEVICE_OUT_WIRED_HEADSET, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 31
                 4. "wired_headphones"; {AUDIO_DEVICE_OUT_WIRED_HEADPHONE, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 32
                 5. Port ID: 438; "bt_sco_out"; {AUDIO_DEVICE_OUT_BLUETOOTH_SCO, @:00:11:22:33:44:55}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 0
                 6. "bt_sco_out"; {AUDIO_DEVICE_OUT_BLUETOOTH_SCO, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 34
                 7. "bt_sco_headset"; {AUDIO_DEVICE_OUT_BLUETOOTH_SCO_HEADSET, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 35
                 8. "bt_sco_car_kit"; {AUDIO_DEVICE_OUT_BLUETOOTH_SCO_CARKIT, @:}
                    Encapsulation modes: 0, metadata types: 0
                    Port Hal ID: 36
                 9. Port ID: 418; "bt_a2dp_out"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP, @:00:11:22:33:44:55}
                    Encapsulation modes: 0, metadata types: 0
                    Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                    "WF-1000XM6"
                    Port Hal ID: 42
                 10. "bt_a2dp_headphones"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_HEADPHONES, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                     Port Hal ID: 43
                 11. "bt_a2dp_speaker"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_SPEAKER, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Encoded formats: AUDIO_FORMAT_SBC, AUDIO_FORMAT_AAC, AUDIO_FORMAT_APTX, AUDIO_FORMAT_APTX_HD, AUDIO_FORMAT_LDAC, AUDIO_FORMAT_CELT, AUDIO_FORMAT_APTX_ADAPTIVE, AUDIO_FORMAT_APTX_TWSP, AUDIO_FORMAT_LC3
                     Port Hal ID: 44
                 12. "hdmi_out"; {AUDIO_DEVICE_OUT_HDMI, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 38
                 13. "usb_device_out"; {AUDIO_DEVICE_OUT_USB_DEVICE, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 48
                 14. "line_out"; {AUDIO_DEVICE_OUT_LINE, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 33
                 15. "ip_out"; {AUDIO_DEVICE_OUT_IP, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 40
                 16. "proxy_out"; {AUDIO_DEVICE_OUT_PROXY, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 39
                 17. "usb_headset"; {AUDIO_DEVICE_OUT_USB_HEADSET, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Port Hal ID: 49
                 18. "bt_ble_headset"; {AUDIO_DEVICE_OUT_BLE_HEADSET, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Encoded formats: AUDIO_FORMAT_LC3, VX_AUDIO_FORMAT_APTX_ADAPTIVE_QLEA, AUDIO_FORMAT_APTX_ADAPTIVE_R4
                     Port Hal ID: 45
                 19. "bt_ble_speaker"; {AUDIO_DEVICE_OUT_BLE_SPEAKER, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Encoded formats: AUDIO_FORMAT_LC3, VX_AUDIO_FORMAT_APTX_ADAPTIVE_QLEA, AUDIO_FORMAT_APTX_ADAPTIVE_R4
                     Port Hal ID: 46
                 20. "bt_ble_broadcast"; {AUDIO_DEVICE_OUT_BLE_BROADCAST, @:}
                     Encapsulation modes: 0, metadata types: 0
                     Encoded formats: AUDIO_FORMAT_LC3
                     Port Hal ID: 47
                - maxOpenCount: 1; curOpenCount: 0
                - maxActiveCount: 1; curActiveCount: 0
                - recommendedMuteDurationMs: 160 ms
           - Input MixPorts (9):
              1. "primary_in"; 0x0000 (AUDIO_INPUT_FLAG_NONE)
                 Port Hal ID: 20
               - Profiles (1):
          4. Handle: 34; "bluetooth"
           - Output MixPorts (2):
              1. "a2dp output"; 0x0000 (AUDIO_OUTPUT_FLAG_NONE)
                 Port Hal ID: 5
               - Profiles (1):
                  1. ""; [dynamic format][dynamic channels][dynamic rates]; AUDIO_FORMAT_DEFAULT (0x0)
                     AUDIO_ENCAPSULATION_TYPE_NONE
               - Supported devices (3):
                1. "BT A2DP Out"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 1
                2. "BT A2DP Headphones"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_HEADPHONES, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 2
                3. "BT A2DP Speaker"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_SPEAKER, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 3
               - maxOpenCount: 1; curOpenCount: 0
               - maxActiveCount: 1; curActiveCount: 0
               - recommendedMuteDurationMs: 0 ms
               - mixerBehaviors: 0
              2. "hearing aid output"; 0x0000 (AUDIO_OUTPUT_FLAG_NONE)
                 Port Hal ID: 6
               - Profiles (1):
                  1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                     sampling rates: 16000, 24000
                     channel masks: 0x0003
                     AUDIO_ENCAPSULATION_TYPE_NONE
               - Supported devices (1):
                1. "BT Hearing Aid Out"; {AUDIO_DEVICE_OUT_HEARING_AID, @:}
                   Encapsulation modes: 0, metadata types: 0
                   Port Hal ID: 4
               - maxOpenCount: 1; curOpenCount: 0
               - maxActiveCount: 1; curActiveCount: 0
               - recommendedMuteDurationMs: 0 ms
           - Declared devices (4):
            1. "BT A2DP Out"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP, @:}
               Encapsulation modes: 0, metadata types: 0
               Port Hal ID: 1
             - Profiles (1):
                1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                   sampling rates: 44100, 48000, 88200, 96000, 192000
                   channel masks: 0x0003
                   AUDIO_ENCAPSULATION_TYPE_NONE
            2. "BT A2DP Headphones"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_HEADPHONES, @:}
               Encapsulation modes: 0, metadata types: 0
               Port Hal ID: 2
             - Profiles (1):
                1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                   sampling rates: 44100, 48000, 88200, 96000, 192000
                   channel masks: 0x0003
                   AUDIO_ENCAPSULATION_TYPE_NONE
            3. "BT A2DP Speaker"; {AUDIO_DEVICE_OUT_BLUETOOTH_A2DP_SPEAKER, @:}
               Encapsulation modes: 0, metadata types: 0
               Port Hal ID: 3
             - Profiles (1):
                1. ""; AUDIO_FORMAT_PCM_16_BIT (0x1)
                   sampling rates: 44100, 48000, 88200, 96000, 192000
                   channel masks: 0x0003
                   AUDIO_ENCAPSULATION_TYPE_NONE
            4. "BT Hearing Aid Out"; {AUDIO_DEVICE_OUT_HEARING_AID, @:}
               Encapsulation modes: 0, metadata types: 0
               Port Hal ID: 4
             - Profiles (1):
                1. ""; [dynamic format][dynamic channels][dynamic rates]; AUDIO_FORMAT_DEFAULT (0x0)
                   AUDIO_ENCAPSULATION_TYPE_NONE
           - Audio Routes (4):
              1. Mix; Sink: "BT A2DP Out"
                 Sources: "a2dp output"
              2. Mix; Sink: "BT A2DP Headphones"
                 Sources: "a2dp output"
              3. Mix; Sink: "BT A2DP Speaker"
                 Sources: "a2dp output"
              4. Mix; Sink: "BT Hearing Aid Out"
                 Sources: "hearing aid output"

         Outputs (16):
         Outputs (16):
          - Output 13 dump:
               sampling rates: 192000
                AUDIO_DEVICE_OUT_BLUETOOTH_A2DP
        """.trimIndent()
    }
}
