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

    /** Where a reported position came from: `sink` (with its time), `hold` (the sink's, not sounding: no time) or `exo`. */
    fun reportSource(reported: PlaybackPositionRules.Reported): String = when {
        !reported.fromSink -> "exo"
        reported.atNanos == null -> "hold"
        else -> "sink"
    }

    /** The first 8 characters of a media id, `-` when there is none. */
    fun shortId(mediaId: String?): String = if (mediaId.isNullOrEmpty()) "-" else mediaId.take(8)
}

/**
 * The position comparison log (diagnostics only, changes nothing). Off unless `adb shell setprop log.tag.MoePosProbe
 * DEBUG` was set before the playback service started (read once in [create]); then every 20 ms on the main thread it
 * logs Media3's `currentPosition`, the sink's record ([SinkPositionRecord]: the position to report, its time, whether it
 * was sounding), the AudioTrack output's last reading ([OutputPositionReading]: Media3's output position `inner`, the
 * raw `getPlaybackHeadPosition` `head`, the last `getTimestamp` (`tsOk`, `tsFrames`, `tsAt`, polled at `tsPoll`), the
 * effective output position `eff` with its source and phase) and the reported value with its time and source
 * ([PlaybackPositionRules]: `sink`, `hold` (no time) or `exo`), and one line for each play / pause / seek. The output
 * fields are written on the playback thread and may mix two readings.
 */
class PositionProbe private constructor(
    private val handler: Handler,
    private val record: SinkPositionRecord,
    private val reading: OutputPositionReading,
    private val reported: (Player) -> PlaybackPositionRules.Reported,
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
        reading.diagnostics = true
        handler.postDelayed(tick, SAMPLE_MS)
        Log.d(TAG, "probe on: sample=${SAMPLE_MS}ms")
    }

    fun stop() {
        running = false
        reading.diagnostics = false
        handler.removeCallbacks(tick)
    }

    private fun sample(player: Player) {
        val now = System.nanoTime()
        record.read(scratch)
        val sink = scratch[0]
        val offset = scratch[2]
        val report = reported(player)
        Log.d(
            TAG,
            "now=$now exo=${player.currentPosition} state=${player.playbackState} playing=${player.isPlaying} " +
                "pwr=${player.playWhenReady} speed=${player.playbackParameters.speed} sink=$sink sinkAt=${scratch[1]} " +
                "off=$offset sinkMs=${PositionProbeRules.trackPositionMs(sink, offset)} sounding=${scratch[4]} " +
                "seg=${scratch[3]}/${record.requestedSegment} " +
                "inner=${reading.probeInnerUs} head=${reading.probeHeadFrames} tsOk=${reading.probeTimestampOk} " +
                "tsFrames=${reading.probeTimestampFrames} tsAt=${reading.probeTimestampNanos} " +
                "tsPoll=${reading.probePollNanos} eff=${reading.probeEffectiveUs} effSrc=${reading.probeSource} " +
                "phase=${reading.probePhase} " +
                "rep=${report.positionMs} repAt=${report.atNanos ?: -1} repSrc=${PositionProbeRules.reportSource(report)} " +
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
        fun create(
            handler: Handler,
            record: SinkPositionRecord,
            reading: OutputPositionReading,
            reported: (Player) -> PlaybackPositionRules.Reported,
            player: () -> Player?,
        ): PositionProbe? {
            if (!Log.isLoggable(TAG, Log.DEBUG)) return null
            return PositionProbe(handler, record, reading, reported, player).also { it.start() }
        }
    }
}
