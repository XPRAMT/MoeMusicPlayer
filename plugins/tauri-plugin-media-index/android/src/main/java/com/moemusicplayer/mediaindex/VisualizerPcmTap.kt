package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * The bridge of the now-playing visual effect's PCM tap (ADR 0056). The FFT runs in Rust, shared with Windows; Android
 * only forwards the PCM Media3 is about to play.
 *
 * [active] is flipped by Rust through the plugin command `setVisualizerTapActive` (`android_visualizer_tap.rs`); while
 * it is false the tap does nothing. [nativeOnVisualizerPcm] hands the interleaved stereo samples (L, R, L, R, ...) played
 * since the previous hand-off (the whole array, oldest first; consecutive hand-offs are continuous and never overlap) to
 * Rust, which passes them to
 * the tap it was given (or drops them when none is set).
 */
object VisualizerTap {
    /** Hand-offs per second of audio: one every `sampleRate / HANDOFFS_PER_SECOND` frames. */
    const val HANDOFFS_PER_SECOND = 60

    @Volatile
    @JvmStatic
    var active: Boolean = false

    @JvmStatic external fun nativeOnVisualizerPcm(samples: FloatArray, sampleRate: Int)

    /** Hands [samples] to Rust; a missing or torn-down bridge never disturbs playback. */
    fun handOff(samples: FloatArray, sampleRate: Int) {
        try {
            nativeOnVisualizerPcm(samples, sampleRate)
        } catch (_: UnsatisfiedLinkError) {
            // No Rust bridge (a JVM test, or the library not loaded yet): nothing to show.
        } catch (_: RuntimeException) {
            // The bridge is being torn down; playback goes on.
        }
    }
}

/**
 * The visual effect's tap, the last effect of the output stage ([OutputEffectsAudioSink], ADR 0056): it reads the bytes
 * the wrapped sink consumed, after the DSD gain, so it shows what is heard. Turns the PCM bytes a sink consumed into the
 * visual effect's hand-offs. While [tapping] is true it turns every
 * frame into a stereo pair (as float in -1..1) and, every `sampleRate / 60` frames of audio (counted in samples, not by a
 * timer), hands [handOff] exactly those new frames, oldest first, interleaved L, R, L, R, ... (2 floats per frame) in one
 * reused array (sized at [configure], never per buffer). Concatenated, the hand-offs are the stereo signal itself: no
 * sample is sent twice.
 *
 * The pair: 1 channel gives (s, s); 2 channels give (L, R); more than 2 give L = the mean of the even-indexed channels and
 * R = the mean of the odd-indexed ones (the rule of the Rust analyzer's `push_interleaved`).
 *
 * A frame split between two calls (a partial consumption ending mid-frame) is carried over in a preallocated frame.
 * [flush] (a new track, a seek), [configure] or the tap switching on drop the samples not handed off yet.
 */
