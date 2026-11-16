package com.moemusicplayer.mediaindex

import com.moemusicplayer.mediaindex.OutputTimestampTracker.Phase
import com.moemusicplayer.mediaindex.OutputTimestampTracker.Source
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The AudioTrack timestamp beside Media3's output position (ADR 0028): when it is valid and what is reported. */
class OutputTimestampTrackerTest {
    private val rate = 48_000
    private val frameBytes = 8

    private fun ms(value: Long): Long = value * 1_000_000L

    /** Frames for [milliseconds] of output. */
    private fun frames(milliseconds: Long): Long = milliseconds * rate / 1000L

    private fun started(writtenMs: Long = 10_000L, playAt: Long = ms(1_000L)): OutputTimestampTracker =
        OutputTimestampTracker(rate, frameBytes).apply {
            onWritten(frames(writtenMs) * frameBytes)
            onPlay(playAt)
        }

    private fun OutputTimestampTracker.assertReport(positionUs: Long, sounding: Boolean, source: Source) {
        assertEquals("position", positionUs, effectiveUs)
        assertEquals("sounding", sounding, this.sounding)
        assertEquals("source", source, this.source)
    }

    /** Two agreeing timestamps (presented frame at its time): 50 ms at 1 095 ms, 60 ms at 1 105 ms. */
    private fun OutputTimestampTracker.validate(): Boolean {
        assertFalse(onTimestamp(true, frames(50L), ms(1_095L), ms(1_100L)))
        return onTimestamp(true, frames(60L), ms(1_105L), ms(1_110L))
    }

    @Test
    fun beforeTheFirstValidTimestampThePositionStandsAtTheStart() {
        val tracker = started()
        assertEquals(Phase.STARTING, tracker.phase)
        tracker.effective(0L, ms(1_005L))
        tracker.assertReport(0L, false, Source.HOLD)
        // Media3's estimate moves on; the report does not.
        tracker.effective(60_000L, ms(1_060L))
        tracker.assertReport(0L, false, Source.HOLD)
        // One timestamp is not enough.
        assertFalse(tracker.onTimestamp(true, frames(50L), ms(1_095L), ms(1_100L)))
        tracker.effective(90_000L, ms(1_100L))
        tracker.assertReport(0L, false, Source.HOLD)
    }

    @Test
    fun aValidTimestampIsCarriedForwardFromItsTime() {
        val tracker = started()
        tracker.effective(0L, ms(1_005L))
        assertTrue(tracker.validate())
        assertEquals(Phase.VALID, tracker.phase)
        // 60 ms presented at 1 105 ms, now 1 120 ms: 75 ms, whatever Media3 says.
        tracker.effective(90_000L, ms(1_120L))
        tracker.assertReport(75_000L, true, Source.TIMESTAMP)
        assertEquals(75_000L, tracker.timestampUs(ms(1_120L)))
        // A later timestamp replaces it.
        assertFalse(tracker.onTimestamp(true, frames(300L), ms(1_345L), ms(1_350L)))
        tracker.effective(320_000L, ms(1_355L))
        tracker.assertReport(310_000L, true, Source.TIMESTAMP)
    }

    @Test
    fun timestampsThatDoNotAgreeOrAreOfBeforeTheStartAreNotValid() {
        val tracker = started()
        // Of before this start (a paused track's last presented frame).
        assertFalse(tracker.onTimestamp(true, frames(40L), ms(990L), ms(1_010L)))
        // Two that disagree by 2 ms: the second becomes the new candidate.
        assertFalse(tracker.onTimestamp(true, frames(50L), ms(1_095L), ms(1_100L)))
        assertFalse(tracker.onTimestamp(true, frames(62L), ms(1_105L), ms(1_110L)))
        assertEquals(Phase.STARTING, tracker.phase)
        // Not advancing.
        assertFalse(tracker.onTimestamp(true, frames(62L), ms(1_115L), ms(1_120L)))
        assertEquals(Phase.STARTING, tracker.phase)
        // A failure drops the candidate: the next one alone is not valid either.
        assertFalse(tracker.onTimestamp(false, 0L, 0L, ms(1_130L)))
        assertFalse(tracker.onTimestamp(true, frames(80L), ms(1_135L), ms(1_140L)))
        assertTrue(tracker.onTimestamp(true, frames(90L), ms(1_145L), ms(1_150L)))
    }

    @Test
    fun withoutTimestampsTheHoldEndsAndMedia3sPositionIsReported() {
        // No timestamp at all for half a second: this route has none.
        val none = started()
        none.effective(0L, ms(1_005L))
        none.effective(400_000L, ms(1_400L))
        none.assertReport(0L, false, Source.HOLD)
        none.effective(510_000L, ms(1_501L))
        none.assertReport(510_000L, true, Source.INNER)
        assertEquals(Phase.LOST, none.phase)
        // Timestamps that never become valid: up to the hold limit.
        val unsteady = started()
        unsteady.effective(0L, ms(1_005L))
        assertFalse(unsteady.onTimestamp(true, frames(40L), ms(1_095L), ms(1_100L)))
        unsteady.effective(900_000L, ms(1_900L))
        unsteady.assertReport(0L, false, Source.HOLD)
        unsteady.effective(1_000_000L, ms(2_001L))
        unsteady.assertReport(1_000_000L, true, Source.INNER)
        // A valid timestamp later still takes over.
        assertFalse(unsteady.onTimestamp(true, frames(1_000L), ms(2_045L), ms(2_050L)))
        assertTrue(unsteady.onTimestamp(true, frames(1_010L), ms(2_055L), ms(2_060L)))
        unsteady.effective(1_060_000L, ms(2_065L))
        unsteady.assertReport(1_020_000L, true, Source.TIMESTAMP)
    }

