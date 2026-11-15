package com.moemusicplayer.mediaindex

import android.content.Context
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.Process
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import java.nio.ByteBuffer

/** The USB exclusive output's native side (ADR 0047), exported from `moemusicplayer_lib` (`src-tauri/src/android_usb_output.rs`). */
internal object UsbExclusiveNative {
    /** Install a claim of the device behind [fd]; false while one is alive. Its loop runs in [nativeLoop]. */
    @JvmStatic external fun nativeStart(fd: Int, rawDescriptors: ByteArray): Boolean
    /** Blocks until the claim ended (the device handed back); the last status as JSON. */
    @JvmStatic external fun nativeLoop(): String?
    @JvmStatic external fun nativeAlive(): Boolean
    /**
     * A ring of [capacityFrames] frames of [encoding] (`ENCODING_PCM_*`); 0 when the encoding is not PCM. A [dsdRate] above
     * 0 makes it the ring of native DSD at that many frames per second (ADR 0049): 16-bit, 4 channels, and the start of
     * what is written is replaced by idle fill.
     */
    @JvmStatic external fun nativeCreateRing(capacityFrames: Int, encoding: Int, channels: Int, dsdRate: Int): Long
    @JvmStatic external fun nativeDestroyRing(ring: Long)
    /** Copy what fits of the direct [buffer] from [offset], [length] bytes; the bytes taken (never blocks). */
    @JvmStatic external fun nativeWrite(ring: Long, buffer: ByteBuffer, offset: Int, length: Int): Int
    /** Frames that came back from the bus: the output's position. */
    @JvmStatic external fun nativePlayedFrames(ring: Long): Long
    @JvmStatic external fun nativeRingEnd(ring: Long)
    @JvmStatic external fun nativeRingFailed(ring: Long): Boolean
    @JvmStatic external fun nativeRingUnderruns(ring: Long): Long
    /**
     * `{ ok, rate, channels, alt, subslotBytes, bits }` or `{ ok: false, reason, permanent }`: `permanent` when the
     * descriptors refuse the format (Rust classifies it; Kotlin never matches the reason's text).
     */
    @JvmStatic external fun nativeAttach(ring: Long, rate: Int, sourceBits: Int, dsd: Boolean, nativeDsd: Boolean, sourceRate: Int): String?
    /** Null when it worked, else the reason. The same for the next three. */
    @JvmStatic external fun nativePlay(ring: Long): String?
    @JvmStatic external fun nativePause(ring: Long): String?
    @JvmStatic external fun nativeDetach(ring: Long): String?
    @JvmStatic external fun nativeRelease(reason: String): String?
    @JvmStatic external fun nativeIdle(reason: String): String?
    @JvmStatic external fun nativeSetGain(gain: Float)
    @JvmStatic external fun nativeStatus(): String?
    /** Null when the device of [rawDescriptors] can take the format, else why not. */
    @JvmStatic external fun nativeSupports(rawDescriptors: ByteArray, rate: Int, channels: Int, sourceBits: Int, dsd: Boolean): String?
    /** Null when the device of [rawDescriptors] has the RAW_DATA alt for native DSD at [rate] frames per second, else why not. */
    @JvmStatic external fun nativeSupportsDsd(rawDescriptors: ByteArray, rate: Int): String?
    /**
     * The rate the device plays a track of [rate] Hz at (ADR 0065): the first of the shared rate order its descriptors
     * and the clock ranges read in this process take; 0 when none.
     */
    @JvmStatic external fun nativeChooseRate(rawDescriptors: ByteArray, rate: Int, channels: Int, sourceBits: Int, dsd: Boolean): Int
}

/**
 * The USB device the exclusive output drives (ADR 0047): the output mode, which USB device the mode plays on, its
 * `UsbDeviceConnection` while a claim runs, and the claim's thread. The thread (`moe-usb-audio`, URGENT_AUDIO) runs
 * the Rust device loop and closes the connection only after Rust has given the device back to the kernel driver.
 * While a claim runs, [held] is the output device as Android listed it before it disappeared (for the router).
 */
internal object UsbExclusiveEngine {
    private const val TAG = "MoeMediaIndex"
    private const val JOIN_MS = 2_500L

    /** The output mode `androidUsbExclusive` (true: 獨佔), as the service last read it. */
    @Volatile var enabled = false
        private set

    /** The chosen output device while the app holds it; read by the router. */
    @Volatile var held: OutputDeviceFacts? = null
        private set

