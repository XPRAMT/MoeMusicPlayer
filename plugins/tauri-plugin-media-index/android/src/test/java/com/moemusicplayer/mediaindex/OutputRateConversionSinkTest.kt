package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * The output-stage rate conversion (ADR 0065): the plan, the converted format, block handling with partial consumption,
 * presentation times, the tail at the end of the stream and flushes, with a fake converter in place of the Rust one.
 */
class OutputRateConversionSinkTest {
    /** A sink like `DefaultAudioSink`: takes at most [take] bytes per call and insists on the same buffer until done. */
    private class FakeSink(var take: Int) {
        val written = java.io.ByteArrayOutputStream()
        val received = mutableListOf<ByteBuffer>()
        val times = mutableListOf<Long>()
        /** The size of every buffer when it was first handed (a block). */
        val sizes = mutableListOf<Int>()
        var held: ByteBuffer? = null
        var configured: Format? = null
        var endCalls = 0
        var flushes = 0
        val sink: AudioSink = Proxy.newProxyInstance(
            AudioSink::class.java.classLoader,
            arrayOf(AudioSink::class.java),
        ) { _, method, args ->
            when (method.name) {
                "configure" -> { configured = (args[0] as AudioSink.AudioSinkConfig).format; null }
                "handleBuffer" -> {
                    val buffer = args[0] as ByteBuffer
                    held?.let { assertSame("the same buffer until it is consumed", it, buffer) }
                    if (held == null) {
                        times += args[1] as Long
                        sizes += buffer.remaining()
                    }
                    received += buffer
                    val count = minOf(take, buffer.remaining())
                    val bytes = ByteArray(count)
                    buffer.get(bytes)
                    written.write(bytes)
                    val done = !buffer.hasRemaining()
                    held = if (done) null else buffer
                    done
                }
                "playToEndOfStream" -> { endCalls++; null }
                "isEnded" -> endCalls > 0
                "flush", "reset" -> { flushes++; held = null; null }
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Long.TYPE -> 0L
                    java.lang.Integer.TYPE -> 0
                    java.lang.Float.TYPE -> 0f
                    else -> null
                }
            }
        } as AudioSink

