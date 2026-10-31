package com.moemusicplayer.mediaindex

/**
 * Constants of the Bluetooth sample-rate follow (ADR 0051). Every value that decides how often and whether the
 * privileged call runs lives here, so the owner can change it in one place.
 */
internal object BluetoothRateConfig {
    /** Kill switch in code: false makes the feature do nothing whatever the setting says. */
    const val ENABLED = true

    /** Two switches start at least this far apart; requests in between are coalesced into the newest one. */
    const val MIN_INTERVAL_MS = 1_000L

    /**
     * At most this many switches for one track load (ADR 0051): one for the first flinger value, one more when Media3
     * then opens a new AudioTrack for the same song. A third value in the same load is our own switch echoing back.
     */
    const val MAX_SWITCHES_PER_LOAD = 2

    /** After a switch, wait this long for the Bluetooth stack's codec broadcast that shows the new rate. */
    const val WAIT_CHANGE_MS = 3_000L

    /** One privileged helper process is given this long. */
    const val COMMAND_TIMEOUT_MS = 8_000L

    /** This many failed calls in a row stop the feature for the rest of the process. */
    const val FAILURES_TO_TRIP = 3

    /** An audio-server symptom this soon after a switch stops the feature for the rest of the process. */
    const val BREAKER_WINDOW_MS = 8_000L
}

/** The codec of an A2DP device as the Bluetooth stack announced it, in plain values. */
internal data class BluetoothCodecState(
    val codecType: Int,
    /** `BluetoothCodecConfig.SAMPLE_RATE_*` of the rate in use (one bit). */
    val rateFlag: Int,
    /** The union of `SAMPLE_RATE_*` the codec offers (`codecsSelectableCapabilities` entries of the same codec). */
    val selectableMask: Int,
)

/** Pure rules of the Bluetooth sample-rate follow (ADR 0051): which rate, whether to switch, and the helper protocol. */
internal object BluetoothRateRules {
    // BluetoothCodecConfig.SAMPLE_RATE_* (one bit per rate).
    const val RATE_44100 = 1
    const val RATE_48000 = 2
    const val RATE_88200 = 4
    const val RATE_96000 = 8
    const val RATE_176400 = 16
    const val RATE_192000 = 32

    private val RATES = listOf(
        RATE_44100 to 44_100,
        RATE_48000 to 48_000,
        RATE_88200 to 88_200,
        RATE_96000 to 96_000,
        RATE_176400 to 176_400,
        RATE_192000 to 192_000,
    )

    fun flagOfHz(hz: Int): Int? = RATES.firstOrNull { it.second == hz }?.first

    fun hzOfFlag(flag: Int): Int? = RATES.firstOrNull { it.first == flag }?.second

    /** The rates a mask offers, ascending, as (flag, Hz). */
    fun ratesIn(mask: Int): List<Pair<Int, Int>> = RATES.filter { mask and it.first != 0 }

    /** 44.1 kHz family (11025 × n) or 48 kHz family (8000 × n): converting inside a family is an integer-ratio step. */
    private fun family(hz: Int): Int? = when {
        hz <= 0 -> null
        hz % 11_025 == 0 -> 44_100
        hz % 8_000 == 0 -> 48_000
        else -> null
    }

    /**
     * The `SAMPLE_RATE_*` flag to switch the codec to for a system mixer rate of [systemHz]: the exact rate when the codec offers it,
     * else (a track above every offered rate) the highest offered rate, else the nearest offered rate of the track's
     * family (44.1 kHz or 48 kHz), else the nearest offered rate; a tie goes to the lower rate. Null when the codec offers none or the track rate is unknown.
     */
    fun pickRate(systemHz: Int, selectableMask: Int): Int? {
        if (systemHz <= 0) return null
        val offered = ratesIn(selectableMask)
        if (offered.isEmpty()) return null
        offered.firstOrNull { it.second == systemHz }?.let { return it.first }
        // Above everything the codec offers: its highest rate. The system mixer picks that same rate for such a track
        // (it resamples once); a lower family rate would resample twice and keep less bandwidth.
        offered.maxByOrNull { it.second }?.let { if (systemHz > it.second) return it.first }
        val wanted = family(systemHz)
        val pool = if (wanted == null) offered else offered.filter { family(it.second) == wanted }.ifEmpty { offered }
        return pool.minWith(compareBy({ kotlin.math.abs(it.second - systemHz) }, { it.second })).first
    }

