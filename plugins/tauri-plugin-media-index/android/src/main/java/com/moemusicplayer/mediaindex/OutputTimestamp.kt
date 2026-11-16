package com.moemusicplayer.mediaindex

import android.media.AudioTimestamp
import android.media.AudioTrack
import android.os.Handler
import android.os.Looper
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.exoplayer.audio.AudioOutputProvider
import androidx.media3.exoplayer.audio.AudioTrackAudioOutput
import androidx.media3.exoplayer.audio.ForwardingAudioOutput

/**
 * Where the AudioTrack really is, from its public timestamp (`AudioTrack.getTimestamp`: frame `framePosition` was
 * presented at `nanoTime`), kept beside Media3's own output position without changing it (ADR 0028). Media3's
 * `AudioTrackPositionTracker` starts every course with an estimate (frames the mixer took, minus a latency guess, held
 * to 0.9–1.1 × speed) and only later moves onto the timestamp, in one step; the timestamp is what is heard.
 *
 * Pure arithmetic and state, no Android types, so it is unit-tested; [TimestampedAudioOutput] feeds it on the playback
 * thread. Positions are output positions in µs in the AudioTrack's frame count (since its creation or last flush), the
 * same count Media3's [AudioTrackAudioOutput.getPositionUs] uses; times are `System.nanoTime()`.
 *
 * Phases:
 * - [Phase.IDLE]: not started or flushed: Media3's position as it is. Paused ([onPause]): where the track stood when it
 *   was paused (the resume anchor: the timestamp carried to the pause, or the position last reported), not Media3's
 *   position, which after a pause counts the frames the mixer had already taken and so stands ahead of what was heard.
 * - [Phase.STARTING]: started ([onPlay]), no valid timestamp yet: the position stands at the start of this course
 *   ([effective] returns that anchor, not sounding): after a pause the resume anchor, otherwise (a new output, a
 *   flush: a seek, a new track) the first reading after the start. Ends when a timestamp is valid, or after
 *   [NO_TIMESTAMP_LIMIT_MS] without any timestamp / [HOLD_LIMIT_MS] without a valid one ([Phase.LOST]).
 * - [Phase.VALID]: the timestamp carried forward to now, at most what was written.
 * - [Phase.LOST]: started and either valid before (a later timestamp failed, e.g. a route change) or given up: Media3's
 *   position, sounding; a valid timestamp again makes it [Phase.VALID].
 * - [Phase.STOPPED]: end of stream ([onStop], Media3 calls `AudioTrack.stop()` once everything is written). The track
 *   still plays what it holds, but a non-offloaded track's `getTimestamp` fails from then on (AOSP `AudioTrack.cpp`:
 *   `stop()` sets `STATE_STOPPED`, and `getTimestamp_l` returns `WOULD_BLOCK` in that state), so the position is the
 *   one at the stop (the timestamp carried to it) carried forward at 1 × and held at what was written: it stops at the
 *   end of the track. Media3 itself does not pause a stopped track, so a pause changes nothing; stopped while paused,
 *   it stands at the resume anchor until the next [onPlay] and runs from there. Without a timestamp at the stop
 *   (still starting, lost): Media3's position (it simulates the same run). Until [onFlush].
 *
 * Valid, as Media3's `AudioTimestampPoller`: a timestamp taken after the start, then a later one with more frames whose
 * carried-forward position agrees with the earlier one's within [MAX_DRIFT_US]; a failed poll drops the earlier one.
 * A valid timestamp more than [MAX_OFFSET_US] away from Media3's position is not used ([Phase.LOST]).
 *
 * Speed: the timestamp is carried forward at 1 ×. Any other AudioTrack speed ([onTrackSpeed]) turns it off: Media3's
 * position as it is (the app does not change the speed today).
 */
class OutputTimestampTracker(private val sampleRate: Int, private val frameBytes: Int) {
    enum class Phase { IDLE, STARTING, VALID, LOST, STOPPED }

    enum class Source(val wire: String) {
        /** Media3's output position as it is. */
        INNER("inner"),

        /** Started, not sounding yet: the anchor. */
        HOLD("hold"),

        /** The AudioTrack timestamp. */
        TIMESTAMP("ts"),

        /** A speed other than 1 ×: Media3's output position. */
        SPEED("speed"),

        /** Paused: the resume anchor. */
        PAUSED("paused"),

        /** Stopped, draining: the position at the stop carried forward. */
        DRAIN("drain"),
    }

    var phase = Phase.IDLE
        private set

    /** The last [effective] result. */
    var effectiveUs = UNKNOWN
        private set
    var sounding = true
        private set
    var source = Source.INNER
        private set

