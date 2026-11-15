package com.moemusicplayer.mediaindex

import android.os.Handler
import android.util.Log
import androidx.media3.common.Player

/** Pure arithmetic of the probe, unit-tested. */
object PositionProbeRules {
    /**
     * The hypothesis under test: track position ≈ (sink position − output stream offset), in ms; [SinkPositionRecord.UNKNOWN]
     * when either is unknown.
     */
    fun trackPositionMs(sinkUs: Long, offsetUs: Long): Long = PlaybackPositionRules.trackPositionMs(sinkUs, offsetUs)

    /** The first 8 characters of a media id, `-` when there is none. */
    fun shortId(mediaId: String?): String = if (mediaId.isNullOrEmpty()) "-" else mediaId.take(8)
}

/**
 * The position comparison log (diagnostics only, changes nothing). Off unless `adb shell setprop log.tag.MoePosProbe
 * DEBUG` was set before the playback service started (read once in [create]); then every 20 ms on the main thread it
 * logs Media3's `currentPosition` next to the sink's own position ([SinkPositionRecord], which is kept whether the probe
 * runs or not: the reported position comes from it, [PlaybackPositionRules]), and one line for each play / pause / seek.
 */
class PositionProbe private constructor(
    private val handler: Handler,
    private val record: SinkPositionRecord,
    private val player: () -> Player?,
) {
    private val scratch = LongArray(SinkPositionRecord.FIELDS)
    private var running = false

    private val tick = object : Runnable {
        override fun run() {
            if (!running) return
            player()?.let { sample(it) }
            handler.postDelayed(this, SAMPLE_MS)
        }
    }

    private fun start() {
        running = true
        handler.postDelayed(tick, SAMPLE_MS)
        Log.d(TAG, "probe on: sample=${SAMPLE_MS}ms")
    }

    fun stop() {
        running = false
        handler.removeCallbacks(tick)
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
                "seg=${scratch[3]}/${record.requestedSegment} " +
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

        /** The probe when `log.tag.MoePosProbe` is DEBUG now, otherwise null (nothing runs). */
        fun create(handler: Handler, record: SinkPositionRecord, player: () -> Player?): PositionProbe? {
            if (!Log.isLoggable(TAG, Log.DEBUG)) return null
            return PositionProbe(handler, record, player).also { it.start() }
        }
    }
}
