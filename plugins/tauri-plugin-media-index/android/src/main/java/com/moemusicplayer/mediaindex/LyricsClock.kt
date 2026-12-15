package com.moemusicplayer.mediaindex

import java.util.concurrent.atomic.AtomicInteger

/**
 * One report of the playback clock for the render thread (ADR 0032, GL overlay): immutable, published by the playback
 * service on the player's thread into [LyricsClock.snapshot] and read by the render thread once per frame.
 *
 * `anchorNanos` is on the `System.nanoTime()` base, which is also the base of `Choreographer`'s frame time (both are
 * CLOCK_MONOTONIC on Android), so the render thread needs no conversion. (`SystemClock.elapsedRealtimeNanos()` is
 * CLOCK_BOOTTIME and would differ after any suspend, so it is not used.) `positionMs` is the position the service
 * reports to Rust (the output sink's own record, `PlaybackPositionRules`), true at `anchorNanos`; while `playing` and
 * `carried` it is advanced to a later time with the shared rule (`PlaybackClockRules.extrapolatePositionMs`, at most
 * two `intervalMs`). Not `carried`: the output was started but is not sounding yet, so it stands where it is.
 */
internal class ClockSnapshot(
    val trackId: String,
    /** Increases with every published snapshot, so the reader can tell a new report from the one it already used. */
    val generation: Long,
    val positionMs: Long,
    val anchorNanos: Long,
    val playing: Boolean,
    val speed: Float,
    /** Ready or buffering with a media item: lyrics are due. */
    val active: Boolean,
    /** [FloatingLyricsRules.NO_TIME] while the track length is unknown. */
    val durationMs: Long,
    /** The player's `playWhenReady`: the user wants it to play (「暫停時隱藏」 tells a pause from buffering by it). */
    val wantsPlay: Boolean = playing,
    /** STATE_BUFFERING. */
    val buffering: Boolean = false,
    /** The position may be advanced from `anchorNanos` (false: not sounding yet, it stands still). */
    val carried: Boolean = true,
    /** The reading's interval (`PlaybackClockRules.readingIntervalMs`): the advance is capped at two of them. */
    val intervalMs: Long = 0L,
    /** Increases with every wake publication (state, track, seek): the reader samples such a report at once. */
    val wakeGeneration: Long = generation,
    /** Increases with every manual jump (a seek): the reader's clock jumps to it. */
    val manualJumps: Long = 0L,
)

/**
 * The published clock. [publish] is called on the player's thread (the main thread); [snapshot] is read from any
 * thread. A "wake" publication (state change, seek, new track) also tells the render thread, a plain poll does not
 * (the render thread reads the newest value at its next frame or sample anyway).
 */
internal object LyricsClock {
    @Volatile
    var snapshot: ClockSnapshot? = null
        private set

    /** Called on the publishing thread after a wake publication; set by the overlay. */
    @Volatile
    var onWake: (() -> Unit)? = null

    /**
     * Called on the publishing thread (the main thread) after a wake publication and after [clear]: the playing state
     * may have changed (「暫停時隱藏」, [FloatingLyricsOverlay]).
     */
    @Volatile
    var onPlayState: (() -> Unit)? = null

    /** How many readers want the clock kept fresh by polling (the GL overlay while it exists). */
    val demand = AtomicInteger()

    private var generation = 0L
    private var wakeGeneration = 0L
    private var manualJumps = 0L

    /**
     * Publish a report: [positionMs] read at [readAtNanos] (null: not sounding yet, not carried forward; it is then
     * dated [nowNanos]). With `wake` false the snapshot is only replaced when something differs from the last one
     * (the reading's time only counts while playing: a paused position is the same at any time).
     */
    @Synchronized
    fun publish(
        trackId: String,
        positionMs: Long,
        playing: Boolean,
        speed: Float,
        active: Boolean,
        durationMs: Long,
        nowNanos: Long,
        wake: Boolean,
        readAtNanos: Long? = nowNanos,
        intervalMs: Long = 0L,
        manualJump: Boolean = false,
        wantsPlay: Boolean = playing,
        buffering: Boolean = false,
    ) {
        val anchor = readAtNanos ?: nowNanos
        val carried = readAtNanos != null
        val last = snapshot
        val unchanged = last != null && trackId == last.trackId && positionMs == last.positionMs &&
            playing == last.playing && speed == last.speed && active == last.active && durationMs == last.durationMs &&
            wantsPlay == last.wantsPlay && buffering == last.buffering && carried == last.carried &&
            intervalMs == last.intervalMs && (!playing || anchor == last.anchorNanos)
        if (!wake && !manualJump && unchanged) return
        if (wake) wakeGeneration += 1
        if (manualJump) manualJumps += 1
        snapshot = ClockSnapshot(
            trackId, ++generation, positionMs, anchor, playing, speed, active, durationMs, wantsPlay, buffering,
            carried, intervalMs, wakeGeneration, manualJumps,
        )
        if (wake) {
            onWake?.invoke()
            onPlayState?.invoke()
        }
    }