    private var playNanos = UNKNOWN
    private var anyTimestamp = false
    private var speedOff = false
    private var lastPollNanos = UNKNOWN
    private var writtenBytes = 0L
    private var anchorUs = UNKNOWN

    /** Where the track stood at the last pause (cleared by a flush): the next start's anchor. */
    private var resumeAnchorUs = UNKNOWN

    /** Stopped: the position at the stop, and since when it runs ([UNKNOWN]: stopped while paused, not yet played). */
    private var drainBaseUs = UNKNOWN
    private var drainNanos = UNKNOWN

    private var lastRawFrames = 0L
    private var wraps = 0L

    private var candidateFrames = UNKNOWN
    private var candidateNanos = UNKNOWN
    private var timestampFrames = UNKNOWN
    private var timestampNanos = UNKNOWN

    /** [AudioTrack.play] is about to be called at [nowNanos]. */
    fun onPlay(nowNanos: Long) {
        if (phase == Phase.STOPPED) {
            if (drainBaseUs != UNKNOWN && drainNanos == UNKNOWN) drainNanos = nowNanos
            return
        }
        val resume = resumeAnchorUs
        restart(Phase.STARTING)
        playNanos = nowNanos
        anchorUs = resume
    }

    /**
     * [AudioTrack.pause] is about to be called at [nowNanos]. Returns the resume anchor when it was just taken from a
     * valid timestamp (the position to report while paused), otherwise [UNKNOWN].
     */
    fun onPause(nowNanos: Long): Long {
        var fromTimestamp = UNKNOWN
        when (phase) {
            Phase.STOPPED -> return UNKNOWN
            Phase.VALID -> {
                fromTimestamp = timestampUs(nowNanos)
                if (fromTimestamp != UNKNOWN) resumeAnchorUs = fromTimestamp
            }
            Phase.STARTING -> if (anchorUs != UNKNOWN) resumeAnchorUs = anchorUs
            Phase.LOST -> if (effectiveUs != UNKNOWN) resumeAnchorUs = effectiveUs
            Phase.IDLE -> Unit
        }
        restart(Phase.IDLE)
        return fromTimestamp
    }

    /** The track's frame count starts again at 0. */
    fun onFlush() {
        restart(Phase.IDLE)
        resumeAnchorUs = UNKNOWN
        drainBaseUs = UNKNOWN
        drainNanos = UNKNOWN
        writtenBytes = 0L
        lastRawFrames = 0L
        wraps = 0L
    }

    /** [AudioTrack.stop] (end of stream) is about to be called at [nowNanos]. */
    fun onStop(nowNanos: Long) {
        when (phase) {
            Phase.STOPPED -> return
            Phase.VALID -> {
                drainBaseUs = timestampUs(nowNanos)
                drainNanos = if (drainBaseUs == UNKNOWN) UNKNOWN else nowNanos
            }
            Phase.IDLE -> {
                drainBaseUs = resumeAnchorUs
                drainNanos = UNKNOWN
            }
            Phase.STARTING, Phase.LOST -> {
                drainBaseUs = UNKNOWN
                drainNanos = UNKNOWN
            }
        }
        phase = Phase.STOPPED
    }

    fun onWritten(bytes: Long) {
        if (bytes > 0L) writtenBytes += bytes
    }

    fun onTrackSpeed(speed: Float) {
        speedOff = speed != 1f
        // Carrying a timestamp forward needs a constant rate: start over (as Media3 does).
        if (phase == Phase.VALID) phase = Phase.LOST
        dropCandidate()
    }

    /** Whether a poll should run now: fast while starting, slow once started. */
    fun dueForPoll(nowNanos: Long): Boolean {
        if (speedOff) return false
        val interval = when (phase) {
            Phase.STARTING -> FAST_POLL_NANOS
            Phase.VALID, Phase.LOST -> SLOW_POLL_NANOS
            Phase.IDLE, Phase.STOPPED -> return false
        }
        return lastPollNanos == UNKNOWN || nowNanos - lastPollNanos >= interval
    }

    /** Whether a timer poll should keep running (only while waiting for the first valid timestamp). */
    fun wantsFastPoll(): Boolean = phase == Phase.STARTING && !speedOff