    /** Why the feature does nothing for a track. */
    enum class SkipReason(val wire: String) {
        DISABLED("the setting or the code switch is off"),
        NO_SOURCE("neither root nor an authorized Shizuku"),
        BREAKER("the circuit breaker stopped the feature"),
        NOT_BLUETOOTH("the track does not go to an A2DP device"),
        USB_EXCLUSIVE("the USB exclusive output plays the track"),
        DSD("DSD track"),
        UNKNOWN_RATE("the system mixer rate (audio_flinger) is unknown"),
        SAME_TRACK("this track was already followed (a re-route after our own switch is not followed)"),
        UNCHANGED("the system mixer rate did not change"),
        NO_RATE("the codec offers no usable rate"),
        UNSUPPORTED("needs Android 13 or newer"),
    }

    sealed class Plan {
        data class Skip(val reason: SkipReason) : Plan()
        /** The codec already runs at the rate the track wants. */
        data class AlreadyOk(val rateFlag: Int) : Plan()
        /** Switch to [rateFlag] (the codec state is known). */
        data class Switch(val rateFlag: Int) : Plan()
        /** The codec state is not known here: the privileged helper reads it and decides with [pickRate] itself. */
        object Ask : Plan()
    }

    /** What the plan depends on, all read by the caller. */
    data class Input(
        val killSwitchCode: Boolean,
        val settingEnabled: Boolean,
        val androidSupported: Boolean,
        val source: MixerRateRules.Source,
        val breakerTripped: Boolean,
        /** The A2DP device's address the track goes to; null: not an A2DP route. */
        val address: String?,
        val usbExclusive: Boolean,
        val dsd: Boolean,
        val systemHz: Int?,
        val state: BluetoothCodecState?,
    )

    fun plan(input: Input): Plan = when {
        !input.killSwitchCode || !input.settingEnabled -> Plan.Skip(SkipReason.DISABLED)
        input.breakerTripped -> Plan.Skip(SkipReason.BREAKER)
        !input.androidSupported -> Plan.Skip(SkipReason.UNSUPPORTED)
        input.address == null -> Plan.Skip(SkipReason.NOT_BLUETOOTH)
        input.usbExclusive -> Plan.Skip(SkipReason.USB_EXCLUSIVE)
        input.dsd -> Plan.Skip(SkipReason.DSD)
        input.systemHz == null || input.systemHz <= 0 -> Plan.Skip(SkipReason.UNKNOWN_RATE)
        input.source == MixerRateRules.Source.PLATFORM -> Plan.Skip(SkipReason.NO_SOURCE)
        input.state == null -> Plan.Ask
        else -> {
            val target = pickRate(input.systemHz, input.state.selectableMask)
            when {
                target == null -> Plan.Skip(SkipReason.NO_RATE)
                target == input.state.rateFlag -> Plan.AlreadyOk(target)
                else -> Plan.Switch(target)
            }
        }
    }

    /** Whether a saved original should be put back now: only when the codec still runs at the rate we set. */
    fun shouldRestore(saved: SavedRate, current: BluetoothCodecState?): Boolean =
        saved.original != saved.applied && (current == null || current.rateFlag == saved.applied)

    /** What a switch left behind for an address: the rate before our first switch and the rate we set last. */
    data class SavedRate(val original: Int, val applied: Int)

    /** The codec and priority a sample-rate request is sent with. */
    data class RateRequestConfig(val codecType: Int, val codecPriority: Int, val rateFlag: Int)

    /**
     * The config of a rate-only request (a follow or a restore): the CURRENT codec with the highest priority. The stack
     * treats priority 0 as "no user preference" and re-selects its favourite codec, so the codec would jump and the
     * rate be lost; the highest priority keeps the codec (ADR 0051). [currentPriority] is deliberately not used.
     */
    @Suppress("UNUSED_PARAMETER")
    fun rateRequest(currentCodecType: Int, currentPriority: Int, rateFlag: Int): RateRequestConfig =
        RateRequestConfig(currentCodecType, BluetoothCodecChoiceConfig.PRIORITY_HIGHEST, rateFlag)

    // ---- identity and diagnostics of the helper -------------------------------------------------------------------

