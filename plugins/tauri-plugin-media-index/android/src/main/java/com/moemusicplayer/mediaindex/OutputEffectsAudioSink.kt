package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.ForwardingAudioSink
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * The Android output stage (user decision: every audio effect on Android is applied here, around Media3's
 * `DefaultAudioSink`, never in the app's processor chain or on the decoder side; ADR 0016, ADR 0056). Media3 1.11.1
 * with float output on skips the app's whole [FloatAwareAudioProcessorChain] for 24/32-bit and float PCM, so only the
 * sink's input sees every buffer a renderer plays, whatever its encoding and whatever the output behind it (the
 * AudioTrack, Bluetooth, the USB exclusive output).
 *
 * The effects run in a fixed order: first [DsdOutputGain] (it changes the samples), then the visual effect's
 * [VisualizerPcmTap] (it reads what the wrapped sink consumed, so it shows what is heard). For a buffer no effect changes
 * (every non-DSD track, native DSD, a DSD track at 0 dB) the wrapped sink gets the caller's buffer itself.
 */
@UnstableApi
class OutputEffectsAudioSink(
    sink: AudioSink,
    private val gain: DsdOutputGain = DsdOutputGain(),
    private val tap: VisualizerPcmTap = VisualizerPcmTap(),
    private val nativeDsd: () -> Boolean = { UsbExclusiveEngine.source.nativeDsd },
    /** The reported position's source ([PlaybackPositionRules]): the position to report is recorded; the answer is never changed. */
    private val positionRecord: SinkPositionRecord = SinkPositionRecord(),
    /** The AudioTrack timestamp beside Media3's output position ([TimestampedAudioOutput]); null: the sink's answer as it is. */
    private val positionReading: OutputPositionReading? = null,
) : ForwardingAudioSink(sink) {
    /** The last position recorded through a timestamped output and the output position it stands for (playback thread). */
    private var lastUs = SinkPositionRecord.UNKNOWN
    private var lastOutputUs = SinkPositionRecord.UNKNOWN
    private var lastOutputId = 0L

    init {
        positionReading?.onMoved = ::outputMoved
    }

    override fun configure(audioSinkConfig: AudioSink.AudioSinkConfig) {
        super.configure(audioSinkConfig)
        gain.configure(audioSinkConfig.format)
        tap.configure(audioSinkConfig.format, skip = nativeDsd())
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        val output = gain.output(buffer)
        val start = output.position()
        val handled = super.handleBuffer(output, presentationTimeUs, encodedAccessUnitCount)
        gain.consumed(buffer, output, handled)
        tap.consumed(output, start, output.position())
        return handled
    }

    /**
     * Returns the wrapped sink's answer unchanged and records the position to report: when the answer went through a
     * timestamped AudioTrack output at 1 × ([OutputPositionReading.calls] moved during the call), the answer moved by
     * (timestamp output position − Media3's output position), i.e. onto what the AudioTrack presents now, or the start
     * of the course while it is not sounding yet ([OutputTimestampTracker]); otherwise the answer itself (the USB
     * exclusive output, another speed). Media3 maps output time to media time linearly at 1 ×, so the difference of
     * the output positions is the difference of the media positions.
     */
    override fun getCurrentPositionUs(sourceEnded: Boolean): Long {
        val reading = positionReading
        val callsBefore = reading?.calls ?: 0L
        val positionUs = super.getCurrentPositionUs(sourceEnded)
        val now = System.nanoTime()
        if (positionUs == AudioSink.CURRENT_POSITION_NOT_SET) return positionUs
        if (reading != null && reading.calls != callsBefore && reading.effectiveUs >= 0L && reading.innerUs >= 0L &&
            atNormalSpeed()
        ) {
            val reportedUs = positionUs + (reading.effectiveUs - reading.innerUs)
            positionRecord.recordPosition(reportedUs, now, reading.sounding)
            lastUs = reportedUs
            lastOutputUs = reading.effectiveUs
            lastOutputId = reading.outputId
        } else {
            positionRecord.recordPosition(positionUs, now)
            lastUs = SinkPositionRecord.UNKNOWN
        }
        return positionUs
    }

    private fun atNormalSpeed(): Boolean {
        val parameters: PlaybackParameters? = playbackParameters
        return parameters == null || parameters.speed == 1f
    }

    /**
     * The output's position moved between two position calls (playback thread): the AudioTrack timestamp became valid
     * (a held position moves to where the track is now, without waiting for the renderer's next call) or the track was
     * paused (the position is where it was paused, not where the renderer last asked). Only the same output's last
     * record is moved, by the output's own difference.
     */
    private fun outputMoved(outputId: Long, nowNanos: Long, outputUs: Long) {
        val last = lastUs
        if (last == SinkPositionRecord.UNKNOWN || outputId != lastOutputId || !atNormalSpeed()) return
        val movedUs = last + (outputUs - lastOutputUs)
        if (positionRecord.replaceLast(last, movedUs, nowNanos)) {
            lastUs = movedUs
            lastOutputUs = outputUs
        }
    }

    override fun setOutputStreamOffsetUs(outputStreamOffsetUs: Long) {
        super.setOutputStreamOffsetUs(outputStreamOffsetUs)
        positionRecord.recordOffset(outputStreamOffsetUs)
    }

    override fun flush() {
        super.flush()
        gain.flush()
        tap.flush()
        lastUs = SinkPositionRecord.UNKNOWN
        positionRecord.invalidatePosition()
    }

    override fun reset() {
        super.reset()
        gain.flush()
        tap.flush()
        lastUs = SinkPositionRecord.UNKNOWN
        positionRecord.invalidateAll()
    }
}

