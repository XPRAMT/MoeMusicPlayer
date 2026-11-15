package com.moemusicplayer.mediaindex

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UsbExclusiveRulesTest {
    private val usable = UsbExclusiveRules.Facts(
        enabled = true,
        chosenKind = "usb",
        deviceAttached = true,
        permitted = true,
        encoding = UsbExclusiveRules.ENCODING_PCM_FLOAT,
        trackFallback = null,
        unsupported = null,
    )

    private fun usbFacts(id: Int, name: String) = OutputDeviceFacts(
        id = id,
        type = AudioOutputRules.TYPE_USB_DEVICE,
        productName = name,
        address = "card=1;device=0",
        sampleRates = listOf(44_100, 48_000),
        channelCounts = listOf(2),
        encodings = emptyList(),
    )

    private val speaker = OutputDeviceFacts(2, AudioOutputRules.TYPE_BUILTIN_SPEAKER, "Phone", "", emptyList(), emptyList(), emptyList())

    @Test
    fun theUsbOutputIsChosenOnlyWhenEverythingAllowsIt() {
        assertEquals(UsbExclusiveRules.Choice.Usb, UsbExclusiveRules.choose(usable))
        for (encoding in listOf(2, 4, 21, 22)) {
            assertEquals(UsbExclusiveRules.Choice.Usb, UsbExclusiveRules.choose(usable.copy(encoding = encoding)))
        }
    }

    @Test
    fun sharedModeANonUsbChoiceOrNoUsbDeviceTakeTheAudioTrackPathSilently() {
        val silent = UsbExclusiveRules.Choice.AudioTrack(null)
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(enabled = false)))
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(enabled = false, chosenKind = null)))
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(chosenKind = "bluetooth")))
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(chosenKind = "speaker")))
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(deviceAttached = false)))
        assertEquals(silent, UsbExclusiveRules.choose(usable.copy(chosenKind = null, deviceAttached = false)))
    }

    @Test
    fun theSystemDefaultInTheExclusiveModePlaysOnTheUsbDevice() {
        assertEquals(UsbExclusiveRules.Choice.Usb, UsbExclusiveRules.choose(usable.copy(chosenKind = null)))
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("未取得 USB 權限"),
            UsbExclusiveRules.choose(usable.copy(chosenKind = null, permitted = false)),
        )
    }

    private val sonyUsb = UsbExclusiveRules.UsbDeviceFacts("/dev/bus/usb/001/002", "Sony Audio")
    private val ka3Usb = UsbExclusiveRules.UsbDeviceFacts("/dev/bus/usb/001/003", "KA3")
    private val sonyChoice = OutputDevicePreference("usb", "Sony Audio", null)
    private val speakerChoice = OutputDevicePreference("speaker", "", null)
    private val headsetChoice = OutputDevicePreference("bluetooth", "WH-1000XM5", "AA:BB:CC:DD:EE:FF")

    @Test
    fun theRoutingTable() {
        fun exclusive(chosen: OutputDevicePreference?, devices: List<UsbExclusiveRules.UsbDeviceFacts>) =
            UsbExclusiveRules.route(UsbExclusiveRules.Wish(true, chosen), devices)
        val shared = UsbExclusiveRules.Route.Shared(noUsbDevice = false)
        val noUsb = UsbExclusiveRules.Route.Shared(noUsbDevice = true)
        // System default with a USB audio device attached: exclusive on it, on the first one when there are several.
        assertEquals(UsbExclusiveRules.Route.Exclusive(sonyUsb), exclusive(null, listOf(sonyUsb)))
        assertEquals(UsbExclusiveRules.Route.Exclusive(sonyUsb), exclusive(null, listOf(sonyUsb, ka3Usb)))
        // A USB device, attached: exclusive on that one.
        assertEquals(UsbExclusiveRules.Route.Exclusive(sonyUsb), exclusive(sonyChoice, listOf(ka3Usb, sonyUsb)))
        // The speaker, Bluetooth, anything that is not USB: shared on it, whatever USB is attached.
        assertEquals(shared, exclusive(speakerChoice, listOf(sonyUsb)))
        assertEquals(shared, exclusive(headsetChoice, listOf(sonyUsb, ka3Usb)))
        assertEquals(shared, exclusive(headsetChoice, emptyList()))
        // The system default or a USB device with no USB audio device attached: shared as chosen, with the hint.
        assertEquals(noUsb, exclusive(null, emptyList()))
        assertEquals(noUsb, exclusive(sonyChoice, emptyList()))
        // The shared mode: shared, no USB at all.
        assertEquals(shared, UsbExclusiveRules.route(UsbExclusiveRules.Wish(false, null), listOf(sonyUsb)))
        assertEquals(shared, UsbExclusiveRules.route(UsbExclusiveRules.Wish(false, sonyChoice), listOf(sonyUsb)))
        assertEquals(sonyUsb.key, UsbExclusiveRules.target(UsbExclusiveRules.Wish(true, null), listOf(sonyUsb)))
        assertNull(UsbExclusiveRules.target(UsbExclusiveRules.Wish(true, headsetChoice), listOf(sonyUsb)))
    }

    @Test
    fun unpluggingThePlayingUsbDeviceHandsItBackAndGoesOnShared() {
        val wish = UsbExclusiveRules.Wish(true, null)
        assertTrue(UsbExclusiveRules.usbDevicesChanged(wish, listOf(sonyUsb), emptyList()))
        val target = UsbExclusiveRules.target(wish, emptyList())
        assertNull(target)
        assertEquals(
            UsbExclusiveRules.OutputChange(handBack = true, newOutput = true),
            UsbExclusiveRules.outputChange(liveOn = sonyUsb.key, claimed = sonyUsb.key, target = target, hasOutput = true),
        )
        // The USB output already failed and an AudioTrack plays: nothing more to re-create.
        assertEquals(
            UsbExclusiveRules.OutputChange(handBack = false, newOutput = false),
            UsbExclusiveRules.outputChange(liveOn = null, claimed = null, target = target, hasOutput = true),
        )
    }

    @Test
    fun attachingAUsbDeviceInTheExclusiveModeGoesExclusiveNow() {
        val wish = UsbExclusiveRules.Wish(true, null)
        assertTrue(UsbExclusiveRules.usbDevicesChanged(wish, emptyList(), listOf(sonyUsb)))
        assertEquals(
            UsbExclusiveRules.OutputChange(handBack = false, newOutput = true),
            UsbExclusiveRules.outputChange(liveOn = null, claimed = null, target = sonyUsb.key, hasOutput = true),
        )
        // A second device attached behind the first: the first one stays.
        assertFalse(UsbExclusiveRules.usbDevicesChanged(wish, listOf(sonyUsb), listOf(sonyUsb, ka3Usb)))
        // Shared mode, or a non-USB device chosen: USB devices coming and going change nothing.
        assertFalse(UsbExclusiveRules.usbDevicesChanged(UsbExclusiveRules.Wish(false, null), emptyList(), listOf(sonyUsb)))
        assertFalse(UsbExclusiveRules.usbDevicesChanged(UsbExclusiveRules.Wish(true, headsetChoice), emptyList(), listOf(sonyUsb)))
        assertFalse(UsbExclusiveRules.usbDevicesChanged(wish, listOf(sonyUsb), listOf(sonyUsb)))
    }

    @Test
    fun aFallbackSaysWhyAndWhetherARetryCanHelp() {
        // No permission yet: transient (retried when the permission is granted).
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("未取得 USB 權限", permanent = false),
            UsbExclusiveRules.choose(usable.copy(permitted = false)),
        )
        // A fallback of the track keeps it shared, with its own class.
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("USB 音訊裝置不支援 705600 Hz", permanent = true),
            UsbExclusiveRules.choose(usable.copy(trackFallback = UsbExclusiveRules.TrackFallback.permanent("USB 音訊裝置不支援 705600 Hz"))),
        )
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("USB 音訊裝置中斷", permanent = false),
            UsbExclusiveRules.choose(usable.copy(trackFallback = UsbExclusiveRules.TrackFallback.transient("USB 音訊裝置中斷"))),
        )
        // Not PCM and the descriptors' refusal: permanent.
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("不是 PCM 音訊", permanent = true),
            UsbExclusiveRules.choose(usable.copy(encoding = 5)),
        )
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("USB 音訊裝置沒有 6 聲道的 PCM 格式", permanent = true),
            UsbExclusiveRules.choose(usable.copy(unsupported = "USB 音訊裝置沒有 6 聲道的 PCM 格式")),
        )
        // Descriptors that could not be read: transient.
        assertEquals(
            UsbExclusiveRules.Choice.AudioTrack("無法讀取 USB 描述元", permanent = false),
            UsbExclusiveRules.choose(usable.copy(unsupported = "無法讀取 USB 描述元", unsupportedPermanent = false)),
        )
        assertEquals(
            UsbExclusiveRules.TrackFallback.permanent("不是 PCM 音訊"),
            UsbExclusiveRules.fallbackOf(UsbExclusiveRules.choose(usable.copy(encoding = 5))),
        )
        assertNull(UsbExclusiveRules.fallbackOf(UsbExclusiveRules.Choice.AudioTrack(null)))
        assertNull(UsbExclusiveRules.fallbackOf(UsbExclusiveRules.Choice.Usb))
    }

    @Test
    fun theFallbackClassFeedsTheSharedRetryRule() {
        assertEquals(OutputRetryRules.FailureClass.NONE, UsbExclusiveRules.failureClass(null))
        assertEquals(
            OutputRetryRules.FailureClass.TRANSIENT,
            UsbExclusiveRules.failureClass(UsbExclusiveRules.TrackFallback.transient("USB 音訊裝置中斷")),
        )
        assertEquals(
            OutputRetryRules.FailureClass.PERMANENT,
            UsbExclusiveRules.failureClass(UsbExclusiveRules.TrackFallback.permanent("不是 PCM 音訊")),
        )
        assertNull(UsbExclusiveRules.retryState(null, 0))
        assertEquals("permanent", UsbExclusiveRules.retryState(UsbExclusiveRules.TrackFallback.permanent("x"), 0))
        assertEquals("waiting", UsbExclusiveRules.retryState(UsbExclusiveRules.TrackFallback.transient("x"), 2))
        assertEquals(
            "exhausted",
            UsbExclusiveRules.retryState(UsbExclusiveRules.TrackFallback.transient("x"), OutputRetryRules.MAX_AUTO_FAILURES),
        )
    }

    @Test
    fun aTransientFallbackIsRetriedByTheRuleAndAPermanentOneOnlyOnSettingOrTrack() {
        val tracker = OutputRetryRules.RetryTracker()
        val transient = UsbExclusiveRules.failureClass(UsbExclusiveRules.TrackFallback.transient("USB 音訊裝置中斷"))
        // A device event: after the settle wait, once.
        tracker.onTrigger(OutputRetryRules.Trigger.DEVICES_CHANGED, 0, transient, true, false)
        assertEquals(OutputRetryRules.Action.defer(OutputRetryRules.SETTLE_MS), tracker.poll(0))
        assertEquals(OutputRetryRules.Action.RETRY_NOW, tracker.poll(OutputRetryRules.SETTLE_MS))
        tracker.onAttempt(false, OutputRetryRules.SETTLE_MS)
        assertEquals(OutputRetryRules.Action.STOP, tracker.poll(OutputRetryRules.SETTLE_MS + 10))
        // Resume (a user trigger): at once.
        tracker.onTrigger(OutputRetryRules.Trigger.RESUME, 5_000, transient, true, false)
        assertEquals(OutputRetryRules.Action.RETRY_NOW, tracker.poll(5_000))
        // A permanent fallback is never retried on a device event, nor on resume.
        val permanent = UsbExclusiveRules.failureClass(UsbExclusiveRules.TrackFallback.permanent("不是 PCM 音訊"))
        tracker.onTrigger(OutputRetryRules.Trigger.DEVICES_CHANGED, 10_000, permanent, true, false)
        assertEquals(OutputRetryRules.Action.STOP, tracker.poll(20_000))
        tracker.onTrigger(OutputRetryRules.Trigger.RESUME, 30_000, permanent, true, false)
        assertEquals(OutputRetryRules.Action.STOP, tracker.poll(30_000))
    }

    @Test
    fun aRetryTakesTheDeviceOnlyWhenTheThreeChecksPass() {
        // A transient fallback of the track is left out: the checks are about the device and the format.
        val failed = usable.copy(trackFallback = UsbExclusiveRules.TrackFallback.transient("USB 音訊裝置中斷"))
        assertEquals(UsbExclusiveRules.Precheck.Pass, UsbExclusiveRules.precheck(failed))
        assertEquals(
            UsbExclusiveRules.Precheck.Fail(UsbExclusiveRules.TrackFallback.transient("未取得 USB 權限")),
            UsbExclusiveRules.precheck(failed.copy(permitted = false)),
        )
        assertEquals(
            UsbExclusiveRules.Precheck.Fail(UsbExclusiveRules.TrackFallback.permanent("USB 音訊裝置不支援 705600 Hz")),
            UsbExclusiveRules.precheck(failed.copy(unsupported = "USB 音訊裝置不支援 705600 Hz")),
        )
        assertEquals(
            UsbExclusiveRules.Precheck.Fail(UsbExclusiveRules.TrackFallback.transient("無法讀取 USB 描述元")),
            UsbExclusiveRules.precheck(failed.copy(unsupported = "無法讀取 USB 描述元", unsupportedPermanent = false)),
        )
        // Unplugged, or the route is no longer exclusive: nothing to retry.
        assertEquals(UsbExclusiveRules.Precheck.NotExclusive, UsbExclusiveRules.precheck(failed.copy(deviceAttached = false)))
        assertEquals(UsbExclusiveRules.Precheck.NotExclusive, UsbExclusiveRules.precheck(failed.copy(enabled = false)))
    }

    @Test
    fun theUsbDeviceIsFoundByItsProductNameOrAsTheOnlyOne() {
        val sony = UsbExclusiveRules.UsbDeviceFacts("/dev/bus/usb/001/002", "Sony Audio")
        val other = UsbExclusiveRules.UsbDeviceFacts("/dev/bus/usb/001/003", "KA3")
        assertEquals(sony, UsbExclusiveRules.pickDevice(" sony audio ", listOf(other, sony)))
        assertEquals(other, UsbExclusiveRules.pickDevice("USB-Audio - KA3", listOf(other)))
        assertNull(UsbExclusiveRules.pickDevice("Unknown", listOf(other, sony)))
        assertNull(UsbExclusiveRules.pickDevice("Sony Audio", emptyList()))
        val unnamed = UsbExclusiveRules.UsbDeviceFacts("/dev/bus/usb/001/004", null)
        assertEquals(unnamed, UsbExclusiveRules.pickDevice("Sony Audio", listOf(unnamed)))
    }

    @Test
    fun theHeldDeviceStaysListedAndKeepsItsPin() {
        val held = usbFacts(31, "Sony Audio")
        val preference = AudioOutputRules.identityOf(held)!!
        // Android removed it while the app drives it: it is listed as it was.
        assertEquals(listOf(speaker, held), UsbExclusiveRules.withHeld(listOf(speaker), held))
        assertEquals(held, AudioOutputRules.find(preference, UsbExclusiveRules.withHeld(listOf(speaker), held)))
        // Back with Android (another id): not listed twice.
        val back = usbFacts(40, "Sony Audio")
        assertEquals(listOf(speaker, back), UsbExclusiveRules.withHeld(listOf(speaker, back), held))
        assertEquals(listOf(speaker), UsbExclusiveRules.withHeld(listOf(speaker), null))
        assertTrue(UsbExclusiveRules.keepsPin(preference, held))
        assertFalse(UsbExclusiveRules.keepsPin(preference, null))
        assertFalse(UsbExclusiveRules.keepsPin(null, held))
        assertFalse(UsbExclusiveRules.keepsPin(OutputDevicePreference("usb", "KA3", null), held))
    }

    @Test
    fun ringSizeAndPositionMath() {
        assertEquals(11_025, UsbExclusiveRules.ringFrames(44_100))
        assertEquals(96_000, UsbExclusiveRules.ringFrames(384_000))
        assertEquals(1, UsbExclusiveRules.ringFrames(0))
        assertEquals(1_000_000L, UsbExclusiveRules.framesToUs(44_100, 44_100))
        assertEquals(22L, UsbExclusiveRules.framesToUs(1, 44_100))
        assertEquals(0L, UsbExclusiveRules.framesToUs(100, 0))
        assertEquals(111_848_106_640L, UsbExclusiveRules.framesToUs(42_949_672_950L, 384_000))
    }

    @Test
    fun aChangeOfTheModeOrDeviceReCreatesTheOutputOnlyWhereItShouldPlayChanges() {
        val usb = listOf(sonyUsb)
        fun change(
            before: UsbExclusiveRules.Wish,
            after: UsbExclusiveRules.Wish,
            hasOutput: Boolean = true,
            devices: List<UsbExclusiveRules.UsbDeviceFacts> = usb,
        ): UsbExclusiveRules.OutputChange {
            // What plays now follows the wish before (the USB output when it routed there).
            val now = UsbExclusiveRules.target(before, devices)
            return UsbExclusiveRules.outputChange(now, now, UsbExclusiveRules.target(after, devices), hasOutput)
        }
        val none = UsbExclusiveRules.OutputChange(handBack = false, newOutput = false)
        val both = UsbExclusiveRules.OutputChange(handBack = true, newOutput = true)
        val renew = UsbExclusiveRules.OutputChange(handBack = false, newOutput = true)
        fun wish(enabled: Boolean, chosen: OutputDevicePreference?) = UsbExclusiveRules.Wish(enabled, chosen)

        // To exclusive while a track plays on the USB device through Android: a new output, now the app's own.
        assertEquals(renew, change(wish(false, sonyChoice), wish(true, sonyChoice)))
        // To exclusive with the system default chosen and a USB device attached: the same.
        assertEquals(renew, change(wish(false, null), wish(true, null)))
        // To shared: the device goes back and the track goes on through an AudioTrack.
        assertEquals(both, change(wish(true, sonyChoice), wish(false, sonyChoice)))
        assertEquals(both, change(wish(true, null), wish(false, null)))
        // Exclusive, to the speaker or Bluetooth: at once to that device, shared; the USB device goes back.
        assertEquals(both, change(wish(true, sonyChoice), wish(true, speakerChoice)))
        assertEquals(both, change(wish(true, null), wish(true, headsetChoice)))
        // Exclusive, from Bluetooth to the system default or the USB device: exclusive now.
        assertEquals(renew, change(wish(true, headsetChoice), wish(true, null)))
        assertEquals(renew, change(wish(true, headsetChoice), wish(true, sonyChoice)))
        // Another USB device: hand back and re-create.
        val two = listOf(sonyUsb, ka3Usb)
        assertEquals(both, change(wish(true, sonyChoice), wish(true, OutputDevicePreference("usb", "KA3", null)), devices = two))
        // The system default and the USB device it plays on: the same device, nothing to do.
        assertEquals(none, change(wish(true, null), wish(true, sonyChoice)))
        assertEquals(none, change(wish(true, sonyChoice), wish(true, null)))
        // Nothing to do: shared to shared (the router re-pins the AudioTrack), exclusive without any USB device.
        assertEquals(none, change(wish(true, headsetChoice), wish(true, speakerChoice)))
        assertEquals(none, change(wish(false, headsetChoice), wish(true, headsetChoice)))
        assertEquals(none, change(wish(false, sonyChoice), wish(false, null)))
        assertEquals(none, change(wish(false, null), wish(true, null), devices = emptyList()))
        // No track loaded: the device still goes back, but there is no output to re-create.
        assertEquals(
            UsbExclusiveRules.OutputChange(handBack = true, newOutput = false),
            change(wish(true, sonyChoice), wish(false, sonyChoice), hasOutput = false),
        )
        assertEquals(none, change(wish(false, sonyChoice), wish(true, sonyChoice), hasOutput = false))
    }

    @Test
    fun theExclusiveDeviceOfAChoice() {
        assertEquals(sonyUsb, UsbExclusiveRules.pickExclusiveDevice(null, listOf(sonyUsb, ka3Usb)))
        assertEquals(ka3Usb, UsbExclusiveRules.pickExclusiveDevice(OutputDevicePreference("usb", "KA3", null), listOf(sonyUsb, ka3Usb)))
        assertNull(UsbExclusiveRules.pickExclusiveDevice(speakerChoice, listOf(sonyUsb)))
        assertNull(UsbExclusiveRules.pickExclusiveDevice(null, emptyList()))
    }

    @Test
    fun onlyPlainPcmConfigsCanGoToTheUsbOutput() {
        assertTrue(UsbExclusiveRules.takesConfig(UsbExclusiveRules.ENCODING_PCM_FLOAT, false, false, false))
        assertTrue(UsbExclusiveRules.takesConfig(UsbExclusiveRules.ENCODING_PCM_16BIT, false, false, false))
        assertFalse(UsbExclusiveRules.takesConfig(5, false, false, false))
        assertFalse(UsbExclusiveRules.takesConfig(UsbExclusiveRules.ENCODING_PCM_FLOAT, true, false, false))
        assertFalse(UsbExclusiveRules.takesConfig(UsbExclusiveRules.ENCODING_PCM_FLOAT, false, true, false))
        assertFalse(UsbExclusiveRules.takesConfig(UsbExclusiveRules.ENCODING_PCM_FLOAT, false, false, true))
    }

    @Test
    fun everyDecisionIsLoggedWithItsReasonAndFacts() {
        val facts = usable.copy(
            rate = 48_000,
            channels = 2,
            source = UsbExclusiveRules.Source(16, false),
            device = "/dev/bus/usb/002/002",
        )
        assertEquals(
            "USB exclusive: getOutputConfig → USB: every check passed; mode=exclusive chosen=usb " +
                "device=/dev/bus/usb/002/002 deviceAttached=true permitted=true encoding=4 rate=48000 channels=2 " +
                "sourceBits=16 dsd=false nativeDsd=false convertedFrom=0 trackFallback=null unsupported=null",
            UsbExclusiveRules.decisionLog("getOutputConfig", facts, UsbExclusiveRules.choose(facts)),
        )
        val off = facts.copy(enabled = false)
        assertTrue(
            UsbExclusiveRules.decisionLog("getAudioOutput", off, UsbExclusiveRules.choose(off))
                .startsWith("USB exclusive: getAudioOutput → AudioTrack: shared mode; mode=shared"),
        )
        val unsupported = facts.copy(unsupported = "USB 音訊裝置不支援 705600 Hz")
        assertTrue(
            UsbExclusiveRules.decisionLog("getAudioOutput", unsupported, UsbExclusiveRules.choose(unsupported))
                .startsWith("USB exclusive: getAudioOutput → AudioTrack (USB 音訊裝置不支援 705600 Hz): the device cannot take the format;"),
        )
        // The reasons follow the order of the choice.
        val systemDefault = facts.copy(chosenKind = null)
        assertEquals("every check passed", UsbExclusiveRules.explain(systemDefault))
        assertTrue(
            UsbExclusiveRules.decisionLog("getAudioOutput", systemDefault, UsbExclusiveRules.choose(systemDefault))
                .contains("mode=exclusive chosen=system default device=/dev/bus/usb/002/002"),
        )
        assertEquals("chosen output is not USB (bluetooth), shared", UsbExclusiveRules.explain(facts.copy(chosenKind = "bluetooth")))
        assertEquals(
            "no USB audio device attached for system default, shared",
            UsbExclusiveRules.explain(facts.copy(chosenKind = null, deviceAttached = false)),
        )
        assertEquals("no USB audio device attached for usb, shared", UsbExclusiveRules.explain(facts.copy(deviceAttached = false)))
        assertEquals("no USB permission", UsbExclusiveRules.explain(facts.copy(permitted = false)))
        assertEquals(
            "this track already fell back (transient, waiting for a retry)",
            UsbExclusiveRules.explain(facts.copy(trackFallback = UsbExclusiveRules.TrackFallback.transient("x"))),
        )
        assertEquals(
            "this track already fell back (permanent)",
            UsbExclusiveRules.explain(facts.copy(trackFallback = UsbExclusiveRules.TrackFallback.permanent("x"))),
        )
        assertEquals("encoding 5 is not linear PCM", UsbExclusiveRules.explain(facts.copy(encoding = 5)))
    }

    private fun ask(
        enabled: Boolean = true,
        chosen: OutputDevicePreference? = null,
        devices: List<UsbExclusiveRules.UsbDeviceFacts> = listOf(sonyUsb),
        permitted: Set<String> = emptySet(),
        refused: Set<String> = emptySet(),
        foreground: Boolean = true,
        inFlight: Boolean = false,
    ) = UsbExclusiveRules.AskFacts(UsbExclusiveRules.Wish(enabled, chosen), devices, permitted, refused, foreground, inFlight)

    @Test
    fun anUnpermittedTargetIsAskedForInTheExclusiveModeInTheForeground() {
        assertEquals(sonyUsb.key, UsbExclusiveRules.autoRequestTarget(ask()))
        // A chosen USB device: that one, not the first.
        assertEquals(
            ka3Usb.key,
            UsbExclusiveRules.autoRequestTarget(ask(chosen = OutputDevicePreference("usb", "KA3", null), devices = listOf(sonyUsb, ka3Usb))),
        )
    }

    @Test
    fun nothingIsAskedWhenThereIsNothingToAsk() {
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(enabled = false)))
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(devices = emptyList())))
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(permitted = setOf(sonyUsb.key))))
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(chosen = OutputDevicePreference("speaker", "Phone", null))))
        // The permission of a device the choice does not play on is not asked.
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(chosen = OutputDevicePreference("usb", "Sony Audio", null), devices = listOf(sonyUsb, ka3Usb), permitted = setOf(sonyUsb.key))))
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(inFlight = true)))
    }

    @Test
    fun theForegroundIsTheProcessImportance() {
        assertTrue(UsbExclusiveRules.isForegroundImportance(100)) // IMPORTANCE_FOREGROUND
        assertFalse(UsbExclusiveRules.isForegroundImportance(125)) // FOREGROUND_SERVICE: only the playback service
        assertFalse(UsbExclusiveRules.isForegroundImportance(150)) // TOP_SLEEPING
        assertFalse(UsbExclusiveRules.isForegroundImportance(200)) // VISIBLE
        assertFalse(UsbExclusiveRules.isForegroundImportance(400)) // CACHED
    }

    @Test
    fun everySkipReasonIsNamed() {
        fun reason(facts: UsbExclusiveRules.AskFacts) = (UsbExclusiveRules.decideAsk(facts) as UsbExclusiveRules.AskDecision.Skip).reason
        assertEquals(UsbExclusiveRules.SkipReason.BACKGROUND, reason(ask(foreground = false)))
        assertEquals(UsbExclusiveRules.SkipReason.IN_FLIGHT, reason(ask(inFlight = true)))
        assertEquals(UsbExclusiveRules.SkipReason.NO_TARGET, reason(ask(enabled = false)))
        assertEquals(UsbExclusiveRules.SkipReason.NO_TARGET, reason(ask(devices = emptyList())))
        assertEquals(UsbExclusiveRules.SkipReason.PERMITTED, reason(ask(permitted = setOf(sonyUsb.key))))
        assertEquals(UsbExclusiveRules.SkipReason.REFUSED, reason(ask(refused = setOf(sonyUsb.key))))
        // The background wins over every other reason.
        assertEquals(UsbExclusiveRules.SkipReason.BACKGROUND, reason(ask(foreground = false, inFlight = true, permitted = setOf(sonyUsb.key))))
        assertEquals(UsbExclusiveRules.AskDecision.Ask(sonyUsb.key), UsbExclusiveRules.decideAsk(ask()))
    }

    @Test
    fun theDecisionLineStatesTheFactsAndTheOutcome() {
        val facts = ask(foreground = false)
        val line = UsbExclusiveRules.decisionLine("attach", facts, UsbExclusiveRules.decideAsk(facts))
        assertEquals(
            "USB exclusive: auto-ask check (trigger=attach) mode=exclusive chosen=systemDefault target=${sonyUsb.key} " +
                "permitted=false refused=false foreground=false inFlight=false -> skip (background)",
            line,
        )
        val asking = ask()
        assertTrue(UsbExclusiveRules.decisionLine("mode", asking, UsbExclusiveRules.decideAsk(asking)).endsWith("-> ask"))
    }

    @Test
    fun theRequestWaitsForTheForeground() {
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(foreground = false)))
        // Back in the foreground, the same facts ask.
        assertEquals(sonyUsb.key, UsbExclusiveRules.autoRequestTarget(ask(foreground = true)))
    }

    @Test
    fun aRefusedDeviceIsNotAskedAgainUntilItIsAttachedAgain() {
        val refused = UsbExclusiveRules.refusedAfterAnswer(emptySet(), sonyUsb.key, granted = false)
        assertEquals(setOf(sonyUsb.key), refused)
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(refused = refused)))
        // Still attached: the refusal stays.
        assertEquals(refused, UsbExclusiveRules.pruneRefused(refused, listOf(sonyUsb, ka3Usb)))
        // Unplugged: forgotten, so attached again it is asked.
        val afterUnplug = UsbExclusiveRules.pruneRefused(refused, listOf(ka3Usb))
        assertEquals(emptySet<String>(), afterUnplug)
        assertEquals(sonyUsb.key, UsbExclusiveRules.autoRequestTarget(ask(refused = afterUnplug)))
        // Another device is not affected by a refusal of the first.
        assertEquals(
            ka3Usb.key,
            UsbExclusiveRules.autoRequestTarget(ask(chosen = OutputDevicePreference("usb", "KA3", null), devices = listOf(sonyUsb, ka3Usb), refused = refused)),
        )
    }

    @Test
    fun aGrantForgetsTheRefusalAndStopsTheAsking() {
        val refused = setOf(sonyUsb.key)
        assertEquals(emptySet<String>(), UsbExclusiveRules.refusedAfterAnswer(refused, sonyUsb.key, granted = true))
        assertNull(UsbExclusiveRules.autoRequestTarget(ask(permitted = setOf(sonyUsb.key), refused = refused)))
    }

    @Test
    fun theSourceKeepsOnlyRealBitDepths() {
        assertEquals(UsbExclusiveRules.Source(16, false), UsbExclusiveRules.sourceOf(16, false))
        assertEquals(UsbExclusiveRules.Source(0, false), UsbExclusiveRules.sourceOf(0, false))
        assertEquals(UsbExclusiveRules.Source(0, false), UsbExclusiveRules.sourceOf(null, false))
        assertEquals(UsbExclusiveRules.Source(0, true), UsbExclusiveRules.sourceOf(1, true))
        assertEquals(UsbExclusiveRules.Source(0, false), UsbExclusiveRules.sourceOf(64, false))
    }

    @Test
    fun a_noisy_right_after_our_own_claim_or_hand_back_is_ignored() {
        // Nothing claimed or handed back yet: a noisy is a real unplug.
        assertFalse(UsbExclusiveRules.noisyFromOwnHandOver(10_000L, null))
        assertTrue(UsbExclusiveRules.noisyFromOwnHandOver(10_000L, 10_000L))
        assertTrue(UsbExclusiveRules.noisyFromOwnHandOver(13_000L, 10_000L))
        assertFalse(UsbExclusiveRules.noisyFromOwnHandOver(13_001L, 10_000L))
        // A clock that went backwards is not ours.
        assertFalse(UsbExclusiveRules.noisyFromOwnHandOver(9_999L, 10_000L))
    }
}
