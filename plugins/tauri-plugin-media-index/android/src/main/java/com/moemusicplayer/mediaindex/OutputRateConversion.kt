package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.ForwardingAudioSink
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Pure rules of the Android output-stage rate conversion (ADR 0065). A track whose rate the output does not take is
 * converted by the app with the shared rubato FFT converter (`player-resample`, the same one Windows uses) instead of
 * Android's resampler, or of falling back from the USB exclusive output to the shared one. The target comes from the
 * one shared rate order (`OutputRateRules`, Rust `player_output_rules::rates`).
 */
internal object OutputRateConversionRules {
    /** The PCM encodings the converter reads (`AudioFormat.ENCODING_PCM_*`, little-endian integers, float). */
    private val CONVERTIBLE = setOf(
        C.ENCODING_PCM_16BIT, C.ENCODING_PCM_24BIT, C.ENCODING_PCM_32BIT, C.ENCODING_PCM_FLOAT,
    )

    /** Frames of output buffer per channel (32 KiB of float per channel). */
    const val OUTPUT_FRAMES = 8_192

    /** One conversion: [encoding] PCM of [channels] from [from] Hz to [to] Hz, handed on as float. */
    data class Plan(val from: Int, val to: Int, val channels: Int, val encoding: Int)

    fun convertible(encoding: Int): Boolean = encoding in CONVERTIBLE

    /**
     * The conversion for a track of [rate] Hz, [channels], [encoding] when the output plays it at [target] Hz; null when
     * nothing is converted (no target, the same rate, not linear PCM the converter reads, native DSD).
     */
    fun plan(rate: Int, channels: Int, encoding: Int, nativeDsd: Boolean, target: Int?): Plan? = when {
        target == null || target <= 0 || rate <= 0 || channels <= 0 -> null
        target == rate || nativeDsd || !convertible(encoding) -> null
        else -> Plan(rate, target, channels, encoding)
    }

    /** [frames] at [from] Hz expressed at [to] Hz, rounded to nearest (encoder delay and padding). */
    fun scaleFrames(frames: Int, from: Int, to: Int): Int =
        if (frames <= 0 || from <= 0) frames else ((frames.toLong() * to + from / 2) / from).toInt()

    /** Microseconds of [frames] at [rate] (rounded down). */
    fun framesToUs(frames: Long, rate: Int): Long = if (rate <= 0) 0L else frames * 1_000_000L / rate

    /** The format the wrapped sink gets for [format] under [plan]: float at the target rate, trims scaled. */
    fun convertedFormat(format: Format, plan: Plan): Format = format.buildUpon()
        .setSampleRate(plan.to)
        .setPcmEncoding(C.ENCODING_PCM_FLOAT)
        .setEncoderDelay(scaleFrames(format.encoderDelay, plan.from, plan.to))
        .setEncoderPadding(scaleFrames(format.encoderPadding, plan.from, plan.to))
        .build()
}

/** The conversion the output stage runs now, for the USB exclusive output and the status (any thread). */
internal object OutputRateConversion {
    @Volatile var current: OutputRateConversionRules.Plan? = null
}

/** A converter the [OutputRateConversionSink] drives (the native one, or a fake in tests). */
internal interface PcmRateConverter {
    /** Convert from [input] (position to limit) into [output] (position to limit); both positions advance. */
    fun process(input: ByteBuffer, output: ByteBuffer)

    /** No more input: [drain] hands out the rest. */
    fun end()

    /** After [end]: the tail into [output] (position to limit; the position advances). */
    fun drain(output: ByteBuffer)

    /** Everything after [end] was handed out. */
    val finished: Boolean

    /** A new stream (flush, seek). */
    fun reset()

    fun release()
}

/** JNI of `src-tauri/src/android_resample.rs`. */
internal object OutputRateConverterNative {
    @JvmStatic external fun nativeCreate(encoding: Int, sourceRate: Int, targetRate: Int, channels: Int): Long
    @JvmStatic external fun nativeRelease(handle: Long)
    @JvmStatic external fun nativeProcess(
        handle: Long, input: ByteBuffer, inOffset: Int, inLength: Int, output: ByteBuffer, outOffset: Int, outLength: Int,
    ): Long
    @JvmStatic external fun nativeEnd(handle: Long)
    @JvmStatic external fun nativeDrain(handle: Long, output: ByteBuffer, offset: Int, length: Int): Int
    @JvmStatic external fun nativeFinished(handle: Long): Boolean
    @JvmStatic external fun nativeReset(handle: Long)
}