@UnstableApi
class VisualizerPcmTap(
    private val tapping: () -> Boolean = { VisualizerTap.active },
    private val handOff: (FloatArray, Int) -> Unit = VisualizerTap::handOff,
) {
    private var encoding = C.ENCODING_INVALID
    private var channels = 0
    private var sampleRate = 0
    private var sampleBytes = 0
    private var frameBytes = 0
    private var enabled = false

    /** The floats of the next hand-off (interleaved L, R); its size is 2 x the frames per hand-off of the format. */
    private var pending = FloatArray(0)
    private var filled = 0

    /** The start of a frame split between two calls. */
    private var carry = ByteBuffer.allocate(0)
    private var carried = 0
    private var wasTapping = false

    fun configure(format: Format, skip: Boolean) {
        val pcm = MimeTypes.AUDIO_RAW == format.sampleMimeType && Util.isEncodingLinearPcm(format.pcmEncoding)
        val bytes = if (pcm) bytesPerSample(format.pcmEncoding) else 0
        enabled = !skip && bytes > 0 && format.channelCount > 0 && format.sampleRate > 0
        if (enabled) {
            encoding = format.pcmEncoding
            channels = format.channelCount
            sampleRate = format.sampleRate
            sampleBytes = bytes
            frameBytes = bytes * channels
            val interval = maxOf(1, sampleRate / VisualizerTap.HANDOFFS_PER_SECOND)
            if (pending.size != interval * 2) pending = FloatArray(interval * 2)
            // Heap and little-endian only for its own absolute reads; the decoding below never uses a buffer's order.
            if (carry.capacity() != frameBytes) carry = ByteBuffer.allocate(frameBytes).order(ByteOrder.LITTLE_ENDIAN)
        }
        flush()
    }

    fun flush() {
        filled = 0
        carried = 0
    }

    /** The sink consumed `buffer[start, end)`; reads it without touching the buffer's position, limit or order. */
    fun consumed(buffer: ByteBuffer, start: Int, end: Int) {
        val on = enabled && tapping()
        if (on && end > start) {
            // A tap that just switched on starts with the audio played from now on.
            if (!wasTapping) flush()
            tap(buffer, start, end)
        }
        wasTapping = on
    }

    private fun tap(buffer: ByteBuffer, start: Int, end: Int) {
        var position = start
        if (carried > 0) {
            while (carried < frameBytes && position < end) carry.put(carried++, buffer.get(position++))
            if (carried < frameBytes) return
            frame(carry, 0)
            carried = 0
        }
        while (position + frameBytes <= end) {
            frame(buffer, position)
            position += frameBytes
        }
        while (position < end) carry.put(carried++, buffer.get(position++))
    }

    private fun frame(source: ByteBuffer, at: Int) {
        var left = 0f
        var right = 0f
        var position = at
        for (channel in 0 until channels) {
            val value = sample(source, position)
            if (channel and 1 == 0) left += value else right += value
            position += sampleBytes
        }
        val samples = pending
        if (channels == 1) {
            samples[filled] = left
            samples[filled + 1] = left
        } else {
            // Even-indexed channels are the left mean, odd-indexed the right (2 channels: just L and R).
            samples[filled] = left / ((channels + 1) / 2)
            samples[filled + 1] = right / (channels / 2)
        }
        filled += 2
        if (filled == samples.size) {
            filled = 0
            handOff(samples, sampleRate)
        }
    }

    private fun sample(b: ByteBuffer, p: Int): Float = when (encoding) {
        C.ENCODING_PCM_8BIT -> ((b.get(p).toInt() and 0xff) - 128) / 128f
        C.ENCODING_PCM_16BIT -> ((b.get(p + 1).toInt() shl 8) or (b.get(p).toInt() and 0xff)) / 32_768f
        C.ENCODING_PCM_16BIT_BIG_ENDIAN -> ((b.get(p).toInt() shl 8) or (b.get(p + 1).toInt() and 0xff)) / 32_768f
        C.ENCODING_PCM_24BIT -> int24(b.get(p + 2), b.get(p + 1), b.get(p)) / 8_388_608f
        C.ENCODING_PCM_24BIT_BIG_ENDIAN -> int24(b.get(p), b.get(p + 1), b.get(p + 2)) / 8_388_608f
        C.ENCODING_PCM_32BIT -> int32(b, p, littleEndian = true) / 2_147_483_648f
        C.ENCODING_PCM_32BIT_BIG_ENDIAN -> int32(b, p, littleEndian = false) / 2_147_483_648f
        C.ENCODING_PCM_FLOAT -> java.lang.Float.intBitsToFloat(int32(b, p, littleEndian = true))
        C.ENCODING_PCM_FLOAT_BIG_ENDIAN -> java.lang.Float.intBitsToFloat(int32(b, p, littleEndian = false))
        C.ENCODING_PCM_DOUBLE -> java.lang.Double.longBitsToDouble(int64(b, p, littleEndian = true)).toFloat()
        C.ENCODING_PCM_DOUBLE_BIG_ENDIAN -> java.lang.Double.longBitsToDouble(int64(b, p, littleEndian = false)).toFloat()
        else -> 0f
    }

    private companion object {
        fun bytesPerSample(encoding: Int): Int = when (encoding) {
            C.ENCODING_PCM_8BIT -> 1
            C.ENCODING_PCM_16BIT, C.ENCODING_PCM_16BIT_BIG_ENDIAN -> 2
            C.ENCODING_PCM_24BIT, C.ENCODING_PCM_24BIT_BIG_ENDIAN -> 3
            C.ENCODING_PCM_32BIT, C.ENCODING_PCM_32BIT_BIG_ENDIAN,
            C.ENCODING_PCM_FLOAT, C.ENCODING_PCM_FLOAT_BIG_ENDIAN -> 4
            C.ENCODING_PCM_DOUBLE, C.ENCODING_PCM_DOUBLE_BIG_ENDIAN -> 8
            else -> 0
        }

        /** A signed 24-bit sample from its most to least significant byte. */
        fun int24(high: Byte, middle: Byte, low: Byte): Int =
            (high.toInt() shl 16) or ((middle.toInt() and 0xff) shl 8) or (low.toInt() and 0xff)

        fun int32(b: ByteBuffer, p: Int, littleEndian: Boolean): Int {
            var value = 0
            for (i in 0 until 4) value = (value shl 8) or (b.get(if (littleEndian) p + 3 - i else p + i).toInt() and 0xff)
            return value
        }

        fun int64(b: ByteBuffer, p: Int, littleEndian: Boolean): Long {
            var value = 0L
            for (i in 0 until 8) value = (value shl 8) or (b.get(if (littleEndian) p + 7 - i else p + i).toLong() and 0xff)
            return value
        }
    }
}
