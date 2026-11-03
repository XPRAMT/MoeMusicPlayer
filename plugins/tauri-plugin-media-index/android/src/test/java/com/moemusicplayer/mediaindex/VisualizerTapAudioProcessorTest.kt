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

    /** All hand-offs one after another. */
    private fun concatenated(recorder: Recorder): FloatArray =
        recorder.windows.fold(FloatArray(0)) { all, samples -> all + samples }

    @Test
    fun framesAreDownmixedToMonoOldestFirst() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 2)
        // Frame n: left = n, right = n + 2, so the mono sample is n + 1.
        processor.queueInput(floats(FloatArray(800 * 2) { if (it % 2 == 0) (it / 2).toFloat() else (it / 2 + 2).toFloat() }))
        assertEquals(1, recorder.windows.size)
        val samples = recorder.windows.single()
        // Exactly the 800 new frames, nothing older (no window padded with silence).
        assertEquals(800, samples.size)
        for (n in 0 until 800) assertEquals(n + 1f, samples[n], 0f)
        assertEquals(listOf(48_000), recorder.rates)
    }

    @Test
    fun aMultichannelFrameIsTheMeanOfItsChannels() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 6)
        processor.queueInput(floats(FloatArray(800 * 6) { (it % 6).toFloat() }))
        recorder.windows.single().forEach { assertEquals(2.5f, it, 1e-6f) }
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
        recorder.windows.forEach { assertEquals(800, it.size) }
    }

    @Test
    fun theHandOffsTogetherAreTheMonoSignalWhateverTheBufferSize() {
        for (chunk in listOf(1, 512, 735, 4_410, 44_100)) {
            val recorder = Recorder()
            val processor = processor({ true }, recorder, 44_100, 2)
            // Frame k: left = 2k, right = 2k + 1, so the mono sample is 2k + 0.5.
            feed(processor, 44_100, chunk) { it.toFloat() }
            assertEquals("chunk $chunk", 60, recorder.windows.size)
            recorder.windows.forEach { assertEquals("chunk $chunk", 735, it.size) }
            val all = concatenated(recorder)
            assertEquals(44_100, all.size)
            for (k in 0 until 44_100) assertEquals("chunk $chunk frame $k", 2f * k + 0.5f, all[k], 0f)
        }
    }

    @Test
    fun nothingIsHandedOffWhileInactiveAndASwitchOnStartsWithTheNewAudio() {
        var on = false
        val recorder = Recorder()
        val processor = processor({ on }, recorder, 48_000, 2)
        feed(processor, 48_000, 4_800) { 1f }
        assertTrue(recorder.windows.isEmpty())
        feed(processor, 500, 500) { 1f }
        on = true
        feed(processor, 800, 800) { 0.5f }
        // The frames played while inactive are not handed off.
        recorder.windows.single().forEach { assertEquals(0.5f, it, 0f) }
        on = false
        feed(processor, 300, 300) { 1f }
        on = true
        feed(processor, 800, 800) { 0.25f }
        assertEquals(2, recorder.windows.size)
        recorder.windows.last().forEach { assertEquals(0.25f, it, 0f) }
    }

    @Test
    fun aFlushDropsThePartialHandOff() {
        val recorder = Recorder()
        val processor = processor({ true }, recorder, 48_000, 2)
        feed(processor, 700, 700) { 1f }
        processor.flush(AudioProcessor.StreamMetadata.DEFAULT)
        feed(processor, 700, 700) { 0.25f }
        assertTrue(recorder.windows.isEmpty())
        feed(processor, 100, 100) { 0.25f }
        recorder.windows.single().forEach { assertEquals(0.25f, it, 0f) }
    }

    @Test
    fun aNewSampleRateSizesTheHandOffAtTheFlush() {
        val sizes = mutableListOf<Int>()
        val processor = VisualizerTapAudioProcessor(tapping = { true }, handOff = { samples, _ -> sizes += samples.size })
        processor.configure(AudioProcessor.AudioFormat(48_000, 2, C.ENCODING_PCM_FLOAT))
        processor.flush(AudioProcessor.StreamMetadata.DEFAULT)
        feed(processor, 800, 800) { 0f }
        processor.configure(AudioProcessor.AudioFormat(96_000, 2, C.ENCODING_PCM_FLOAT))
        processor.flush(AudioProcessor.StreamMetadata.DEFAULT)
        feed(processor, 1_600, 1_600) { 0f }
        assertEquals(listOf(800, 1_600), sizes)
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
        VisualizerTap.handOff(FloatArray(800), 48_000)
    }
}