/** The shared Rust converter. Media3's buffers that are not direct go through one direct scratch buffer. */
internal class NativePcmRateConverter private constructor(private var handle: Long) : PcmRateConverter {
    private var scratch: ByteBuffer = ByteBuffer.allocateDirect(0)

    private fun direct(input: ByteBuffer): ByteBuffer {
        if (input.isDirect) return input
        val size = input.remaining()
        if (scratch.capacity() < size) scratch = ByteBuffer.allocateDirect(size)
        scratch.clear()
        scratch.put(input.duplicate()).flip()
        return scratch
    }

    override fun process(input: ByteBuffer, output: ByteBuffer) {
        if (handle == 0L) return
        val source = direct(input)
        val packed = OutputRateConverterNative.nativeProcess(
            handle, source, source.position(), source.remaining(), output, output.position(), output.remaining(),
        )
        input.position(input.position() + (packed ushr 32).toInt())
        output.position(output.position() + (packed and 0xFFFF_FFFFL).toInt())
    }

    override fun end() {
        if (handle != 0L) OutputRateConverterNative.nativeEnd(handle)
    }

    override fun drain(output: ByteBuffer) {
        if (handle == 0L) return
        val produced = OutputRateConverterNative.nativeDrain(handle, output, output.position(), output.remaining())
        output.position(output.position() + produced)
    }

    override val finished: Boolean
        get() = handle == 0L || OutputRateConverterNative.nativeFinished(handle)

    override fun reset() {
        if (handle != 0L) OutputRateConverterNative.nativeReset(handle)
    }

    override fun release() {
        if (handle != 0L) OutputRateConverterNative.nativeRelease(handle)
        handle = 0L
    }

    companion object {
        /** Null when Rust refuses the conversion (an encoding it does not read, rates rubato cannot take). */
        fun create(plan: OutputRateConversionRules.Plan): PcmRateConverter? {
            val handle = OutputRateConverterNative.nativeCreate(plan.encoding, plan.from, plan.to, plan.channels)
            return if (handle == 0L) null else NativePcmRateConverter(handle)
        }
    }
}

/**
 * The rate conversion at the Media3 output stage (ADR 0065), the innermost wrapper around `DefaultAudioSink`, inside
 * [OutputEffectsAudioSink] (so the DSD gain and the visual effect's tap see the track at its own rate). Like every
 * Android audio effect it sits at the sink's input, never in the app's processor chain or on the decoder side (Media3
 * skips that chain for 24/32-bit and float PCM; ADR 0016, ADR 0056), so every buffer of every encoding passes here.
 *
 * At [configure], [targetRate] says the rate the output plays the track at (the USB exclusive output's choice, or the
 * Bluetooth output list's); when it is not the track's own, the wrapped sink is configured for float at the target and
 * every buffer goes through the converter: [handleBuffer] converts what the wrapped sink has room for (one output block
 * at a time, the same block object until the wrapped sink took all of it, as `DefaultAudioSink` requires), and moves the
 * input position by what was converted. Presentation times of the blocks are the first input time after the configure or
 * flush plus the output frames so far at the target rate, so the wrapped sink sees one continuous stream. At the end
 * ([playToEndOfStream]) the converter's tail is handed on before the wrapped sink plays to the end. A flush starts the
 * converter over; nothing else allocates after [configure].
 */
