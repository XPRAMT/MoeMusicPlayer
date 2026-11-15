package com.moemusicplayer.mediaindex

import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** Runs the helper through `su` (ADR 0051). */
internal class RootBluetoothRateBackend(private val apkPath: String) : BluetoothRateBackend {
    override fun run(request: BluetoothRateRules.HelperRequest, timeoutMs: Long): BluetoothRateRules.HelperResult {
        val command = BluetoothRateRules.shellCommand(apkPath, request)
            ?: return BluetoothRateRules.HelperResult.Failed("the command could not be built")
        val result = RootAccess.exec(command, timeoutMs, OUTPUT_LIMIT)
        if (result.timedOut) return BluetoothRateRules.HelperResult.TimedOut
        return BluetoothRateRules.parseResult(result.stdout + "\n" + result.stderr)
    }
}

/** Runs the helper through Shizuku (the shell user; ADR 0051). */
internal class ShizukuBluetoothRateBackend(private val apkPath: String) : BluetoothRateBackend {
    override fun run(request: BluetoothRateRules.HelperRequest, timeoutMs: Long): BluetoothRateRules.HelperResult {
        val command = BluetoothRateRules.shellCommand(apkPath, request)
            ?: return BluetoothRateRules.HelperResult.Failed("the command could not be built")
        val result = ShizukuAccess.exec(command, timeoutMs, OUTPUT_LIMIT)
        if (result.timedOut) return BluetoothRateRules.HelperResult.TimedOut
        return BluetoothRateRules.parseResult(result.stdout + "\n" + result.stderr)
    }
}

private const val OUTPUT_LIMIT = 16 * 1024

/** The saved original rates, in SharedPreferences (`moe_bt_rate`, key: address, value: `original,applied`). */
internal class PrefsBluetoothRateStore(context: Context) : BluetoothRateStore {
    private val prefs = context.applicationContext.getSharedPreferences("moe_bt_rate", Context.MODE_PRIVATE)

    override fun all(): Map<String, BluetoothRateRules.SavedRate> {
        val out = LinkedHashMap<String, BluetoothRateRules.SavedRate>()
        for ((key, value) in prefs.all) {
            val parts = (value as? String)?.split(',') ?: continue
            val original = parts.getOrNull(0)?.toIntOrNull() ?: continue
            val applied = parts.getOrNull(1)?.toIntOrNull() ?: continue
            out[key] = BluetoothRateRules.SavedRate(original, applied)
        }
        return out
    }

    override fun put(address: String, saved: BluetoothRateRules.SavedRate) {
        prefs.edit().putString(address, "${saved.original},${saved.applied}").apply()
    }

    override fun remove(address: String) {
        prefs.edit().remove(address).apply()
    }
}

internal class ExecutorScheduler : BluetoothRateScheduler {
    private val executor = ScheduledThreadPoolExecutor(1) { runnable ->
        Thread(runnable, "moe-bt-rate").apply { isDaemon = true }
    }.apply { removeOnCancelPolicy = true }

    override fun schedule(delayMs: Long, task: () -> Unit) {
        try {
            executor.schedule({ task() }, delayMs, TimeUnit.MILLISECONDS)
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            // The service is gone.
        }
    }

    /** Lets the queued tasks (the restore) finish, then ends the thread. */
    fun finish() = executor.shutdown()
}

/**
 * Wires the Bluetooth sample-rate follow (ADR 0051) to the device: the setting, root / Shizuku, the codec broadcast
 * ([BluetoothCodecWatch]) and the saved rates. One per playback service; a service-less restore (the setting turned
 * off while the app plays nothing) uses [restoreWithoutService].
 */
internal class BluetoothRateFollow private constructor(context: Context) {
    private val appContext = context.applicationContext
    private val scheduler = ExecutorScheduler()
    private val store = PrefsBluetoothRateStore(appContext)
    @Volatile private var enabled = false
    private val controller = BluetoothRateController(Environment(), store, scheduler)
    private val ldacScheduler = ExecutorScheduler()
    private val ldacReader = BluetoothLdacModeReader(LdacEnvironment(), ldacScheduler)
    private val statusScheduler = ExecutorScheduler()
    private val statusReader = BluetoothCodecStatusReader(StatusEnvironment(), statusScheduler)
    private var attachedBefore: Set<String> = emptySet()
    /** The static rates of the outputs that reach an A2DP device (the prediction before a track starts, ADR 0051). */
    private val outputs = A2dpOutputRates(appContext)

