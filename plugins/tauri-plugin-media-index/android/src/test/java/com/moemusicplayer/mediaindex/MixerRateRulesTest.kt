package com.moemusicplayer.mediaindex

import com.moemusicplayer.mediaindex.MixerRateRules.Panel
import com.moemusicplayer.mediaindex.MixerRateRules.RootState
import com.moemusicplayer.mediaindex.MixerRateRules.ShizukuState
import com.moemusicplayer.mediaindex.MixerRateRules.Source
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MixerRateRulesTest {
    private fun select(root: RootState, shizuku: ShizukuState, code: Boolean = true, setting: Boolean = true) =
        MixerRateRules.selectSource(root, shizuku, code, setting)

    @Test fun rootComesFirstThenAGrantedShizukuThenThePlatformValue() {
        assertEquals(Source.ROOT, select(RootState.AVAILABLE, ShizukuState.GRANTED))
        assertEquals(Source.SHIZUKU, select(RootState.UNAVAILABLE, ShizukuState.GRANTED))
        assertEquals(Source.SHIZUKU, select(RootState.UNKNOWN, ShizukuState.GRANTED))
        assertEquals(Source.PLATFORM, select(RootState.UNKNOWN, ShizukuState.NOT_RUNNING))
        assertEquals(Source.PLATFORM, select(RootState.UNAVAILABLE, ShizukuState.NEEDS_PERMISSION))
        assertEquals(Source.PLATFORM, select(RootState.UNAVAILABLE, ShizukuState.NOT_INSTALLED))
        assertEquals(Source.PLATFORM, select(RootState.UNAVAILABLE, ShizukuState.DENIED))
    }

    @Test fun killSwitchesForcePlatform() {
        assertEquals(Source.PLATFORM, select(RootState.AVAILABLE, ShizukuState.GRANTED, code = false))
        assertEquals(Source.PLATFORM, select(RootState.AVAILABLE, ShizukuState.GRANTED, setting = false))
    }

    @Test fun noDumpWhenUsbOrDsdOwnsTheDeviceOrThereIsNoPort() {
        assertTrue(MixerRateRules.mayDump(Source.ROOT, false, false, 214))
        assertFalse(MixerRateRules.mayDump(Source.ROOT, true, false, 214))
        assertFalse(MixerRateRules.mayDump(Source.SHIZUKU, false, true, 214))
        assertFalse(MixerRateRules.mayDump(Source.PLATFORM, false, false, 214))
        assertFalse(MixerRateRules.mayDump(Source.ROOT, false, false, null))
        assertFalse(MixerRateRules.mayDump(Source.ROOT, false, false, 0))
    }

    @Test fun theStatusShowsNothingWhilePendingAndThePlatformValueWhenNotUsedOrFailed() {
        val found = MixerRateRules.resolve(44100, MixerRateRules.Lookup.Found(96000, Source.ROOT))
        assertEquals(96000, found.rate)
        assertEquals(Source.ROOT, found.source)
        assertNull(MixerRateRules.resolve(44100, MixerRateRules.Lookup.Pending).rate)
        assertEquals(44100, MixerRateRules.resolve(44100, MixerRateRules.Lookup.Failed).rate)
        assertEquals(Source.PLATFORM, MixerRateRules.resolve(44100, MixerRateRules.Lookup.NotUsed).source)
        assertNull(MixerRateRules.resolve(null, MixerRateRules.Lookup.Failed).rate)
        assertNull(MixerRateRules.resolve(null, MixerRateRules.Lookup.NotUsed).source)
    }

    @Test fun panelStatesFollowThePriority() {
        fun p(root: RootState, s: ShizukuState, setting: Boolean = true) =
            MixerRateRules.panelState(root, s, true, setting)
        assertEquals(Panel.ROOT_ACTIVE, p(RootState.AVAILABLE, ShizukuState.NOT_INSTALLED))
        assertEquals(Panel.SHIZUKU_ACTIVE, p(RootState.UNKNOWN, ShizukuState.GRANTED))
        assertEquals(Panel.SHIZUKU_NEEDS_PERMISSION, p(RootState.UNKNOWN, ShizukuState.NEEDS_PERMISSION))
        assertEquals(Panel.SHIZUKU_DENIED, p(RootState.UNAVAILABLE, ShizukuState.DENIED))
        assertEquals(Panel.SHIZUKU_NOT_RUNNING, p(RootState.UNKNOWN, ShizukuState.NOT_RUNNING))
        assertEquals(Panel.SHIZUKU_NOT_RUNNING, p(RootState.UNKNOWN, ShizukuState.TOO_OLD))
        assertEquals(Panel.NONE, p(RootState.UNKNOWN, ShizukuState.NOT_INSTALLED))
        assertEquals(Panel.DISABLED, p(RootState.AVAILABLE, ShizukuState.GRANTED, setting = false))
    }

    @Test fun shizukuStateFollowsTheApiFacts() {
        fun s(installed: Boolean, alive: Boolean, old: Boolean = false, granted: Boolean = false, rationale: Boolean = false) =
            MixerRateRules.shizukuState(installed, alive, old, granted, rationale)
        assertEquals(ShizukuState.NOT_INSTALLED, s(false, false))
        assertEquals(ShizukuState.NOT_RUNNING, s(true, false))
        assertEquals(ShizukuState.TOO_OLD, s(true, true, old = true))
        assertEquals(ShizukuState.GRANTED, s(true, true, granted = true))
        assertEquals(ShizukuState.DENIED, s(true, true, rationale = true))
        assertEquals(ShizukuState.NEEDS_PERMISSION, s(true, true))
    }

    @Test fun theDefaultOrderAsksTheFlingerFirst() {
        assertEquals(listOf(MixerRateRules.Dump.FLINGER, MixerRateRules.Dump.METRICS), MixerRateConfig.DUMP_ORDER)
        assertEquals(MixerRateRules.Dump.METRICS, MixerRateRules.FLINGER_SECOND.first())
    }

    private fun gate(maxRuns: Int = 30, windowMs: Long = 60_000) =
        DumpGate(1_000, listOf(150L, 300L, 600L, 1_200L), maxRuns, windowMs)

    @Test fun theFirstRunOfALookupStartsAtOnce() {
        val gate = gate()
        assertEquals(0L, gate.request(5_000))
        assertNull(gate.request(5_010)) // coalesced into the pending first run
        assertTrue(gate.begin(5_000))
        assertTrue(gate.finish(5_020, found = true).delayMs == null)
    }

    @Test fun aMissingTrackIsRetriedAtTheBackoffDelaysThenGivenUp() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        val delays = ArrayList<Long?>()
        var now = 0L
        var gaveUp = false
        repeat(5) {
            val next = gate.finish(now + 20, found = false)
            delays += next.delayMs
            gaveUp = next.gaveUp
            if (next.delayMs != null) {
                now += 20 + next.delayMs!!
                assertTrue(gate.begin(now))
            }
        }
        assertEquals(listOf<Long?>(150L, 300L, 600L, 1_200L, null), delays)
        assertTrue(gaveUp)
    }

    @Test fun aRetrySucceedingStopsTheChain() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        assertEquals(150L, gate.finish(20, found = false).delayMs)
        assertTrue(gate.begin(170))
        val done = gate.finish(190, found = true)
        assertNull(done.delayMs)
        assertFalse(done.gaveUp)
    }

    @Test fun aRequestDuringARunGivesExactlyOneFollowUpAfterTheMinimumGap() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        assertNull(gate.request(100))
        assertNull(gate.request(200))
        // the follow-up lookup starts at least 1 s after the first lookup started, asked at 300
        val next = gate.finish(300, found = true)
        assertEquals(700L, next.delayMs)
        assertTrue(gate.begin(1_000))
        assertNull(gate.finish(1_020, found = true).delayMs)
    }

    @Test fun aRequestWhileARetryWaitsRestartsTheLookup() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        assertEquals(150L, gate.finish(20, found = false).delayMs)
        // a new track: the waiting retry is replaced by a first run (the gap since the lookup start is 1 s)
        assertEquals(780L, gate.request(220))
        assertTrue(gate.begin(1_000))
        // and its retries start from the beginning
        assertEquals(150L, gate.finish(1_020, found = false).delayMs)
    }

    @Test fun aLookupRightAfterAnotherWaitsForTheMinimumGap() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        gate.finish(20, found = true)
        assertEquals(800L, gate.request(200))
    }

    @Test fun aLateLookupHasNoDelay() {
        val gate = gate()
        gate.request(0)
        gate.begin(0)
        gate.finish(20, found = true)
        assertEquals(0L, gate.request(60_000))
    }

    @Test fun theRunCapDelaysRunsUntilTheOldestLeavesTheWindow() {
        val gate = gate(maxRuns = 3, windowMs = 10_000)
        for (t in listOf(0L, 2_000L, 4_000L)) {
            gate.request(t)
            assertTrue(gate.begin(t))
            gate.finish(t + 10, found = true)
        }
        // three runs started in the last 10 s: the next may start when the first is 10 s old
        assertEquals(5_000L, gate.request(5_000))
        // a retry is held back the same way
        assertTrue(gate.begin(10_000))
        assertEquals(1_990L, gate.finish(10_010, found = false).delayMs)
    }

    @Test fun anAbortedRunLeavesNoTraceAndAllowsTheNextRequest() {
        val gate = gate()
        gate.request(0)
        gate.abort()
        assertEquals(0L, gate.request(100))
    }

    @Test fun noPanelStateSaysTheLookupStoppedForTheProcess() {
        // There is no circuit breaker any more (user decision): no state stands for it.
        assertEquals(
            listOf("rootActive", "shizukuActive", "shizukuNeedsPermission", "shizukuDenied", "shizukuNotRunning", "none", "disabled"),
            Panel.values().map { it.wire },
        )
    }

    @Test fun theCacheRemembersFailuresTooAndWhichDumpGaveTheRate() {
        val cache = MixerRateCache()
        val key = cache.key(214, 44)
        assertNull(cache.lookup(key))
        cache.put(key, null, null)
        assertEquals(MixerRateCache.Entry(null, null), cache.lookup(key))
        assertNull(cache.lookup(cache.key(214, 45)))
        cache.put(key, 96000, MixerRateRules.Dump.FLINGER)
        assertEquals(MixerRateCache.Entry(96000, MixerRateRules.Dump.FLINGER), cache.lookup(key))
    }

    @Test fun forTheFollowAFlingerEntryIsUsedAsItIs() {
        val cache = MixerRateCache()
        val key = cache.key(214, 44)
        cache.put(key, 96000, MixerRateRules.Dump.FLINGER)
        assertEquals(MixerRateCache.Entry(96000, MixerRateRules.Dump.FLINGER), cache.lookup(key, forFollow = true))
        assertEquals(MixerRateCache.Entry(96000, MixerRateRules.Dump.FLINGER), cache.lookup(key))
    }

    @Test fun forTheFollowAnUnknownOrMetricsEntryIsLookedUpAgainOnce() {
        val cache = MixerRateCache()
        val unknown = cache.key(214, 44)
        cache.put(unknown, null, null)
        assertNull(cache.lookup(unknown, forFollow = true))
        // dropped: the retries of that lookup dump too, until a new result is stored
        assertNull(cache.lookup(unknown))
        cache.put(unknown, 48000, MixerRateRules.Dump.FLINGER)
        assertEquals(48000, cache.lookup(unknown)?.rate)

        val metrics = cache.key(215, 44)
        cache.put(metrics, 44100, MixerRateRules.Dump.METRICS)
        assertEquals(44100, cache.lookup(metrics)?.rate)
        assertNull(cache.lookup(metrics, forFollow = true))
        assertNull(cache.lookup(metrics))
    }

    @Test fun anUnknownRateIsNeverStoredWithADump() {
        val cache = MixerRateCache()
        val key = cache.key(1, null)
        cache.put(key, null, MixerRateRules.Dump.FLINGER)
        assertEquals(MixerRateCache.Entry(null, null), cache.lookup(key))
    }
}