    /**
     * One `getTimestamp` result at [nowNanos]: [ok] whether it returned one, [rawFrames] its `framePosition` (32-bit,
     * wraps), [atNanos] its `nanoTime`. Returns true when this made the timestamp valid.
     */
    fun onTimestamp(ok: Boolean, rawFrames: Long, atNanos: Long, nowNanos: Long): Boolean {
        lastPollNanos = nowNanos
        if (phase != Phase.STARTING && phase != Phase.VALID && phase != Phase.LOST) return false
        if (!ok) {
            if (phase == Phase.VALID) phase = Phase.LOST
            dropCandidate()
            giveUpIfDue(nowNanos)
            return false
        }
        val frames = unwrap(rawFrames)
        // A timestamp of before this start (the time a paused track last presented) says nothing about now.
        if (atNanos < playNanos) {
            giveUpIfDue(nowNanos)
            return false
        }
        anyTimestamp = true
        if (phase == Phase.VALID) {
            timestampFrames = frames
            timestampNanos = atNanos
            return false
        }
        val advancing = candidateFrames != UNKNOWN && frames > candidateFrames &&
            Math.abs(carriedUs(candidateFrames, candidateNanos, nowNanos) - carriedUs(frames, atNanos, nowNanos)) < MAX_DRIFT_US
        if (advancing) {
            phase = Phase.VALID
            timestampFrames = frames
            timestampNanos = atNanos
            dropCandidate()
            return true
        }
        candidateFrames = frames
        candidateNanos = atNanos
        giveUpIfDue(nowNanos)
        return false
    }

    /** The timestamp's output position at [nowNanos], at most what was written; [UNKNOWN] unless [Phase.VALID]. */
    fun timestampUs(nowNanos: Long): Long {
        if (phase != Phase.VALID || speedOff) return UNKNOWN
        return minOf(carriedUs(timestampFrames, timestampNanos, nowNanos), writtenUs())
    }

    fun writtenUs(): Long = if (frameBytes <= 0 || sampleRate <= 0) Long.MAX_VALUE else framesToUs(writtenBytes / frameBytes)

    /**
     * The output position to report for Media3's [innerUs] at [nowNanos] (also kept in [effectiveUs], [sounding],
     * [source]). [innerUs] is taken at most at what was written, as `DefaultAudioSink` takes it.
     */
    fun effective(innerUs: Long, nowNanos: Long) {
        val inner = minOf(innerUs, writtenUs())
        giveUpIfDue(nowNanos)
        if (speedOff) return set(inner, true, Source.SPEED)
        when (phase) {
            Phase.IDLE -> if (resumeAnchorUs != UNKNOWN) set(resumeAnchorUs, true, Source.PAUSED) else set(inner, true, Source.INNER)
            Phase.LOST -> set(inner, true, Source.INNER)
            Phase.STOPPED -> {
                if (drainBaseUs == UNKNOWN) return set(inner, true, Source.INNER)
                val running = if (drainNanos == UNKNOWN) 0L else maxOf(0L, (nowNanos - drainNanos) / 1_000L)
                val drained = minOf(drainBaseUs + running, writtenUs())
                if (Math.abs(drained - inner) > MAX_OFFSET_US) set(inner, true, Source.INNER) else set(drained, true, Source.DRAIN)
            }
            Phase.STARTING -> {
                if (anchorUs == UNKNOWN) anchorUs = inner
                set(anchorUs, false, Source.HOLD)
            }
            Phase.VALID -> {
                val timestamp = timestampUs(nowNanos)
                if (Math.abs(timestamp - inner) > MAX_OFFSET_US) {
                    phase = Phase.LOST
                    set(inner, true, Source.INNER)
                } else {
                    set(timestamp, true, Source.TIMESTAMP)
                }
            }
        }
    }

    private fun set(positionUs: Long, sounding: Boolean, source: Source) {
        effectiveUs = positionUs
        this.sounding = sounding
        this.source = source
    }

    private fun giveUpIfDue(nowNanos: Long) {
        if (phase != Phase.STARTING || playNanos == UNKNOWN) return
        val elapsedMs = (nowNanos - playNanos) / 1_000_000L
        if (elapsedMs > HOLD_LIMIT_MS || (!anyTimestamp && elapsedMs > NO_TIMESTAMP_LIMIT_MS)) phase = Phase.LOST
    }

    private fun restart(next: Phase) {
        phase = next
        playNanos = UNKNOWN
        anyTimestamp = false
        lastPollNanos = UNKNOWN
        anchorUs = UNKNOWN
        timestampFrames = UNKNOWN
        timestampNanos = UNKNOWN
        dropCandidate()
    }

    private fun dropCandidate() {
        candidateFrames = UNKNOWN
        candidateNanos = UNKNOWN
    }

    private fun unwrap(rawFrames: Long): Long {
        val raw = rawFrames and 0xFFFF_FFFFL
        if (raw < lastRawFrames) wraps += 1
        lastRawFrames = raw
        return raw + (wraps shl 32)
    }

    private fun framesToUs(frames: Long): Long = frames * 1_000_000L / sampleRate

