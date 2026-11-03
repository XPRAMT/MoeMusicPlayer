package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor.AudioFormat
import androidx.media3.common.audio.AudioProcessor.StreamMetadata
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import java.nio.ByteBuffer

/**
 * The bridge of the now-playing visual effect's PCM tap (ADR 0056). The FFT runs in Rust, shared with Windows; Android
 * only forwards the PCM Media3 is about to play.
 *
 * [active] is flipped by Rust through the plugin command `setVisualizerTapActive` (`android_visualizer_tap.rs`); while
 * it is false [VisualizerTapAudioProcessor] only copies the bytes through. [nativeOnVisualizerPcm] hands the newest
 * [WINDOW] mono samples to Rust, which passes them to the tap it was given (or drops them when none is set).
 */
object VisualizerTap {
    /** The mono samples in one hand-off. A power of two (the ring index wraps with a mask). */
    const val WINDOW = 2048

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
 * A pass-through tap at the end of [FloatAwareAudioProcessorChain] (after the float converter and the DSD gain): the
 * output is the input's bytes, unchanged and without delay. While [tapping] is true it also downmixes every frame to
 * mono (the mean of the channels) into a [VisualizerTap.WINDOW]-sample ring and, every `sampleRate / 60` frames of
 * audio (counted in samples, not by a timer), hands [handOff] a copy of the newest window, oldest sample first, in
 * one reused array: nothing is allocated per buffer.
 *
 * Media3 hands the processors whole decoder buffers (a converted WAV track arrives in 100 ms pieces), so the hand-offs
 * of one buffer arrive together; each one still carries the window that ends at its own frame.
 *
 * It is active for float PCM only; native DSD (raw slots) never reaches it, the chain leaves it out with the converter.
 */
@UnstableApi
class VisualizerTapAudioProcessor(
    private val tapping: () -> Boolean = { VisualizerTap.active },
    private val handOff: (FloatArray, Int) -> Unit = VisualizerTap::handOff,
) : BaseAudioProcessor() {
    private val ring = FloatArray(VisualizerTap.WINDOW)
    private val window = FloatArray(VisualizerTap.WINDOW)
    private var next = 0
    private var sinceHandOff = 0
    private var interval = 1
    private var wasTapping = false

    override fun onConfigure(inputAudioFormat: AudioFormat): AudioFormat =
        if (inputAudioFormat.encoding == C.ENCODING_PCM_FLOAT && inputAudioFormat.channelCount > 0) {
            inputAudioFormat
        } else {
            AudioFormat.NOT_SET
        }

    override fun onFlush(streamMetadata: StreamMetadata) {
        interval = maxOf(1, inputAudioFormat.sampleRate / VisualizerTap.HANDOFFS_PER_SECOND)
        restart()
    }

    override fun onReset() {
        interval = 1
        restart()
        wasTapping = false
    }

    /** A new stream (a track, a seek) or a tap just switched on: the window starts from silence. */
    private fun restart() {
        ring.fill(0f)
        next = 0
        sinceHandOff = 0
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val start = inputBuffer.position()
        val end = inputBuffer.limit()
        val size = end - start
        if (size == 0) return
        val on = tapping()
        if (on) {
            if (!wasTapping) restart()
            // Media3 hands processors direct buffers in native byte order; absolute reads leave the position alone.
            downmixAndHandOff(inputBuffer, start, end)
        }
        wasTapping = on
        replaceOutputBuffer(size).put(inputBuffer).flip()
    }

    private fun downmixAndHandOff(input: ByteBuffer, start: Int, end: Int) {
        val channels = inputAudioFormat.channelCount
        val frameBytes = 4 * channels
        val scale = 1f / channels
        val mask = VisualizerTap.WINDOW - 1
        var position = start
        while (position + frameBytes <= end) {
            var sum = 0f
            for (channel in 0 until channels) {
                sum += input.getFloat(position)
                position += 4
            }
            ring[next] = sum * scale
            next = (next + 1) and mask
            if (++sinceHandOff >= interval) {
                sinceHandOff = 0
                // Oldest first: the ring from the write index to its end, then its start.
                val tail = VisualizerTap.WINDOW - next
                System.arraycopy(ring, next, window, 0, tail)
                System.arraycopy(ring, 0, window, tail, next)
                handOff(window, inputAudioFormat.sampleRate)
            }
        }
    }
}
