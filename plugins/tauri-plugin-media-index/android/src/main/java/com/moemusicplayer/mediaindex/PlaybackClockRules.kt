package com.moemusicplayer.mediaindex

/**
 * Mirror of `player_output_rules::clock` and `player_output_rules::position` (ADR 0028): the one playback clock every
 * moving position follows (the page's progress bar and lyrics, the Windows native lyric windows, and here the floating
 * lyrics), and the one rule for advancing a position read earlier to now. Checked against
 * `tests/fixtures/playback-clock-vectors.json`, which the Rust reference generates; the constants have the same names
 * and values as there and in `src/lib/playback-clock.ts`.
 *
 * The shown position never moves back or skips, except for a jump: a manual seek or track change (`force`), another
 * track, or a sample more than [JUMP_DEVIATION_MS] from the shown estimate. Any other deviation of at least
 * [IGNORE_DEVIATION_MS] is absorbed only by running faster or slower ([convergencePlan], never stopping, never
 * backwards). Not playing holds the estimate where it is shown, and playing again starts from there, applying the
 * resuming sample's own deviation at once. Times are milliseconds on one monotonic clock, passed in explicitly.
 */
internal object PlaybackClockRules {
    const val IGNORE_DEVIATION_MS = 30.0
    const val JUMP_DEVIATION_MS = 1000.0
    const val CONVERGE_MS = 750.0
    const val MIN_CONVERGE_RATE = 1.0 / 3.0
    const val MAX_CONVERGE_RATE = 3.0
    /** How often a playing sample is taken (the page's `PLAYBACK_POLL_MS`); also at once after a change. */
    const val SAMPLE_INTERVAL_MS = 500.0
    /** A reading is advanced by at most this many of its intervals ([readingIntervalMs]). */
    const val MAX_AGE_INTERVALS = 2L

    data class Clock(
        val trackId: String?,
        val baseMs: Double,
        val baseAt: Double,
        val rate: Double,
        val convergeUntil: Double,
        val playing: Boolean,
        val durationMs: Double?,
        val jumpId: Long,
        val convergeId: Long,
    ) {
        /** Unclamped estimate. */
        fun rawPosition(now: Double): Double {
            if (!playing) return baseMs
            val elapsed = maxOf(0.0, now - baseAt)
            val converging = maxOf(0.0, minOf(elapsed, convergeUntil - baseAt))
            return baseMs + converging * rate + (elapsed - converging)
        }

        /** The shown position at [now]. */
        fun estimate(now: Double): Double = clampToDuration(rawPosition(now), durationMs)

        fun pastEnd(now: Double): Boolean = playing && durationMs != null && durationMs > 0.0 && rawPosition(now) >= durationMs

        /** Where a running correction ends; null when not playing or at rate 1. */
        fun bend(now: Double): Bend? {
            if (!playing) return null
            val left = maxOf(0.0, convergeUntil - maxOf(now, baseAt))
            if (!(left > 0.0) || rate == 1.0 || !(rate > 0.0)) return null
            return Bend(rawPosition(now) + left * rate, left)
        }

        /** Milliseconds from [now] until the clock reaches [positionMs] if it ran on as it is (negative: passed). */
        fun timeAt(now: Double, positionMs: Double): Double {
            val raw = rawPosition(now)
            if (positionMs <= raw) return positionMs - raw
            val bend = bend(now) ?: return positionMs - raw
            if (positionMs <= bend.positionMs) return (positionMs - raw) / rate
            return bend.ms + (positionMs - bend.positionMs)
        }

        /** Milliseconds until the clock reaches [targetMs] (0 if it has), or null when it is not playing. */
        fun msUntil(now: Double, targetMs: Double): Double? =
            if (!playing || !targetMs.isFinite()) null else maxOf(0.0, timeAt(now, targetMs))
    }

    data class Sample(val trackId: String?, val positionMs: Double, val playing: Boolean, val durationMs: Double?)

    data class Plan(val rate: Double, val ms: Double)