    private fun carriedUs(frames: Long, atNanos: Long, nowNanos: Long): Long =
        framesToUs(frames) + (nowNanos - atNanos) / 1_000L

    companion object {
        const val UNKNOWN = -1L

        /** Poll interval while waiting for the first valid timestamp (Media3's fast poll). */
        const val FAST_POLL_NANOS = 10_000_000L

        /** Poll interval once sounding: often enough to follow a route change, cheap (a shared memory read). */
        const val SLOW_POLL_NANOS = 200_000_000L

        /** Started this long without any timestamp: none will come on this route (Media3 waits as long). */
        const val NO_TIMESTAMP_LIMIT_MS = 500L

        /** Started this long without a valid timestamp: stop holding, report Media3's position. */
        const val HOLD_LIMIT_MS = 1_000L

        /** Two timestamps agree when their carried-forward positions differ by less than this (Media3's value). */
        const val MAX_DRIFT_US = 1_000L

        /** A valid timestamp this far from Media3's position is wrong (Media3's value). */
        const val MAX_OFFSET_US = 5_000_000L
    }
}

/**
 * What the AudioTrack output said at the last position call, for [OutputEffectsAudioSink] (playback thread only,
 * except the `probe…` fields, which the [PositionProbe] reads on the main thread: each is volatile, together they may
 * mix two readings, diagnostics only). One per player; [TimestampedAudioOutput] writes it inside every
 * `getPositionUs` call it answers, and [calls] counts them, so the sink knows whether the call it just made went
 * through a timestamped output (the USB exclusive output does not: its position is the device's own frame count).
 */
class OutputPositionReading {
    var calls = 0L
        private set

    /** Which output answered last ([nextOutputId]): a held position is only moved on by the same output's timestamp. */
    var outputId = 0L
        private set
    private var lastOutputId = 0L

    fun nextOutputId(): Long {
        lastOutputId += 1
        return lastOutputId
    }

    /** Media3's output position (at most what was written). */
    var innerUs = OutputTimestampTracker.UNKNOWN
        private set
    var effectiveUs = OutputTimestampTracker.UNKNOWN
        private set
    var sounding = true
        private set
    var source = OutputTimestampTracker.Source.INNER
        private set

    /**
     * Called when the output's position to report moved outside a position call: the timestamp became valid (timer
     * poll) or the track was paused (the timestamp carried to the pause). `(outputId, nowNanos, output position µs)`.
     */
    var onMoved: ((Long, Long, Long) -> Unit)? = null

    /** Set by the probe: the output also reads the raw playback head for it. */
    @Volatile var diagnostics = false

    @Volatile var probeHeadFrames = OutputTimestampTracker.UNKNOWN
    @Volatile var probeTimestampOk = false
    @Volatile var probeTimestampFrames = OutputTimestampTracker.UNKNOWN
    @Volatile var probeTimestampNanos = OutputTimestampTracker.UNKNOWN
    @Volatile var probePollNanos = OutputTimestampTracker.UNKNOWN
    @Volatile var probeInnerUs = OutputTimestampTracker.UNKNOWN
    @Volatile var probeEffectiveUs = OutputTimestampTracker.UNKNOWN
    @Volatile var probeSource = OutputTimestampTracker.Source.INNER.wire
    @Volatile var probePhase = OutputTimestampTracker.Phase.IDLE.name

    fun answered(innerUs: Long, tracker: OutputTimestampTracker, outputId: Long = 0L) {
        calls += 1
        this.outputId = outputId
        this.innerUs = innerUs
        effectiveUs = tracker.effectiveUs
        sounding = tracker.sounding
        source = tracker.source
        if (diagnostics) {
            probeInnerUs = innerUs
            probeEffectiveUs = effectiveUs
            probeSource = source.wire
            probePhase = tracker.phase.name
        }
    }

    fun polled(ok: Boolean, frames: Long, atNanos: Long, nowNanos: Long) {
        if (!diagnostics) return
        probeTimestampOk = ok
        probeTimestampFrames = frames
        probeTimestampNanos = atNanos
        probePollNanos = nowNanos
    }
}

/**
 * Media3's AudioTrack output, unchanged in everything it does and returns, plus the AudioTrack timestamp beside it
 * ([OutputTimestampTracker], written to [reading] on every [getPositionUs]). Polls `getTimestamp` on the playback
 * thread: inside position calls when due, and from a short timer on the playback thread's looper while waiting for the
 * first valid timestamp after a start, so the hold ends when the timestamp becomes valid and not only at the
 * renderer's next position call.
 *
 * Only for PCM outputs that are not offloaded or tunnelled ([wrap]); any other output is used as it is.
 */