    private inner class StatusEnvironment : BluetoothCodecStatusEnvironment {
        override fun nowMs() = SystemClock.elapsedRealtime()
        override fun supported() = BluetoothCodecWatch.supported()
        override fun source() = privilegedSource(appContext)
        override fun backend(source: MixerRateRules.Source) = privilegedBackend(appContext, source)
        override fun known(address: String) = BluetoothCodecWatch.known(address)
        override fun store(address: String, state: BluetoothRateRules.HelperResult.State) =
            BluetoothCodecWatch.setReadState(address, state)
        override fun log(message: String) {
            Log.i(TAG, message)
        }
    }

    private inner class LdacEnvironment : BluetoothLdacModeEnvironment {
        override fun nowMs() = SystemClock.elapsedRealtime()
        override fun supported() = BluetoothCodecWatch.supported()
        override fun source() = privilegedSource(appContext)
        override fun backend(source: MixerRateRules.Source) = privilegedBackend(appContext, source)
        override fun codecType(address: String) = BluetoothCodecWatch.state(address)?.codecType
        override fun known(address: String) = BluetoothCodecWatch.ldacMode(address) != null
        override fun store(address: String, mode: Long) = BluetoothCodecWatch.setLdacMode(address, mode)
        override fun log(message: String) {
            Log.i(TAG, message)
        }
    }

    private inner class Environment : BluetoothRateEnvironment {
        override fun nowMs() = SystemClock.elapsedRealtime()
        override fun settingEnabled() = enabled
        override fun androidSupported() = BluetoothCodecWatch.supported()

        override fun source() = privilegedSource(appContext)

        override fun backend(source: MixerRateRules.Source) = privilegedBackend(appContext, source)

        override fun codecState(address: String) = BluetoothCodecWatch.state(address)

        override fun awaitRate(address: String, rateFlag: Int, timeoutMs: Long): Boolean =
            BluetoothCodecWatch.listening() && BluetoothCodecWatch.awaitRate(address, rateFlag, timeoutMs)

        override fun log(message: String) {
            Log.i(TAG, message)
        }

        override fun switchSent() = BluetoothPauseGuard.shared.switchSent(SystemClock.elapsedRealtime())

        override fun switchSettled() = BluetoothPauseGuard.shared.switchSettled(SystemClock.elapsedRealtime())
    }

    /** The setting as last applied ([setEnabled]), for the service's self-reconcile. */
    val settingEnabled: Boolean get() = enabled

    /** Whether the follow is on (the setting and the code switch). */
    val active: Boolean get() = enabled && BluetoothRateConfig.ENABLED

    /** The predicted system mixer rate for a track whose AudioTrack runs at [trackHz]; null: no prediction (ADR 0051). */
    fun predict(trackHz: Int): Int? =
        if (BluetoothPrePlayConfig.PREDICT_ENABLED) BluetoothPrePlayRules.predict(trackHz, outputs.rates) else null

    /**
     * The static rates of the outputs that reach an A2DP device while the follow is on (the list the prediction uses),
     * for the output stage's rate conversion (ADR 0065): a track at a rate not listed is converted by the app to the
     * shared rate order's choice among them. Null: the list is not known.
     */
    fun conversionRates(): Set<Int>? = if (active && BluetoothPrePlayConfig.PREDICT_ENABLED) outputs.rates else null

    /** Whether the output list is known (a held start can be worth it). */
    fun outputsKnown(): Boolean = BluetoothPrePlayConfig.PREDICT_ENABLED && outputs.rates != null

    /** Switch to the predicted rate before the start; [done] runs on the follow's thread (ADR 0051). */
    fun prePlay(request: BluetoothRateRequest, done: () -> Unit) {
        if (enabled) controller.prePlay(request, done) else done()
    }

    /** The setting (any thread). Turning it off puts the original rates back. */
    fun setEnabled(value: Boolean) {
        val was = enabled
        enabled = value
        if (was && !value) controller.restoreAll("follow turned off")
        if (!was && value) {
            controller.forgetFollowedTrack()
            outputs.refresh("follow turned on")
        }
        if (value) BluetoothCodecWatch.ensure(appContext)
    }

