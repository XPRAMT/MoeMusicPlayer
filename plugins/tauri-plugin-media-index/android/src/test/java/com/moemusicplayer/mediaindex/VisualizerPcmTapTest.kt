package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import java.nio.ByteOrder

class VisualizerPcmTapTest {
    private class Recorder {
        val windows = mutableListOf<FloatArray>()
        val rates = mutableListOf<Int>()
        var array: FloatArray? = null
        val handOff: (FloatArray, Int) -> Unit = { samples, rate ->
            array = array ?: samples
            assertSame("one reused array", array, samples)
            windows += samples.copyOf()
            rates += rate
        }

        fun all(): FloatArray = windows.fold(FloatArray(0)) { all, samples -> all + samples }
    }

    private fun pcm(encoding: Int, rate: Int = 48_000, channels: Int = 2): Format =
        Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(encoding)
            .setSampleRate(rate).setChannelCount(channels).build()

    private fun tap(recorder: Recorder, format: Format, on: () -> Boolean = { true }): VisualizerPcmTap =
        VisualizerPcmTap(tapping = on, handOff = recorder.handOff).also { it.configure(format, skip = false) }

    private fun direct(size: Int, order: ByteOrder = ByteOrder.LITTLE_ENDIAN): ByteBuffer =
        ByteBuffer.allocateDirect(size).order(order)

    /** Feeds the whole buffer as consumed in one go. */
    private fun feedAll(tap: VisualizerPcmTap, buffer: ByteBuffer) = tap.consumed(buffer, buffer.position(), buffer.limit())

    /** Stereo frames whose left sample is `frame / 1000` and right `-frame / 2000`. */
    private fun stereoValue(index: Int): Double {
        val frame = index / 2
        return if (index % 2 == 0) frame / 1_000.0 else -frame / 2_000.0
    }

    /** One 800-frame hand-off is 1600 floats, interleaved L, R. */
    private fun assertStereoRamp(samples: FloatArray, delta: Float) {
        assertEquals(1_600, samples.size)
        for (i in samples.indices) assertEquals("float $i", stereoValue(i).toFloat(), samples[i], delta)
    }

