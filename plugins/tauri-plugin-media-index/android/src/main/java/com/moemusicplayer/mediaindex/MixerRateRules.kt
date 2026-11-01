package com.moemusicplayer.mediaindex

import org.json.JSONObject

/**
 * Constants of the privileged mixer-rate lookup (ADR 0048). Every value that decides how often and whether `dumpsys` runs
 * lives here, so the owner can change it in one place.
 */
internal object MixerRateConfig {
    /**
     * Kill switch in code: false makes the lookup skip to `getNativeOutputSampleRate` whatever else is set. The second
     * kill switch is the hidden `settings.json` boolean `androidRealMixerRate` (read over JNI).
     */
    const val PRIVILEGED_LOOKUP_ENABLED = true

    /** The dumps of one lookup run, in order, until one gives the rate. Flip to [FLINGER_SECOND] to ask `media.metrics` first. */
    val DUMP_ORDER: List<MixerRateRules.Dump> = MixerRateRules.FLINGER_FIRST

    /**
     * Two lookups (a new track or route) start at least this far apart; requests in between are coalesced into one. The
     * dumps are cheap, so this is short.
     */
    const val MIN_GAP_MS = 1_000L

    /**
     * The first run of a lookup starts at once. When the track is not in the dump yet, the lookup retries after each of
     * these delays and then gives up (the platform value is shown).
     */
    val RETRY_BACKOFF_MS: List<Long> = listOf(150L, 300L, 600L, 1_200L)

    /** No more than this many runs start within [RUN_WINDOW_MS], whatever asks. */
    const val MAX_RUNS_PER_WINDOW = 30
    const val RUN_WINDOW_MS = 60_000L

    /** One `dumpsys` is given this long, and its output is read up to this size. */
    const val DUMP_TIMEOUT_MS = 6_000L
    const val DUMP_MAX_BYTES = 4 * 1024 * 1024

    /** `su -c id` after the user asked (the root manager may show its grant dialog), and silently before a lookup. */
    const val ROOT_ASK_TIMEOUT_MS = 20_000L
    const val ROOT_SILENT_TIMEOUT_MS = 3_000L
}

/**
 * Pure rules of the lookup (ADR 0048): which source, when a dump may run and the panel state. There is no circuit
 * breaker: a failed dump is logged and the next trigger tries again within the [DumpGate] limits.
 */
internal object MixerRateRules {
    enum class Dump { FLINGER, METRICS }

    val FLINGER_FIRST = listOf(Dump.FLINGER, Dump.METRICS)
    val FLINGER_SECOND = listOf(Dump.METRICS, Dump.FLINGER)

    /** Which source gives the 「系統」 step. */
    enum class Source(val wire: String) {
        ROOT("root"),
        SHIZUKU("shizuku"),
        /** `AudioTrack.getNativeOutputSampleRate`: the stream-level value. */
        PLATFORM("platform"),
    }

    enum class ShizukuState { NOT_INSTALLED, NOT_RUNNING, TOO_OLD, NEEDS_PERMISSION, DENIED, GRANTED }

    /** Root is known only after a probe the user asked for (the grant dialog belongs to the root manager). */
    enum class RootState { UNKNOWN, AVAILABLE, UNAVAILABLE }

    /**
     * The source for the next lookup. Root first, then a Shizuku that is running and permitted; otherwise the platform
     * value. Either kill switch means the platform value, whatever else is available.
     */
    fun selectSource(
        root: RootState,
        shizuku: ShizukuState,
        killSwitchCode: Boolean,
        settingEnabled: Boolean,
    ): Source = when {
        !killSwitchCode || !settingEnabled -> Source.PLATFORM
        root == RootState.AVAILABLE -> Source.ROOT
        shizuku == ShizukuState.GRANTED -> Source.SHIZUKU
        else -> Source.PLATFORM
    }

    /**
     * Whether a dump may run now. Never when the USB exclusive output (or native DSD) owns the device: the track does not
     * go through AudioFlinger then. Never without a track port id.
     */
    fun mayDump(source: Source, usbOutputActive: Boolean, nativeDsdActive: Boolean, portId: Int?): Boolean =
        source != Source.PLATFORM && !usbOutputActive && !nativeDsdActive && portId != null && portId > 0

    /** What the status shows for the 「系統」 step: the value and where it came from; null: leave the step out. */
    class Resolved(val rate: Int?, val source: Source?)

