package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class VisualizerTapAudioProcessorTest {
    private class Recorder {
        val windows = mutableListOf<FloatArray>()
        val rates = mutableListOf<Int>()
        var array: FloatArray? = null
        val sink: (FloatArray, Int) -> Unit = { samples, rate ->
            array = array ?: samples
            assertSame("one reused array", array, samples)
            windows += samples.copyOf()
            rates += rate
        }
    }

    private fun processor(on: () -> Boolean, recorder: Recorder, rate: Int, channels: Int): VisualizerTapAudioProcessor {
        val processor = VisualizerTapAudioProcessor(tapping = on, handOff = recorder.sink)
        val format = AudioProcessor.AudioFormat(rate, channels, C.ENCODING_PCM_FLOAT)
        assertEquals(format, processor.configure(format))
        processor.flush(AudioProcessor.StreamMetadata.DEFAULT)
        assertTrue(processor.isActive)
        return processor
    }

    private fun floats(samples: FloatArray): ByteBuffer {
        val buffer = ByteBuffer.allocateDirect(samples.size * 4).order(ByteOrder.nativeOrder())
        samples.forEach(buffer::putFloat)
        buffer.flip()
        return buffer
    }

    private fun bytes(buffer: ByteBuffer): ByteArray {
        val copy = buffer.duplicate()
        return ByteArray(copy.remaining()).also { copy.get(it) }
    }

    /** Feeds [frames] stereo frames in buffers of [chunk] frames and returns the processor's output bytes. */
    private fun feed(processor: VisualizerTapAudioProcessor, frames: Int, chunk: Int, sample: (Int) -> Float): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        var frame = 0
        while (frame < frames) {
            val count = minOf(chunk, frames - frame)
            val input = floats(FloatArray(count * 2) { sample(frame * 2 + it) })
            processor.queueInput(input)
            assertFalse("the input is consumed", input.hasRemaining())
            out.write(bytes(processor.output))
            frame += count
        }
        return out.toByteArray()
    }

    @Test
    fun theOutputIsTheInputByteForByteWhetherTappingOrNot() {
        for (on in listOf(true, false)) {
            val processor = processor({ on }, Recorder(), 48_000, 2)
            val samples = FloatArray(3_000) { (it % 97) / 97f - 0.5f }
            val input = floats(samples)
            val expected = bytes(input)
            processor.queueInput(input)
            assertArrayEquals(expected, bytes(processor.output))
        }
    }

    @Test
    fun framesAreDownmixedToMonoNewestLastAfterSilence() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 2)
        // Frame n: left = n, right = n + 2, so the mono sample is n + 1.
        processor.queueInput(floats(FloatArray(800 * 2) { if (it % 2 == 0) (it / 2).toFloat() else (it / 2 + 2).toFloat() }))
        assertEquals(1, recorder.windows.size)
        val window = recorder.windows.single()
        assertEquals(VisualizerTap.WINDOW, window.size)
        // The ring started from silence at the flush: 1248 zeros, then the 800 frames oldest first.
        for (i in 0 until VisualizerTap.WINDOW - 800) assertEquals(0f, window[i], 0f)
        for (n in 0 until 800) assertEquals(n + 1f, window[VisualizerTap.WINDOW - 800 + n], 0f)
        assertEquals(listOf(48_000), recorder.rates)
    }

    @Test
    fun aMultichannelFrameIsTheMeanOfItsChannels() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 6)
        processor.queueInput(floats(FloatArray(800 * 6) { (it % 6).toFloat() }))
        assertEquals(2.5f, recorder.windows.single().last(), 1e-6f)
    }

    @Test
    fun handOffsFollowTheSampleCountAt48kHz() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 2)
        // One second in Media3-sized pieces (a converted WAV arrives in 100 ms buffers), then one more frame.
        feed(processor, 48_000, 4_800) { 0.1f }
        assertEquals(60, recorder.windows.size)
        feed(processor, 799, 799) { 0.1f }
        assertEquals(60, recorder.windows.size)
        feed(processor, 1, 1) { 0.1f }
        assertEquals(61, recorder.windows.size)
    }

    @Test
    fun handOffsFollowTheSampleCountAt44_1kHzWhateverTheBufferSize() {
        for (chunk in listOf(1, 512, 735, 4_410, 44_100)) {
            val recorder = Recorder()
            val processor = processor({ true }, recorder, 44_100, 2)
            feed(processor, 44_100, chunk) { it.toFloat() }
            assertEquals("chunk $chunk", 60, recorder.windows.size)
            // Every hand-off ends at its own 735th frame: frame k has left = 2k, right = 2k + 1, mono 2k + 0.5.
            recorder.windows.forEachIndexed { index, window ->
                val lastFrame = (index + 1) * 735 - 1
                assertEquals("chunk $chunk hand-off $index", 2f * lastFrame + 0.5f, window.last(), 0f)
            }
        }
    }

    @Test
    fun nothingIsHandedOffWhileInactiveAndASwitchOnStartsFromSilence() {
        var on = false
        val recorder = Recorder()
        val processor = processor({ on }, recorder, 48_000, 2)
        feed(processor, 48_000, 4_800) { 1f }
        assertTrue(recorder.windows.isEmpty())
        on = true
        feed(processor, 800, 800) { 0.5f }
        assertEquals(1, recorder.windows.size)
        // The frames played while inactive are not in the window.
        val window = recorder.windows.single()
        assertEquals(0f, window[VisualizerTap.WINDOW - 801], 0f)
        assertEquals(0.5f, window.last(), 0f)
    }

    @Test
    fun aFlushRestartsTheCountAndTheWindow() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 2)
        feed(processor, 700, 700) { 1f }
        processor.flush(AudioProcessor.StreamMetadata.DEFAULT)
        feed(processor, 700, 700) { 0.25f }
        assertTrue(recorder.windows.isEmpty())
        feed(processor, 100, 100) { 0.25f }
        val window = recorder.windows.single()
        assertEquals(0f, window[VisualizerTap.WINDOW - 801], 0f)
        assertEquals(0.25f, window[VisualizerTap.WINDOW - 800], 0f)
    }

    @Test
    fun onlyFloatPcmIsTapped() {
        val processor = VisualizerTapAudioProcessor(tapping = { true }, handOff = { _, _ -> })
        processor.configure(AudioProcessor.AudioFormat(44_100, 2, C.ENCODING_PCM_16BIT))
        assertFalse(processor.isActive)
    }

    @Test
    fun theDefaultHandOffSurvivesAMissingRustBridge() {
        // No native library in a JVM test: the UnsatisfiedLinkError is swallowed.
        VisualizerTap.handOff(FloatArray(VisualizerTap.WINDOW), 48_000)
    }
}
