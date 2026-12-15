package com.moemusicplayer.mediaindex

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class LyricsClockTest {
    private val ms = 1_000_000L

    @Before
    fun reset() = LyricsClock.resetForTest()

    @After
    fun cleanup() = LyricsClock.resetForTest()

    private fun publish(
        position: Long, nowMs: Long, playing: Boolean = true, wake: Boolean = false, track: String = "a",
        readAtMs: Long? = nowMs, manualJump: Boolean = false,
    ) = LyricsClock.publish(
        track, position, playing, 1f, true, 200_000L, nowMs * ms, wake,
        readAtNanos = readAtMs?.let { it * ms }, intervalMs = 50L, manualJump = manualJump,
    )

    @Test
    fun aRepublishOfTheSameReadingKeepsTheSnapshot() {
        publish(1000, 140, readAtMs = 100)
        val first = LyricsClock.snapshot!!
        publish(1000, 180, readAtMs = 100)
        assertSame(first, LyricsClock.snapshot)
        publish(1040, 180, readAtMs = 140)
        val second = LyricsClock.snapshot!!
        assertEquals(1040L, second.positionMs)
        assertEquals(140 * ms, second.anchorNanos)
        assertEquals(50L, second.intervalMs)
        assertTrue(second.generation > first.generation)
    }

    @Test
    fun aPausedPositionIsTheSameAtAnyTime() {
        publish(1000, 100, playing = false)
        val first = LyricsClock.snapshot!!
        publish(1000, 5000, playing = false)
        assertSame(first, LyricsClock.snapshot)
    }

    @Test
    fun aPositionThatIsNotSoundingYetIsNotCarried() {
        publish(2000, 1000, readAtMs = null)
        val s = LyricsClock.snapshot!!
        assertEquals(false, s.carried)
        assertEquals(1000 * ms, s.anchorNanos)
    }

    @Test
    fun aWakePublicationAlwaysReplacesAndWakesTheReader() {
        var wakes = 0
        LyricsClock.onWake = { wakes++ }
        publish(1000, 100)
        assertEquals(0, wakes)
        val before = LyricsClock.snapshot!!.wakeGeneration
        publish(1000, 100, wake = true)
        assertEquals(1, wakes)
        assertTrue(LyricsClock.snapshot!!.wakeGeneration > before)
        publish(1000, 100, wake = true, manualJump = true)
        assertEquals(1L, LyricsClock.snapshot!!.manualJumps)
        LyricsClock.clear()
        assertNull(LyricsClock.snapshot)
        assertEquals(3, wakes)
    }

    @Test
    fun generationsAlwaysIncrease() {
        var last = 0L
        repeat(10) { i ->
            publish(i * 100L, i * 100L, wake = true)
            val g = LyricsClock.snapshot!!.generation
            assertTrue(g > last)
            last = g
        }
    }

    private fun snapshot(
        position: Long, anchorMs: Double, playing: Boolean = true, track: String = "a", gen: Long = 1,
        wake: Long = 1, jumps: Long = 0, carried: Boolean = true,
    ) = ClockSnapshot(
        track, gen, position, (anchorMs * ms).toLong(), playing, 1f, true, 200_000L,
        carried = carried, intervalMs = 50L, wakeGeneration = wake, manualJumps = jumps,
    )

    private fun at(t: Double) = (t * ms).toLong()

    @Test
    fun theFirstReportIsAdvancedToTheFrameTimeAndThenRunsOn() {
        val model = ClockModel()
        val s = snapshot(1000, 100.0)
        assertEquals(1016.0, model.positionAt(s, at(116.0)), 1e-6)
        assertEquals(1100.0, model.positionAt(s, at(200.0)), 1e-6)
    }

    @Test
    fun aFrameTimeBeforeTheReportIsTheReport() {
        val model = ClockModel()
        assertEquals(1000.0, model.positionAt(snapshot(1000, 100.0), at(90.0)), 1e-6)
    }

    @Test
    fun theAdvanceStopsAtTwoIntervals() {
        val model = ClockModel()
        // A reading 400 ms old with an interval of 50 ms: advanced by 100 ms only (the sink stopped).
        assertEquals(1100.0, model.positionAt(snapshot(1000, 0.0), at(400.0)), 1e-6)
    }

    @Test
    fun aPausedClockHoldsWhereItIsShown() {
        val model = ClockModel()
        model.positionAt(snapshot(1000, 0.0), at(0.0))
        // Paused 300 ms later, the service's paused position a little behind: it holds where it was shown.
        val paused = snapshot(1250, 300.0, playing = false, gen = 2, wake = 2)
        assertEquals(1300.0, model.positionAt(paused, at(300.0)), 1e-6)
        assertEquals(1300.0, model.positionAt(paused, at(5_000.0)), 1e-6)
    }

    @Test
    fun aDeviationBetweenReportsChangesOnlyTheSpeed() {
        val model = ClockModel()
        model.positionAt(snapshot(0, 0.0), at(0.0))
        var last = 0.0
        var t = 0.0
        // Frames at 120 Hz; the reports run 200 ms ahead from 1 s on (sampled at the next 500 ms sample).
        while (t < 3_000.0) {
            val s = if (t < 1_000.0) snapshot(t.toLong(), t, gen = 2) else snapshot((t + 200).toLong(), t, gen = 3)
            val p = model.positionAt(s, at(t))
            assertTrue("never backwards at $t", p >= last)
            assertTrue("no step at $t: $last -> $p", p - last < 8.3334 * PlaybackClockRules.MAX_CONVERGE_RATE + 1e-6)
            last = p
            t += 8.3333
        }
        assertEquals(t - 8.3333 + 200.0, last, 5.0)
    }

    @Test
    fun aBigJumpIsTakenAtOnce() {
        val model = ClockModel()
        model.positionAt(snapshot(1000, 0.0), at(0.0))
        val seek = snapshot(60_000, 100.0, gen = 2, wake = 2)
        assertEquals(60_000.0, model.positionAt(seek, at(100.0)), 1e-6)
    }

    @Test
    fun aManualSeekJumpsHoweverSmall() {
        val model = ClockModel()
        model.positionAt(snapshot(1000, 0.0), at(0.0))
        val seek = snapshot(1400, 100.0, gen = 2, wake = 2, jumps = 1)
        assertEquals(1400.0, model.positionAt(seek, at(100.0)), 1e-6)
    }

    @Test
    fun aPositionNotSoundingYetStandsStillAndTheClockSlowsDown() {
        val model = ClockModel()
        model.positionAt(snapshot(5_000, 0.0), at(0.0))
        // After a seek the course stands at its start until the output sounds: the clock runs on at a third.
        val held = snapshot(5_000, 500.0, gen = 2, carried = false)
        val p = model.positionAt(held, at(500.0))
        assertEquals(5_500.0, p, 1e-6)
        assertEquals(5_500.0 + 100.0 / 3.0, model.positionAt(held, at(600.0)), 1e-6)
    }

    @Test
    fun aNewTrackStartsFromItsOwnReport() {
        val model = ClockModel()
        model.positionAt(snapshot(1000, 0.0, track = "a"), at(1.0))
        assertEquals(10.0, model.positionAt(snapshot(10, 5.0, track = "b", gen = 2, wake = 2), at(5.0)), 1e-6)
    }

    @Test
    fun theWakeTimeFollowsTheClockThroughACorrection() {
        val model = ClockModel()
        model.positionAt(snapshot(0, 0.0), at(0.0))
        // 300 ms behind at the next sample: 1.4 for 750 ms.
        model.positionAt(snapshot(800, 500.0, gen = 2), at(500.0))
        assertEquals(100.0 / 1.4, model.msUntil(at(500.0), 600.0)!!, 1e-6)
        assertEquals(500.0, model.msUntilSample(at(500.0))!!, 1e-6)
    }

    @Test
    fun noSnapshotIsNoClock() {
        val model = ClockModel()
        assertTrue(model.positionAt(null, 0).isNaN())
        assertNull(model.msUntil(0, 100.0))
    }
}