    /** The privileged lookup of the current track. */
    sealed class Lookup {
        /** No privileged source in use: the platform value is the answer. */
        object NotUsed : Lookup()
        /** A source is in use and the run has not finished: nothing is shown rather than a stream-level guess. */
        object Pending : Lookup()
        /** The source could not tell (row missing, unparsable, command failed): the next source, the platform value. */
        object Failed : Lookup()
        data class Found(val rate: Int, val source: Source) : Lookup()
    }

    fun resolve(platformRate: Int?, lookup: Lookup): Resolved = when (lookup) {
        is Lookup.Found -> Resolved(lookup.rate, lookup.source)
        Lookup.Pending -> Resolved(null, null)
        Lookup.NotUsed, Lookup.Failed -> Resolved(platformRate, platformRate?.let { Source.PLATFORM })
    }

    // ---- the settings panel (ADR 0039 convention: explanation first) ---------------------------------------------

    /** The state the explanation panel shows. */
    enum class Panel(val wire: String) {
        ROOT_ACTIVE("rootActive"),
        SHIZUKU_ACTIVE("shizukuActive"),
        /** Shizuku runs and can be asked. */
        SHIZUKU_NEEDS_PERMISSION("shizukuNeedsPermission"),
        /** "Deny and don't ask again": only the Shizuku app can allow it. */
        SHIZUKU_DENIED("shizukuDenied"),
        /** Shizuku is installed but not running (or too old). */
        SHIZUKU_NOT_RUNNING("shizukuNotRunning"),
        /** No root, no Shizuku. */
        NONE("none"),
        /** The hidden switch (or the code constant) turned the lookup off. */
        DISABLED("disabled"),
    }

    fun panelState(
        root: RootState,
        shizuku: ShizukuState,
        killSwitchCode: Boolean,
        settingEnabled: Boolean,
    ): Panel = when {
        !killSwitchCode || !settingEnabled -> Panel.DISABLED
        root == RootState.AVAILABLE -> Panel.ROOT_ACTIVE
        shizuku == ShizukuState.GRANTED -> Panel.SHIZUKU_ACTIVE
        shizuku == ShizukuState.NEEDS_PERMISSION -> Panel.SHIZUKU_NEEDS_PERMISSION
        shizuku == ShizukuState.DENIED -> Panel.SHIZUKU_DENIED
        shizuku == ShizukuState.NOT_RUNNING || shizuku == ShizukuState.TOO_OLD -> Panel.SHIZUKU_NOT_RUNNING
        else -> Panel.NONE
    }

    /**
     * The Shizuku state from the facts the API gives (every call guarded by the caller): installed, `pingBinder`,
     * `isPreV11`, `checkSelfPermission == GRANTED`, `shouldShowRequestPermissionRationale`.
     */
    fun shizukuState(
        installed: Boolean,
        binderAlive: Boolean,
        preV11: Boolean,
        granted: Boolean,
        rationale: Boolean,
    ): ShizukuState = when {
        !binderAlive -> if (installed) ShizukuState.NOT_RUNNING else ShizukuState.NOT_INSTALLED
        preV11 -> ShizukuState.TOO_OLD
        granted -> ShizukuState.GRANTED
        rationale -> ShizukuState.DENIED
        else -> ShizukuState.NEEDS_PERMISSION
    }

    fun panelJson(
        panel: Panel,
        root: RootState,
        shizuku: ShizukuState,
        shizukuInstalled: Boolean,
        source: Source,
    ): JSONObject = JSONObject().apply {
        put("state", panel.wire)
        put("root", root.name.lowercase())
        put("shizuku", shizuku.name.lowercase())
        put("shizukuInstalled", shizukuInstalled)
        put("source", source.wire)
    }
}

/**
 * Schedules the dump runs of one lookup (ADR 0048 safety): at most one run in flight; the first run of a lookup starts
 * at once (or as soon as [minGapMs] after the previous lookup's first run allows); while the track is not in the dump
 * yet, the lookup retries after each delay of [backoffMs] and then gives up; a request made while a run is in flight is
 * coalesced into exactly one follow-up lookup (the newest track); a request made while only a retry is waiting restarts
 * the lookup; and no more than [maxRuns] runs start within [windowMs]. Pure: the caller passes the clock.
 */