    data class Bend(val positionMs: Double, val ms: Double)

    fun clampToDuration(positionMs: Double, durationMs: Double?): Double {
        val lower = if (positionMs.isFinite()) maxOf(0.0, positionMs) else 0.0
        return if (durationMs != null && durationMs > 0.0) minOf(lower, durationMs) else lower
    }

    fun convergencePlan(deviation: Double): Plan {
        val wanted = 1.0 + deviation / CONVERGE_MS
        val rate = wanted.coerceIn(MIN_CONVERGE_RATE, MAX_CONVERGE_RATE)
        return Plan(rate, if (rate == wanted) CONVERGE_MS else deviation / (rate - 1.0))
    }

    private fun jump(sample: Sample, now: Double, previous: Clock?) = Clock(
        trackId = sample.trackId,
        baseMs = clampToDuration(sample.positionMs, sample.durationMs),
        baseAt = now,
        rate = 1.0,
        convergeUntil = now,
        playing = sample.playing,
        durationMs = sample.durationMs,
        jumpId = (previous?.jumpId ?: 0L) + 1L,
        convergeId = previous?.convergeId ?: 0L,
    )

    private fun continueFrom(clock: Clock, sample: Sample, now: Double, fromMs: Double, plan: Plan?) = clock.copy(
        baseMs = clampToDuration(fromMs, sample.durationMs),
        baseAt = now,
        rate = plan?.rate ?: 1.0,
        convergeUntil = if (plan != null) now + plan.ms else now,
        convergeId = if (plan != null) clock.convergeId + 1L else clock.convergeId,
        playing = sample.playing,
        durationMs = sample.durationMs,
    )

    /** Apply a sample (its position at [now]); see `player_output_rules::clock::correct`. */
    fun correct(clock: Clock?, sample: Sample, now: Double, force: Boolean = false): Clock {
        if (clock == null || force || clock.trackId != sample.trackId) return jump(sample, now, clock)
        val shown = clock.estimate(now)
        val deviation = clampToDuration(sample.positionMs, sample.durationMs) - shown
        if (Math.abs(deviation) > JUMP_DEVIATION_MS) return jump(sample, now, clock)
        val sameDuration = clock.durationMs == sample.durationMs
        if (!sample.playing) {
            return if (!clock.playing && sameDuration) clock else continueFrom(clock, sample, now, shown, null)
        }
        val negligible = Math.abs(deviation) < IGNORE_DEVIATION_MS
        if (!clock.playing) return continueFrom(clock, sample, now, shown, if (negligible) null else convergencePlan(deviation))
        if (negligible) return if (sameDuration) clock else clock.copy(durationMs = sample.durationMs)
        return continueFrom(clock, sample, now, shown, convergencePlan(deviation))
    }

    /** How often the source measures plus how often a measurement is handed on: a reading's interval. */
    fun readingIntervalMs(measureMs: Long, deliveryMs: Long): Long = measureMs + deliveryMs

    /**
     * The position at [nowNanos] of [reportedMs] read at [reportedAtNanos]: advanced only while [playing], by the time
     * since the reading × [speed], at most [MAX_AGE_INTERVALS] × [intervalMs] of it, never below the reported position
     * and never past [durationMs] (a reported position already past it stays).
     */
    fun extrapolatePositionMs(
        reportedMs: Long,
        reportedAtNanos: Long,
        nowNanos: Long,
        speed: Double,
        durationMs: Long?,
        playing: Boolean,
        intervalMs: Long,
    ): Long {
        if (!playing || !speed.isFinite() || speed <= 0.0 || nowNanos <= reportedAtNanos) return reportedMs
        val ageNanos = minOf(nowNanos - reportedAtNanos, maxOf(0L, intervalMs) * MAX_AGE_INTERVALS * 1_000_000L)
        val position = reportedMs + Math.round(ageNanos / 1_000_000.0 * speed)
        return if (durationMs != null && position > durationMs) maxOf(durationMs, reportedMs) else position
    }
}
