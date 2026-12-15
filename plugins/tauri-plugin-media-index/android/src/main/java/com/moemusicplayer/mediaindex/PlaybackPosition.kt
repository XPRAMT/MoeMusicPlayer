package com.moemusicplayer.mediaindex

import androidx.media3.exoplayer.audio.AudioSink

/**
 * The output position the sink last recorded, with its nanoTime, whether it was sounding yet, the output stream offset
 * Media3 last set ([AudioSink.setOutputStreamOffsetUs]) and the playback segment the position belongs to.
 * [OutputEffectsAudioSink] writes it every time the renderer asks [AudioSink.getCurrentPositionUs] (on the playback
 * thread, as often as the player's work loop runs: every 10 ms at most, and only every few hundred ms right after a
 * start), and again when the output's position moves in between ([replaceLast]: the AudioTrack's timestamp first
 * becomes valid, or the track is paused); the value
 * is the sink's answer moved onto the AudioTrack timestamp when there is one ([OutputPositionReading]), never what the
 * sink returns. [snapshot] readers on the main thread pick the reported position from it ([PlaybackPositionRules]).
 *
 * Not sounding ([recordPosition] with `sounding` false): the output was started but the AudioTrack has no valid
 * timestamp yet, so the position stands at the start of this course (nothing is heard yet, or nothing tells how far it
 * got); it must not be carried forward.
 *
 * A segment is one uninterrupted course of the position: the main thread opens a new one ([requestNewSegment]) at every
 * seek, item change and start of playing, and a player message sent right after it ([startSegment], on the playback
 * thread, so it runs after the playback thread handled the seek or the item) drops the position written before. Until
 * then the position belongs to the old segment and is not used: a seek within a second is not reported from the
 * position before it.
 *
 * The interval between two positions written in a row within one segment is kept too (the sink's measured update
 * interval, carried over to later segments until it is measured again): a reader caps how far it advances a position
 * by it (`PlaybackClockRules.readingIntervalMs`), as Windows does with its pull interval.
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
    @Volatile private var sounding = 1L
    @Volatile private var intervalNanos = UNKNOWN

    /** Playback thread only: the position last written and for [replaceLast]. */
    private var lastWrittenUs = UNKNOWN

    /** Playback thread only: when [recordPosition] last wrote, and in which segment (for the update interval). */
    private var lastRecordNanos = UNKNOWN
    private var lastRecordSegment = UNKNOWN

    /** Main thread only writes it: the segment a position must belong to now. */
    @Volatile var requestedSegment = 0L
        private set

    fun recordPosition(positionUs: Long, nowNanos: Long, sounding: Boolean = true) {
        if (positionUs == AudioSink.CURRENT_POSITION_NOT_SET) return
        // The update interval: only between two positions in a row of one course (a pause or a seek between them is
        // not the sink's cadence).
        if (lastRecordNanos != UNKNOWN && lastRecordSegment == segment && nowNanos > lastRecordNanos) {
            intervalNanos = nowNanos - lastRecordNanos
        }
        lastRecordNanos = nowNanos
        lastRecordSegment = segment
        write(positionUs, nowNanos, offsetUs, segment, if (sounding) 1L else 0L)
    }

    /**
     * The position [expectedUs] is still the last one written (no flush, offset, segment or newer position since):
     * replace it by the sounding [positionUs] at [nowNanos]. Returns whether it did.
     */
    fun replaceLast(expectedUs: Long, positionUs: Long, nowNanos: Long): Boolean {
        if (lastWrittenUs != expectedUs || expectedUs == UNKNOWN) return false
        write(positionUs, nowNanos, offsetUs, segment, 1L)
        return true
    }

    /**
     * A new output stream offset (a new stream): the last position was measured against the old one, so it no longer
     * holds until the next [recordPosition]. [offsetUs] `C.TIME_UNSET` (or any negative) is kept as unknown.
     */
    fun recordOffset(offsetUs: Long) = write(UNKNOWN, UNKNOWN, if (offsetUs >= 0L) offsetUs else UNKNOWN, segment, 1L)

    /** A flush (seek, new start): the last position no longer holds. The offset stays: Media3 does not set it again. */
    fun invalidatePosition() {
        lastRecordNanos = UNKNOWN
        write(UNKNOWN, UNKNOWN, offsetUs, segment, 1L)
    }

    /** A reset (the sink is released, the renderer sets the offset again for the next stream). */
    fun invalidateAll() {
        lastRecordNanos = UNKNOWN
        write(UNKNOWN, UNKNOWN, UNKNOWN, segment, 1L)
    }

    /** Main thread: a new segment begins; returns its number, for the [startSegment] message sent right after. */
    fun requestNewSegment(): Long {
        requestedSegment += 1
        return requestedSegment
    }

    /** Playback thread (a player message): positions from now on belong to [number]; the last one does not. */
    fun startSegment(number: Long) {
        lastRecordNanos = UNKNOWN
        write(UNKNOWN, UNKNOWN, offsetUs, number, 1L)
    }

    private fun write(positionUs: Long, atNanos: Long, offsetUs: Long, segment: Long, sounding: Long) {
        sequence += 1
        this.positionUs = positionUs
        this.atNanos = atNanos
        this.offsetUs = offsetUs
        this.segment = segment
        this.sounding = sounding
        sequence += 1
        lastWrittenUs = positionUs
    }

    /**
     * Fills [into] (at least [FIELDS] long) with `[sink position µs, its nanoTime, offset µs, segment, sounding (1 or
     * 0), update interval ns]`, [UNKNOWN] where nothing is known.
     */
    fun read(into: LongArray) {
        while (true) {
            val before = sequence
            // A write in progress takes a few field stores: try again.
            if (before and 1L != 0L) continue
            val position = positionUs
            val at = atNanos
            val offset = offsetUs
            val number = segment
            val heard = sounding
            val interval = intervalNanos
            if (sequence != before) continue
            into[0] = position
            into[1] = at
            into[2] = offset
            into[3] = number
            into[4] = heard
            into[5] = interval
            return
        }
    }

    companion object {
        const val UNKNOWN = -1L
        const val FIELDS = 6
    }
}

