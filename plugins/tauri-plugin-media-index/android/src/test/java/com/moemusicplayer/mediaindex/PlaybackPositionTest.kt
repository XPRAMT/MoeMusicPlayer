package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.exoplayer.audio.AudioSink
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import java.lang.reflect.Proxy

/** The reported position: the sink's own record and the rule that picks it or Media3's `currentPosition`. */
class PlaybackPositionTest {
    private val unknown = SinkPositionRecord.UNKNOWN
    private val offset = 1_000_000_000_000L
    private val ms = 1_000_000L

    private fun SinkPositionRecord.snapshot(): LongArray = LongArray(SinkPositionRecord.FIELDS).also { read(it) }

    private fun choose(
        trackMs: Long? = 10_000L,
        at: Long = 1_000 * ms,
        offsetUs: Long = offset,
        recordSegment: Long = 3L,
        currentSegment: Long = 3L,
        current: Long = 9_800L,
        playing: Boolean = true,
        speed: Float = 1f,
        duration: Long? = 200_000L,
        now: Long = 1_005 * ms,
    ) = PlaybackPositionRules.choose(
        sinkUs = trackMs?.let { offsetUs + it * 1000L } ?: unknown,
        sinkAtNanos = if (trackMs == null) unknown else at,
        offsetUs = offsetUs,
        recordSegment = recordSegment,
        currentSegment = currentSegment,
        currentPositionMs = current,
        playing = playing,
        speed = speed,
        durationMs = duration,
        nowNanos = now,
    )

    @Test
    fun playingUsesTheSinkPositionWithItsOwnTime() {
        assertEquals(PlaybackPositionRules.Reported(10_000L, 1_000 * ms, true), choose())
    }

    @Test
    fun pausedUsesTheSinkPositionAtTheReadingTime() {
        assertEquals(
            PlaybackPositionRules.Reported(10_000L, 60_000 * ms, true),
            choose(current = 10_000L, playing = false, now = 60_000 * ms),
        )
    }

    @Test
    fun fallsBackToCurrentPositionAtTheReadingTime() {
        val fallback = PlaybackPositionRules.Reported(9_800L, 1_005 * ms, false)
        // Nothing recorded (a flush, a reset, a new offset before the next answer).
        assertEquals(fallback, choose(trackMs = null))
        assertEquals(fallback, choose(offsetUs = unknown))
        // Written before the last seek / item change / start of playing reached the playback thread.
        assertEquals(fallback, choose(recordSegment = 2L))
        // Before the stream start (a new offset, the old stream still playing) or past the end.
        assertEquals(PlaybackPositionRules.Reported(0L, 1_005 * ms, false), choose(trackMs = -5L, current = 0L))
        assertEquals(PlaybackPositionRules.Reported(199_500L, 1_005 * ms, false), choose(trackMs = 200_001L, current = 199_500L))
        // Too far from Media3's position.
        assertEquals(fallback, choose(trackMs = 11_000L))
        assertEquals(fallback, choose(trackMs = 8_700L))
        // Negative positions are reported as 0.
        assertEquals(PlaybackPositionRules.Reported(0L, 1_005 * ms, false), choose(trackMs = null, current = -3L))
    }

    @Test
    fun anOldRecordIsCarriedForwardBeforeComparing() {
        // Paused at 10 s for a minute, then playing before the sink answered again: carried forward it is 70 s.
        assertEquals(
            PlaybackPositionRules.Reported(10_000L, 61_000 * ms, false),
            choose(current = 10_000L, at = 1_000 * ms, now = 61_000 * ms),
        )
        // The same record while paused holds.
        assertEquals(true, choose(current = 10_000L, playing = false, now = 61_000 * ms).fromSink)
        // At double speed 400 ms later the sink is 800 ms ahead of an old reading of 10 s.
        assertEquals(true, choose(current = 10_000L, speed = 2f, now = 1_400 * ms).fromSink)
        assertEquals(false, choose(current = 10_000L, speed = 2f, now = 1_600 * ms).fromSink)
    }