        fun floats(): FloatArray {
            val bytes = ByteBuffer.wrap(written.toByteArray()).order(ByteOrder.nativeOrder()).asFloatBuffer()
            return FloatArray(bytes.remaining()).also { bytes.get(it) }
        }
    }

    /**
     * A converter that doubles the rate by repeating every frame, holding [chunk] input frames before it converts them
     * (like the FFT's fixed chunk): the tail only comes out after [end].
     */
    private class Doubler(private val channels: Int, private val chunk: Int = 4) : PcmRateConverter {
        val held = ArrayList<Float>()
        val pending = ArrayDeque<Float>()
        var ended = false
        var resets = 0
        var released = false

        private fun emit(output: ByteBuffer) {
            output.order(ByteOrder.nativeOrder())
            while (pending.isNotEmpty() && output.remaining() >= 4) output.putFloat(pending.removeFirst())
        }

        private fun convertHeld() {
            for (frame in held.chunked(channels)) repeat(2) { pending.addAll(frame) }
            held.clear()
        }

        override fun process(input: ByteBuffer, output: ByteBuffer) {
            val order = input.order()
            input.order(ByteOrder.nativeOrder())
            while (true) {
                emit(output)
                if (pending.isNotEmpty() || input.remaining() < 4 * channels) break
                repeat(channels) { held.add(input.getFloat()) }
                if (held.size == chunk * channels) convertHeld()
            }
            input.order(order)
        }

        override fun end() {
            ended = true
        }

        override fun drain(output: ByteBuffer) {
            if (ended && held.isNotEmpty()) convertHeld()
            emit(output)
        }

        override val finished: Boolean get() = ended && held.isEmpty() && pending.isEmpty()

        override fun reset() {
            resets++
            held.clear()
            pending.clear()
            ended = false
        }

        override fun release() {
            released = true
        }
    }

    private fun config(rate: Int, channels: Int, encoding: Int = C.ENCODING_PCM_FLOAT, delay: Int = 0): AudioSink.AudioSinkConfig =
        AudioSink.AudioSinkConfig.Builder(
            Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(encoding)
                .setSampleRate(rate).setChannelCount(channels).setEncoderDelay(delay).setEncoderPadding(delay).build(),
        ).build()

    private fun floats(samples: FloatArray): ByteBuffer {
        val buffer = ByteBuffer.allocateDirect(samples.size * 4).order(ByteOrder.nativeOrder())
        samples.forEach(buffer::putFloat)
        buffer.flip()
        return buffer
    }

    private class Setup(take: Int, target: Int?, nativeDsd: Boolean = false, channels: Int = 2) {
        val fake = FakeSink(take)
        var converter: Doubler? = null
        val sink = OutputRateConversionSink(fake.sink, { target }, { nativeDsd }) { plan ->
            Doubler(plan.channels).also { converter = it }
        }
    }

    /** Feed [buffer] until the sink took all of it (Media3 calls again with the same buffer). */
    private fun feed(sink: OutputRateConversionSink, buffer: ByteBuffer, timeUs: Long, maxCalls: Int = 1000) {
        repeat(maxCalls) { if (sink.handleBuffer(buffer, timeUs, 1)) return }
        error("the buffer was never taken")
    }

    private fun doubled(samples: FloatArray, channels: Int): FloatArray =
        samples.toList().chunked(channels).flatMap { frame -> frame + frame }.toFloatArray()

    @Test
    fun theRulesPlanOnlyARealConversionOfReadablePcm() {
        val rules = OutputRateConversionRules
        assertEquals(OutputRateConversionRules.Plan(176_400, 96_000, 2, C.ENCODING_PCM_16BIT), rules.plan(176_400, 2, C.ENCODING_PCM_16BIT, false, 96_000))
        assertNull(rules.plan(96_000, 2, C.ENCODING_PCM_16BIT, false, 96_000))
        assertNull(rules.plan(96_000, 2, C.ENCODING_PCM_16BIT, false, null))
        assertNull(rules.plan(96_000, 2, C.ENCODING_PCM_16BIT, true, 48_000))
        assertNull(rules.plan(96_000, 2, C.ENCODING_PCM_8BIT, false, 48_000))
        assertNull(rules.plan(0, 2, C.ENCODING_PCM_FLOAT, false, 48_000))
        assertTrue(rules.convertible(C.ENCODING_PCM_24BIT) && rules.convertible(C.ENCODING_PCM_32BIT))
        assertEquals(1_045, rules.scaleFrames(576, 44_100, 80_000))
        assertEquals(1_254, rules.scaleFrames(576, 44_100, 96_000))
        assertEquals(0, rules.scaleFrames(0, 44_100, 96_000))
        assertEquals(500_000L, rules.framesToUs(48_000, 96_000))
    }

    @Test
    fun withoutAConversionTheWrappedSinkGetsTheCallersFormatAndBuffer() {
        val setup = Setup(take = 1 shl 20, target = 48_000)
        setup.sink.configure(config(48_000, 2))
        assertEquals(48_000, setup.fake.configured!!.sampleRate)
        assertNull(setup.sink.currentPlan)
        assertNull(OutputRateConversion.current)
        val buffer = floats(floatArrayOf(0.1f, 0.2f))
        assertTrue(setup.sink.handleBuffer(buffer, 7L, 1))
        assertSame(buffer, setup.fake.received.single())
        assertEquals(listOf(7L), setup.fake.times)
    }

    @Test
    fun nativeDsdIsNeverConverted() {
        val setup = Setup(take = 1 shl 20, target = 44_100, nativeDsd = true)
        setup.sink.configure(config(88_200, 4, C.ENCODING_PCM_16BIT))
        assertEquals(88_200, setup.fake.configured!!.sampleRate)
        assertNull(setup.converter)
    }

    @Test
    fun aConvertedTrackIsFloatAtTheTargetWithItsTrimsScaled() {
        val setup = Setup(take = 1 shl 20, target = 96_000)
        setup.sink.configure(config(48_000, 2, C.ENCODING_PCM_16BIT, delay = 1_000))
        val configured = setup.fake.configured!!
        assertEquals(96_000, configured.sampleRate)
        assertEquals(C.ENCODING_PCM_FLOAT, configured.pcmEncoding)
        assertEquals(2_000, configured.encoderDelay)
        assertEquals(2_000, configured.encoderPadding)
        assertEquals(OutputRateConversionRules.Plan(48_000, 96_000, 2, C.ENCODING_PCM_16BIT), OutputRateConversion.current)
        setup.sink.reset()
        assertNull(OutputRateConversion.current)
        assertTrue(setup.converter!!.released)
    }

    @Test
    fun blocksAreHandedWholeWithContinuousTimesAndTheTailComesOutAtTheEnd() {
        for (take in listOf(4, 12, 1 shl 20)) {
            val setup = Setup(take = take, target = 96_000)
            setup.sink.configure(config(48_000, 2))
            val first = FloatArray(10) { it / 100f }
            val second = FloatArray(6) { 0.5f + it / 100f }
            feed(setup.sink, floats(first), 1_000_000L)
            feed(setup.sink, floats(second), 1_000_000L + 5 * 1_000_000L / 48_000)
            // 8 frames were taken in two chunks of 4; the last frame is held in the converter until the end.
            assertFalse(setup.sink.isEnded)
            var calls = 0
            while (setup.fake.endCalls == 0 && calls++ < 1000) setup.sink.playToEndOfStream()
            assertEquals("take $take", 1, setup.fake.endCalls)
            assertTrue(setup.sink.isEnded)
            assertArrayEquals("take $take", doubled(first + second, 2), setup.fake.floats(), 0f)
            // Every block's time is the first input time plus the output frames before it at 96 kHz.
            var frames = 0L
            val expected = mutableListOf<Long>()
            for (size in setup.fake.sizes) {
                expected += 1_000_000L + frames * 1_000_000L / 96_000
                frames += size / 8
            }
            assertEquals("take $take", expected, setup.fake.times)
        }
    }

    @Test
    fun aFlushStartsTheConverterAndTheTimesOver() {
        val setup = Setup(take = 1 shl 20, target = 96_000)
        setup.sink.configure(config(48_000, 1))
        feed(setup.sink, floats(FloatArray(6) { 0.1f }), 0L)
        setup.sink.flush()
        assertEquals(1, setup.converter!!.resets)
        assertEquals(1, setup.fake.flushes)
        setup.fake.times.clear()
        feed(setup.sink, floats(FloatArray(4) { 0.2f }), 2_000_000L)
        assertEquals(listOf(2_000_000L), setup.fake.times)
    }

    @Test
    fun theSameConversionKeepsItsConverterAndAnotherOneReplacesIt() {
        val setup = Setup(take = 1 shl 20, target = 96_000)
        setup.sink.configure(config(48_000, 2))
        val first = setup.converter
        setup.sink.configure(config(48_000, 2))
        assertSame(first, setup.converter)
        setup.sink.configure(config(44_100, 2))
        assertTrue(first!!.released)
        assertEquals(OutputRateConversionRules.Plan(44_100, 96_000, 2, C.ENCODING_PCM_FLOAT), setup.sink.currentPlan)
    }

    @Test
    fun theUsbOutputSeesAConvertedStreamMarkedWithTheTracksRate() {
        val source = UsbExclusiveRules.Source(16, false)
        val plan = OutputRateConversionRules.Plan(176_400, 96_000, 2, C.ENCODING_PCM_16BIT)
        assertEquals(176_400, UsbExclusiveRules.outputSource(source, plan, 96_000).convertedFrom)
        assertEquals(0, UsbExclusiveRules.outputSource(source, plan, 176_400).convertedFrom)
        assertEquals(0, UsbExclusiveRules.outputSource(source, null, 96_000).convertedFrom)
        assertEquals(0, UsbExclusiveRules.outputSource(UsbExclusiveRules.Source(0, true, true), plan, 96_000).convertedFrom)
    }
}