@UnstableApi
internal class TimestampedAudioOutput private constructor(
    private val inner: AudioTrackAudioOutput,
    private val track: AudioTrack,
    private val tracker: OutputTimestampTracker,
    private val reading: OutputPositionReading,
) : ForwardingAudioOutput(inner) {
    private val timestamp = AudioTimestamp()
    private val id = reading.nextOutputId()

    /** The looper of the thread that starts the output (Media3's playback thread), taken at the first [play]. */
    private var handler: Handler? = null
    private var timerPosted = false
    private val timer = Runnable {
        timerPosted = false
        val now = System.nanoTime()
        if (tracker.dueForPoll(now) && poll(now)) {
            // Media3's position is checked against it at the next position call ([OutputTimestampTracker.effective]).
            val timestampUs = tracker.timestampUs(now)
            if (timestampUs >= 0L) reading.onMoved?.invoke(id, now, timestampUs)
        }
        scheduleTimer()
    }

    override fun play() {
        if (handler == null) handler = Looper.myLooper()?.let(::Handler)
        tracker.onPlay(System.nanoTime())
        super.play()
        scheduleTimer()
    }

    override fun pause() {
        val movedUs = tracker.onPause(System.nanoTime())
        super.pause()
        cancelTimer()
        if (movedUs >= 0L) reading.onMoved?.invoke(id, System.nanoTime(), movedUs)
    }

    override fun flush() {
        super.flush()
        tracker.onFlush()
        cancelTimer()
    }

    override fun stop() {
        tracker.onStop(System.nanoTime())
        super.stop()
        cancelTimer()
    }

    override fun release() {
        cancelTimer()
        super.release()
    }

    override fun write(buffer: java.nio.ByteBuffer, encodedAccessUnitCount: Int, presentationTimeUs: Long): Boolean {
        val before = buffer.remaining()
        try {
            return super.write(buffer, encodedAccessUnitCount, presentationTimeUs)
        } finally {
            tracker.onWritten((before - buffer.remaining()).toLong())
        }
    }

    override fun setPlaybackParameters(playbackParams: PlaybackParameters) {
        super.setPlaybackParameters(playbackParams)
        tracker.onTrackSpeed(
            try {
                inner.playbackParameters.speed
            } catch (_: RuntimeException) {
                playbackParams.speed
            },
        )
    }

    override fun getPositionUs(): Long {
        val positionUs = super.getPositionUs()
        val now = System.nanoTime()
        if (tracker.dueForPoll(now)) poll(now)
        tracker.effective(positionUs, now)
        reading.answered(minOf(positionUs, tracker.writtenUs()), tracker, id)
        if (reading.diagnostics) {
            reading.probeHeadFrames = try {
                track.playbackHeadPosition.toLong() and 0xFFFF_FFFFL
            } catch (_: RuntimeException) {
                OutputTimestampTracker.UNKNOWN
            }
        }
        return positionUs
    }

    /** One `getTimestamp`; returns true when it made the timestamp valid. */
    private fun poll(now: Long): Boolean {
        val ok = try {
            track.getTimestamp(timestamp)
        } catch (_: RuntimeException) {
            false
        }
        reading.polled(
            ok,
            if (ok) timestamp.framePosition else OutputTimestampTracker.UNKNOWN,
            if (ok) timestamp.nanoTime else OutputTimestampTracker.UNKNOWN,
            now,
        )
        return tracker.onTimestamp(ok, timestamp.framePosition, timestamp.nanoTime, now)
    }

    private fun scheduleTimer() {
        val handler = handler ?: return
        if (timerPosted || !tracker.wantsFastPoll()) return
        timerPosted = handler.postDelayed(timer, OutputTimestampTracker.FAST_POLL_NANOS / 1_000_000L)
    }

    private fun cancelTimer() {
        handler?.removeCallbacks(timer)
        timerPosted = false
    }

    companion object {
        /** [output] wrapped when it is a plain PCM AudioTrack output; otherwise [output] itself. */
        fun wrap(output: AudioTrackAudioOutput, config: AudioOutputProvider.OutputConfig, reading: OutputPositionReading): ForwardingAudioOutput? {
            if (!Util.isEncodingLinearPcm(config.encoding) || config.isOffload || config.isTunneling) return null
            val track = output.audioTrack
            val frameBytes = Util.getPcmFrameSize(config.encoding, track.channelCount)
            if (frameBytes <= 0 || track.sampleRate <= 0) return null
            return TimestampedAudioOutput(output, track, OutputTimestampTracker(track.sampleRate, frameBytes), reading)
        }
    }
}