    /** Called (any thread) when [held] changes. */
    @Volatile var onHeldChanged: (() -> Unit)? = null

    /**
     * Why the current track does not play on the USB output; cleared at every load, by a change of the setting or of
     * the target device, and (a transient one) by a retry of the shared rule ([setFallback], [beginRetry]).
     */
    @Volatile var trackFallback: UsbExclusiveRules.TrackFallback? = null
        private set

    /** The one shared retry rule for this engine's transient fallbacks (`OutputRetryRules`, mirror of `player-output-rules`). */
    private val retry = OutputRetryRules.RetryTracker()
    private val retryLock = Any()

    /**
     * A retry cleared the fallback and retired the shared output; its outcome is not known yet. Success: the USB
     * output's position advances ([retrySucceeded]); failure: a fallback is recorded again ([setFallback]), also one at
     * play (the claim, the clock) after the attach worked, so a device that keeps failing reaches the rule's limit.
     */
    private var retryInFlight = false

    /** Record why the track plays shared (any thread). A retry on its way failed with it. */
    fun setFallback(fallback: UsbExclusiveRules.TrackFallback) = synchronized(retryLock) {
        trackFallback = fallback
        if (retryInFlight) {
            retryInFlight = false
            retry.onAttempt(false, SystemClock.elapsedRealtime())
        }
    }

    /**
     * The fallback no longer holds (the setting or the target device changed, a new load): the track gets a fresh
     * chance. A user [trigger] also restarts the rule's count of automatic failures; null: not a trigger of the rule
     * (a change of the target device, which the rule treats as a new chance itself).
     */
    fun clearFallback(trigger: OutputRetryRules.Trigger?) = synchronized(retryLock) {
        trackFallback = null
        retryInFlight = false
        if (trigger != null && trigger.isUser) {
            val now = SystemClock.elapsedRealtime()
            retry.onTrigger(trigger, now, OutputRetryRules.FailureClass.NONE, null, false)
            retry.onAttempt(true, now)
        }
    }

    /** A trigger of the shared rule (main thread); [targetPresent]: the USB device of the route is attached. */
    fun retryTrigger(trigger: OutputRetryRules.Trigger, nowMs: Long, targetPresent: Boolean) = synchronized(retryLock) {
        retry.onTrigger(trigger, nowMs, UsbExclusiveRules.failureClass(trackFallback), targetPresent, false)
    }

    /** Whether the rule says to retry now (any thread, memory only: the command poll asks every round). */
    fun retryDue(nowMs: Long): Boolean = synchronized(retryLock) {
        !retryInFlight && trackFallback != null && retry.poll(nowMs) == OutputRetryRules.Action.RETRY_NOW
    }

    /**
     * The rule said retry and the cheap checks passed (main thread): the fallback is cleared. With an output open the
     * caller retires it now and the outcome comes later; without one there is nothing to cut and the next output decides.
     */
    fun beginRetry(nowMs: Long, hasOutput: Boolean) = synchronized(retryLock) {
        trackFallback = null
        if (hasOutput) retryInFlight = true else retry.onAttempt(true, nowMs)
    }

    /** The rule said retry but a cheap check failed (main thread): the shared track goes on, the attempt counts. */
    fun retryRefused(fallback: UsbExclusiveRules.TrackFallback, nowMs: Long) = synchronized(retryLock) {
        trackFallback = fallback
        retry.onAttempt(false, nowMs)
    }

    /** The rule said retry but the route is not exclusive any more: the fallback is moot and is dropped. */
    fun retryNotNeeded(nowMs: Long) = synchronized(retryLock) {
        trackFallback = null
        retry.onAttempt(true, nowMs)
    }

    /** The USB output's position advanced: a retry on its way worked (playback thread). */
    fun retrySucceeded() = synchronized(retryLock) {
        if (!retryInFlight) return@synchronized
        retryInFlight = false
        retry.onAttempt(true, SystemClock.elapsedRealtime())
    }

    /** The source of the track being loaded (bits per sample, DSD), from the load command. */
    @Volatile var source = UsbExclusiveRules.Source(0, false)

    /**
     * Why the DSD track being loaded plays as PCM although native passthrough is on (the card shows it as
     * 「DSD 直通無法使用：…」), null when it plays natively, the setting is off or the track is not DSD (ADR 0049).
     * An output or setting change during the track sets it again as the output now is.
     */
    @Volatile var dsdReason: String? = null

    /** The output Media3 plays through now, when it is ours. */
    @Volatile var current: UsbAudioOutput? = null

