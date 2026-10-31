package com.moemusicplayer.mediaindex

import android.content.Context
import android.media.AudioTrack
import android.os.Build
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/**
 * The real mixer rate of the playing AudioTrack from a privileged `dumpsys` (ADR 0048). Safety rules, from a real
 * incident (audioserver aborted about 2 s after a flinger dump): the dump runs on its own thread, at most once per
 * track creation or route change (the first run at once; while the track is not in the dump yet it retries at the short
 * [MixerRateConfig.RETRY_BACKOFF_MS] delays), lookups never closer than [MixerRateConfig.MIN_GAP_MS] (requests in
 * between are coalesced), at most [MixerRateConfig.MAX_RUNS_PER_WINDOW] runs a minute, never while the USB exclusive output or native DSD owns the device, never when a kill switch
 * is off, and an audio-server symptom soon after a dump stops it for the rest of the process.
 */
internal class MixerRateLookup(
    context: Context,
    /** The hidden `settings.json` boolean (`androidRealMixerRate`). */
    private val settingEnabled: () -> Boolean,
    /** Called (any thread) when the answer changed. */
    private val onChange: () -> Unit,
) {
    private val appContext = context.applicationContext
    private val executor = ScheduledThreadPoolExecutor(1) { runnable ->
        Thread(runnable, "moe-mixer-rate").apply { isDaemon = true }
    }.apply { removeOnCancelPolicy = true }
    private val gate = DumpGate(
        MixerRateConfig.MIN_GAP_MS, MixerRateConfig.RETRY_BACKOFF_MS,
        MixerRateConfig.MAX_RUNS_PER_WINDOW, MixerRateConfig.RUN_WINDOW_MS,
    )
    /** The waiting run (first run or retry); replaced when a new request restarts the lookup. */
    private var scheduled: java.util.concurrent.ScheduledFuture<*>? = null

    @Volatile private var track: WeakReference<AudioTrack>? = null
    @Volatile private var routeKey: Int? = null

    /**
     * Called (on the lookup thread) when a fresh `dumpsys media.audio_flinger` run gave the track's mixer thread rate:
     * the port id and the rate. Only the flinger value is passed on (the Bluetooth rate follow, ADR 0051); a
     * `media.metrics` value or the platform value never is.
     */
    @Volatile var onFlingerRate: ((portId: Int, rate: Int) -> Unit)? = null

    /** What the status shows for the current track. */
    @Volatile var lookup: MixerRateRules.Lookup = MixerRateRules.Lookup.NotUsed
        private set

    /** A track exists or was re-routed: look up its thread rate (coalesced, off every app thread that matters). */
    fun request(newTrack: AudioTrack, routedDeviceId: Int?) {
        track = WeakReference(newTrack)
        routeKey = routedDeviceId
        if (!allowed()) {
            setLookup(MixerRateRules.Lookup.NotUsed)
            return
        }
        // A privileged source is probably in use: show nothing for the 「系統」 step instead of the stream-level value.
        if (MixerRatePrefs.rootOptIn(appContext) || ShizukuAccess.binderAlive()) setLookup(MixerRateRules.Lookup.Pending)
        val delay = synchronized(gate) { gate.request(SystemClock.elapsedRealtime()) } ?: return
        schedule(delay, replace = true)
    }

    /** The track is gone. */
    fun forget() {
        track = null
        routeKey = null
        setLookup(MixerRateRules.Lookup.NotUsed)
    }

    /** The user asked to check the sources again: the lookup of the current track may run again. */
    fun recheck() {
        cache.clear()
        val current = track?.get() ?: return
        request(current, routeKey)
    }

    fun shutdown() {
        executor.shutdownNow()
    }

    /** An audio-server symptom (called from the player and routing callbacks, any thread). */
    fun symptom(what: String) {
        val tripped = synchronized(breaker) { breaker.symptom(SystemClock.elapsedRealtime(), what) }
        if (tripped) {
            Log.w(TAG, "mixer rate lookup disabled for this process: ${breaker.reason}")
            setLookup(MixerRateRules.Lookup.NotUsed)
        }
    }

    private fun allowed() = MixerRateConfig.PRIVILEGED_LOOKUP_ENABLED && settingEnabled() && !breaker.tripped

    private fun schedule(delayMs: Long, replace: Boolean = false) {
        try {
            synchronized(gate) {
                if (replace) scheduled?.cancel(false)
                scheduled = executor.schedule({ runOnce() }, delayMs, TimeUnit.MILLISECONDS)
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            // The service is gone.
        }
    }

    private fun setLookup(value: MixerRateRules.Lookup) {
        if (lookup == value) return
        lookup = value
        onChange()
    }

    /** Executor thread. */
    private fun runOnce() {
        val audioTrack = track?.get()
        val rootState = currentRoot()
        val shizuku = ShizukuAccess.state(appContext)
        val source = MixerRateRules.selectSource(
            rootState, shizuku, MixerRateConfig.PRIVILEGED_LOOKUP_ENABLED, settingEnabled(), breaker.tripped,
        )
        if (source == MixerRateRules.Source.PLATFORM || audioTrack == null) {
            synchronized(gate) { gate.abort() }
            setLookup(MixerRateRules.Lookup.NotUsed)
            return
        }
        if (!synchronized(gate) { gate.begin(SystemClock.elapsedRealtime()) }) return
        val portId = portIdOf(audioTrack)
        val key = portId?.let { cache.key(it, routeKey) }
        var rate: Int? = null
        var fromFlinger = false
        var cached = false
        if (key != null && cache.has(key)) {
            // Already looked up (or already given up) for this track and route: no dump.
            rate = cache.get(key)
            cached = true
        } else if (portId != null) {
            if (!MixerRateRules.mayDump(source, usbOutputActive(), UsbExclusiveEngine.source.nativeDsd, portId)) {
                synchronized(gate) { gate.abort() }
                setLookup(MixerRateRules.Lookup.NotUsed)
                return
            }
            try {
                val found = dump(source, portId)
                rate = found?.first
                fromFlinger = found?.second == MixerRateRules.Dump.FLINGER
            } catch (error: Exception) {
                Log.w(TAG, "mixer rate lookup failed: $error")
                if (source == MixerRateRules.Source.ROOT) RootAccess.forget()
            }
        }
        // No port id yet counts as "not found yet": the track may not have reported it, so the lookup retries.
        val next = synchronized(gate) { gate.finish(SystemClock.elapsedRealtime(), rate != null || cached) }
        if (breaker.tripped) {
            setLookup(MixerRateRules.Lookup.NotUsed)
            return
        }
        if (rate != null) {
            if (!cached && key != null) {
                cache.put(key, rate)
                Log.i(TAG, "mixer rate of port $portId via ${source.wire}: $rate")
            }
            setLookup(MixerRateRules.Lookup.Found(rate, source))
            if (fromFlinger && portId != null) onFlingerRate?.invoke(portId, rate)
        } else if (next.gaveUp || cached) {
            if (key != null && !cached) {
                cache.put(key, null)
                Log.i(TAG, "mixer rate of port $portId via ${source.wire}: unknown")
            }
            setLookup(MixerRateRules.Lookup.Failed)
        }
        next.delayMs?.let { schedule(it) }
    }

    /** One run: the dumps of [MixerRateConfig.DUMP_ORDER] until one gives the rate (with the dump that gave it), stopping at a tripped breaker. */
    private fun dump(source: MixerRateRules.Source, portId: Int): Pair<Int, MixerRateRules.Dump>? {
        for (which in MixerRateConfig.DUMP_ORDER) {
            if (breaker.tripped) return null
            val service = if (which == MixerRateRules.Dump.FLINGER) "media.audio_flinger" else "media.metrics"
            synchronized(breaker) { breaker.dumpStarted() }
            val result = try {
                if (source == MixerRateRules.Source.ROOT) {
                    RootAccess.dumpsys(service, MixerRateConfig.DUMP_TIMEOUT_MS, MixerRateConfig.DUMP_MAX_BYTES)
                } else {
                    ShizukuAccess.dumpsys(service, MixerRateConfig.DUMP_TIMEOUT_MS, MixerRateConfig.DUMP_MAX_BYTES)
                }
            } catch (error: Exception) {
                synchronized(breaker) { breaker.dumpEnded(SystemClock.elapsedRealtime(), error.toString()) }
                throw error
            }
            // Only a short or failed output is read for the death text: a full dump may mention such words in its logs.
            val errorText = result.stderr + (if (result.stdout.length < SHORT_OUTPUT) result.stdout else "")
            synchronized(breaker) { breaker.dumpEnded(SystemClock.elapsedRealtime(), errorText) }
            if (breaker.tripped) {
                Log.w(TAG, "mixer rate lookup disabled for this process: ${breaker.reason}")
                return null
            }
            if (result.timedOut) {
                Log.w(TAG, "dumpsys $service timed out")
                continue
            }
            val rate = if (which == MixerRateRules.Dump.FLINGER) {
                MixerRateDumpParsers.fromFlingerDump(result.stdout, portId)
            } else {
                MixerRateDumpParsers.fromMetricsDump(result.stdout, portId)
            }
            if (rate != null) return rate to which
        }
        return null
    }

    private fun currentRoot(): MixerRateRules.RootState {
        if (RootAccess.state == MixerRateRules.RootState.UNKNOWN && MixerRatePrefs.rootOptIn(appContext)) {
            RootAccess.probe(MixerRateConfig.ROOT_SILENT_TIMEOUT_MS)
        }
        return RootAccess.state
    }

    private fun usbOutputActive(): Boolean = UsbExclusiveEngine.held != null

    companion object {
        private const val TAG = "MoeMediaIndex"
        private const val SHORT_OUTPUT = 2048

        /** `AudioTrack.MetricsConstants.PORT_ID` (API 29); the key is used directly so the call links on older systems. */
        private const val PORT_ID_KEY = "android.media.audiotrack.portId"

        /** Process-wide: a tripped breaker outlives a restarted playback service. */
        private val breaker = DumpBreaker(MixerRateConfig.BREAKER_WINDOW_MS)
        private val cache = MixerRateCache()

        val breakerTripped: Boolean get() = breaker.tripped

        /**
         * One more `dumpsys [service]` behind this lookup's circuit breaker (ADR 0048 safety; the A2DP output list of
         * ADR 0051): null when the breaker is tripped, the dump timed out or it reported a dead audio server.
         */
        fun guardedDumpsys(source: MixerRateRules.Source, service: String): String? {
            if (breaker.tripped || source == MixerRateRules.Source.PLATFORM) return null
            synchronized(breaker) { breaker.dumpStarted() }
            val result = try {
                if (source == MixerRateRules.Source.ROOT) {
                    RootAccess.dumpsys(service, MixerRateConfig.DUMP_TIMEOUT_MS, MixerRateConfig.DUMP_MAX_BYTES)
                } else {
                    ShizukuAccess.dumpsys(service, MixerRateConfig.DUMP_TIMEOUT_MS, MixerRateConfig.DUMP_MAX_BYTES)
                }
            } catch (error: Exception) {
                synchronized(breaker) { breaker.dumpEnded(SystemClock.elapsedRealtime(), error.toString()) }
                throw error
            }
            val errorText = result.stderr + (if (result.stdout.length < SHORT_OUTPUT) result.stdout else "")
            synchronized(breaker) { breaker.dumpEnded(SystemClock.elapsedRealtime(), errorText) }
            if (breaker.tripped || result.timedOut) return null
            return result.stdout
        }
        val breakerReason: String? get() = breaker.reason

        /** The track's port id in AudioFlinger (its metrics), or null when unknown. */
        fun portIdOf(track: AudioTrack): Int? {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
            return try {
                track.metrics.getInt(PORT_ID_KEY, -1).takeIf { it > 0 }
            } catch (_: RuntimeException) {
                null
            }
        }
    }
}

/** The explanation panel's state and actions (ADR 0048), for the page. */
internal object MixerRatePanel {
    /** Executor thread or any non-main thread: probes `su` and Shizuku and answers the panel's state. */
    fun status(context: Context, settingEnabled: Boolean): JSONObject {
        val root = RootAccess.state
        val shizuku = ShizukuAccess.state(context)
        val panel = MixerRateRules.panelState(
            root, shizuku, MixerRateConfig.PRIVILEGED_LOOKUP_ENABLED, settingEnabled, MixerRateLookup.breakerTripped,
        )
        val source = MixerRateRules.selectSource(
            root, shizuku, MixerRateConfig.PRIVILEGED_LOOKUP_ENABLED, settingEnabled, MixerRateLookup.breakerTripped,
        )
        return MixerRateRules.panelJson(panel, root, shizuku, ShizukuAccess.installed(context), source)
            .put("rootOptIn", MixerRatePrefs.rootOptIn(context))
    }

    /** `su -c id`, asked for by the user: the root manager shows its own dialog; remembers the answer. */
    fun checkRoot(context: Context) {
        val state = RootAccess.probe(MixerRateConfig.ROOT_ASK_TIMEOUT_MS)
        MixerRatePrefs.setRootOptIn(context, state == MixerRateRules.RootState.AVAILABLE)
    }
}
