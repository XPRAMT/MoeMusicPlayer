package com.moemusicplayer.mediaindex

import androidx.media3.exoplayer.audio.AudioSink

/**
 * What the output sink last answered for its position ([AudioSink.getCurrentPositionUs], called by the audio renderer
 * on the playback thread about every 10 ms while it plays) with its nanoTime, the output stream offset Media3 last set
 * ([AudioSink.setOutputStreamOffsetUs]) and the playback segment the position belongs to. [OutputEffectsAudioSink]
 * writes it always (a few volatile stores per call; nothing here changes a value the sink returns), [snapshot]
 * readers on the main thread pick the reported position from it ([PlaybackPositionRules]).
 *
 * A segment is one uninterrupted course of the position: the main thread opens a new one ([requestNewSegment]) at every
 * seek, item change and start of playing, and a player message sent right after it ([startSegment], on the playback
 * thread, so it runs after the playback thread handled the seek or the item) drops the position written before. Until
 * then the position belongs to the old segment and is not used: a seek within a second is not reported from the
 * position before it.
 *
 * One writer (the playback thread), no allocation: every write goes under a sequence counter (odd while a write is in
 * progress), so a reader never pairs a position with the time, offset or segment of another one.
 */
class SinkPositionRecord {
    @Volatile private var sequence = 0L
    @Volatile private var positionUs = UNKNOWN
    @Volatile private var atNanos = UNKNOWN
    @Volatile private var offsetUs = UNKNOWN
    @Volatile private var segment = 0L

    /** Main thread only writes it: the segment a position must belong to now. */
    @Volatile var requestedSegment = 0L
        private set

    fun recordPosition(positionUs: Long, nowNanos: Long) {
        if (positionUs == AudioSink.CURRENT_POSITION_NOT_SET) return
        write(positionUs, nowNanos, offsetUs, segment)
    }

    /**
     * A new output stream offset (a new stream): the last position was measured against the old one, so it no longer
     * holds until the next [recordPosition]. [offsetUs] `C.TIME_UNSET` (or any negative) is kept as unknown.
     */
    fun recordOffset(offsetUs: Long) = write(UNKNOWN, UNKNOWN, if (offsetUs >= 0L) offsetUs else UNKNOWN, segment)

    /** A flush (seek, new start): the last position no longer holds. The offset stays: Media3 does not set it again. */
    fun invalidatePosition() = write(UNKNOWN, UNKNOWN, offsetUs, segment)

    /** A reset (the sink is released, the renderer sets the offset again for the next stream). */
    fun invalidateAll() = write(UNKNOWN, UNKNOWN, UNKNOWN, segment)

    /** Main thread: a new segment begins; returns its number, for the [startSegment] message sent right after. */
    fun requestNewSegment(): Long {
        requestedSegment += 1
        return requestedSegment
    }

    /** Playback thread (a player message): positions from now on belong to [number]; the last one does not. */
    fun startSegment(number: Long) = write(UNKNOWN, UNKNOWN, offsetUs, number)

    private fun write(positionUs: Long, atNanos: Long, offsetUs: Long, segment: Long) {
        sequence += 1
        this.positionUs = positionUs
        this.atNanos = atNanos
        this.offsetUs = offsetUs
        this.segment = segment
        sequence += 1
    }

    /** Fills [into] (at least [FIELDS] long) with `[sink position µs, its nanoTime, offset µs, segment]`, [UNKNOWN] where nothing is known. */
    fun read(into: LongArray) {
        while (true) {
            val before = sequence
            // A write in progress takes a few field stores: try again.
            if (before and 1L != 0L) continue
            val position = positionUs
            val at = atNanos
            val offset = offsetUs
            val number = segment
            if (sequence != before) continue
            into[0] = position
            into[1] = at
            into[2] = offset
            into[3] = number
            return
        }
    }

    companion object {
        const val UNKNOWN = -1L
        const val FIELDS = 4
    }
}

/**
 * Which position the playback service reports to Rust (`positionMs` with its `positionAtNanos`, ADR 0028). Media3's
 * `currentPosition` moves only in steps (about every 0.25 s while playing), so a reading of it is behind by a varying
 * amount; the output sink's own position ([SinkPositionRecord]) is asked by the renderer about every 10 ms and is the
 * value Media3's position is made of, so it is reported whenever it can be trusted, paired with the time it was
 * measured. Otherwise the report is what it was before: `currentPosition` at the reading time. No smoothing, no
 * monotonic rule: only the source changes (the front end's clock handles the rest).
 */
object PlaybackPositionRules {
    /** The sink position and `currentPosition` may differ at most this much (the 0.25 s step plus margin). */
    const val MAX_DIFFERENCE_MS = 1_000L

    data class Reported(val positionMs: Long, val atNanos: Long, val fromSink: Boolean)

    /** Track position = (sink position − output stream offset), in ms; [SinkPositionRecord.UNKNOWN] when either is unknown. */
    fun trackPositionMs(sinkUs: Long, offsetUs: Long): Long =
        if (sinkUs < 0L || offsetUs < 0L) SinkPositionRecord.UNKNOWN else Math.floorDiv(sinkUs - offsetUs, 1000L)

    /**
     * The sink position is used when the record is known and of [currentSegment] (written after the last seek, item
     * change and start of playing reached the playback thread), lies in `0..durationMs` (no upper bound when
     * [durationMs] is null) and, carried forward to [nowNanos] while [playing] at [speed], differs from
     * [currentPositionMs] by at most [MAX_DIFFERENCE_MS] (guards a record that is old or of another stream). Its time
     * is the record's time while [playing] (Rust carries it forward from there); while not playing the sink is not
     * asked any more and its last position still holds now, so the reading time [nowNanos] goes with it (nothing is
     * carried forward from an old time even if a later state were taken as playing). Otherwise [currentPositionMs]
     * (at least 0) at [nowNanos].
     */
    fun choose(
        sinkUs: Long,
        sinkAtNanos: Long,
        offsetUs: Long,
        recordSegment: Long,
        currentSegment: Long,
        currentPositionMs: Long,
        playing: Boolean,
        speed: Float,
        durationMs: Long?,
        nowNanos: Long,
    ): Reported {
        val fallback = Reported(currentPositionMs.coerceAtLeast(0L), nowNanos, false)
        if (recordSegment != currentSegment || sinkAtNanos < 0L) return fallback
        val trackMs = trackPositionMs(sinkUs, offsetUs)
        if (trackMs < 0L) return fallback
        if (durationMs != null && trackMs > durationMs) return fallback
        val carriedMs = if (playing && speed > 0f && nowNanos > sinkAtNanos) {
            trackMs + Math.round((nowNanos - sinkAtNanos) / 1_000_000.0 * speed)
        } else {
            trackMs
        }
        if (Math.abs(carriedMs - currentPositionMs) > MAX_DIFFERENCE_MS) return fallback
        return Reported(trackMs, if (playing) sinkAtNanos else nowNanos, true)
    }
}
