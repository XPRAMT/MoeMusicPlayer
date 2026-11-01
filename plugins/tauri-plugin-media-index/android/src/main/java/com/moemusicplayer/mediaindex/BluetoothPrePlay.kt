package com.moemusicplayer.mediaindex

import android.content.Context
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** Constants of the play-before-switch prediction and of the Bluetooth pause guard (ADR 0051). */
internal object BluetoothPrePlayConfig {
    /** Kill switch in code for the prediction (false: no pre-play switch; the flinger check alone, as in d51a8ddf). */
    const val PREDICT_ENABLED = true

    /**
     * The longest a track is held silent before it starts, waiting for its AudioTrack and the codec switch; after that it
     * plays whatever happened. Covers [BluetoothRateConfig.WAIT_CHANGE_MS] plus the helper's start.
     */
    const val HOLD_MAX_MS = 4_000L

    /** When no AudioTrack shows up this long after a held load, the hold ends (the track plays without a prediction). */
    const val HOLD_TRACK_WAIT_MS = 1_500L

    /**
     * After a switch, pause keys from the Bluetooth stack are ignored this long (the headset answers the AVDTP SUSPEND of
     * the codec reconfiguration with an AVRCP PAUSE, ADR 0051). The window starts when the switch is sent and ends this
     * long after the later of "sent" and "confirmed / given up".
     */
    const val IGNORE_PAUSE_MS = 1_000L

    /** One `dumpsys media.audio_policy` (the A2DP output list) at most this often, and at most this many per window. */
    const val POLICY_MIN_GAP_MS = 5_000L
    const val POLICY_MAX_RUNS = 6
    const val POLICY_WINDOW_MS = 600_000L
}

/** Pure rules of the prediction (ADR 0051). */
internal object BluetoothPrePlayRules {
    /**
     * The mixer rate the system is predicted to play a track of [trackHz] (the rate Media3 gives its AudioTrack) at, from
     * the static rates of the outputs that can reach an A2DP device: the exact rate when an output has it, else the
     * highest output rate (the owner's observation of the system, not yet proven by a log; the flinger check after the
     * start corrects a wrong guess). Null: the list is unknown or empty, or the track rate is unknown — no prediction.
     */
    fun predict(trackHz: Int, outputRates: Set<Int>?): Int? {
        if (trackHz <= 0 || outputRates.isNullOrEmpty()) return null
        if (trackHz in outputRates) return trackHz
        return outputRates.max()
    }

    private val MIX_PORT = Regex("""^\s*\d+\. "([^"]*)"; 0x[0-9a-fA-F]+ \(([^)]*)\)""")
    /** A section of the dump itself (" Outputs (16):", "Policy Engine dump:"), not of a module. */
    private val TOP_LEVEL = Regex("""^ ?[A-Za-z]""")
    private val RATES = Regex("""sampling rates:\s*([0-9, ]+)""")

    /** Output flags whose threads do not mix a normal music track. */
    private val NOT_MIXER = listOf(
        "DIRECT", "MMAP_NOIRQ", "COMPRESS_OFFLOAD", "VOIP_RX", "INCALL_MUSIC", "SPATIALIZER", "HW_AV_SYNC", "BIT_PERFECT",
    )

    /**
     * `dumpsys media.audio_policy`: the output mix ports (by name) of every hardware module whose supported devices
     * include an A2DP device, with their static sampling rates. Ports with only dynamic rates, ports that do not mix
     * (direct, offload, MMAP…) and input ports are left out. Empty map: none found.
     */
    fun a2dpOutputRates(text: String): Map<String, Set<Int>> {
        val out = LinkedHashMap<String, Set<Int>>()
        var inOutputs = false
        var name: String? = null
        var mixes = false
        var rates = LinkedHashSet<Int>()
        var a2dp = false
        fun close() {
            val n = name
            if (n != null && mixes && a2dp && rates.isNotEmpty()) out[n] = (out[n].orEmpty() + rates)
            name = null
            rates = LinkedHashSet()
            a2dp = false
        }
        for (line in text.lineSequence()) {
            val trimmed = line.trim()
            when {
                trimmed.startsWith("- Output MixPorts") -> { close(); inOutputs = true; continue }
                trimmed.startsWith("- Input MixPorts") || trimmed.startsWith("- Declared devices") ||
                    trimmed.startsWith("- Routes") || trimmed.contains("Handle:") || TOP_LEVEL.containsMatchIn(line) -> { close(); inOutputs = false; continue }
            }
            if (!inOutputs) continue
            val port = MIX_PORT.find(line)
            if (port != null && port.groupValues[1].isNotEmpty()) {
                close()
                name = port.groupValues[1]
                mixes = NOT_MIXER.none { port.groupValues[2].contains("AUDIO_OUTPUT_FLAG_$it") }
                continue
            }
            if (name == null) continue
            RATES.find(line)?.let { match ->
                match.groupValues[1].split(',').mapNotNull { it.trim().toIntOrNull() }.filter { it > 0 }.forEach(rates::add)
            }
            if (line.contains("AUDIO_DEVICE_OUT_BLUETOOTH_A2DP")) a2dp = true
        }
        close()
        return out
    }
}

/**
 * Pause keys from the Bluetooth stack just after our own codec switch (ADR 0051). Pure: the caller passes the clock.
 * A switch "pending" (sent, not yet confirmed) keeps the window open, bounded by [maxPendingMs].
 */
internal class BluetoothPauseGuard(private val windowMs: Long, private val maxPendingMs: Long) {
    private var sentMs: Long? = null
    private var settledMs: Long? = null

    fun switchSent(nowMs: Long) {
        sentMs = nowMs
        settledMs = null
    }