@UnstableApi
class OutputRateConversionSink internal constructor(
    sink: AudioSink,
    private val targetRate: (Format) -> Int?,
    private val nativeDsd: () -> Boolean,
    private val converterFactory: (OutputRateConversionRules.Plan) -> PcmRateConverter?,
) : ForwardingAudioSink(sink) {
    /** The production sink: the shared Rust converter, native DSD from the USB exclusive engine. */
    constructor(sink: AudioSink, targetRate: (Format) -> Int?) :
        this(sink, targetRate, { UsbExclusiveEngine.source.nativeDsd }, { NativePcmRateConverter.create(it) })

    private var plan: OutputRateConversionRules.Plan? = null
    private var converter: PcmRateConverter? = null
    private var out: ByteBuffer = ByteBuffer.allocateDirect(0).order(ByteOrder.nativeOrder())
    private var outPtsUs = 0L
    /** The input presentation time of the first frame after the configure or flush. */
    private var basePtsUs: Long? = null
    private var framesOut = 0L
    private var ending = false
    private var tailHanded = false

    /** The conversion of the configured track, null when it plays at its own rate. */
    internal val currentPlan: OutputRateConversionRules.Plan? get() = plan

    override fun configure(audioSinkConfig: AudioSink.AudioSinkConfig) {
        val format = audioSinkConfig.format
        val raw = MimeTypes.AUDIO_RAW == format.sampleMimeType
        val dsd = nativeDsd()
        val target = if (raw && !dsd && OutputRateConversionRules.convertible(format.pcmEncoding)) targetRate(format) else null
        val next = OutputRateConversionRules.plan(format.sampleRate, format.channelCount, format.pcmEncoding, dsd, target)
        if (next != plan || (next != null && converter == null)) {
            converter?.release()
            converter = next?.let(converterFactory)
            plan = if (converter != null) next else null
            plan?.let { val bytes = OutputRateConversionRules.OUTPUT_FRAMES * it.channels * 4
                if (out.capacity() < bytes) out = ByteBuffer.allocateDirect(bytes).order(ByteOrder.nativeOrder())
            }
            restart()
        }
        OutputRateConversion.current = plan
        val current = plan
        super.configure(
            if (current == null) audioSinkConfig else rebuilt(audioSinkConfig, OutputRateConversionRules.convertedFormat(format, current)),
        )
    }

    private fun rebuilt(config: AudioSink.AudioSinkConfig, format: Format): AudioSink.AudioSinkConfig {
        val builder = AudioSink.AudioSinkConfig.Builder(format).setOutputChannelMapping(config.outputChannelMapping)
        config.timeline?.let(builder::setTimeline)
        config.mediaPeriodId?.let(builder::setMediaPeriodId)
        return builder.build()
    }

    private fun restart() {
        out.clear().limit(0)
        basePtsUs = null
        framesOut = 0
        ending = false
        tailHanded = false
    }

    /** Fill [out] with the next block from [fill] and stamp its presentation time. */
    private inline fun nextBlock(plan: OutputRateConversionRules.Plan, fill: (ByteBuffer) -> Unit) {
        out.clear()
        outPtsUs = (basePtsUs ?: 0L) + OutputRateConversionRules.framesToUs(framesOut, plan.to)
        fill(out)
        out.flip()
        framesOut += out.remaining() / (4 * plan.channels)
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        val c = converter
        val p = plan
        if (c == null || p == null) return super.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount)
        if (basePtsUs == null) basePtsUs = presentationTimeUs
        while (true) {
            if (out.hasRemaining() && !super.handleBuffer(out, outPtsUs, 1)) return false
            if (!buffer.hasRemaining()) return true
            val before = buffer.position()
            nextBlock(p) { c.process(buffer, it) }
            if (!out.hasRemaining() && buffer.position() == before) {
                // Only a partial frame is left (Media3 sends whole frames): nothing more to take.
                buffer.position(buffer.limit())
                return true
            }
        }
    }

    override fun playToEndOfStream() {
        val c = converter
        val p = plan
        if (c == null || p == null) return super.playToEndOfStream()
        if (!ending) {
            c.end()
            ending = true
        }
        while (!tailHanded) {
            if (out.hasRemaining() && !super.handleBuffer(out, outPtsUs, 1)) return
            if (c.finished) {
                tailHanded = true
                break
            }
            nextBlock(p) { c.drain(it) }
            if (!out.hasRemaining() && c.finished) tailHanded = true
        }
        super.playToEndOfStream()
    }

    override fun isEnded(): Boolean = (converter == null || tailHanded) && super.isEnded()

    override fun hasPendingData(): Boolean = super.hasPendingData() || out.hasRemaining()

    override fun flush() {
        converter?.reset()
        restart()
        super.flush()
    }

    override fun reset() {
        releaseConverter()
        super.reset()
    }

    override fun release() {
        releaseConverter()
        super.release()
    }

    private fun releaseConverter() {
        converter?.release()
        converter = null
        plan = null
        OutputRateConversion.current = null
        restart()
    }
}
