package com.moemusicplayer.mediaindex

import org.junit.Assert.assertFalse
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject

class PlaybackProtocolStateTest {
    @Test
    fun expiredLoadCannotAcknowledgeALaterRequestForTheSameTrack() {
        val fence = PlaybackLoadFence()
        val firstInstance = fence.begin("command-1", "track-7")

        assertTrue(fence.cancel("command-1"))
        val secondInstance = fence.begin("command-2", "track-7")

        assertTrue(secondInstance > firstInstance)
        assertFalse(fence.matchesReady("track-7", "command-1"))
        assertTrue(fence.matchesReady("track-7", "command-2"))
        assertFalse(fence.finish("command-1"))
        assertFalse("a stale timeout must not cancel the current load", fence.cancel("command-1"))
        assertTrue(fence.matchesReady("track-7", "command-2"))
    }

    @Test
    fun queueCapabilitiesExposeOnlyRustAuthorizedTransportActions() {
        val empty = QueueCapabilities(canNext = false, canPrevious = false)
        assertFalse(empty.allowsNext())
        assertFalse(empty.allowsPrevious())

        val singleTrack = QueueCapabilities(canNext = true, canPrevious = false)
        assertTrue(singleTrack.allowsNext())
        assertFalse(singleTrack.allowsPrevious())

        val multiTrack = QueueCapabilities(canNext = true, canPrevious = true)
        assertTrue(multiTrack.allowsNext())
        assertTrue(multiTrack.allowsPrevious())
    }

    @Test
    fun ackWireFixtureCarriesGlobalStringEventIdAndNumericGenerationAndLoadInstance() {
        val snapshot = PlaybackEventEnvelope.snapshot(
            serviceGeneration = 7L,
            loadInstance = 12L,
            trackId = "track-7",
            mediaKey = "command-12",
            state = "paused",
            positionMs = 1234L,
            durationMs = 9000L,
            volume = 0.75,
            error = null,
            positionAtNanos = 123_456_789_000L,
            speed = 1.25,
        )
        val ack = PlaybackEventEnvelope.sequence(
            JSONObject()
                .put("kind", "ack")
                .put("commandId", "12")
                .put("requestId", "19")
                .put("snapshot", snapshot),
            serviceGeneration = 7L,
            eventId = "184",
        )
        val encodedFixture = ack.toString()
        val decoded = JSONObject(encodedFixture)
        val decodedSnapshot = decoded.getJSONObject("snapshot")

        assertEquals("ack", decoded.getString("kind"))
        assertEquals("184", decoded.getString("eventId"))
        assertEquals("12", decoded.getString("commandId"))
        assertEquals("19", decoded.getString("requestId"))
        assertEquals(1, decoded.getInt("v"))
        assertEquals(7L, decoded.getLong("serviceGeneration"))
        assertEquals(12L, decodedSnapshot.getLong("loadInstance"))
        assertEquals(7L, decodedSnapshot.getLong("serviceGeneration"))
        assertEquals("track-7", decodedSnapshot.getString("trackId"))
        assertEquals("command-12", decodedSnapshot.getString("mediaKey"))
        assertTrue(decoded.get("eventId") is String)
        assertTrue(decoded.get("serviceGeneration") is Number)
        assertTrue(decodedSnapshot.get("loadInstance") is Number)
        assertTrue(decodedSnapshot.get("serviceGeneration") is Number)
        assertTrue(decodedSnapshot.isNull("error"))
        assertEquals(123_456_789_000L, decodedSnapshot.getLong("positionAtNanos"))
        assertEquals(1.25, decodedSnapshot.getDouble("speed"), 0.0)
    }

    @Test
    fun aSnapshotWithoutAReadingTimeSaysSo() {
        val snapshot = PlaybackEventEnvelope.snapshot(
            serviceGeneration = 1L, loadInstance = 0L, trackId = null, mediaKey = null, state = "empty",
            positionMs = 0L, durationMs = null, volume = 1.0, error = null,
        )
        assertTrue(JSONObject(snapshot.toString()).isNull("positionAtNanos"))
        assertEquals(1.0, snapshot.getDouble("speed"), 0.0)
    }

    @Test
    fun aSeekWhilePlayingIsBufferingNotAPause() {
        fun name(isPlaying: Boolean, playWhenReady: Boolean, buffering: Boolean, ready: Boolean = false) =
            playbackStateName(
                hasError = false, ended = false, isPlaying = isPlaying, playWhenReady = playWhenReady,
                buffering = buffering, stopped = false, ready = ready, hasItem = true,
            )
        // seekTo while playing: Media3 drops to STATE_BUFFERING with isPlaying false but playWhenReady still true.
        assertEquals("buffering", name(isPlaying = false, playWhenReady = true, buffering = true))
        assertEquals("playing", name(isPlaying = true, playWhenReady = true, buffering = false, ready = true))
        // A seek while paused stays paused/ready, never buffering.
        assertEquals("ready", name(isPlaying = false, playWhenReady = false, buffering = true))
        assertEquals("paused", name(isPlaying = false, playWhenReady = false, buffering = false, ready = true))
        assertEquals(
            "error",
            playbackStateName(true, false, false, true, true, false, false, true),
        )
        assertEquals("empty", playbackStateName(false, false, false, true, true, false, false, false))
    }

    @Test
    fun aLoadThatIsOnlyWaitingDoesNotHoldBackTheNextCommand() {
        // A track on a slow server: its load waits for the source; the next choice of track must still be fetched.
        assertTrue(PlaybackCommandGate.mayPreempt(loadAwaitingReady = true, artworkPreparing = false))
        assertTrue(PlaybackCommandGate.mayPreempt(loadAwaitingReady = false, artworkPreparing = true))
        // Any other command in flight (a seek, a pause) still holds the next one back.
        assertFalse(PlaybackCommandGate.mayPreempt(loadAwaitingReady = false, artworkPreparing = false))
        // A load whose file is still being checked (a slow server) is replaceable too.
        assertTrue(
            PlaybackCommandGate.mayPreempt(loadAwaitingReady = false, artworkPreparing = false, preflighting = true),
        )
    }

    @Test
    fun onlyTheNewestLoadMaySwitchTracksOnceItsFileHasBeenChecked() {
        val gate = LoadPreflightGate()
        gate.begin("load-1")
        assertTrue(gate.mayCommit("load-1"))
        // The user chose another track while the first file was still being checked.
        gate.begin("load-2")
        assertFalse(gate.mayCommit("load-1"))
        assertTrue(gate.mayCommit("load-2"))
    }

    @Test
    fun aLoadRustGaveUpWaitingForIsNeverSwitchedTo() {
        val gate = LoadPreflightGate()
        gate.begin("load-5")
        gate.cancel("load-5")
        assertFalse(gate.mayCommit("load-5"))
        gate.finish("load-5")
        // A later load with the same id cannot exist, but a finished cancellation is forgotten.
        gate.begin("load-5")
        assertTrue(gate.mayCommit("load-5"))
        // Cancelling nothing in particular changes nothing.
        gate.cancel("")
        assertTrue(gate.mayCommit("load-5"))
    }
}