    /**
     * The package name the Bluetooth service's package-vs-uid check accepts for the helper's uid: root is `root`, the
     * system uid is `android`, everything else (the shell, 2000) is `com.android.shell`.
     */
    fun packageForUid(uid: Int): String = when (uid) {
        0 -> "root"
        1000 -> "android"
        else -> "com.android.shell"
    }

    /** A failure text that names the step of the helper that failed, so the log shows where it stopped. */
    fun stepError(step: String, detail: String): String = "$step: $detail"

    /** A name for a `BluetoothCodecConfig.CODEC_TYPE_*` value (SBC 0, AAC 1, aptX 2, aptX HD 3, LDAC 4, Opus 6). */
    fun codecName(codecType: Int): String = when (codecType) {
        0 -> "SBC"
        1 -> "AAC"
        2 -> "aptX"
        3 -> "aptX HD"
        4 -> "LDAC"
        5 -> "aptX Adaptive"
        6 -> "Opus"
        else -> "codec $codecType"
    }

    /** The human-readable line the helper prints before the `RESULT STATE` line of the `state` command. */
    fun describeState(codecType: Int, rateFlag: Int, selectableMask: Int, specifics: List<Long> = emptyList()): String {
        val current = hzOfFlag(rateFlag)?.toString() ?: "flag $rateFlag"
        val offered = ratesIn(selectableMask).joinToString(",") { it.second.toString() }.ifEmpty { "none" }
        val extra = if (specifics.isEmpty()) "" else " codecSpecific=${specifics.joinToString(",")}"
        return "INFO codec=${codecName(codecType)}($codecType) sampleRate=$current selectable=$offered$extra"
    }

    // ---- the helper process (app_process, shell or root) ---------------------------------------------------------

    private val ADDRESS = Regex("^[0-9A-Fa-f]{2}(:[0-9A-Fa-f]{2}){5}$")

    fun validAddress(address: String): Boolean = ADDRESS.matches(address)

    /** The commands of [BluetoothRateHelper]. */
    sealed class HelperRequest {
        /** Read the codec, pick the rate for the system mixer rate [systemHz] and switch when it differs. */
        data class Follow(val address: String, val systemHz: Int) : HelperRequest()
        /** Switch to [rateFlag] (a restore). */
        data class Set(val address: String, val rateFlag: Int) : HelperRequest()
        data class State(val address: String) : HelperRequest()
        /** List the codecs the headset offers and the one in use (the codec priority list, ADR 0052). */
        data class Codecs(val address: String) : HelperRequest()
        /** Switch to the codec [key] (`t<type>` or `x<id>`), keeping the sample rate as near as the codec allows. */
        data class SetCodec(val address: String, val key: String) : HelperRequest()
    }

    fun parseRequest(args: List<String>): HelperRequest? {
        if (args.size != 3) return null
        val address = args[1].uppercase()
        if (!validAddress(address)) return null
        if (args[0] == "codec") {
            return if (BluetoothCodecChoiceRules.validKey(args[2])) HelperRequest.SetCodec(address, args[2]) else null
        }
        val number = args[2].toIntOrNull() ?: return null
        return when (args[0]) {
            "codecs" -> if (number == 0) HelperRequest.Codecs(address) else null
            "follow" -> if (number in 1..1_000_000) HelperRequest.Follow(address, number) else null
            "set" -> if (hzOfFlag(number) != null) HelperRequest.Set(address, number) else null
            "state" -> if (number == 0) HelperRequest.State(address) else null
            else -> null
        }
    }

    fun requestArgs(request: HelperRequest): List<String> = when (request) {
        is HelperRequest.Follow -> listOf("follow", request.address, request.systemHz.toString())
        is HelperRequest.Set -> listOf("set", request.address, request.rateFlag.toString())
        is HelperRequest.State -> listOf("state", request.address, "0")
        is HelperRequest.Codecs -> listOf("codecs", request.address, "0")
        is HelperRequest.SetCodec -> listOf("codec", request.address, request.key)
    }

