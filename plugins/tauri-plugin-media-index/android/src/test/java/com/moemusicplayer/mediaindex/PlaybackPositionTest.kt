package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.PlaybackParameters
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

    /** The position fields (without the update interval, checked on its own below). */
    private fun SinkPositionRecord.snapshot(): LongArray = LongArray(SinkPositionRecord.FIELDS).also { read(it) }.copyOf(5)

    private fun SinkPositionRecord.interval(): Long = LongArray(SinkPositionRecord.FIELDS).also { read(it) }[5]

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
        sounding: Boolean = true,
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
        recordSounding = sounding,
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
        assertArrayEquals(longArrayOf(offset + 20_000L, 11L, offset, 0L, 1L), record.snapshot())
        record.recordOffset(2 * offset)
        assertArrayEquals(longArrayOf(unknown, unknown, 2 * offset, 0L, 1L), record.snapshot())
        record.recordOffset(C.TIME_UNSET)
        assertEquals(unknown, record.snapshot()[2])
    }

    @Test
    fun flushDropsThePositionAndResetDropsBoth() {
        val record = SinkPositionRecord()
        record.recordOffset(1_000L)
        record.recordPosition(9_000L, 5L)
        record.invalidatePosition()
        assertArrayEquals(longArrayOf(unknown, unknown, 1_000L, 0L, 1L), record.snapshot())
        record.recordPosition(9_000L, 5L)
        record.invalidateAll()
        assertArrayEquals(longArrayOf(unknown, unknown, unknown, 0L, 1L), record.snapshot())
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
        assertArrayEquals(longArrayOf(offset + 5_010_000L, 8L, offset, 0L, 1L), record.snapshot())
        record.startSegment(number)
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 1L, 1L), record.snapshot())
        record.recordPosition(offset + 900_000L, 9L)
        assertArrayEquals(longArrayOf(offset + 900_000L, 9L, offset, 1L, 1L), record.snapshot())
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
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 0L, 1L), record.snapshot())
        sink.reset()
        assertEquals(unknown, record.snapshot()[2])
    }

    @Test
    fun aPositionNotSoundingYetIsReportedWithoutATime() {
        // Started, the AudioTrack has no valid timestamp yet: the start position, not carried forward by Rust.
        assertEquals(PlaybackPositionRules.Reported(10_000L, null, true), choose(current = 10_400L, sounding = false))
        assertEquals("hold", PositionProbeRules.reportSource(choose(current = 10_400L, sounding = false)))
        assertEquals("sink", PositionProbeRules.reportSource(choose()))
        assertEquals("exo", PositionProbeRules.reportSource(choose(trackMs = null)))
        // Media3's own position runs on meanwhile for at most the hold limit.
        val limit = PlaybackPositionRules.MAX_DIFFERENCE_MS + OutputTimestampTracker.HOLD_LIMIT_MS
        assertEquals(true, choose(current = 10_000L + limit, sounding = false).fromSink)
        assertEquals(false, choose(current = 10_001L + limit, sounding = false).fromSink)
        assertEquals(true, choose(current = 9_000L, sounding = false).fromSink)
        assertEquals(false, choose(current = 8_999L, sounding = false).fromSink)
        // Of another segment: Media3's position as before.
        assertEquals(PlaybackPositionRules.Reported(9_800L, 1_005 * ms, false), choose(recordSegment = 2L, sounding = false))
        // Paused: it holds now, like any other paused position.
        assertEquals(
            PlaybackPositionRules.Reported(10_000L, 60_000 * ms, true),
            choose(current = 10_000L, playing = false, now = 60_000 * ms, sounding = false),
        )
    }

    @Test
    fun theLastPositionIsReplacedOnlyWhileItIsStillTheLastOne() {
        val record = SinkPositionRecord()
        record.recordOffset(offset)
        record.recordPosition(offset + 5_000_000L, 7L, sounding = false)
        assertArrayEquals(longArrayOf(offset + 5_000_000L, 7L, offset, 0L, 0L), record.snapshot())
        // Not the held one.
        assertEquals(false, record.replaceLast(offset + 4_000_000L, offset + 5_050_000L, 8L))
        assertEquals(true, record.replaceLast(offset + 5_000_000L, offset + 5_050_000L, 8L))
        assertArrayEquals(longArrayOf(offset + 5_050_000L, 8L, offset, 0L, 1L), record.snapshot())
        // A sounding one moves too (a pause moves it to where the track was paused).
        assertEquals(true, record.replaceLast(offset + 5_050_000L, offset + 5_060_000L, 9L))
        assertArrayEquals(longArrayOf(offset + 5_060_000L, 9L, offset, 0L, 1L), record.snapshot())
        // Dropped by a new segment or a flush in between.
        record.recordPosition(offset + 6_000_000L, 10L, sounding = false)
        record.startSegment(record.requestNewSegment())
        assertEquals(false, record.replaceLast(offset + 6_000_000L, offset + 6_050_000L, 11L))
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 1L, 1L), record.snapshot())
        record.recordPosition(offset + 6_000_000L, 12L, sounding = false)
        record.invalidatePosition()
        assertEquals(false, record.replaceLast(offset + 6_000_000L, offset + 6_050_000L, 13L))
    }

    /** A sink like `DefaultAudioSink` whose position call goes through a timestamped output (it fills [reading]). */
    private class TimestampedSink(val reading: OutputPositionReading, val tracker: OutputTimestampTracker) {
        var answer = 0L
        var innerUs = 0L
        var nowNanos = 0L
        var throughOutput = true
        var speed = 1f
        val sink: AudioSink = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            when (method.name) {
                "getCurrentPositionUs" -> {
                    if (throughOutput) {
                        tracker.effective(innerUs, nowNanos)
                        reading.answered(innerUs, tracker)
                    }
                    answer
                }
                "getPlaybackParameters" -> PlaybackParameters(speed)
                else -> null
            }
        } as AudioSink
    }

    @Test
    fun sinkRecordsTheAnswerMovedOntoTheTimestampAndReturnsItUnchanged() {
        val reading = OutputPositionReading()
        val tracker = OutputTimestampTracker(48_000, 8).apply {
            onWritten(48_000L * 8 * 10)
            onPlay(1_000 * ms)
        }
        val fake = TimestampedSink(reading, tracker)
        val record = SinkPositionRecord()
        val sink = OutputEffectsAudioSink(fake.sink, positionRecord = record, nativeDsd = { false }, positionReading = reading)
        sink.setOutputStreamOffsetUs(offset)

        // Started: the first reading's output position (400 ms) is the anchor; the answer for 500 ms is moved back.
        fake.answer = offset + 10_000_000L
        fake.innerUs = 400_000L
        fake.nowNanos = 1_001 * ms
        assertEquals(fake.answer, sink.getCurrentPositionUs(false))
        fake.innerUs = 500_000L
        fake.answer = offset + 10_100_000L
        assertEquals(fake.answer, sink.getCurrentPositionUs(false))
        assertEquals(offset + 10_000_000L, record.snapshot()[0])
        assertEquals(0L, record.snapshot()[4])

        // The timestamp becomes valid between two position calls (the output's timer): the held position moves on.
        // Another output's timestamp does not move it.
        reading.onMoved!!.invoke(7L, 1_190 * ms, 900_000L)
        assertEquals(0L, record.snapshot()[4])
        reading.onMoved!!.invoke(0L, 1_200 * ms, 450_000L)
        assertArrayEquals(longArrayOf(offset + 10_050_000L, 1_200 * ms, offset, 0L, 1L), record.snapshot())

        // Valid: the answer moved by (timestamp − Media3's output position).
        tracker.onTimestamp(true, 48L * 1_000L, 1_195 * ms, 1_200 * ms)
        tracker.onTimestamp(true, 48L * 1_010L, 1_205 * ms, 1_210 * ms)
        fake.innerUs = 1_100_000L
        fake.answer = offset + 10_700_000L
        fake.nowNanos = 1_215 * ms
        assertEquals(fake.answer, sink.getCurrentPositionUs(false))
        // Timestamp: 1 010 ms + 10 ms = 1 020 ms; Media3: 1 100 ms → 80 ms earlier.
        assertEquals(offset + 10_620_000L, record.snapshot()[0])
        assertEquals(1L, record.snapshot()[4])
        // Paused 30 ms of track later: the record moves to where the track was paused, by the output's difference.
        reading.onMoved!!.invoke(0L, 1_245 * ms, 1_050_000L)
        assertArrayEquals(longArrayOf(offset + 10_650_000L, 1_245 * ms, offset, 0L, 1L), record.snapshot())

        // Another speed: the answer as it is.
        fake.speed = 2f
        fake.answer = offset + 10_800_000L
        sink.getCurrentPositionUs(false)
        assertEquals(offset + 10_800_000L, record.snapshot()[0])
        assertEquals(1L, record.snapshot()[4])

        // An output that is not timestamped (the USB exclusive output): the answer as it is.
        fake.speed = 1f
        fake.throughOutput = false
        fake.answer = offset + 10_900_000L
        sink.getCurrentPositionUs(false)
        assertEquals(offset + 10_900_000L, record.snapshot()[0])

        // A flush drops the held position: a late timer promotes nothing.
        fake.throughOutput = true
        tracker.onFlush()
        tracker.onWritten(48_000L * 8)
        tracker.onPlay(2_000 * ms)
        fake.innerUs = 0L
        fake.answer = offset + 20_000_000L
        fake.nowNanos = 2_001 * ms
        sink.getCurrentPositionUs(false)
        assertEquals(0L, record.snapshot()[4])
        sink.flush()
        reading.onMoved!!.invoke(0L, 2_100 * ms, 50_000L)
        assertArrayEquals(longArrayOf(unknown, unknown, offset, 0L, 1L), record.snapshot())
    }

    @Test
    fun theRecordKeepsTheSinksUpdateIntervalWithinACourse() {
        val record = SinkPositionRecord()
        record.recordOffset(offset)
        assertEquals(unknown, record.interval())
        record.recordPosition(offset + 1_000_000L, 100 * ms)
        assertEquals(unknown, record.interval())
        record.recordPosition(offset + 1_010_000L, 110 * ms)
        assertEquals(10 * ms, record.interval())
        // A new course (a seek, a start after a pause): the gap before it is not the cadence; the last interval stays.
        record.startSegment(1L)
        record.recordPosition(offset + 5_000_000L, 2_000 * ms)
        assertEquals(10 * ms, record.interval())
        record.recordPosition(offset + 5_012_000L, 2_012 * ms)
        assertEquals(12 * ms, record.interval())
        record.invalidatePosition()
        record.recordPosition(offset + 6_000_000L, 9_000 * ms)
        assertEquals(12 * ms, record.interval())
    }

    @Test
    fun theReportedPositionCarriesTheSinksIntervalRoundedUp() {
        fun pick(intervalNanos: Long, trackMs: Long? = 10_000L) = PlaybackPositionRules.choose(
            sinkUs = trackMs?.let { offset + it * 1000L } ?: unknown,
            sinkAtNanos = if (trackMs == null) unknown else 1_000 * ms,
            offsetUs = offset,
            recordSegment = 3L,
            currentSegment = 3L,
            currentPositionMs = 9_800L,
            playing = true,
            speed = 1f,
            durationMs = 200_000L,
            nowNanos = 1_005 * ms,
            recordIntervalNanos = intervalNanos,
        )
        assertEquals(10L, pick(10 * ms).measureIntervalMs)
        assertEquals(11L, pick(10 * ms + 1).measureIntervalMs)
        assertEquals(0L, pick(unknown).measureIntervalMs)
        // A reading of `currentPosition` is taken now: nothing to add for the measurement.
        assertEquals(0L, pick(10 * ms, trackMs = null).measureIntervalMs)
    }
}