    /** No player (service stopped): readers see no clock. */
    @Synchronized
    fun clear() {
        snapshot = null
        onWake?.invoke()
        onPlayState?.invoke()
    }

    /** Test hook: forget everything. */
    @Synchronized
    fun resetForTest() {
        snapshot = null
        onWake = null
        onPlayState = null
        generation = 0L
        wakeGeneration = 0L
        manualJumps = 0L
        demand.set(0)
    }
}

/**
 * The render thread's view of the clock: the shared playback clock (`PlaybackClockRules`, the same rule as the page's
 * progress bar and lyrics and the Windows native lyric windows), sampled from the newest [ClockSnapshot] every
 * [PlaybackClockRules.SAMPLE_INTERVAL_MS] and at once after a wake publication (state, track, seek), with the reported
 * position advanced to the frame time. One instance per render thread; not thread safe.
 */
internal class ClockModel {
    private var clock: PlaybackClockRules.Clock? = null
    private var lastWake = -1L
    private var lastJumps = -1L
    private var sampledAtMs = Double.NaN

    /**
     * The shown position (fractional ms) at `nowNanos` (the frame time) for `snapshot`; NaN when there is no clock.
     * `nowNanos` earlier than the report (made after the frame's vsync) counts as the report's own time.
     */
    fun positionAt(snapshot: ClockSnapshot?, nowNanos: Long): Double {
        if (snapshot == null) {
            reset()
            return Double.NaN
        }
        val now = nowNanos / 1_000_000.0
        val due = clock == null || snapshot.wakeGeneration != lastWake || snapshot.manualJumps != lastJumps ||
            !(now - sampledAtMs < PlaybackClockRules.SAMPLE_INTERVAL_MS)
        if (due) sample(snapshot, nowNanos, now)
        return clock!!.estimate(now)
    }

    private fun sample(snapshot: ClockSnapshot, nowNanos: Long, now: Double) {
        val duration = snapshot.durationMs.takeIf { it != FloatingLyricsRules.NO_TIME && it > 0L }
        val position = if (snapshot.carried) {
            PlaybackClockRules.extrapolatePositionMs(
                snapshot.positionMs, snapshot.anchorNanos, nowNanos, snapshot.speed.toDouble(), duration,
                snapshot.playing, snapshot.intervalMs,
            )
        } else {
            snapshot.positionMs
        }
        val force = lastJumps >= 0L && snapshot.manualJumps != lastJumps
        clock = PlaybackClockRules.correct(
            clock,
            PlaybackClockRules.Sample(snapshot.trackId, position.toDouble(), snapshot.playing, duration?.toDouble()),
            now,
            force,
        )
        lastWake = snapshot.wakeGeneration
        lastJumps = snapshot.manualJumps
        sampledAtMs = now
    }

    /** Milliseconds from `nowNanos` until the clock reaches `positionMs`, or null when it is not playing. */
    fun msUntil(nowNanos: Long, positionMs: Double): Double? = clock?.msUntil(nowNanos / 1_000_000.0, positionMs)

    /** Milliseconds from `nowNanos` until the next periodic sample is due (0 when it is), or null when not playing. */
    fun msUntilSample(nowNanos: Long): Double? {
        val c = clock ?: return null
        if (!c.playing) return null
        return maxOf(0.0, sampledAtMs + PlaybackClockRules.SAMPLE_INTERVAL_MS - nowNanos / 1_000_000.0)
    }

    fun reset() {
        clock = null
        lastWake = -1L
        lastJumps = -1L
        sampledAtMs = Double.NaN
    }
}