    /** The flinger dump gave the playing track's mixer rate (main thread). */
    fun onSystemRate(request: BluetoothRateRequest) {
        if (enabled) controller.request(request)
    }

    /** Listens for codec announcements so an LDAC codec gets its bitrate mode read (the service owns one follow). */
    private fun attach() {
        BluetoothCodecWatch.onNeedRefresh = { address -> statusReader.request(address, force = true) }
        BluetoothCodecWatch.onAnnounced = { address, codecType ->
            if (codecType == BluetoothCodecRules.CODEC_LDAC) ldacReader.request(address)
        }
    }

    /** A track is loaded on the A2DP device [address] (main thread; only memory is read). */
    fun onTrackLoaded(address: String?) {
        if (address == null) return
        ldacReader.request(address)
        // A track load is a chance to learn an unknown codec (the broadcast is not sticky).
        statusReader.request(address, rearm = true)
    }

    /** The service started: an A2DP device that is already connected has its codec read (main thread). */
    fun serviceStarted(attachedA2dp: Set<String>) {
        attachedBefore = attachedA2dp
        for (address in attachedA2dp) statusReader.request(address, rearm = true)
        if (enabled && attachedA2dp.isNotEmpty()) outputs.refresh("service started")
    }

    /** The output page is showing: an unknown codec is read, without starting the backoff over (any thread). */
    fun ensureStatus(attachedA2dp: Set<String>) {
        for (address in attachedA2dp) statusReader.request(address)
    }

    /** The attached A2DP devices' addresses changed (main thread). */
    fun devicesChanged(attachedA2dp: Set<String>) {
        controller.devicesChanged(attachedA2dp)
        // A device that appeared (a connection or a route change) is read afresh, with a new backoff.
        val appeared = attachedA2dp - attachedBefore
        val changed = attachedA2dp != attachedBefore
        attachedBefore = attachedA2dp
        for (address in appeared) statusReader.request(address, rearm = true)
        // A connection or a route change can open other outputs: the list is read again (rate-limited).
        if (enabled && changed && attachedA2dp.isNotEmpty()) outputs.refresh("a2dp devices changed")
    }

    /** The service ends: the original rates are put back on the worker thread, which then stops. */
    fun shutdown() {
        BluetoothCodecWatch.onAnnounced = null
        BluetoothCodecWatch.onNeedRefresh = null
        ldacScheduler.finish()
        statusScheduler.finish()
        outputs.shutdown()
        controller.restoreAll("service ended")
        scheduler.finish()
    }

    /** At service start: saved rates of an earlier run are put back when the follow is off. */
    fun restorePendingIfOff() {
        if (!enabled && store.all().isNotEmpty()) controller.restoreAll("follow is off")
    }

    companion object {
        private const val TAG = "MoeMediaIndex"

        fun create(context: Context): BluetoothRateFollow = BluetoothRateFollow(context).also { it.attach() }

        /** Root or an authorized Shizuku, or the platform (neither); root is only probed after the user's opt-in. */
        internal fun privilegedSource(appContext: Context): MixerRateRules.Source {
            if (RootAccess.state == MixerRateRules.RootState.UNKNOWN && MixerRatePrefs.rootOptIn(appContext)) {
                RootAccess.probe(MixerRateConfig.ROOT_SILENT_TIMEOUT_MS)
            }
            return MixerRateRules.selectSource(
                RootAccess.state, ShizukuAccess.state(appContext), true, true,
            )
        }

        internal fun privilegedBackend(appContext: Context, source: MixerRateRules.Source): BluetoothRateBackend? {
            val apk = appContext.applicationInfo.sourceDir ?: return null
            return when (source) {
                MixerRateRules.Source.ROOT -> RootBluetoothRateBackend(apk)
                MixerRateRules.Source.SHIZUKU -> ShizukuBluetoothRateBackend(apk)
                MixerRateRules.Source.PLATFORM -> null
            }
        }

        /** The setting was turned off while no playback service runs: a short-lived worker puts the rates back. */
        fun restoreWithoutService(context: Context) {
            val follow = BluetoothRateFollow(context)
            if (follow.store.all().isEmpty() || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
                follow.scheduler.finish()
                return
            }
            follow.controller.restoreAll("follow turned off")
            follow.scheduler.finish()
        }
    }
}