    fun switchSettled(nowMs: Long) {
        if (sentMs != null) settledMs = nowMs
    }

    /** Whether the window is open at [nowMs]. */
    fun open(nowMs: Long): Boolean {
        val sent = sentMs ?: return false
        if (nowMs < sent) return false
        val settled = settledMs
        val end = if (settled == null) sent + maxPendingMs + windowMs else maxOf(sent, settled) + windowMs
        return nowMs <= end
    }

    /**
     * Whether a media key is swallowed: only from the Bluetooth stack, only inside the window, and only a key that would
     * pause ([KEY_PAUSE] always; [KEY_TOGGLE] only while playing or about to play).
     */
    fun shouldIgnore(nowMs: Long, key: Key, fromBluetooth: Boolean, playingOrStarting: Boolean): Boolean {
        if (!fromBluetooth || !open(nowMs)) return false
        return when (key) {
            Key.PAUSE -> true
            Key.TOGGLE -> playingOrStarting
            Key.OTHER -> false
        }
    }

    enum class Key { PAUSE, TOGGLE, OTHER }

    companion object {
        /** `KeyEvent.KEYCODE_*` as a [Key]. */
        fun keyOf(keyCode: Int): Key = when (keyCode) {
            127 -> Key.PAUSE // KEYCODE_MEDIA_PAUSE
            85, 79 -> Key.TOGGLE // KEYCODE_MEDIA_PLAY_PAUSE, KEYCODE_HEADSETHOOK
            else -> Key.OTHER
        }

        /** The Bluetooth stack's package and uid (`Process.BLUETOOTH_UID`). */
        fun fromBluetooth(packageName: String?, uid: Int): Boolean =
            packageName == "com.android.bluetooth" || uid == 1002 || (uid % 100_000) == 1002

        /** Process-wide: the switch is sent on the follow's thread, the keys arrive on the main thread. */
        val shared = BluetoothPauseGuard(
            BluetoothPrePlayConfig.IGNORE_PAUSE_MS,
            BluetoothRateConfig.WAIT_CHANGE_MS,
        )
    }
}

/**
 * The static rates of the outputs that can reach an A2DP device, read from one privileged `dumpsys media.audio_policy`
 * when a headset connects, the route changes or the follow is switched on (never per track), behind its own rate limit
 * and with the mixer lookup's timeout and size cap (ADR 0048). Null rates: not known (no privileged source, a failure, a dump
 * that lists none).
 */
internal class A2dpOutputRates(context: Context) {
    private val appContext = context.applicationContext
    private val executor = ScheduledThreadPoolExecutor(1) { runnable ->
        Thread(runnable, "moe-a2dp-outputs").apply { isDaemon = true }
    }.apply { removeOnCancelPolicy = true }
    private val starts = ArrayDeque<Long>()
    private var lastStartMs: Long? = null
    private var scheduled = false

    /** By output profile name (never a port id: those change at every reconnection). */
    @Volatile var profiles: Map<String, Set<Int>>? = null
        private set

    val rates: Set<Int>? get() = profiles?.values?.flatten()?.toSet()?.takeIf { it.isNotEmpty() }

    /** Read again soon (coalesced and rate-limited); [why] goes to the log. */
    fun refresh(why: String) {
        val delay = synchronized(starts) {
            if (scheduled) return
            val now = SystemClock.elapsedRealtime()
            while (starts.isNotEmpty() && now - starts.first() >= BluetoothPrePlayConfig.POLICY_WINDOW_MS) starts.removeFirst()
            val gap = lastStartMs?.let { it + BluetoothPrePlayConfig.POLICY_MIN_GAP_MS - now } ?: 0L
            val cap = if (starts.size < BluetoothPrePlayConfig.POLICY_MAX_RUNS) 0L
            else starts[starts.size - BluetoothPrePlayConfig.POLICY_MAX_RUNS] + BluetoothPrePlayConfig.POLICY_WINDOW_MS - now
            scheduled = true
            maxOf(0L, gap, cap)
        }
        try {
            executor.schedule({ run(why) }, delay, TimeUnit.MILLISECONDS)
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            synchronized(starts) { scheduled = false }
        }
    }

    fun shutdown() = executor.shutdownNow()

    private fun run(why: String) {
        synchronized(starts) {
            scheduled = false
            val now = SystemClock.elapsedRealtime()
            lastStartMs = now
            starts.addLast(now)
        }
        if (UsbExclusiveEngine.held != null || UsbExclusiveEngine.source.nativeDsd) {
            Log.i(TAG, "a2dp outputs: not read ($why), the USB exclusive output owns the device")
            return
        }
        val source = BluetoothRateFollow.privilegedSource(appContext)
        if (source == MixerRateRules.Source.PLATFORM) {
            profiles = null
            Log.i(TAG, "a2dp outputs: unknown ($why), neither root nor an authorized Shizuku")
            return
        }
        val text = try {
            MixerRateLookup.privilegedDumpsys(source, "media.audio_policy")
        } catch (error: Exception) {
            Log.w(TAG, "a2dp outputs: dump failed ($why): $error")
            null
        }
        if (text == null) {
            Log.i(TAG, "a2dp outputs: unknown ($why), the dump gave nothing")
            return
        }
        val found = BluetoothPrePlayRules.a2dpOutputRates(text)
        profiles = found.takeIf { it.isNotEmpty() }
        Log.i(TAG, "a2dp outputs via ${source.wire} ($why): " + if (found.isEmpty()) "none listed" else found.entries.joinToString { "${it.key}=${it.value.joinToString("/")}" })
    }

    private companion object {
        const val TAG = "MoeMediaIndex"
    }
}