    @Test
    fun aFailedTimestampAfterSoundingFallsBackWithoutHolding() {
        val tracker = started()
        tracker.validate()
        assertFalse(tracker.onTimestamp(false, 0L, 0L, ms(1_400L)))
        assertEquals(Phase.LOST, tracker.phase)
        tracker.effective(300_000L, ms(1_400L))
        tracker.assertReport(300_000L, true, Source.INNER)
    }

    @Test
    fun aPauseHoldsWhereTheTrackWasPausedAndTheResumeStartsThere() {
        val tracker = started()
        tracker.validate()
        // Paused at 1 205 ms: 60 ms presented at 1 105 ms → 160 ms (the position to report while paused).
        assertEquals(160_000L, tracker.onPause(ms(1_205L)))
        assertEquals(Phase.IDLE, tracker.phase)
        assertFalse(tracker.dueForPoll(ms(5_000L)))
        // Media3's position after the pause counts what the mixer had taken: ahead. The report stays.
        tracker.effective(262_000L, ms(1_300L))
        tracker.assertReport(160_000L, true, Source.PAUSED)
        // Playing again: held at the resume anchor, not at Media3's first reading after the start.
        tracker.onPlay(ms(2_000L))
        tracker.effective(262_040L, ms(2_001L))
        tracker.assertReport(160_000L, false, Source.HOLD)
        // The paused track's last timestamp (of before this start) is not used.
        assertFalse(tracker.onTimestamp(true, frames(160L), ms(1_205L), ms(2_010L)))
        tracker.effective(262_100L, ms(2_010L))
        tracker.assertReport(160_000L, false, Source.HOLD)
        // Valid again: where the track really is.
        assertFalse(tracker.onTimestamp(true, frames(160L), ms(2_075L), ms(2_080L)))
        assertTrue(tracker.onTimestamp(true, frames(170L), ms(2_085L), ms(2_090L)))
        tracker.effective(270_000L, ms(2_095L))
        tracker.assertReport(180_000L, true, Source.TIMESTAMP)
    }

    @Test
    fun aPauseWhileStartingKeepsTheAnchorAndAFlushDropsIt() {
        val tracker = started()
        tracker.effective(400_000L, ms(1_005L))
        assertEquals(OutputTimestampTracker.UNKNOWN, tracker.onPause(ms(1_050L)))
        tracker.effective(450_000L, ms(1_100L))
        tracker.assertReport(400_000L, true, Source.PAUSED)
        tracker.onPlay(ms(1_200L))
        tracker.effective(460_000L, ms(1_201L))
        tracker.assertReport(400_000L, false, Source.HOLD)
        // Lost (given up): the position last reported is the resume anchor.
        tracker.effective(1_400_000L, ms(2_300L))
        tracker.assertReport(1_400_000L, true, Source.INNER)
        tracker.onPause(ms(2_300L))
        tracker.effective(1_500_000L, ms(2_400L))
        tracker.assertReport(1_400_000L, true, Source.PAUSED)

        // A flush (a seek, a new track): nothing written any more, the frame count and the anchor start again.
        tracker.onFlush()
        assertEquals(0L, tracker.writtenUs())
        tracker.effective(80_000L, ms(2_500L))
        tracker.assertReport(0L, true, Source.INNER)
        tracker.onWritten(frames(1_000L) * frameBytes)
        tracker.onPlay(ms(3_000L))
        tracker.effective(5_000L, ms(3_001L))
        tracker.assertReport(5_000L, false, Source.HOLD)
    }

    @Test
    fun afterTheStopTheTrackDrainsAt1xUpToWhatWasWritten() {
        val tracker = started(writtenMs = 300L)
        tracker.validate()
        // Stopped at 1 205 ms: 160 ms; timestamps fail from now on, the position runs on by itself.
        tracker.onStop(ms(1_205L))
        assertEquals(Phase.STOPPED, tracker.phase)
        assertFalse(tracker.dueForPoll(ms(1_300L)))
        tracker.effective(150_000L, ms(1_305L))
        tracker.assertReport(260_000L, true, Source.DRAIN)
        // Media3 does not pause a stopped track: a pause changes nothing, a play neither.
        assertEquals(OutputTimestampTracker.UNKNOWN, tracker.onPause(ms(1_310L)))
        tracker.effective(160_000L, ms(1_330L))
        tracker.assertReport(285_000L, true, Source.DRAIN)
        tracker.onPlay(ms(1_340L))
        assertEquals(Phase.STOPPED, tracker.phase)
        // It ends at what was written.
        tracker.effective(170_000L, ms(1_600L))
        tracker.assertReport(300_000L, true, Source.DRAIN)
        // The next course (a reload of the same track for repeat one, a new track) flushes: a fresh start.
        tracker.onFlush()
        tracker.onWritten(frames(1_000L) * frameBytes)
        tracker.onPlay(ms(3_000L))
        assertEquals(Phase.STARTING, tracker.phase)
        tracker.effective(0L, ms(3_001L))
        tracker.assertReport(0L, false, Source.HOLD)
    }