    /** The helper's one result line. */
    sealed class HelperResult {
        data class Switched(val codecType: Int, val from: Int, val to: Int, val changed: Boolean) : HelperResult()
        /** [specifics] are the codec's `codecSpecific1..4` (empty when the helper did not report them). */
        data class State(
            val codecType: Int,
            val rateFlag: Int,
            val selectableMask: Int,
            val specifics: List<Long> = emptyList(),
        ) : HelperResult()
        /** The key of the codec in use, the codecs this phone can encode and the ones the headset can be switched to. */
        data class Codecs(val activeKey: String?, val local: List<CodecOffer>, val selectable: List<CodecOffer>) : HelperResult()
        /** A codec switch: [changed] is false when the codec was already in use. */
        data class CodecSwitched(val fromKey: String?, val toKey: String, val changed: Boolean) : HelperResult()
        data class Failed(val reason: String) : HelperResult()
        object TimedOut : HelperResult()
    }

    fun formatResult(result: HelperResult): String = when (result) {
        is HelperResult.Switched -> "RESULT OK ${result.codecType} ${result.from} ${result.to} ${if (result.changed) 1 else 0}"
        is HelperResult.State ->
            "RESULT STATE ${result.codecType} ${result.rateFlag} ${result.selectableMask}" +
                result.specifics.joinToString("") { " $it" }
        is HelperResult.Codecs ->
            "RESULT CODECS ${result.activeKey ?: "-"} ${BluetoothCodecChoiceRules.formatOffers(result.local)} " +
                BluetoothCodecChoiceRules.formatOffers(result.selectable)
        is HelperResult.CodecSwitched ->
            "RESULT CODEC ${result.fromKey ?: "-"} ${result.toKey} ${if (result.changed) 1 else 0}"
        is HelperResult.Failed -> "RESULT ERR ${result.reason.replace('\n', ' ').take(300)}"
        HelperResult.TimedOut -> "RESULT ERR timeout"
    }

    /** The last `RESULT` line of the helper's output, or a failure when there is none. */
    fun parseResult(output: String): HelperResult {
        val line = output.lineSequence().map { it.trim() }.lastOrNull { it.startsWith("RESULT ") }
            ?: return HelperResult.Failed("no result: ${output.trim().take(200)}")
        val parts = line.split(' ')
        fun number(index: Int): Int? = parts.getOrNull(index)?.toIntOrNull()
        return when (parts.getOrNull(1)) {
            "OK" -> {
                val values = (2..5).map(::number)
                if (values.any { it == null }) HelperResult.Failed("unreadable result: $line")
                else HelperResult.Switched(values[0]!!, values[1]!!, values[2]!!, values[3]!! != 0)
            }
            "STATE" -> {
                val values = (2..4).map(::number)
                // Older helpers print three numbers; newer ones add codecSpecific1..4 (all four or none).
                val specifics = parts.drop(5).map { it.toLongOrNull() }
                if (values.any { it == null } || specifics.any { it == null } || (specifics.size != 0 && specifics.size != 4)) {
                    HelperResult.Failed("unreadable result: $line")
                } else {
                    HelperResult.State(values[0]!!, values[1]!!, values[2]!!, specifics.map { it!! })
                }
            }
            "CODECS" -> {
                val active = parts.getOrNull(2)?.takeIf { it != "-" && BluetoothCodecChoiceRules.validKey(it) }
                val local = BluetoothCodecChoiceRules.parseOffers(parts.getOrNull(3))
                val selectable = BluetoothCodecChoiceRules.parseOffers(parts.getOrNull(4))
                if (parts.size != 5 || local == null || selectable == null) HelperResult.Failed("unreadable result: $line")
                else HelperResult.Codecs(active, local, selectable)
            }
            "CODEC" -> {
                val from = parts.getOrNull(2)?.takeIf { it != "-" }
                val to = parts.getOrNull(3)
                val changed = parts.getOrNull(4)
                if (to == null || !BluetoothCodecChoiceRules.validKey(to) || (changed != "0" && changed != "1")) {
                    HelperResult.Failed("unreadable result: $line")
                } else {
                    HelperResult.CodecSwitched(from, to, changed == "1")
                }
            }
            "ERR" -> HelperResult.Failed(line.removePrefix("RESULT ERR").trim().ifEmpty { "unknown" })
            else -> HelperResult.Failed("unreadable result: $line")
        }
    }

    /**
     * The shell command that runs [BluetoothRateHelper] from the installed APK. Every argument is validated by
     * [parseRequest] first (an address and numbers only), and the APK path is single-quoted.
     */
    fun shellCommand(apkPath: String, request: HelperRequest): String? {
        if (apkPath.isEmpty() || apkPath.contains('\'') || apkPath.contains('\n')) return null
        val args = requestArgs(request)
        if (parseRequest(args) != request) return null
        return "CLASSPATH='$apkPath' app_process /system/bin ${HELPER_CLASS} ${args.joinToString(" ")}"
    }