/**
 * The DSD gain (`dsd.gainDb`, ADR 0016) at the output stage. The Rust converter serves DSD as float PCM at a fixed 0 dB
 * because Media3 prebuffers many seconds of it; this multiplies the gain in as the samples enter the sink, so a change
 * is heard within the output buffer. It eases toward a changed gain frame by frame with the curve Windows uses
 * ([DsdGainRules], mirror of `player_dsd::gain`), reading the setting from Rust once per new buffer, and jumps to it
 * where the output restarts ([configure], [flush]: a new track, a seek, a switch of the DSD form).
 *
 * Active only for a DSD track converted to PCM ([applies]: `UsbExclusiveEngine.source.dsd` and not `nativeDsd`, set
 * before Media3 configures the sink for the track) whose sink input is float PCM (the converter's output). Any other
 * track, and native DSD (raw slots), passes through untouched: [output] returns the caller's buffer.
 *
 * The scaled samples go to one preallocated direct buffer, grown only when a larger input arrives. Media3 hands the same
 * input again after a partial consumption, its position advanced only by what was consumed: the scaled buffer then still
 * holds exactly the not-yet-consumed bytes, so they are handed on as they are and never scaled twice, and [consumed]
 * moves the input's position by exactly what the wrapped sink consumed of the scaled buffer. At unity (0 dB, settled)
 * a new buffer is not copied at all.
 */
@UnstableApi
class DsdOutputGain(
    private val applies: () -> Boolean = { UsbExclusiveEngine.source.let { it.dsd && !it.nativeDsd } },
    private val targetDb: () -> Float = { DsdBridge.nativeDsdGainDb() },
) {
    /** True while the current track gets the gain. */
    var enabled = false
        private set

    private var channels = 0
    private var coefficient = 0f
    private var now = 1f
    private var cachedDb = Float.NaN
    private var cachedLinear = 1f

    private var scaled: ByteBuffer = ByteBuffer.allocateDirect(0).order(ByteOrder.nativeOrder())

    /** Where the input stood when [scaled] was filled from it: `scaled[k]` is `input[inputStart + k]`. */
    private var inputStart = 0
    private var state = State.IDLE

    private enum class State {
        /** No buffer in progress: the next call brings a new one. */
        IDLE,

        /** The wrapped sink holds the caller's buffer itself (unity gain): continue with it. */
        DIRECT,

        /** The wrapped sink holds [scaled]: continue with its remaining bytes. */
        SCALED,
    }

    fun configure(format: Format) {
        enabled = applies() && MimeTypes.AUDIO_RAW == format.sampleMimeType &&
            format.pcmEncoding == C.ENCODING_PCM_FLOAT && format.channelCount > 0 && format.sampleRate > 0
        if (enabled) {
            channels = format.channelCount
            coefficient = DsdGainRules.smoothingCoefficient(format.sampleRate)
        }
        flush()
    }

    fun flush() {
        state = State.IDLE
        scaled.clear().limit(0)
        if (enabled) now = target()
    }

    private fun target(): Float {
        val db = targetDb()
        if (db != cachedDb) {
            cachedDb = db
            cachedLinear = DsdGainRules.dbToLinear(db)
        }
        return cachedLinear
    }

    /** The buffer to hand the wrapped sink for [input]: [input] itself, or [scaled]. */
    fun output(input: ByteBuffer): ByteBuffer {
        if (!enabled) return input
        when (state) {
            State.DIRECT -> return input
            State.SCALED ->
                // The same input again, advanced by what was consumed: hand on the rest already scaled.
                if (input.position() == inputStart + scaled.position() && input.limit() == inputStart + scaled.limit()) {
                    return scaled
                }
            State.IDLE -> Unit
        }
        val target = target()
        if (now == target && target == 1f) {
            state = State.DIRECT
            return input
        }
        scale(input, target)
        state = State.SCALED
        return scaled
    }

    /** The wrapped sink took `output` from [output]; [handled]: it consumed the whole buffer. */
    fun consumed(input: ByteBuffer, output: ByteBuffer, handled: Boolean) {
        if (output !== input) input.position(if (handled) input.limit() else inputStart + output.position())
        if (handled || !output.hasRemaining()) state = State.IDLE
    }

    private fun scale(input: ByteBuffer, target: Float) {
        val start = input.position()
        val end = input.limit()
        val size = end - start
        if (scaled.capacity() < size) scaled = ByteBuffer.allocateDirect(size).order(ByteOrder.nativeOrder())
        scaled.clear().limit(size)
        inputStart = start
        // Media3's float PCM is in native order whatever the buffer's own order flag; it is restored afterwards.
        val order = input.order()
        input.order(ByteOrder.nativeOrder())
        try {
            val frameBytes = 4 * channels
            var from = start
            var to = 0
            while (from + frameBytes <= end) {
                now = DsdGainRules.step(now, target, coefficient)
                for (channel in 0 until channels) {
                    scaled.putFloat(to, input.getFloat(from) * now)
                    from += 4
                    to += 4
                }
            }
            // A trailing partial frame (Media3 sends whole frames) is passed on unscaled.
            while (from < end) scaled.put(to++, input.get(from++))
        } finally {
            input.order(order)
        }
    }
}