    @Test
    fun stoppedWhilePausedItStandsUntilPlayedThenRuns() {
        val tracker = started(writtenMs = 300L)
        tracker.validate()
        assertEquals(160_000L, tracker.onPause(ms(1_205L)))
        tracker.onStop(ms(1_300L))
        tracker.effective(262_000L, ms(1_400L))
        tracker.assertReport(160_000L, true, Source.DRAIN)
        tracker.onPlay(ms(2_000L))
        tracker.effective(262_000L, ms(2_100L))
        tracker.assertReport(260_000L, true, Source.DRAIN)
        tracker.effective(262_000L, ms(2_500L))
        tracker.assertReport(300_000L, true, Source.DRAIN)
    }

    @Test
    fun stoppedWithoutAValidTimestampReportsMedia3sPosition() {
        val tracker = started()
        tracker.effective(0L, ms(1_005L))
        tracker.onStop(ms(1_050L))
        tracker.effective(40_000L, ms(1_100L))
        tracker.assertReport(40_000L, true, Source.INNER)
        // A track that played through gaplessly (repeat one queued as the next item): no stop, no flush, still valid.
        val gapless = started()
        gapless.validate()
        gapless.effective(2_000_000L, ms(3_100L))
        gapless.assertReport(2_055_000L, true, Source.TIMESTAMP)
        assertEquals(Phase.VALID, gapless.phase)
    }

    @Test
    fun anotherSpeedTurnsTheTimestampOff() {
        val tracker = started()
        tracker.validate()
        tracker.onTrackSpeed(1.5f)
        assertFalse(tracker.dueForPoll(ms(2_000L)))
        assertFalse(tracker.wantsFastPoll())
        tracker.effective(200_000L, ms(1_200L))
        tracker.assertReport(200_000L, true, Source.SPEED)
        assertEquals(OutputTimestampTracker.UNKNOWN, tracker.timestampUs(ms(1_200L)))
        // Back at 1 ×: valid again only after two agreeing timestamps.
        tracker.onTrackSpeed(1f)
        assertEquals(Phase.LOST, tracker.phase)
        tracker.effective(210_000L, ms(1_210L))
        tracker.assertReport(210_000L, true, Source.INNER)
    }

    @Test
    fun theTimestampIsCappedByWhatWasWrittenAndAFarOneIsNotUsed() {
        val short = started(writtenMs = 70L)
        short.validate()
        short.effective(60_000L, ms(1_200L))
        short.assertReport(70_000L, true, Source.TIMESTAMP)
        // Media3's position is capped the same way (as DefaultAudioSink caps it).
        short.onPause(ms(1_300L))
        short.effective(90_000L, ms(1_300L))
        short.assertReport(70_000L, true, Source.PAUSED)

        val far = started()
        far.validate()
        far.effective(6_000_000L, ms(1_120L))
        far.assertReport(6_000_000L, true, Source.INNER)
        assertEquals(Phase.LOST, far.phase)
    }

    @Test
    fun pollsAreFastWhileStartingAndSlowAfterwards() {
        val tracker = started()
        assertTrue(tracker.wantsFastPoll())
        assertTrue(tracker.dueForPoll(ms(1_001L)))
        tracker.onTimestamp(false, 0L, 0L, ms(1_001L))
        assertFalse(tracker.dueForPoll(ms(1_010L)))
        assertTrue(tracker.dueForPoll(ms(1_011L)))
        tracker.validate()
        assertFalse(tracker.wantsFastPoll())
        assertFalse(tracker.dueForPoll(ms(1_300L)))
        assertTrue(tracker.dueForPoll(ms(1_310L)))
        assertFalse(OutputTimestampTracker(rate, frameBytes).dueForPoll(ms(1L)))
    }

    @Test
    fun theFramePositionWrapsAt32Bits() {
        val start = 0xFFFF_FFFFL - frames(5L)
        val tracker = OutputTimestampTracker(rate, frameBytes).apply {
            onWritten(frames(200_000_000L) * frameBytes)
            onPlay(ms(1_000L))
        }
        assertFalse(tracker.onTimestamp(true, start, ms(1_095L), ms(1_100L)))
        // 10 ms later the raw count passed 2^32.
        assertTrue(tracker.onTimestamp(true, (start + frames(10L)) and 0xFFFF_FFFFL, ms(1_105L), ms(1_110L)))
        val expectedUs = (start + frames(10L)) * 1_000_000L / rate + 5_000L
        assertEquals(expectedUs, tracker.timestampUs(ms(1_110L)))
    }
}