internal class DumpGate(
    private val minGapMs: Long,
    private val backoffMs: List<Long>,
    private val maxRuns: Int,
    private val windowMs: Long,
) {
    /** What to do after a run: wait [delayMs] and run again ([delayMs] null: nothing more); [gaveUp]: the retries ran out. */
    class Next(val delayMs: Long?, val gaveUp: Boolean)

    private var lastLookupStartMs: Long? = null
    private val starts = ArrayDeque<Long>()
    private var pending = false
    private var running = false
    private var rerun = false
    private var attempt = 0

    /**
     * The delay after which to call [begin], or null when the request is coalesced (a first run is already pending, or a
     * run is in flight and will be followed by one more). When a retry is waiting, the lookup restarts: the caller
     * replaces the waiting timer with this delay.
     */
    fun request(nowMs: Long): Long? {
        if (running) {
            rerun = true
            return null
        }
        if (pending && attempt == 0) return null
        pending = true
        attempt = 0
        return firstDelay(nowMs)
    }

    private fun firstDelay(nowMs: Long): Long {
        val gap = (lastLookupStartMs ?: (Long.MIN_VALUE / 2)) + minGapMs - nowMs
        return maxOf(0L, gap, capDelay(nowMs))
    }

    private fun capDelay(nowMs: Long): Long {
        while (starts.isNotEmpty() && nowMs - starts.first() >= windowMs) starts.removeFirst()
        if (starts.size < maxRuns) return 0
        return maxOf(0L, starts[starts.size - maxRuns] + windowMs - nowMs)
    }

    /** The scheduled time came: true when the run starts now (it is then "running" until [finish]). */
    fun begin(nowMs: Long): Boolean {
        if (!pending || running) return false
        pending = false
        running = true
        if (attempt == 0) lastLookupStartMs = nowMs
        starts.addLast(nowMs)
        return true
    }

    /** The run found nothing to do (a skip condition): no dump was made, nothing is remembered. */
    fun abort() {
        pending = false
        running = false
        rerun = false
        attempt = 0
    }

    /** The run ended; [found]: the track was in the dump. A request that arrived meanwhile starts a fresh lookup. */
    fun finish(nowMs: Long, found: Boolean): Next {
        running = false
        if (rerun) {
            rerun = false
            pending = true
            attempt = 0
            return Next(firstDelay(nowMs), false)
        }
        if (found) {
            attempt = 0
            return Next(null, false)
        }
        if (attempt < backoffMs.size) {
            val delay = maxOf(backoffMs[attempt], capDelay(nowMs))
            attempt++
            pending = true
            return Next(delay, false)
        }
        attempt = 0
        return Next(null, true)
    }
}

/**
 * The rates found for tracks, by port id and route, with the dump that gave each, so a track is dumped once (a failed
 * lookup is remembered too, as an entry without a rate). Thread-safe: the lookup thread reads and writes it.
 */
internal class MixerRateCache {
    /** [rate] null: the lookup gave up; [dump]: which dump gave [rate] (null with a null rate). */
    data class Entry(val rate: Int?, val dump: MixerRateRules.Dump?)

    private val entries = HashMap<String, Entry>()

    fun key(portId: Int, routeKey: Int?): String = "$portId/${routeKey ?: -1}"

    /**
     * The entry to use instead of a dump, or null when a dump is due. [forFollow]: the Bluetooth rate follow was just
     * turned on and needs a flinger value (ADR 0051), so an unknown or a `media.metrics` entry does not count and the
     * key is looked up again once (the entry is dropped, so the retries of that lookup dump too and its result is
     * stored anew); a flinger entry is used as it is.
     */
    @Synchronized
    fun lookup(key: String, forFollow: Boolean = false): Entry? {
        val entry = entries[key] ?: return null
        if (forFollow && (entry.rate == null || entry.dump != MixerRateRules.Dump.FLINGER)) {
            entries.remove(key)
            return null
        }
        return entry
    }

    @Synchronized
    fun put(key: String, rate: Int?, dump: MixerRateRules.Dump?) {
        // The cache only needs the live tracks: keep it small.
        if (entries.size >= 16 && key !in entries) entries.clear()
        entries[key] = Entry(rate, if (rate == null) null else dump)
    }

    @Synchronized
    fun clear() = entries.clear()
}