    /** The USB device ([UsbExclusiveRules.UsbDeviceFacts.key], its `deviceName`) a claim runs on, null when none. */
    @Volatile var claimed: String? = null
        private set

    private val lock = Any()
    private var thread: Thread? = null
    private val rawCache = HashMap<String, ByteArray>()

    fun setEnabled(value: Boolean) {
        enabled = value
        if (!value) release("已切換為共享模式")
    }

    /** A new track is loaded: it gets its own chance on the USB output (the rule's `newTrack` trigger). */
    fun newTrack(next: UsbExclusiveRules.Source, dsdPcmReason: String? = null) {
        source = next
        clearFallback(OutputRetryRules.Trigger.NEW_TRACK)
        dsdReason = dsdPcmReason
    }

    /**
     * The native DSD output could not be used after the load chose it (the device went away, refused the rate, ...): the
     * track is reloaded through the DSD-to-PCM converter and gets its own chance on the USB output as PCM (ADR 0049).
     */
    fun dsdPassthroughFailed(reason: String) {
        source = source.copy(nativeDsd = false)
        clearFallback(OutputRetryRules.Trigger.NEW_TRACK)
        dsdReason = reason
    }

    /** The attached USB audio devices, in `UsbManager` order (by device name). */
    fun usbDevices(usb: UsbManager?): List<UsbExclusiveRules.UsbDeviceFacts> = try {
        usb?.let(UsbAudioReader::audioDevices)?.map { UsbExclusiveRules.UsbDeviceFacts(it.deviceName, safeName(it)) }
            ?: emptyList()
    } catch (_: RuntimeException) {
        emptyList()
    }

    /**
     * The USB device the exclusive mode plays [preference] on (ADR 0047): the first USB audio device for the system
     * default (null), the matching one for a USB device, none for anything else.
     */
    fun findDevice(usb: UsbManager, preference: OutputDevicePreference?): UsbDevice? {
        val devices = UsbAudioReader.audioDevices(usb)
        val facts = devices.map { UsbExclusiveRules.UsbDeviceFacts(it.deviceName, safeName(it)) }
        val picked = UsbExclusiveRules.pickExclusiveDevice(preference, facts) ?: return null
        return devices.firstOrNull { it.deviceName == picked.key }
    }

    /**
     * The page's view of the routing table for the saved choice [saved] (ADR 0047): which USB device the exclusive
     * mode plays on (`usbDevice`: its product name and whether the app may open it), whether none is attached
     * (`noUsbDevice`) and how many USB audio devices there are.
     */
    fun routeJson(context: Context, saved: OutputDevicePreference?): JSONObject {
        val usb = context.getSystemService(Context.USB_SERVICE) as? UsbManager
        val devices = usbDevices(usb)
        val route = UsbExclusiveRules.route(UsbExclusiveRules.Wish(true, saved), devices)
        return JSONObject().apply {
            put("usbDevices", devices.size)
            put("noUsbDevice", route is UsbExclusiveRules.Route.Shared && route.noUsbDevice)
            val target = (route as? UsbExclusiveRules.Route.Exclusive)?.device
            val device = target?.let { picked -> usb?.let(UsbAudioReader::audioDevices)?.firstOrNull { it.deviceName == picked.key } }
            put(
                "usbDevice",
                target?.let {
                    JSONObject().apply {
                        put("key", it.key)
                        put("productName", it.productName ?: JSONObject.NULL)
                        put("permitted", device != null && usb?.hasPermission(device) == true)
                    }
                } ?: JSONObject.NULL,
            )
        }
    }

    private fun safeName(device: UsbDevice): String? = try {
        device.productName
    } catch (_: SecurityException) {
        null
    }

    private fun cacheKey(device: UsbDevice) = "${device.deviceName}:${device.vendorId}:${device.productId}"

    /** The raw descriptors of [device] (read once per plug of the device; needs permission). */
    fun descriptorsOf(usb: UsbManager, device: UsbDevice): ByteArray? {
        synchronized(lock) { rawCache[cacheKey(device)]?.let { return it } }
        val connection = try {
            usb.openDevice(device)
        } catch (error: RuntimeException) {
            null
        } ?: return null
        return try {
            connection.rawDescriptors?.also { raw -> synchronized(lock) { rawCache[cacheKey(device)] = raw } }
        } catch (_: RuntimeException) {
            null
        } finally {
            connection.close()
        }
    }