    const val HELPER_CLASS = "com.moemusicplayer.mediaindex.BluetoothRateHelper"
}

/** Failures that come from the way the privileged process is run, not from the device (never counted by a breaker). */
internal object PrivilegedRunnerErrors {
    /** The text of a Shizuku remote process asked for its exit value while it still runs, or the JDK's own exception. */
    fun isRunnerBug(text: String?): Boolean =
        text != null && (text.contains("hasn't exited") || text.contains("IllegalThreadStateException"))

    fun isRunnerBug(result: BluetoothRateRules.HelperResult): Boolean =
        result is BluetoothRateRules.HelperResult.Failed && isRunnerBug(result.reason)
}

/**
 * The circuit breaker of the Bluetooth rate follow (ADR 0051): [failuresToTrip] failed calls in a row, or an audio
 * symptom within [windowMs] after a switch, stop the feature for the rest of the process. Pure.
 */
internal class BluetoothRateBreaker(private val windowMs: Long, private val failuresToTrip: Int) {
    var tripped = false
        private set
    var reason: String? = null
        private set
    private var failures = 0
    private var lastSwitchEndMs: Long? = null
    private var switchRunning = false

    fun switchStarted() {
        switchRunning = true
    }

    /** A call that ended for a reason that says nothing about the device (a bug of the runner): counted as nothing. */
    fun switchIgnored() {
        switchRunning = false
    }

    fun switchEnded(nowMs: Long, ok: Boolean) {
        switchRunning = false
        lastSwitchEndMs = nowMs
        if (ok) {
            failures = 0
        } else if (++failures >= failuresToTrip) {
            trip("$failures failed calls in a row")
        }
    }

    /** A sink error, a player error: true when it tripped the breaker. */
    fun symptom(nowMs: Long, what: String): Boolean {
        if (tripped) return false
        val last = lastSwitchEndMs
        val soon = switchRunning || (last != null && nowMs - last in 0..windowMs)
        if (!soon) return false
        trip("$what within ${windowMs} ms of a switch")
        return true
    }

    private fun trip(why: String) {
        if (tripped) return
        tripped = true
        reason = why
    }
}

/** Where the saved rates live (SharedPreferences on the device). */
internal interface BluetoothRateStore {
    fun all(): Map<String, BluetoothRateRules.SavedRate>
    fun put(address: String, saved: BluetoothRateRules.SavedRate)
    fun remove(address: String)
}

/** One privileged way of running the helper (root or Shizuku). */
internal interface BluetoothRateBackend {
    /** Blocking; runs off every app thread that matters. */
    fun run(request: BluetoothRateRules.HelperRequest, timeoutMs: Long): BluetoothRateRules.HelperResult
}

/** Runs the controller's tasks later, on its own thread. */
internal interface BluetoothRateScheduler {
    fun schedule(delayMs: Long, task: () -> Unit)
}

/** What the controller needs from the device; a fake in the unit tests. */
internal interface BluetoothRateEnvironment {
    fun nowMs(): Long
    fun settingEnabled(): Boolean
    fun androidSupported(): Boolean
    fun source(): MixerRateRules.Source
    fun backend(source: MixerRateRules.Source): BluetoothRateBackend?
    fun codecState(address: String): BluetoothCodecState?
    /** Blocks up to [timeoutMs] until the stack announced [rateFlag] for the address; false when it did not (or cannot be heard). */
    fun awaitRate(address: String, rateFlag: Int, timeoutMs: Long): Boolean
    fun log(message: String)
    /** A switch request is about to reach the Bluetooth stack (the pause guard's window opens, ADR 0051). */
    fun switchSent() {}
    /** That switch was confirmed, given up on or failed. */
    fun switchSettled() {}
}

/** What the playback service knows when the flinger dump gave the mixer rate of the playing track (ADR 0051). */
internal data class BluetoothRateRequest(
    /** The A2DP device's address the track goes to, null when it goes elsewhere. */
    val address: String?,
    val usbExclusive: Boolean,
    val dsd: Boolean,
    /** The rate of the AudioFlinger mixer thread the track plays on (`dumpsys media.audio_flinger` only). */
    val systemHz: Int?,
    /** The track's AudioFlinger port id (see [BluetoothRateController.process]); null: unknown. */
    val portId: Int? = null,
    /** Which track load this value belongs to (a counter of the service's loads); null: unknown. */
    val loadId: Long? = null,
)

