package com.moemusicplayer.mediaindex

import org.junit.Assert.assertEquals
import org.junit.Test

/** The position comparison probe (diagnostics only). */
class PositionProbeTest {
    private val unknown = SinkPositionRecord.UNKNOWN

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
}
