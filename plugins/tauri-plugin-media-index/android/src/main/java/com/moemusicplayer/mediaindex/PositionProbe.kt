package com.moemusicplayer.mediaindex

import android.os.Handler
import android.util.Log
import androidx.media3.common.Player
import androidx.media3.exoplayer.audio.AudioSink

/**
 * Diagnostics only: what the output sink last answered for its position ([AudioSink.getCurrentPositionUs], called by the
 * audio renderer on the playback thread) and the output stream offset Media3 last set
 * ([AudioSink.setOutputStreamOffsetUs]). [OutputEffectsAudioSink] writes it, [PositionProbe] reads it on the main
 * thread. While [enabled] is false (the default: the probe is off) [recordPosition] and [recordOffset] do nothing but
 * read that flag; nothing here changes a value the sink returns.
 *
 * One writer (the playback thread), no allocation: the position and its time are written under a sequence counter (odd
 * while a write is in progress), so a reader never pairs a position with the time of another one.
 */
class SinkPositionRecord {
    @Volatile var enabled = false

    @Volatile private var sequence = 0L
    @Volatile private var positionUs = UNKNOWN
    @Volatile private var atNanos = UNKNOWN
    @Volatile private var offsetUs = UNKNOWN

    fun recordPosition(positionUs: Long, nowNanos: Long) {
        if (!enabled || positionUs == AudioSink.CURRENT_POSITION_NOT_SET) return
        writePosition(positionUs, nowNanos)
    }

    /** [offsetUs] `C.TIME_UNSET` (or any negative) is kept as unknown. */
    fun recordOffset(offsetUs: Long) {
        if (!enabled) return
        this.offsetUs = if (offsetUs >= 0L) offsetUs else UNKNOWN
    }

    /** A flush (seek, new start): the last position no longer holds. The offset stays: Media3 does not set it again. */
    fun invalidatePosition() {
        if (!enabled) return
        writePosition(UNKNOWN, UNKNOWN)
    }

    /** A reset (the sink is released, the renderer sets the offset again for the next stream). */
    fun invalidateAll() {
        if (!enabled) return
        writePosition(UNKNOWN, UNKNOWN)
        offsetUs = UNKNOWN
    }

    private fun writePosition(positionUs: Long, atNanos: Long) {
        sequence += 1
        this.positionUs = positionUs
        this.atNanos = atNanos
        sequence += 1
    }

    /** Fills [into] with `[sink position µs, its nanoTime, offset µs]`, [UNKNOWN] where nothing is known. */
    fun read(into: LongArray) {
        while (true) {
            val before = sequence
            // A write in progress takes a few field stores: try again.
            if (before and 1L != 0L) continue
            val position = positionUs
            val at = atNanos
            if (sequence != before) continue
            into[0] = position
            into[1] = at
            into[2] = offsetUs
            return
        }
    }

    companion object {
        const val UNKNOWN = -1L
    }
}

/** Pure arithmetic of the probe, unit-tested. */
object PositionProbeRules {
    /**
     * The hypothesis under test: track position ≈ (sink position − output stream offset), in ms; [SinkPositionRecord.UNKNOWN]
     * when either is unknown.
     */
    fun trackPositionMs(sinkUs: Long, offsetUs: Long): Long =
        if (sinkUs < 0L || offsetUs < 0L) SinkPositionRecord.UNKNOWN else Math.floorDiv(sinkUs - offsetUs, 1000L)

    /** The first 8 characters of a media id, `-` when there is none. */
    fun shortId(mediaId: String?): String = if (mediaId.isNullOrEmpty()) "-" else mediaId.take(8)
}

/**
 * The position comparison log (diagnostics only, changes nothing). Off unless `adb shell setprop log.tag.MoePosProbe
 * DEBUG` was set before the playback service started (read once in [create]); then every 20 ms on the main thread it
 * logs Media3's `currentPosition` next to the sink's own position, and one line for each play / pause / seek.
 */
class PositionProbe private constructor(
    private val handler: Handler,
    private val record: SinkPositionRecord,
    private val player: () -> Player?,
) {
    private val scratch = LongArray(3)
    private var running = false

    private val tick = object : Runnable {
        override fun run() {
            if (!running) return
            player()?.let { sample(it) }
            handler.postDelayed(this, SAMPLE_MS)
        }
    }

    private fun start() {
        record.enabled = true
        running = true
        handler.postDelayed(tick, SAMPLE_MS)
        Log.d(TAG, "probe on: sample=${SAMPLE_MS}ms")
    }

    fun stop() {
        running = false
        handler.removeCallbacks(tick)
        record.enabled = false
    }

    private fun sample(player: Player) {
        val now = System.nanoTime()
        record.read(scratch)
        val sink = scratch[0]
        val offset = scratch[2]
        Log.d(
            TAG,
            "now=$now exo=${player.currentPosition} state=${player.playbackState} playing=${player.isPlaying} " +
                "pwr=${player.playWhenReady} speed=${player.playbackParameters.speed} sink=$sink sinkAt=${scratch[1]} " +
                "off=$offset sinkMs=${PositionProbeRules.trackPositionMs(sink, offset)} " +
                "item=${PositionProbeRules.shortId(player.currentMediaItem?.mediaId)}",
        )
    }

    /** [event] `play` / `pause` / `seek`, logged before the player executes it; [source] `rust` or `session`. */
    fun event(event: String, source: String, targetMs: Long? = null) {
        if (!running) return
        val player = player() ?: return
        Log.d(
            TAG,
            "now=${System.nanoTime()} event=$event src=$source target=${targetMs ?: -1} exo=${player.currentPosition} " +
                "item=${PositionProbeRules.shortId(player.currentMediaItem?.mediaId)}",
        )
    }

    companion object {
        const val TAG = "MoePosProbe"
        const val SAMPLE_MS = 20L

        /** The probe when `log.tag.MoePosProbe` is DEBUG now, otherwise null (nothing runs, [record] stays off). */
        fun create(handler: Handler, record: SinkPositionRecord, player: () -> Player?): PositionProbe? {
            if (!Log.isLoggable(TAG, Log.DEBUG)) return null
            return PositionProbe(handler, record, player).also { it.start() }
        }
    }
}