/**
 * The Bluetooth sample-rate follow (ADR 0051). When the flinger dump gives the playing track's mixer rate, the service passes a [BluetoothRateRequest]; on the
 * controller's own thread this asks the privileged helper to set the A2DP codec's sample rate to the nearest rate the
 * codec offers, once per track, rate-limited and coalesced, and puts the original rate back when asked ([restoreAll]).
 * Nothing here runs on the main or playback thread, and nothing blocks the load: playback goes on whatever happens.
 */
internal class BluetoothRateController(
    private val env: BluetoothRateEnvironment,
    private val store: BluetoothRateStore,
    private val scheduler: BluetoothRateScheduler,
    private val breaker: BluetoothRateBreaker = sharedBreaker,
) {
    private val lock = Any()
    private var latest: BluetoothRateRequest? = null
    private var scheduled = false
    private var lastSwitchStartMs: Long? = null
    private val triedGone = HashSet<String>()
    /** The (load, port) a switch was last sent for: the same AudioTrack of the same load is not followed again. */
    private var followedKey: Pair<Long?, Int>? = null
    /** The load the switches are counted for, and how many were sent for it (at most [BluetoothRateConfig.MAX_SWITCHES_PER_LOAD]). */
    private var countedLoad: Long? = null
    private var switchesThisLoad = 0
    /** The last system mixer rate that was followed (or needed no switch); an unchanged value does nothing. */
    private var lastFollowedHz: Int? = null

    /** The follow was turned on again: the playing track may be followed once more. */
    fun forgetFollowedTrack() {
        synchronized(lock) {
            followedKey = null
            countedLoad = null
            switchesThisLoad = 0
            lastFollowedHz = null
        }
    }

    /** The anti back-and-forth rules (ADR 0051), before anything else; null: go on. */
    private fun guard(request: BluetoothRateRequest): BluetoothRateRules.SkipReason? = synchronized(lock) {
        when {
            request.systemHz != null && request.systemHz == lastFollowedHz -> BluetoothRateRules.SkipReason.UNCHANGED
            request.portId != null && followedKey == (request.loadId to request.portId) -> BluetoothRateRules.SkipReason.SAME_TRACK
            request.loadId != null && request.loadId == countedLoad &&
                switchesThisLoad >= BluetoothRateConfig.MAX_SWITCHES_PER_LOAD -> BluetoothRateRules.SkipReason.SAME_TRACK
            else -> null
        }
    }

    private fun noteSwitch(request: BluetoothRateRequest) = synchronized(lock) {
        request.portId?.let { followedKey = request.loadId to it }
        if (request.loadId != countedLoad) {
            countedLoad = request.loadId
            switchesThisLoad = 0
        }
        switchesThisLoad++
    }

    /**
     * Before a track starts (ADR 0051): switch to the PREDICTED system mixer rate in [request] on the controller's
     * thread (same spacing, guards, breaker and per-load count as a flinger value), then call [done] on that thread
     * whatever happened. The flinger value that follows checks the guess.
     */
    fun prePlay(request: BluetoothRateRequest, done: () -> Unit) {
        if (!BluetoothRateConfig.ENABLED || request.address == null) {
            done()
            return
        }
        val delay = synchronized(lock) { delayUntilAllowed() }
        scheduler.schedule(delay) {
            try {
                env.log("bluetooth rate: before the start, predicted mixer rate ${request.systemHz} Hz")
                process(request)
            } catch (error: Exception) {
                env.log("bluetooth rate: unexpected failure: $error")
            } finally {
                done()
            }
        }
    }

    /** A system mixer rate is known (main thread; only memory is touched). */
    fun request(request: BluetoothRateRequest) {
        if (!BluetoothRateConfig.ENABLED || request.address == null) return
        val delay = synchronized(lock) {
            latest = request
            if (scheduled) return
            scheduled = true
            delayUntilAllowed()
        }
        scheduler.schedule(delay) { run() }
    }

    private fun delayUntilAllowed(): Long {
        val last = lastSwitchStartMs ?: return 0L
        return maxOf(0L, last + BluetoothRateConfig.MIN_INTERVAL_MS - env.nowMs())
    }

    /** Scheduler thread. */
    private fun run() {
        val request = synchronized(lock) {
            val wait = delayUntilAllowed()
            if (wait > 0L) {
                // A switch started in between: keep the minimum spacing.
                scheduler.schedule(wait) { run() }
                return
            }
            scheduled = false
            latest.also { latest = null }
        } ?: return
        try {
            process(request)
        } catch (error: Exception) {
            env.log("bluetooth rate: unexpected failure: $error")
        }
    }

    /** One track: decide and, when a switch is due, carry it out. Returns the plan (for the tests). */
    fun process(request: BluetoothRateRequest): BluetoothRateRules.Plan {
        val address = request.address
        // Anti back-and-forth (ADR 0051): a switch can reopen the A2DP output and re-route the track, which gives a new
        // flinger value for the SAME AudioTrack of the same load; that value is not followed. An unchanged value does nothing.
        guard(request)?.let { reason ->
            env.log("bluetooth rate: skipped, ${reason.wire} (port ${request.portId}, load ${request.loadId})")
            return BluetoothRateRules.Plan.Skip(reason)
        }
        val source = env.source()
        val plan = BluetoothRateRules.plan(
            BluetoothRateRules.Input(
                killSwitchCode = BluetoothRateConfig.ENABLED,
                settingEnabled = env.settingEnabled(),
                androidSupported = env.androidSupported(),
                source = source,
                breakerTripped = breaker.tripped,
                address = address,
                usbExclusive = request.usbExclusive,
                dsd = request.dsd,
                systemHz = request.systemHz,
                state = address?.let(env::codecState),
            ),
        )
        if (address == null || request.systemHz == null) return plan
        when (plan) {
            is BluetoothRateRules.Plan.Skip -> env.log("bluetooth rate: skipped, ${plan.reason.wire}")
            is BluetoothRateRules.Plan.AlreadyOk -> {
                synchronized(lock) { lastFollowedHz = request.systemHz }
                env.log("bluetooth rate: already at ${BluetoothRateRules.hzOfFlag(plan.rateFlag)} Hz")
            }
            is BluetoothRateRules.Plan.Switch -> {
                noteSwitch(request)
                if (switchTo(source, BluetoothRateRules.HelperRequest.Set(address, plan.rateFlag), address)) {
                    synchronized(lock) { lastFollowedHz = request.systemHz }
                }
            }
            BluetoothRateRules.Plan.Ask -> {
                noteSwitch(request)
                if (switchTo(source, BluetoothRateRules.HelperRequest.Follow(address, request.systemHz), address)) {
                    synchronized(lock) { lastFollowedHz = request.systemHz }
                }
            }
        }
        return plan
    }

    private fun switchTo(
        source: MixerRateRules.Source,
        helper: BluetoothRateRules.HelperRequest,
        address: String,
    ): Boolean {
        val backend = env.backend(source) ?: return false
        synchronized(lock) { lastSwitchStartMs = env.nowMs() }
        env.switchSent()
        val result = try {
            call(backend, helper)
        } catch (error: Exception) {
            env.switchSettled()
            throw error
        }
        if (result !is BluetoothRateRules.HelperResult.Switched || !result.changed) env.switchSettled()
        when (result) {
            is BluetoothRateRules.HelperResult.Switched -> {
                if (!result.changed) {
                    env.log("bluetooth rate: already at ${BluetoothRateRules.hzOfFlag(result.to)} Hz")
                    return true
                }
                val previous = store.all()[address]
                store.put(address, BluetoothRateRules.SavedRate(previous?.original ?: result.from, result.to))
                val heard = env.awaitRate(address, result.to, BluetoothRateConfig.WAIT_CHANGE_MS)
                env.switchSettled()
                env.log(
                    "bluetooth rate: ${BluetoothRateRules.hzOfFlag(result.from)} -> ${BluetoothRateRules.hzOfFlag(result.to)} Hz, " +
                        if (heard) "confirmed by the codec broadcast" else "not confirmed within ${BluetoothRateConfig.WAIT_CHANGE_MS} ms",
                )
                return true
            }
            is BluetoothRateRules.HelperResult.Failed -> env.log("bluetooth rate: failed, ${result.reason}")
            BluetoothRateRules.HelperResult.TimedOut -> env.log("bluetooth rate: the helper timed out")
            else -> env.log("bluetooth rate: unexpected answer")
        }
        return false
    }

    /** Runs the helper once with the breaker around it. */
    private fun call(
        backend: BluetoothRateBackend,
        helper: BluetoothRateRules.HelperRequest,
    ): BluetoothRateRules.HelperResult {
        synchronized(breaker) { breaker.switchStarted() }
        val result = try {
            backend.run(helper, BluetoothRateConfig.COMMAND_TIMEOUT_MS)
        } catch (error: Exception) {
            BluetoothRateRules.HelperResult.Failed(error.toString())
        }
        val ok = result is BluetoothRateRules.HelperResult.Switched || result is BluetoothRateRules.HelperResult.State
        synchronized(breaker) {
            if (PrivilegedRunnerErrors.isRunnerBug(result)) breaker.switchIgnored() else breaker.switchEnded(env.nowMs(), ok)
        }
        if (breaker.tripped) env.log("bluetooth rate: disabled for this process, ${breaker.reason}")
        return result
    }

    /** An audio-server symptom (a sink or player error, any thread). */
    fun symptom(what: String) {
        val tripped = synchronized(breaker) { breaker.symptom(env.nowMs(), what) }
        if (tripped) env.log("bluetooth rate: disabled for this process, ${breaker.reason}")
    }

    /**
     * Put the original rate back on the controller's thread (the follow was turned off, the service ends). Only an
     * address whose codec still runs at the rate we set is touched; one that fails stays saved for the next time.
     */
    fun restoreAll(why: String, only: Set<String>? = null) {
        scheduler.schedule(0L) { restoreNow(why, only) }
    }

    /** Scheduler thread (public for the unit tests). [only]: the addresses to look at, null for every saved one. */
    fun restoreNow(why: String, only: Set<String>?) {
        val saved = store.all()
        if (saved.isEmpty() || breaker.tripped) return
        val source = env.source()
        val backend = env.backend(source) ?: return
        for ((address, rates) in saved) {
            if (only != null && address !in only) continue
            val state = env.codecState(address)
            if (!BluetoothRateRules.shouldRestore(rates, state)) {
                env.log("bluetooth rate: $why, $address is no longer at the rate we set, nothing to restore")
                store.remove(address)
                continue
            }
            env.switchSent()
            val result = try {
                call(backend, BluetoothRateRules.HelperRequest.Set(address, rates.original))
            } finally {
                env.switchSettled()
            }
            if (result is BluetoothRateRules.HelperResult.Switched) {
                store.remove(address)
                if (result.changed) {
                    env.switchSent()
                    env.awaitRate(address, rates.original, BluetoothRateConfig.WAIT_CHANGE_MS)
                    env.switchSettled()
                }
                env.log("bluetooth rate: $why, $address back to ${BluetoothRateRules.hzOfFlag(rates.original)} Hz")
            } else {
                env.log("bluetooth rate: $why, could not restore $address")
            }
        }
    }

    /**
     * The attached A2DP devices changed (main thread; only memory is read): a device with a saved rate that is gone
     * gets one restore attempt (usually too late, the stack forgets it), and when the follow is off a device that is
     * back gets its original rate.
     */
    fun devicesChanged(attached: Set<String>) {
        val saved = store.all()
        if (saved.isEmpty()) {
            synchronized(lock) { triedGone.clear() }
            return
        }
        val settingOn = env.settingEnabled()
        val gone = HashSet<String>()
        synchronized(lock) {
            triedGone.retainAll(saved.keys - attached)
            for (address in saved.keys) {
                if (address !in attached && triedGone.add(address)) gone.add(address)
            }
        }
        if (gone.isNotEmpty()) restoreAll("device disconnected", gone)
        val back = saved.keys.filterTo(HashSet()) { it in attached }
        if (!settingOn && back.isNotEmpty()) restoreAll("follow is off", back)
    }

    companion object {
        /** Process-wide: a tripped breaker outlives a restarted playback service. */
        val sharedBreaker = BluetoothRateBreaker(BluetoothRateConfig.BREAKER_WINDOW_MS, BluetoothRateConfig.FAILURES_TO_TRIP)

        /** For the settings page: whether the breaker stopped the feature. */
        val breakerTripped: Boolean get() = sharedBreaker.tripped
    }
}
