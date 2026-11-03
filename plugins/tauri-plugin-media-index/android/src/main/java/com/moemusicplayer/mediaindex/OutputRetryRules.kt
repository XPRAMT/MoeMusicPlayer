package com.moemusicplayer.mediaindex

/**
 * Kotlin mirror of `crates/player-output-rules` (the one shared retry rule for failed audio-output changes).
 * The reference is the Rust crate; `tests/fixtures/output-retry-vectors.json` is checked by both
 * (`OutputRetryVectorsTest`). Time is passed in explicitly (milliseconds on any monotonic clock).
 */
object OutputRetryRules {
    const val MIN_GAP_MS = 1000L
    const val SETTLE_MS = 500L
    const val MAX_AUTO_FAILURES = 3

    enum class Trigger(val wire: String, val isUser: Boolean) {
        RESUME("resume", true),
        NEW_TRACK("newTrack", true),
        SETTING_CHANGED("settingChanged", true),
        PERMISSION_GRANTED("permissionGranted", true),
        DEVICES_CHANGED("devicesChanged", false),
        ROUTE_CHANGED("routeChanged", false),
        DEVICE_FREED("deviceFreed", false),
        // Windows exclusive only (a stream that consumes frames too slowly); here so the shared vectors parse.
        STREAM_SLOWED("streamSlowed", false);

        companion object {
            fun parse(name: String): Trigger = values().first { it.wire == name }
        }
    }

    enum class FailureClass(val wire: String) {
        NONE("none"),
        TRANSIENT("transient"),
        PERMANENT("permanent");

        companion object {
            fun parse(name: String): FailureClass = values().first { it.wire == name }
        }
    }

    /** [name] is "retryNow", "defer" or "stop"; [delayMs] is set only for "defer". */
    data class Action(val name: String, val delayMs: Long? = null) {
        companion object {
            val RETRY_NOW = Action("retryNow")
            val STOP = Action("stop")
            fun defer(ms: Long) = Action("defer", ms)
        }
    }

    data class DecideInput(
        val trigger: Trigger,
        val failure: FailureClass,
        val targetPresent: Boolean?,
        val targetChanged: Boolean,
        val msSinceTrigger: Long,
        val msSinceLastAttempt: Long?,
        val attemptsForTrigger: Int,
        val autoFailuresInRow: Int,
    )

    /** Same order as the Rust `decide`. */
    fun decide(input: DecideInput): Action {
        if (input.failure == FailureClass.NONE) return Action.STOP
        if (input.attemptsForTrigger >= 1) return Action.STOP
        if (input.targetPresent == false) return Action.STOP
        if (input.failure == FailureClass.PERMANENT &&
            !(input.trigger == Trigger.SETTING_CHANGED || input.trigger == Trigger.NEW_TRACK || input.targetChanged)
        ) return Action.STOP
        if (input.trigger.isUser) return Action.RETRY_NOW
        if (input.autoFailuresInRow >= MAX_AUTO_FAILURES) return Action.STOP
        val settle = maxOf(SETTLE_MS - input.msSinceTrigger, 0L)
        val gap = input.msSinceLastAttempt?.let { maxOf(MIN_GAP_MS - it, 0L) } ?: 0L
        val wait = maxOf(settle, gap)
        return if (wait == 0L) Action.RETRY_NOW else Action.defer(wait)
    }

    private class Pending(
        val trigger: Trigger,
        val atMs: Long,
        var failure: FailureClass,
        var targetPresent: Boolean?,
        var targetChanged: Boolean,
        var attempts: Int = 0,
    )

    /** Pure state machine around [decide]; semantics as documented on the Rust `RetryTracker`. */
    class RetryTracker {
        private var pending: Pending? = null
        private var lastAttemptMs: Long? = null
        var autoFailuresInRow: Int = 0
            private set

        fun onTrigger(trigger: Trigger, nowMs: Long, failure: FailureClass, targetPresent: Boolean?, targetChanged: Boolean) {
            val p = pending
            if (p != null && !trigger.isUser && !p.trigger.isUser && p.attempts == 0 &&
                maxOf(nowMs - p.atMs, 0L) < SETTLE_MS
            ) {
                p.failure = failure
                p.targetPresent = targetPresent
                p.targetChanged = p.targetChanged || targetChanged
                return
            }
            pending = Pending(trigger, nowMs, failure, targetPresent, targetChanged)
        }

        fun poll(nowMs: Long): Action {
            val p = pending ?: return Action.STOP
            return decide(
                DecideInput(
                    p.trigger, p.failure, p.targetPresent, p.targetChanged,
                    maxOf(nowMs - p.atMs, 0L),
                    lastAttemptMs?.let { maxOf(nowMs - it, 0L) },
                    p.attempts, autoFailuresInRow,
                ),
            )
        }

        fun onAttempt(ok: Boolean, nowMs: Long) {
            val p = pending ?: return
            if (p.trigger.isUser) autoFailuresInRow = 0
            if (ok) autoFailuresInRow = 0 else if (!p.trigger.isUser) autoFailuresInRow++
            p.attempts++
            lastAttemptMs = nowMs
        }
    }
}