    @Test
    fun boundsAreInclusiveAndAnUnknownDurationHasNoUpperBound() {
        assertEquals(true, choose(trackMs = 0L, current = 0L).fromSink)
        assertEquals(true, choose(trackMs = 200_000L, current = 199_500L).fromSink)
        assertEquals(true, choose(trackMs = 500_000L, current = 499_500L, duration = null).fromSink)
        assertEquals(true, choose(trackMs = 10_000L, current = 9_000L, now = 1_000 * ms).fromSink)
        assertEquals(false, choose(trackMs = 10_000L, current = 8_999L, now = 1_000 * ms).fromSink)
    }

    @Test
    fun recordKeepsTheLastPositionAndANewOffsetDropsIt() {
        val record = SinkPositionRecord()
        record.recordOffset(offset)
        record.recordPosition(offset + 20_000L, 11L)
        record.recordPosition(AudioSink.CURRENT_POSITION_NOT_SET, 12L)
        assertArrayEquals(longArrayOf(offset + 20_000L, 11L, offset, 0L), record.snapshot())
        record.recordOffset(2 * offset)
        assertArrayEquals(longArrayOf(unknown, unknown, 2 * offset, 0L), record.snapshot())
        record.recordOffset(C.TIME_UNSET)
        assertEquals(unknown, record.snapshot()[2])
    }

    @Test
    fun flushDropsThePositionAndResetDropsBoth() {
        val record = SinkPositionRecord()
        record.recordOffset(1_000L)
        record.recordPosition(9_000L, 5L)
        record.invalidatePosition()
        assertArrayEquals(longArrayOf(unknown, unknown, 1_000L, 0L), record.snapshot())
        record.recordPosition(9_000L, 5L)
        record.invalidateAll()
        assertArrayEquals(longArrayOf(unknown, unknown, unknown, 0L), record.snapshot())
    }

    @Test
    fun aNewSegmentDropsThePositionUntilItsMessageRanAndTheSinkAnswers() {
        val record = SinkPositionRecord()
        record.recordOffset(offset)
        record.recordPosition(offset + 5_000_000L, 7L)
        val number = record.requestNewSegment()
        assertEquals(1L, number)
        assertEquals(1L, record.requestedSegment)
        // The playback thread still answers for the old course: it stays of segment 0.
        record.recordPosition(offset + 5_010_000L, 8L)
        assertArrayEquals(longArrayOf(offset + 5_010_000L, 8L, offset, 0L), record.snapshot())
        record.startSegment(number)
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 1L), record.snapshot())
        record.recordPosition(offset + 900_000L, 9L)
        assertArrayEquals(longArrayOf(offset + 900_000L, 9L, offset, 1L), record.snapshot())
    }

    @Test
    fun sinkReturnsTheWrappedValueAndAlwaysRecordsIt() {
        var answer = offset + 123_000L
        var offsetSet = 0L
        val inner = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, args ->
            when (method.name) {
                "getCurrentPositionUs" -> answer
                "setOutputStreamOffsetUs" -> {
                    offsetSet = args[0] as Long
                    null
                }
                else -> null
            }
        } as AudioSink
        val record = SinkPositionRecord()
        val sink = OutputEffectsAudioSink(inner, positionRecord = record, nativeDsd = { false })

        sink.setOutputStreamOffsetUs(offset)
        assertEquals(offset, offsetSet)
        assertEquals(answer, sink.getCurrentPositionUs(false))
        assertEquals(answer, record.snapshot()[0])
        answer = AudioSink.CURRENT_POSITION_NOT_SET
        assertEquals(AudioSink.CURRENT_POSITION_NOT_SET, sink.getCurrentPositionUs(true))
        assertEquals(offset + 123_000L, record.snapshot()[0])

        sink.flush()
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 0L), record.snapshot())
        sink.reset()
        assertEquals(unknown, record.snapshot()[2])
    }
}
