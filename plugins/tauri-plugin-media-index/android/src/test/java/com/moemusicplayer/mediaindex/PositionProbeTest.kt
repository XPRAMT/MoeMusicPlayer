package com.moemusicplayer.mediaindex

import androidx.media3.exoplayer.audio.AudioSink
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import java.lang.reflect.Proxy

/** The position comparison probe (diagnostics only): it records what the sink answers and never changes it. */
class PositionProbeTest {
    private val unknown = SinkPositionRecord.UNKNOWN

    private fun SinkPositionRecord.snapshot(): LongArray = LongArray(3).also { read(it) }

    @Test
    fun trackPositionIsSinkMinusOffsetInMs() {
        assertEquals(1_500L, PositionProbeRules.trackPositionMs(1_000_001_500_000L, 1_000_000_000_000L))
        assertEquals(1_500L, PositionProbeRules.trackPositionMs(1_000_001_500_999L, 1_000_000_000_000L))
        assertEquals(-1L, PositionProbeRules.trackPositionMs(999_999_999_000L, 1_000_000_000_000L))
        assertEquals(unknown, PositionProbeRules.trackPositionMs(unknown, 1_000_000_000_000L))
        assertEquals(unknown, PositionProbeRules.trackPositionMs(1_000_001_500_000L, unknown))
    }

    @Test
    fun shortIdTakesEightCharacters() {
        assertEquals("abcdef01", PositionProbeRules.shortId("abcdef0123456789"))
        assertEquals("abc", PositionProbeRules.shortId("abc"))
        assertEquals("-", PositionProbeRules.shortId(null))
        assertEquals("-", PositionProbeRules.shortId(""))
    }

    @Test
    fun recordDoesNothingWhileOff() {
        val record = SinkPositionRecord()
        record.recordPosition(5_000L, 77L)
        record.recordOffset(1_000L)
        assertArrayEquals(longArrayOf(unknown, unknown, unknown), record.snapshot())
    }

    @Test
    fun recordKeepsTheLastPositionAndOffset() {
        val record = SinkPositionRecord().apply { enabled = true }
        record.recordOffset(1_000_000_000_000L)
        record.recordPosition(1_000_000_020_000L, 11L)
        record.recordPosition(AudioSink.CURRENT_POSITION_NOT_SET, 12L)
        assertArrayEquals(longArrayOf(1_000_000_020_000L, 11L, 1_000_000_000_000L), record.snapshot())
        record.recordOffset(androidx.media3.common.C.TIME_UNSET)
        assertEquals(unknown, record.snapshot()[2])
    }

    @Test
    fun flushDropsThePositionAndResetDropsBoth() {
        val record = SinkPositionRecord().apply { enabled = true }
        record.recordOffset(1_000L)
        record.recordPosition(9_000L, 5L)
        record.invalidatePosition()
        assertArrayEquals(longArrayOf(unknown, unknown, 1_000L), record.snapshot())
        record.recordPosition(9_000L, 5L)
        record.invalidateAll()
        assertArrayEquals(longArrayOf(unknown, unknown, unknown), record.snapshot())
    }

    @Test
    fun sinkReturnsTheWrappedValueAndRecordsIt() {
        var answer = 1_000_000_123_000L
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

        // Off: the value passes through and nothing is kept.
        assertEquals(answer, sink.getCurrentPositionUs(false))
        assertEquals(unknown, record.snapshot()[0])

        record.enabled = true
        sink.setOutputStreamOffsetUs(1_000_000_000_000L)
        assertEquals(1_000_000_000_000L, offsetSet)
        assertEquals(answer, sink.getCurrentPositionUs(false))
        assertEquals(answer, record.snapshot()[0])
        answer = AudioSink.CURRENT_POSITION_NOT_SET
        assertEquals(AudioSink.CURRENT_POSITION_NOT_SET, sink.getCurrentPositionUs(true))
        assertEquals(1_000_000_123_000L, record.snapshot()[0])

        sink.flush()
        assertArrayEquals(longArrayOf(unknown, unknown, 1_000_000_000_000L), record.snapshot())
        sink.reset()
        assertEquals(unknown, record.snapshot()[2])
    }
}