/**
 * Which position the playback service reports to Rust (`positionMs` with its `positionAtNanos`, ADR 0028). Media3's
 * `currentPosition` is the renderer's last sink answer carried forward on the main thread, so a reading of it is off
 * by a varying amount; the sink's own record ([SinkPositionRecord]) is reported whenever it can be trusted, paired with
 * the time it was measured. Otherwise the report is what it was before: `currentPosition` at the reading time. No
 * smoothing, no monotonic rule: only the source changes (the front end's clock handles the rest).
 */
object PlaybackPositionRules {
    /** The sink position and `currentPosition` may differ at most this much (guards a record that is old or of another stream). */
    const val MAX_DIFFERENCE_MS = 1_000L

    /**
     * [atNanos] null: the position is not carried forward from any time (the output was started but is not sounding
     * yet, [SinkPositionRecord]); Rust then reports it as it is until the next snapshot.
     */
    data class Reported(
        val positionMs: Long,
        val atNanos: Long?,
        val fromSink: Boolean,
        /** How often the source measures it (the sink's update interval; 0 for a reading of `currentPosition` now). */
        val measureIntervalMs: Long = 0L,
    )

    /** Track position = (sink position − output stream offset), in ms; [SinkPositionRecord.UNKNOWN] when either is unknown. */
    fun trackPositionMs(sinkUs: Long, offsetUs: Long): Long =
        if (sinkUs < 0L || offsetUs < 0L) SinkPositionRecord.UNKNOWN else Math.floorDiv(sinkUs - offsetUs, 1000L)

    /**
     * The sink position is used when the record is known and of [currentSegment] (written after the last seek, item
     * change and start of playing reached the playback thread), lies in `0..durationMs` (no upper bound when
     * [durationMs] is null) and is close enough to [currentPositionMs]:
     * - sounding ([recordSounding]): carried forward to [nowNanos] while [playing] at [speed], it differs from
     *   [currentPositionMs] by at most [MAX_DIFFERENCE_MS]. Its time is the record's time while [playing] (Rust carries
     *   it forward from there); while not playing the sink's last position still holds now, so the reading time
     *   [nowNanos] goes with it.
     * - not sounding yet while [playing]: it stands where this course starts and is reported without a time (not
     *   carried forward). Media3's own position moves on meanwhile, from the same start, for at most
     *   [OutputTimestampTracker.HOLD_LIMIT_MS]: it may be ahead of it by that much more.
     * Otherwise [currentPositionMs] (at least 0) at [nowNanos].
     *
     * The two sources differ by little (both come from the sink), so a change of source within a course (a record
     * dropped at a segment or a flush until the sink answers again) moves the reported position by little; the
     * [MAX_DIFFERENCE_MS] guard only rejects a record of another course.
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
        recordSounding: Boolean = true,
        recordIntervalNanos: Long = SinkPositionRecord.UNKNOWN,
    ): Reported {
        // Rounded up: a cap from it must not be shorter than the real cadence.
        val measureMs = if (recordIntervalNanos > 0L) (recordIntervalNanos + 999_999L) / 1_000_000L else 0L
        val fallback = Reported(currentPositionMs.coerceAtLeast(0L), nowNanos, false)
        if (recordSegment != currentSegment || sinkAtNanos < 0L) return fallback
        val trackMs = trackPositionMs(sinkUs, offsetUs)
        if (trackMs < 0L) return fallback
        if (durationMs != null && trackMs > durationMs) return fallback
        if (playing && !recordSounding) {
            val ahead = currentPositionMs - trackMs
            if (ahead < -MAX_DIFFERENCE_MS || ahead > MAX_DIFFERENCE_MS + OutputTimestampTracker.HOLD_LIMIT_MS) return fallback
            return Reported(trackMs, null, true, measureMs)
        }
        val carriedMs = if (playing && speed > 0f && nowNanos > sinkAtNanos) {
            trackMs + Math.round((nowNanos - sinkAtNanos) / 1_000_000.0 * speed)
        } else {
            trackMs
        }
        if (Math.abs(carriedMs - currentPositionMs) > MAX_DIFFERENCE_MS) return fallback
        return Reported(trackMs, if (playing) sinkAtNanos else nowNanos, true, measureMs)
    }
}
