package com.moemusicplayer.mediaindex

import com.moemusicplayer.mediaindex.BluetoothRateRules.HelperRequest
import com.moemusicplayer.mediaindex.BluetoothRateRules.HelperResult
import com.moemusicplayer.mediaindex.BluetoothRateRules.Plan
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BluetoothRateControllerTest {
    private val address = "AA:BB:CC:DD:EE:FF"
    private val ldac = 1 or 2 or 4 or 8

    private class FakeStore : BluetoothRateStore {
        val saved = LinkedHashMap<String, BluetoothRateRules.SavedRate>()
        override fun all(): Map<String, BluetoothRateRules.SavedRate> = LinkedHashMap(saved)
        override fun put(address: String, saved: BluetoothRateRules.SavedRate) { this.saved[address] = saved }
        override fun remove(address: String) { saved.remove(address) }
    }

    private class FakeScheduler : BluetoothRateScheduler {
        val tasks = ArrayList<Pair<Long, () -> Unit>>()
        override fun schedule(delayMs: Long, task: () -> Unit) { tasks.add(delayMs to task) }
        fun runAll() {
            while (tasks.isNotEmpty()) tasks.removeAt(0).second()
        }
    }

    private class FakeBackend(var answer: (HelperRequest) -> HelperResult) : BluetoothRateBackend {
        val calls = ArrayList<HelperRequest>()
        override fun run(request: HelperRequest, timeoutMs: Long): HelperResult {
            calls.add(request)
            return answer(request)
        }
    }

    private class Fixture(val backend: FakeBackend) {
        var now = 100_000L
        var enabled = true
        var source = MixerRateRules.Source.ROOT
        var state: BluetoothCodecState? = null
        var heard = true
        val awaited = ArrayList<Int>()
        val logs = ArrayList<String>()
        val store = FakeStore()
        val scheduler = FakeScheduler()
        val env = object : BluetoothRateEnvironment {
            override fun nowMs() = now
            override fun settingEnabled() = enabled
            override fun androidSupported() = true
            override fun source() = source
            override fun backend(source: MixerRateRules.Source) = if (source == MixerRateRules.Source.PLATFORM) null else backend
            override fun codecState(address: String) = state
            override fun awaitRate(address: String, rateFlag: Int, timeoutMs: Long): Boolean {
                awaited.add(rateFlag)
                return heard
            }
            override fun log(message: String) { logs.add(message) }
        }
        val controller = BluetoothRateController(env, store, scheduler)
    }

    private fun request(hz: Int?, address: String? = this.address, usb: Boolean = false, dsd: Boolean = false, port: Int? = null, load: Long? = null) =
        BluetoothRateRequest(address, usb, dsd, hz, port, load)

    @Test fun aNewSongOnTheSameAudioTrackIsFollowedWhenTheSystemRateChangedAndLeftAloneWhenNot() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        assertEquals(Plan.Ask, f.controller.process(request(44_100, port = 5, load = 1)))
        f.state = BluetoothCodecState(4, 1, ldac)
        // Load 2 keeps AudioTrack 5 and the same 44.1 kHz thread: nothing to do, no helper call.
        assertEquals(Plan.Skip(BluetoothRateRules.SkipReason.UNCHANGED), f.controller.process(request(44_100, port = 5, load = 2)))
        // Load 3 keeps AudioTrack 5 but the system now mixes at 96 kHz: followed.
        assertEquals(Plan.Ask, f.controller.process(request(96_000, port = 5, load = 3)))
        assertEquals(2, f.backend.calls.size)
    }

    @Test fun atMostTwoSwitchesAreSentForOneLoad() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        assertEquals(Plan.Ask, f.controller.process(request(44_100, port = 1, load = 9)))
        f.state = BluetoothCodecState(4, 1, ldac)
        // Media3 opened a new AudioTrack for the same song: one more follow is allowed.
        assertEquals(Plan.Ask, f.controller.process(request(96_000, port = 2, load = 9)))
        f.state = BluetoothCodecState(4, 8, ldac)
        assertEquals(Plan.Skip(BluetoothRateRules.SkipReason.SAME_TRACK), f.controller.process(request(48_000, port = 3, load = 9)))
        assertEquals(2, f.backend.calls.size)
    }

    @Test fun eachTrackIsFollowedOnceSoASwitchThatReroutesTheTrackDoesNotBounce() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        // Track port 7 plays on a 44.1 kHz thread: switch 48 -> 44.1 kHz.
        assertEquals(Plan.Ask, f.controller.process(request(44_100, port = 7)))
        // The switch reopened the output; the same track now reads 48 kHz: not followed again.
        f.state = BluetoothCodecState(4, 1, ldac)
        assertEquals(Plan.Skip(BluetoothRateRules.SkipReason.SAME_TRACK), f.controller.process(request(48_000, port = 7)))
        assertEquals(1, f.backend.calls.size)
        // The next track (another port) is followed.
        assertEquals(Plan.Ask, f.controller.process(request(96_000, port = 8)))
        assertEquals(2, f.backend.calls.size)
    }

    @Test fun aValueThatNeedsNoSwitchDoesNotUseUpTheTrackAndTurningTheFollowOnAgainForgetsIt() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        assertEquals(Plan.AlreadyOk(2), f.controller.process(request(48_000, port = 3)))
        assertEquals(Plan.Ask, f.controller.process(request(44_100, port = 3)))
        f.controller.forgetFollowedTrack()
        f.state = BluetoothCodecState(4, 1, ldac)
        assertEquals(Plan.Ask, f.controller.process(request(48_000, port = 3)))
    }

    private fun ok(from: Int, to: Int, changed: Boolean = true) = HelperResult.Switched(4, from, to, changed)

    /** The rate a fake helper ends at: a restore's explicit rate, or what the real helper picks from the full LDAC list. */
    private fun rateOf(request: HelperRequest): Int = when (request) {
        is HelperRequest.Set -> request.rateFlag
        is HelperRequest.Follow -> BluetoothRateRules.pickRate(request.systemHz, ldac)!!
        else -> error("unexpected $request")
    }

    @Test fun aBroadcastThatOffersOnlyTheCurrentRateStillLetsTheHelperSwitch() {
        // Tablet 2026-10-31 (LDAC): the app's codec broadcast listed only 96 kHz as selectable, the helper read 44.1-96 kHz.
        // Planning from the broadcast concluded "already at 96 kHz" and the UNCHANGED guard then kept it there.
        val f = Fixture(FakeBackend { request -> ok(8, rateOf(request)) })
        f.state = BluetoothCodecState(4, 8, 8)
        assertEquals(Plan.Ask, f.controller.process(request(44_100, port = 1, load = 1)))
        assertEquals(listOf<HelperRequest>(HelperRequest.Follow(address, 44_100)), f.backend.calls)
        assertEquals(BluetoothRateRules.SavedRate(8, 1), f.store.saved[address])
        assertTrue(f.logs.none { it.contains("already at") })
    }

    @Test fun theHelperFindingNothingToDoIsRememberedAsFollowed() {
        val f = Fixture(FakeBackend { ok(2, 2, changed = false) })
        f.state = BluetoothCodecState(4, 2, 2)
        assertEquals(Plan.Ask, f.controller.process(request(32_000, port = 1, load = 1)))
        assertEquals(Plan.Skip(BluetoothRateRules.SkipReason.UNCHANGED), f.controller.process(request(32_000, port = 2, load = 2)))
        assertEquals(1, f.backend.calls.size)
    }

    @Test fun aKnownStateSwitchesWithAnExplicitRateAndSavesTheOriginal() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        val plan = f.controller.process(request(44_100))
        assertEquals(Plan.Ask, plan)
        assertEquals(listOf<HelperRequest>(HelperRequest.Follow(address, 44_100)), f.backend.calls)
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
        assertEquals(listOf(1), f.awaited)
    }

    @Test fun anUnknownStateLetsTheHelperDecide() {
        val f = Fixture(FakeBackend { ok(2, 8) })
        val plan = f.controller.process(request(96_000))
        assertEquals(Plan.Ask, plan)
        assertEquals(listOf<HelperRequest>(HelperRequest.Follow(address, 96_000)), f.backend.calls)
        assertEquals(BluetoothRateRules.SavedRate(2, 8), f.store.saved[address])
    }

    @Test fun nothingIsCalledWhenTheCodecAlreadyRunsAtTheRate() {
        val f = Fixture(FakeBackend { ok(2, 2) })
        f.state = BluetoothCodecState(4, 2, ldac)
        assertEquals(Plan.AlreadyOk(2), f.controller.process(request(48_000)))
        assertTrue(f.backend.calls.isEmpty())
        assertTrue(f.store.saved.isEmpty())
    }

    @Test fun theOriginalIsKeptFromTheFirstSwitch() {
        val f = Fixture(FakeBackend { request -> if (rateOf(request) == 1) ok(2, 1) else ok(1, 8) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.process(request(44_100))
        f.state = BluetoothCodecState(4, 1, ldac)
        f.controller.process(request(96_000))
        assertEquals(BluetoothRateRules.SavedRate(2, 8), f.store.saved[address])
    }

    @Test fun aHelperThatChangedNothingSavesNothing() {
        val f = Fixture(FakeBackend { ok(2, 2, changed = false) })
        f.controller.process(request(48_000))
        assertTrue(f.store.saved.isEmpty())
        assertTrue(f.awaited.isEmpty())
    }

    @Test fun skippedCasesNeverCallThePrivilegedBackend() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.process(request(44_100, address = null))
        f.controller.process(request(44_100, usb = true))
        f.controller.process(request(44_100, dsd = true))
        f.controller.process(request(null))
        f.source = MixerRateRules.Source.PLATFORM
        f.controller.process(request(44_100))
        f.source = MixerRateRules.Source.ROOT
        f.enabled = false
        f.controller.process(request(44_100))
        assertTrue(f.backend.calls.isEmpty())
    }

    @Test fun aFailureLeavesEverythingAsIsAndTheNextTriggerTriesAgain() {
        var fail = true
        val f = Fixture(FakeBackend { request -> if (fail) HelperResult.Failed("SecurityException") else ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        // No circuit breaker (user decision): failures in a row never stop the feature.
        repeat(5) { f.controller.process(request(44_100)) }
        assertTrue(f.store.saved.isEmpty())
        assertEquals(5, f.backend.calls.size)
        fail = false
        f.controller.process(request(44_100))
        assertEquals(6, f.backend.calls.size)
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
    }

    @Test fun aTimeoutSavesNothingAndIsTriedAgain() {
        val f = Fixture(FakeBackend { HelperResult.TimedOut })
        f.controller.process(request(44_100))
        assertTrue(f.store.saved.isEmpty())
        f.controller.process(request(44_100))
        assertEquals(2, f.backend.calls.size)
    }

    @Test fun anUnconfirmedChangeIsStillRemembered() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.heard = false
        f.controller.process(request(44_100))
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
        assertTrue(f.logs.any { it.contains("not confirmed") })
    }

    // ---- scheduling: once per track, spaced, coalesced ------------------------------------------------------------

    @Test fun requestsInAHurryAreCoalescedIntoTheNewestOne() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.request(request(48_000))
        f.controller.request(request(96_000))
        f.controller.request(request(44_100))
        assertEquals(1, f.scheduler.tasks.size)
        f.scheduler.runAll()
        assertEquals(listOf<HelperRequest>(HelperRequest.Follow(address, 44_100)), f.backend.calls)
    }

    @Test fun twoSwitchesStartAtLeastOneSecondApart() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.request(request(44_100))
        f.scheduler.runAll()
        assertEquals(1, f.backend.calls.size)
        // The next track comes 0.4 s later: scheduled 0.6 s from now, not at once.
        f.now += 400
        f.controller.request(request(96_000))
        assertEquals(600L, f.scheduler.tasks.single().first)
        // If the task fires early it waits for the rest instead of switching.
        f.now += 200
        f.scheduler.tasks.removeAt(0).second()
        assertEquals(1, f.backend.calls.size)
        assertEquals(400L, f.scheduler.tasks.single().first)
        f.now += 400
        f.scheduler.runAll()
        assertEquals(2, f.backend.calls.size)
    }

    @Test fun aSkippedTrackDoesNotUseUpTheInterval() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.request(request(48_000))
        f.scheduler.runAll()
        f.now += 100
        f.controller.request(request(44_100))
        assertEquals(0L, f.scheduler.tasks.single().first)
    }

    @Test fun aDriftAfterTheSwitchIsOnlyCorrectedWhenTheSystemRateChanges() {
        val f = Fixture(FakeBackend { ok(2, 1) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.request(request(44_100))
        f.scheduler.runAll()
        // The user changes the rate in developer options: nothing is scheduled, nothing is called.
        f.state = BluetoothCodecState(4, 8, ldac)
        f.now += 60_000
        f.scheduler.runAll()
        assertEquals(1, f.backend.calls.size)
        // The system rate did not change: nothing is done.
        assertEquals(Plan.Skip(BluetoothRateRules.SkipReason.UNCHANGED), f.controller.process(request(44_100)))
        // It changed: planned from the new state.
        assertEquals(Plan.Ask, f.controller.process(request(48_000)))
    }

    // ---- off, then on again ----------------------------------------------------------------------------------------

    @Test fun offThenOnThenANewTrackFollowsAgainAndTakesTheThenCurrentRateAsTheOriginal() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.state = BluetoothCodecState(4, 2, ldac)
        f.controller.request(request(96_000))
        f.scheduler.runAll()
        assertEquals(BluetoothRateRules.SavedRate(2, 8), f.store.saved[address])
        // Off: the original comes back and the record is gone.
        f.state = BluetoothCodecState(4, 8, ldac)
        f.backend.answer = { request -> ok(8, rateOf(request)) }
        f.controller.restoreAll("follow turned off")
        f.scheduler.runAll()
        assertTrue(f.store.saved.isEmpty())
        assertEquals(HelperRequest.Set(address, 2), f.backend.calls.last())
        // On again; the codec is now at 48 kHz (the original). The next track (44.1 kHz) is followed.
        f.state = BluetoothCodecState(4, 2, ldac)
        f.backend.answer = { request -> ok(2, rateOf(request)) }
        f.now += 2_000
        f.controller.request(request(44_100))
        f.scheduler.runAll()
        assertEquals(HelperRequest.Follow(address, 44_100), f.backend.calls.last())
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
    }

    @Test fun switchingOnWhileATrackPlaysAppliesTheCurrentTracksRateAtOnceAndFollowingContinues() {
        val f = Fixture(FakeBackend { request -> ok(2, rateOf(request)) })
        f.enabled = false
        f.state = BluetoothCodecState(4, 2, ldac)
        // The service asks again with the loaded track as soon as the switch turns on.
        f.enabled = true
        f.controller.request(request(96_000))
        f.scheduler.runAll()
        assertEquals(listOf<HelperRequest>(HelperRequest.Follow(address, 96_000)), f.backend.calls)
        assertEquals(BluetoothRateRules.SavedRate(2, 8), f.store.saved[address])
        // The next track one second later is followed too.
        f.state = BluetoothCodecState(4, 8, ldac)
        f.now += 1_000
        f.controller.request(request(44_100))
        f.scheduler.runAll()
        assertEquals(HelperRequest.Follow(address, 44_100), f.backend.calls.last())
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
    }

    @Test fun aRestoreWaitsForTheCodecBroadcastOfTheOriginalRate() {
        val f = Fixture(FakeBackend { request -> ok(1, rateOf(request)) })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.state = BluetoothCodecState(4, 1, ldac)
        f.controller.restoreNow("off", null)
        assertEquals(listOf(2), f.awaited)
    }

    // ---- restoring -------------------------------------------------------------------------------------------------

    @Test fun turningItOffPutsTheOriginalBack() {
        val f = Fixture(FakeBackend { request -> ok(1, rateOf(request)) })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.state = BluetoothCodecState(4, 1, ldac)
        f.controller.restoreAll("off")
        f.scheduler.runAll()
        assertEquals(listOf<HelperRequest>(HelperRequest.Set(address, 2)), f.backend.calls)
        assertTrue(f.store.saved.isEmpty())
    }

    @Test fun aRateTheUserChangedMeanwhileIsLeftAlone() {
        val f = Fixture(FakeBackend { ok(1, 2) })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.state = BluetoothCodecState(4, 8, ldac)
        f.controller.restoreNow("off", null)
        assertTrue(f.backend.calls.isEmpty())
        assertTrue(f.store.saved.isEmpty())
    }

    @Test fun aFailedRestoreStaysSavedForTheNextTime() {
        val f = Fixture(FakeBackend { HelperResult.Failed("device not connected") })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.controller.restoreNow("service ended", null)
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
    }

    @Test fun aDisconnectedDeviceGetsOneRestoreAttemptAndAReturnedDeviceIsRestoredWhenOff() {
        val f = Fixture(FakeBackend { HelperResult.Failed("gone") })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.controller.devicesChanged(emptySet())
        f.controller.devicesChanged(emptySet())
        f.scheduler.runAll()
        assertEquals(1, f.backend.calls.size)
        // It comes back with the setting off: restored (this time it works).
        f.backend.answer = { ok(1, 2) }
        f.enabled = false
        f.controller.devicesChanged(setOf(address))
        f.scheduler.runAll()
        assertEquals(2, f.backend.calls.size)
        assertTrue(f.store.saved.isEmpty())
    }

    @Test fun aDeviceThatIsBackWhileFollowingKeepsItsSavedRate() {
        val f = Fixture(FakeBackend { ok(1, 2) })
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        f.controller.devicesChanged(setOf(address))
        f.scheduler.runAll()
        assertTrue(f.backend.calls.isEmpty())
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
    }

    @Test fun aFailedRestoreStaysSavedAndIsTriedAgainNextTime() {
        var fail = true
        val f = Fixture(FakeBackend { if (fail) HelperResult.Failed("SecurityException") else ok(1, 2) })
        f.state = BluetoothCodecState(4, 1, ldac)
        f.store.put(address, BluetoothRateRules.SavedRate(2, 1))
        repeat(4) { f.controller.restoreNow("off", null) }
        assertEquals(4, f.backend.calls.size)
        assertEquals(BluetoothRateRules.SavedRate(2, 1), f.store.saved[address])
        fail = false
        f.controller.restoreNow("off", null)
        assertTrue(f.store.saved.isEmpty())
    }
}