    @Test
    fun sixteenBitIntegerIsReadAsInterleavedStereo() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_16BIT))
        val buffer = direct(1_600 * 2)
        for (i in 0 until 1_600) buffer.putShort(Math.round(stereoValue(i) * 32_768).toInt().toShort())
        buffer.flip()
        feedAll(tap, buffer)
        assertStereoRamp(recorder.windows.single(), 1e-4f)
        assertEquals(listOf(48_000), recorder.rates)
    }

    @Test
    fun eightBitUnsignedIsReadAsInterleavedStereo() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_8BIT))
        val buffer = direct(1_600)
        repeat(800) { buffer.put(192.toByte()).put(64.toByte()) }
        buffer.flip()
        feedAll(tap, buffer)
        val out = recorder.windows.single()
        for (n in 0 until 800) {
            assertEquals(0.5f, out[2 * n], 0f)
            assertEquals(-0.5f, out[2 * n + 1], 0f)
        }
    }

    @Test
    fun sixteenBitBigEndianIsReadAsInterleavedStereo() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_16BIT_BIG_ENDIAN))
        val buffer = direct(1_600 * 2, ByteOrder.BIG_ENDIAN)
        for (i in 0 until 1_600) buffer.putShort(Math.round(stereoValue(i) * 32_768).toInt().toShort())
        buffer.flip()
        feedAll(tap, buffer)
        assertStereoRamp(recorder.windows.single(), 1e-4f)
    }

    @Test
    fun twentyFourBitPackedIntegerIsReadAsInterleavedStereo() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_24BIT))
        val buffer = direct(1_600 * 3)
        for (i in 0 until 1_600) {
            val v = Math.round(stereoValue(i) * 8_388_608).toInt()
            buffer.put(v.toByte()).put((v shr 8).toByte()).put((v shr 16).toByte())
        }
        buffer.flip()
        feedAll(tap, buffer)
        assertStereoRamp(recorder.windows.single(), 1e-6f)
        // Full scale both ways: left is the minimum, right the maximum, never mixed.
        val extremes = direct(6 * 800)
        repeat(800) { extremes.put(0).put(0).put(0x80.toByte()).put(-1).put(-1).put(0x7f) }
        extremes.flip()
        feedAll(tap, extremes)
        val out = recorder.windows.last()
        for (n in 0 until 800) {
            assertEquals(-1f, out[2 * n], 1e-6f)
            assertEquals(8_388_607f / 8_388_608f, out[2 * n + 1], 1e-6f)
        }
    }

    @Test
    fun twentyFourBitBigEndianIsReadAsInterleavedStereo() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_24BIT_BIG_ENDIAN))
        val buffer = direct(1_600 * 3)
        for (i in 0 until 1_600) {
            val v = Math.round(stereoValue(i) * 8_388_608).toInt()
            buffer.put((v shr 16).toByte()).put((v shr 8).toByte()).put(v.toByte())
        }
        buffer.flip()
        feedAll(tap, buffer)
        assertStereoRamp(recorder.windows.single(), 1e-6f)
    }

    @Test
    fun thirtyTwoBitIntegerIsReadAsInterleavedStereoInEitherByteOrder() {
        for (big in listOf(false, true)) {
            val recorder = Recorder()
            val tap = tap(recorder, pcm(if (big) C.ENCODING_PCM_32BIT_BIG_ENDIAN else C.ENCODING_PCM_32BIT))
            val buffer = direct(1_600 * 4, if (big) ByteOrder.BIG_ENDIAN else ByteOrder.LITTLE_ENDIAN)
            for (i in 0 until 1_600) buffer.putInt(Math.round(stereoValue(i) * 2_147_483_648.0).toInt())
            buffer.flip()
            feedAll(tap, buffer)
            assertStereoRamp(recorder.windows.single(), 1e-6f)
        }
    }

    @Test
    fun floatIsReadAsInterleavedStereoWhateverTheBuffersOrder() {
        for (order in listOf(ByteOrder.LITTLE_ENDIAN, ByteOrder.BIG_ENDIAN)) {
            val recorder = Recorder()
            val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT))
            // The PCM_FLOAT data is little-endian; the ByteBuffer's own order flag must not matter.
            val buffer = direct(1_600 * 4, ByteOrder.LITTLE_ENDIAN)
            for (i in 0 until 1_600) buffer.putFloat(stereoValue(i).toFloat())
            buffer.flip()
            buffer.order(order)
            feedAll(tap, buffer)
            assertStereoRamp(recorder.windows.single(), 1e-6f)
        }
    }

    @Test
    fun bigEndianFloatAndBothDoubleOrdersAreReadAsInterleavedStereo() {
        val cases = listOf(
            C.ENCODING_PCM_FLOAT_BIG_ENDIAN to 4,
            C.ENCODING_PCM_DOUBLE to 8,
            C.ENCODING_PCM_DOUBLE_BIG_ENDIAN to 8,
        )
        for ((encoding, bytes) in cases) {
            val big = encoding != C.ENCODING_PCM_DOUBLE
            val recorder = Recorder()
            val tap = tap(recorder, pcm(encoding))
            val buffer = direct(1_600 * bytes, if (big) ByteOrder.BIG_ENDIAN else ByteOrder.LITTLE_ENDIAN)
            for (i in 0 until 1_600) {
                if (bytes == 4) buffer.putFloat(stereoValue(i).toFloat()) else buffer.putDouble(stereoValue(i))
            }
            buffer.flip()
            feedAll(tap, buffer)
            assertStereoRamp(recorder.windows.single(), 1e-6f)
        }
    }

    @Test
    fun aMonoStreamGivesTheSameSampleOnBothSides() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT, channels = 1))
        val buffer = direct(800 * 4)
        for (n in 0 until 800) buffer.putFloat(n / 1_000f)
        buffer.flip()
        feedAll(tap, buffer)
        val out = recorder.windows.single()
        assertEquals(1_600, out.size)
        for (n in 0 until 800) {
            assertEquals(n / 1_000f, out[2 * n], 0f)
            assertEquals(n / 1_000f, out[2 * n + 1], 0f)
        }
    }

    @Test
    fun sixChannelsMeanTheEvenIndexedIntoLeftAndTheOddIndexedIntoRight() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT, channels = 6))
        val buffer = direct(800 * 6 * 4)
        // Channels 0..5 hold 0, .1, .2, .3, .4, .5: even mean (0 + .2 + .4) / 3 = .2, odd mean (.1 + .3 + .5) / 3 = .3.
        for (i in 0 until 800 * 6) buffer.putFloat((i % 6) / 10f)
        buffer.flip()
        feedAll(tap, buffer)
        val out = recorder.windows.single()
        assertEquals(1_600, out.size)
        for (n in 0 until 800) {
            assertEquals(0.2f, out[2 * n], 1e-6f)
            assertEquals(0.3f, out[2 * n + 1], 1e-6f)
        }
    }

    @Test
    fun threeChannelsMeanChannelsZeroAndTwoIntoLeftAndKeepOneAsRight() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT, channels = 3))
        val buffer = direct(800 * 3 * 4)
        repeat(800) { buffer.putFloat(0.2f).putFloat(0.6f).putFloat(0.4f) }
        buffer.flip()
        feedAll(tap, buffer)
        val out = recorder.windows.single()
        for (n in 0 until 800) {
            assertEquals(0.3f, out[2 * n], 1e-6f)
            assertEquals(0.6f, out[2 * n + 1], 1e-6f)
        }
    }

    @Test
    fun handOffsAreContinuousWhateverTheSplitEvenMidFrameAndMidSample() {
        // 24-bit stereo: 6 bytes per frame; splits of 1, 5, 7 bytes cut samples and frames apart.
        for (split in listOf(1, 5, 7, 6 * 735, 6 * 44_100)) {
            val recorder = Recorder()
            val tap = tap(recorder, pcm(C.ENCODING_PCM_24BIT, rate = 44_100))
            val buffer = direct(44_100 * 6)
            for (frame in 0 until 44_100) {
                for (v in intArrayOf(frame * 2, frame * 2 + 2)) buffer.put(v.toByte()).put((v shr 8).toByte()).put((v shr 16).toByte())
            }
            buffer.flip()
            var position = 0
            while (position < buffer.limit()) {
                val end = minOf(buffer.limit(), position + split)
                tap.consumed(buffer, position, end)
                position = end
            }
            assertEquals("split $split", 60, recorder.windows.size)
            recorder.windows.forEach { assertEquals(2 * 735, it.size) }
            val all = recorder.all()
            assertEquals(2 * 44_100, all.size)
            for (k in 0 until 44_100) {
                assertEquals("split $split frame $k left", (2f * k) / 8_388_608f, all[2 * k], 0f)
                assertEquals("split $split frame $k right", (2f * k + 2) / 8_388_608f, all[2 * k + 1], 0f)
            }
        }
    }

    @Test
    fun handOffsFollowTheSampleCountAt48kHz() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT))
        val second = direct(48_000 * 8)
        while (second.hasRemaining()) second.putFloat(0.1f)
        second.flip()
        feedAll(tap, second)
        assertEquals(60, recorder.windows.size)
        recorder.windows.forEach { assertEquals(2 * 800, it.size) }
        val frame = direct(8)
        frame.putFloat(0.1f).putFloat(0.1f).flip()
        repeat(799) { feedAll(tap, frame) }
        assertEquals(60, recorder.windows.size)
        feedAll(tap, frame)
        assertEquals(61, recorder.windows.size)
    }

    @Test
    fun nothingIsHandedOffWhileInactiveAndASwitchOnStartsWithTheNewAudio() {
        var on = false
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT), on = { on })
        fun frames(count: Int, value: Float) = direct(count * 8).also { b ->
            repeat(count * 2) { b.putFloat(value) }
            b.flip()
        }
        feedAll(tap, frames(48_000, 1f))
        feedAll(tap, frames(500, 1f))
        assertTrue(recorder.windows.isEmpty())
        on = true
        feedAll(tap, frames(800, 0.5f))
        recorder.windows.single().forEach { assertEquals(0.5f, it, 0f) }
        feedAll(tap, frames(300, 0.75f))
        on = false
        feedAll(tap, frames(600, 1f))
        on = true
        feedAll(tap, frames(800, 0.25f))
        assertEquals(2, recorder.windows.size)
        recorder.windows.last().forEach { assertEquals(0.25f, it, 0f) }
    }

    @Test
    fun aFlushDropsThePartialHandOffAndAHalfFrame() {
        val recorder = Recorder()
        val tap = tap(recorder, pcm(C.ENCODING_PCM_FLOAT))
        val ones = direct(700 * 8).also { b -> repeat(1_400) { b.putFloat(1f) }; b.flip() }
        feedAll(tap, ones)
        tap.consumed(ones, 0, 5) // half a frame
        tap.flush()
        val quarter = direct(800 * 8).also { b -> repeat(1_600) { b.putFloat(0.25f) }; b.flip() }
        feedAll(tap, quarter)
        recorder.windows.single().forEach { assertEquals(0.25f, it, 0f) }
    }

    @Test
    fun aNewFormatSizesTheHandOffAtConfigure() {
        val sizes = mutableListOf<Int>()
        val tap = VisualizerPcmTap(tapping = { true }, handOff = { samples, _ -> sizes += samples.size })
        tap.configure(pcm(C.ENCODING_PCM_FLOAT, rate = 48_000), skip = false)
        feedAll(tap, direct(800 * 8))
        tap.configure(pcm(C.ENCODING_PCM_16BIT, rate = 96_000), skip = false)
        feedAll(tap, direct(1_600 * 4))
        assertEquals(listOf(1_600, 3_200), sizes)
    }

    @Test
    fun encodedAndNativeDsdStreamsAreNotTapped() {
        val recorder = Recorder()
        val encoded = VisualizerPcmTap(tapping = { true }, handOff = recorder.handOff)
        encoded.configure(
            Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AC3).setSampleRate(48_000).setChannelCount(2).build(),
            skip = false,
        )
        feedAll(encoded, direct(48_000))
        val dsd = VisualizerPcmTap(tapping = { true }, handOff = recorder.handOff)
        dsd.configure(pcm(C.ENCODING_PCM_16BIT, rate = 88_200, channels = 4), skip = true)
        feedAll(dsd, direct(88_200 * 8))
        assertTrue(recorder.windows.isEmpty())
    }

    /** A sink that consumes at most [take] bytes per call and records the bytes it was given. */
    private class FakeSink(var take: Int) {
        val written = java.io.ByteArrayOutputStream()
        var flushes = 0
        val sink: AudioSink = Proxy.newProxyInstance(
            AudioSink::class.java.classLoader,
            arrayOf(AudioSink::class.java),
        ) { _, method, args ->
            when (method.name) {
                "handleBuffer" -> {
                    val buffer = args[0] as ByteBuffer
                    val count = minOf(take, buffer.remaining())
                    val bytes = ByteArray(count)
                    buffer.get(bytes)
                    written.write(bytes)
                    !buffer.hasRemaining()
                }
                "flush" -> { flushes++; null }
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Long.TYPE -> 0L
                    java.lang.Integer.TYPE -> 0
                    java.lang.Float.TYPE -> 0f
                    else -> null
                }
            }
        } as AudioSink
    }

    @Test
    fun theSinkTapsOnlyWhatItsDelegateConsumedAndLeavesTheBytesAlone() {
        val recorder = Recorder()
        val fake = FakeSink(take = 1_000)
        val sink = OutputEffectsAudioSink(
            fake.sink, DsdOutputGain({ false }, { 0f }), VisualizerPcmTap({ true }, recorder.handOff), nativeDsd = { false },
        )
        sink.configure(AudioSink.AudioSinkConfig.Builder(pcm(C.ENCODING_PCM_16BIT, rate = 44_100)).build())
        val buffer = direct(1_470 * 4)
        for (frame in 0 until 1_470) buffer.putShort(frame.toShort()).putShort(frame.toShort())
        buffer.flip()
        val original = ByteArray(buffer.remaining()).also { buffer.duplicate().get(it) }
        // A full output takes part of the buffer; the renderer hands the same buffer again until it is consumed.
        var calls = 0
        while (!sink.handleBuffer(buffer, 0L, 1)) {
            calls++
            // Only the consumed bytes are tapped: 1000 bytes = 250 frames per call, never a frame twice.
            assertEquals(minOf(1_470, 250 * calls) / 735, recorder.windows.size)
        }
        assertArrayEquals("the delegate gets the bytes unchanged", original, fake.written.toByteArray())
        assertEquals(2, recorder.windows.size)
        val all = recorder.all()
        assertEquals(2 * 1_470, all.size)
        recorder.windows.forEach { assertEquals(2 * 735, it.size) }
        for (k in 0 until 1_470) {
            assertEquals(k / 32_768f, all[2 * k], 0f)
            assertEquals(k / 32_768f, all[2 * k + 1], 0f)
        }
        sink.flush()
        assertEquals(1, fake.flushes)
    }

    @Test
    fun theSinkForwardsUnchangedWhileTheEffectIsOff() {
        val recorder = Recorder()
        val fake = FakeSink(take = Int.MAX_VALUE)
        val sink = OutputEffectsAudioSink(
            fake.sink, DsdOutputGain({ false }, { 0f }), VisualizerPcmTap({ false }, recorder.handOff), nativeDsd = { false },
        )
        sink.configure(AudioSink.AudioSinkConfig.Builder(pcm(C.ENCODING_PCM_FLOAT)).build())
        val buffer = direct(48_000 * 8).also { b -> repeat(96_000) { b.putFloat(it / 96_000f) }; b.flip() }
        val original = ByteArray(buffer.remaining()).also { buffer.duplicate().get(it) }
        assertTrue(sink.handleBuffer(buffer, 0L, 1))
        assertArrayEquals(original, fake.written.toByteArray())
        assertTrue(recorder.windows.isEmpty())
    }

    @Test
    fun theDefaultHandOffSurvivesAMissingRustBridge() {
        // No native library in a JVM test: the UnsatisfiedLinkError is swallowed.
        VisualizerTap.handOff(FloatArray(800), 48_000)
    }
}
