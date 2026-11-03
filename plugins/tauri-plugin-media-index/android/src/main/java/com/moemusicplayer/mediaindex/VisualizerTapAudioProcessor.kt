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
 * it is false [VisualizerTapAudioProcessor] only copies the bytes through. [nativeOnVisualizerPcm] hands the mono
 * samples played since the previous hand-off (the whole array, oldest first; consecutive hand-offs are continuous and
 * never overlap) to Rust, which passes them to the tap it was given (or drops them when none is set).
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
 * A pass-through tap at the end of [FloatAwareAudioProcessorChain] (after the float converter and the DSD gain): the
 * output is the input's bytes, unchanged and without delay. While [tapping] is true it also downmixes every frame to
 * mono (the mean of the channels) and, every `sampleRate / 60` frames of audio (counted in samples, not by a timer),
 * hands [handOff] exactly those new mono samples, oldest first, in one reused array (sized once per stream format at
 * the flush, never per buffer). Concatenated, the hand-offs are the mono signal itself: no sample is sent twice.
 *
 * Media3 hands the processors whole decoder buffers (a converted WAV track arrives in 100 ms pieces), so the hand-offs
 * of one buffer arrive together; Rust (`BandAnalyzer`'s playhead) spreads them over its frames at the pace of the wall
 * clock. A flush (a new track, a seek) or the tap switching on drops the samples not handed off yet.
 *
 * It is active for float PCM only; native DSD (raw slots) never reaches it, the chain leaves it out with the converter.
 */
@UnstableApi
class VisualizerTapAudioProcessor(
    private val tapping: () -> Boolean = { VisualizerTap.active },
    private val handOff: (FloatArray, Int) -> Unit = VisualizerTap::handOff,
) : BaseAudioProcessor() {
    /** The samples of the next hand-off; its size is the hand-off interval of the current stream format. */
    private var pending = FloatArray(0)
    private var filled = 0
    private var wasTapping = false

    override fun onConfigure(inputAudioFormat: AudioFormat): AudioFormat =
        if (inputAudioFormat.encoding == C.ENCODING_PCM_FLOAT && inputAudioFormat.channelCount > 0) {
            inputAudioFormat
        } else {
            AudioFormat.NOT_SET
        }

    override fun onFlush(streamMetadata: StreamMetadata) {
        val interval = maxOf(1, inputAudioFormat.sampleRate / VisualizerTap.HANDOFFS_PER_SECOND)
        if (pending.size != interval) pending = FloatArray(interval)
        filled = 0
    }

    override fun onReset() {
        filled = 0
        wasTapping = false
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val start = inputBuffer.position()
        val end = inputBuffer.limit()
        val size = end - start
        if (size == 0) return
        val on = tapping() && pending.isNotEmpty()
        if (on) {
            // A tap that just switched on starts with the audio played from now on.
            if (!wasTapping) filled = 0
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
        val samples = pending
        var position = start
        while (position + frameBytes <= end) {
            var sum = 0f
            for (channel in 0 until channels) {
                sum += input.getFloat(position)
                position += 4
            }
            samples[filled] = sum * scale
            if (++filled == samples.size) {
                filled = 0
                handOff(samples, inputAudioFormat.sampleRate)
            }
        }
    }
}