    /**
     * Make sure a claim of [device] runs (open it and start the device thread); [facts] is the output device as
     * Android lists it now. False when it cannot be opened.
     */
    fun ensureRunning(usb: UsbManager, device: UsbDevice, facts: OutputDeviceFacts?): Boolean = synchronized(lock) {
        if (UsbExclusiveNative.nativeAlive()) return true
        // A claim that just ended may still be closing its connection.
        thread?.let { old ->
            old.join(JOIN_MS)
            if (old.isAlive) return false
        }
        val connection: UsbDeviceConnection = try {
            usb.openDevice(device)
        } catch (error: RuntimeException) {
            Log.w(TAG, "USB exclusive: openDevice failed: $error")
            null
        } ?: return false
        val raw = try {
            connection.rawDescriptors
        } catch (_: RuntimeException) {
            null
        }
        if (raw == null || !UsbExclusiveNative.nativeStart(connection.fileDescriptor, raw)) {
            connection.close()
            return false
        }
        rawCache[cacheKey(device)] = raw
        claimed = device.deviceName
        if (facts != null) held = facts
        onHeldChanged?.invoke()
        Log.i(TAG, "USB exclusive: claim of ${device.deviceName} (${device.vendorId}:${device.productId})")
        thread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            try {
                val status = UsbExclusiveNative.nativeLoop() ?: "null"
                UsbAudioReader.logInParts("USB exclusive:", status)
            } catch (error: Throwable) {
                Log.e(TAG, "USB exclusive: device loop failed", error)
            } finally {
                // Only now: Rust has released the interfaces and reattached the kernel driver.
                connection.close()
                claimed = null
                held = null
                onHeldChanged?.invoke()
                Log.i(TAG, "USB exclusive: connection closed")
            }
        }, "moe-usb-audio").apply { start() }
        true
    }

    /** Give the device back now (stop, shared mode, service gone). */
    fun release(reason: String) {
        if (!UsbExclusiveNative.nativeAlive()) return
        markHandOver()
        UsbExclusiveNative.nativeRelease(reason)?.let { Log.i(TAG, "USB exclusive: release: $it") }
    }

    /**
     * The player stopped wanting to play (a pause of the user, the end of the queue): a claim ends now and the device
     * goes back to Android; the next play claims it again. A pause while buffering never calls this (ADR 0047).
     */
    fun idle(reason: String) {
        if (!UsbExclusiveNative.nativeAlive()) return
        markHandOver()
        UsbExclusiveNative.nativeIdle(reason)?.let { Log.i(TAG, "USB exclusive: idle: $it") }
    }

    /** When we last claimed or handed back the device (elapsed realtime), for [noisyFromOwnHandOver]. */
    @Volatile private var handOverAtMs: Long? = null

    /** A claim or hand-back of ours is about to run. */
    fun markHandOver() {
        handOverAtMs = SystemClock.elapsedRealtime()
    }

    /** A BECOMING_NOISY now is Android reacting to our own claim or hand-back, not a device unplugged. */
    fun noisyFromOwnHandOver(): Boolean =
        UsbExclusiveRules.noisyFromOwnHandOver(SystemClock.elapsedRealtime(), handOverAtMs)

    /** The status the settings page reads (`android_audio_output_status` → `exclusive`). */
    fun statusJson(): JSONObject {
        val engine = try {
            UsbExclusiveNative.nativeStatus()?.let(::JSONObject)
        } catch (_: Throwable) {
            null
        }
        val output = current
        val state = engine?.optString("state")
        // The track's output is ours (also while the device went back to Android after a pause or before the first play: play claims it).
        val active = output != null && !output.failed
        return JSONObject().apply {
            put("enabled", enabled)
            put("active", active)
            put("state", state ?: JSONObject.NULL)
            val fallback = trackFallback
            put("fallbackReason", fallback?.reason ?: JSONObject.NULL)
            // `waiting` / `exhausted` / `permanent` (null without a fallback): what the shared retry rule does next.
            put("fallbackRetry", UsbExclusiveRules.retryState(fallback, synchronized(retryLock) { retry.autoFailuresInRow }) ?: JSONObject.NULL)
            // Native DSD (ADR 0049): the card says 「DSD 直通」; or why a DSD track plays as PCM although the setting is on.
            put("dsdNative", active && source.nativeDsd)
            put("dsdFallbackReason", dsdReason ?: JSONObject.NULL)
            put("engine", engine ?: JSONObject.NULL)
        }
    }
}
