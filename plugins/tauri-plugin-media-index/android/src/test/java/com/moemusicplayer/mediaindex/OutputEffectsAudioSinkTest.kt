package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.exoplayer.audio.AudioSink
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * The Android output stage (ADR 0016, ADR 0056): the DSD gain at the sink input with the shared curve
 * (`tests/fixtures/dsd-gain-vectors.json`), partial consumption, untouched passthrough and the order gain -> tap.
 */
class OutputEffectsAudioSinkTest {
    private val vectors: JSONObject by lazy {
        var dir: File? = File("").absoluteFile
        while (dir != null && !File(dir, "tests/fixtures/dsd-gain-vectors.json").exists()) dir = dir.parentFile
        JSONObject(File(dir!!, "tests/fixtures/dsd-gain-vectors.json").readText())
    }

    private val tolerance = 1e-6f

    private fun JSONObject.float(key: String): Float = getDouble(key).toFloat()

    /**
     * A sink that consumes at most [take] bytes per call, records the bytes and the buffer objects it was given, and,
     * like `DefaultAudioSink`, insists on the same buffer object until it consumed it.
     */
    private class FakeSink(var take: Int) {
        val written = java.io.ByteArrayOutputStream()
        val received = mutableListOf<ByteBuffer>()
        var held: ByteBuffer? = null
        var flushes = 0
        val sink: AudioSink = Proxy.newProxyInstance(
            AudioSink::class.java.classLoader,
            arrayOf(AudioSink::class.java),
        ) { _, method, args ->
            when (method.name) {
                "handleBuffer" -> {
                    val buffer = args[0] as ByteBuffer
                    held?.let { assertSame("the same buffer until it is consumed", it, buffer) }
                    received += buffer
                    val count = minOf(take, buffer.remaining())
                    val bytes = ByteArray(count)
                    buffer.get(bytes)
                    written.write(bytes)
                    val done = !buffer.hasRemaining()
                    held = if (done) null else buffer
                    done
                }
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

    private fun format(rate: Int, channels: Int, encoding: Int = C.ENCODING_PCM_FLOAT): AudioSink.AudioSinkConfig =
        AudioSink.AudioSinkConfig.Builder(
            Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(encoding)
                .setSampleRate(rate).setChannelCount(channels).build(),
        ).build()

    private fun floats(samples: FloatArray): ByteBuffer {
        val buffer = ByteBuffer.allocateDirect(samples.size * 4).order(ByteOrder.nativeOrder())
        samples.forEach(buffer::putFloat)
        buffer.flip()
        return buffer
    }

    private fun bytesOf(buffer: ByteBuffer): ByteArray = ByteArray(buffer.remaining()).also { buffer.duplicate().get(it) }

    /** Plays [buffer] to the end the way the renderer does: the same buffer again until the sink took all of it. */
    private fun play(sink: AudioSink, buffer: ByteBuffer, fake: FakeSink) {
        val start = buffer.position()
        val writtenBefore = fake.written.size()
        while (!sink.handleBuffer(buffer, 0L, 1)) {
            // The input advanced by exactly what the wrapped sink consumed.
            assertEquals(start + fake.written.size() - writtenBefore, buffer.position())
        }
        assertFalse(buffer.hasRemaining())
        assertEquals(buffer.limit() - start, fake.written.size() - writtenBefore)
    }

    private class Setup(rate: Int, channels: Int, var db: Float, take: Int = Int.MAX_VALUE, applies: Boolean = true) {
        val fake = FakeSink(take)
        val recorder = mutableListOf<Float>()
        var tapOn = false
        val sink = OutputEffectsAudioSink(
            fake.sink,
            DsdOutputGain(applies = { applies }, targetDb = { db }),
            VisualizerPcmTap({ tapOn }, { samples, _ -> samples.forEach { recorder += it } }),
            nativeDsd = { false },
        )

        init {
            sink.configure(
                AudioSink.AudioSinkConfig.Builder(
                    Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(C.ENCODING_PCM_FLOAT)
                        .setSampleRate(rate).setChannelCount(channels).build(),
                ).build(),
            )
        }
    }

    private val rampName = Regex("""^(-?[\d.]+) dB to (-?[\d.]+) dB at (\d+) Hz$""")

    @Test
    fun theSinkFollowsTheSharedRampsAcrossBuffers() {
        val ramps = vectors.getJSONArray("ramps")
        assertTrue(ramps.length() >= 9)
        for (r in 0 until ramps.length()) {
            val ramp = ramps.getJSONObject(r)
            val name = ramp.getString("name")
            val (fromDb, toDb, rate) = rampName.matchEntire(name)!!.destructured
            assertEquals(name, ramp.getInt("rate"), rate.toInt())
            assertEquals(name, ramp.float("from"), DsdGainRules.dbToLinear(fromDb.toFloat()), tolerance)
            assertEquals(name, ramp.float("to"), DsdGainRules.dbToLinear(toDb.toFloat()), tolerance)
            val checkpoints = ramp.getJSONArray("checkpoints")
            val expectedAt = HashMap<Int, Float>()
            for (i in 0 until checkpoints.length()) {
                val c = checkpoints.getJSONObject(i)
                expectedAt[c.getInt("frame")] = c.float("gain")
            }
            val frames = maxOf(expectedAt.keys.max(), ramp.getInt("settleFrame")) + 10
            // Stereo, left 1 and right -0.5: the output is the gain curve itself, one step per frame.
            val setup = Setup(rate.toInt(), 2, fromDb.toFloat())
            setup.db = toDb.toFloat()
            val chunk = rate.toInt() / 10
            var sent = 0
            while (sent < frames) {
                val count = minOf(chunk, frames - sent)
                play(setup.sink, floats(FloatArray(count * 2) { if (it % 2 == 0) 1f else -0.5f }), setup.fake)
                sent += count
            }
            val out = setup.fake.floats()
            var gain = DsdGainRules.dbToLinear(fromDb.toFloat())
            val target = DsdGainRules.dbToLinear(toDb.toFloat())
            val coefficient = DsdGainRules.smoothingCoefficient(rate.toInt())
            for (frame in 1..frames) {
                gain = DsdGainRules.step(gain, target, coefficient)
                val left = out[2 * (frame - 1)]
                assertEquals("$name frame $frame", gain, left, 0f)
                assertEquals("$name frame $frame right", -0.5f * gain, out[2 * (frame - 1) + 1], 0f)
                expectedAt[frame]?.let { assertEquals("$name checkpoint $frame", it, left, tolerance) }
            }
            assertEquals(name, ramp.float("settled"), out[out.size - 2], tolerance)
        }
    }

    @Test
    fun aFlushAtTheSinkJumpsToTheTarget() {
        val cases = vectors.getJSONArray("flush")
        for (k in 0 until cases.length()) {
            val case = cases.getJSONObject(k)
            val setup = Setup(case.getInt("rate"), 1, case.float("startDb"))
            val events = case.getJSONArray("events")
            for (i in 0 until events.length()) {
                val e = events.getJSONObject(i)
                setup.db = e.float("targetDb")
                when (e.getString("op")) {
                    "step" -> play(setup.sink, floats(FloatArray(e.getInt("frames")) { 1f }), setup.fake)
                    // One more frame after the flush shows the gain it jumped to (a step at the target is a no-op).
                    "flush" -> {
                        setup.sink.flush()
                        play(setup.sink, floats(floatArrayOf(1f)), setup.fake)
                    }
                    else -> error("unknown op")
                }
                assertEquals("${case.getString("name")} $e", e.float("gain"), setup.fake.floats().last(), tolerance)
            }
        }
    }

    @Test
    fun partialConsumptionScalesEveryInputByteExactlyOnce() {
        for (take in listOf(1, 7, 333)) {
            val setup = Setup(176_400, 2, 3f, take = take)
            setup.db = 0f
            val inputs = mutableListOf<Float>()
            var scaledBuffer: ByteBuffer? = null
            for (b in 0 until 4) {
                val samples = FloatArray(1_000 * 2) { (it + b * 7) % 97 / 97f - 0.5f }
                inputs += samples.toList()
                val buffer = floats(samples)
                val original = bytesOf(buffer)
                setup.fake.received.clear()
                play(setup.sink, buffer, setup.fake)
                // The input's bytes are never changed, and the wrapped sink got one preallocated buffer every time.
                buffer.position(0)
                assertArrayEquals("take $take", original, bytesOf(buffer))
                val distinct = setup.fake.received.distinct()
                assertEquals("take $take", 1, distinct.size)
                assertNotSame(buffer, distinct.single())
                scaledBuffer?.let { assertSame("take $take: reused, not reallocated", it, distinct.single()) }
                scaledBuffer = distinct.single()
            }
            val out = setup.fake.floats()
            assertEquals(inputs.size, out.size)
            var gain = DsdGainRules.dbToLinear(3f)
            val coefficient = DsdGainRules.smoothingCoefficient(176_400)
            for (frame in 0 until inputs.size / 2) {
                gain = DsdGainRules.step(gain, 1f, coefficient)
                assertEquals("take $take frame $frame", inputs[2 * frame] * gain, out[2 * frame], 0f)
                assertEquals("take $take frame $frame", inputs[2 * frame + 1] * gain, out[2 * frame + 1], 0f)
            }
        }
    }

    @Test
    fun aLargerBufferGrowsTheScaledBufferOnce() {
        val setup = Setup(176_400, 2, 3f)
        play(setup.sink, floats(FloatArray(200) { 0.5f }), setup.fake)
        val small = setup.fake.received.last()
        play(setup.sink, floats(FloatArray(2_000) { 0.5f }), setup.fake)
        val large = setup.fake.received.last()
        assertNotSame(small, large)
        play(setup.sink, floats(FloatArray(200) { 0.5f }), setup.fake)
        play(setup.sink, floats(FloatArray(2_000) { 0.5f }), setup.fake)
        assertSame(large, setup.fake.received[setup.fake.received.size - 2])
        assertSame(large, setup.fake.received.last())
    }

    @Test
    fun unityGainHandsOnTheInputItselfEvenIfTheGainChangesMidBuffer() {
        val setup = Setup(176_400, 2, 0f, take = 100)
        val buffer = floats(FloatArray(1_000) { it / 1_000f })
        val original = bytesOf(buffer)
        assertFalse(setup.sink.handleBuffer(buffer, 0L, 1))
        // The setting changes while the sink still holds the input: the rest goes unscaled, as the buffer began.
        setup.db = 3f
        while (!setup.sink.handleBuffer(buffer, 0L, 1)) Unit
        assertTrue(setup.fake.received.all { it === buffer })
        assertArrayEquals(original, setup.fake.written.toByteArray())
        // The next buffer gets the new gain.
        val next = floats(FloatArray(2) { 1f })
        play(setup.sink, next, setup.fake)
        assertNotSame(next, setup.fake.received.last())
        assertTrue(setup.fake.floats().last() > 1f)
    }

    @Test
    fun otherTracksNativeDsdAndNonFloatAreUntouched() {
        // A track that is not converted DSD (a FLAC, or native DSD: `applies` is false for both).
        val other = Setup(176_400, 2, 3f, applies = false)
        val buffer = floats(FloatArray(1_000) { it / 1_000f })
        val original = bytesOf(buffer)
        play(other.sink, buffer, other.fake)
        assertTrue(other.fake.received.all { it === buffer })
        assertArrayEquals(original, other.fake.written.toByteArray())
        // Converted DSD whose sink input is not float (not the converter's output): not scaled either.
        val gain = DsdOutputGain(applies = { true }, targetDb = { 3f })
        gain.configure(Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(C.ENCODING_PCM_16BIT)
            .setSampleRate(44_100).setChannelCount(2).build())
        assertFalse(gain.enabled)
        val pcm16 = ByteBuffer.allocateDirect(8)
        assertSame(pcm16, gain.output(pcm16))
    }

    @Test
    fun theTapSeesTheScaledSamples() {
        val setup = Setup(48_000, 2, 6f)
        setup.tapOn = true
        play(setup.sink, floats(FloatArray(800 * 2) { 0.5f }), setup.fake)
        val at6 = DsdGainRules.dbToLinear(6f)
        assertEquals(2 * 800, setup.recorder.size) // interleaved L, R
        setup.recorder.forEach { assertEquals(0.5f * at6, it, 0f) }
    }

    @Test
    fun flushAndConfigureDropAPartlyConsumedBufferAndJumpToTheTarget() {
        val setup = Setup(176_400, 1, 3f, take = 40)
        val buffer = floats(FloatArray(100) { 1f })
        assertFalse(setup.sink.handleBuffer(buffer, 0L, 1))
        assertEquals(40, buffer.position())
        // A seek: the rest of that buffer is dropped, and the new one starts at the (changed) setting.
        setup.db = 6f
        setup.sink.flush()
        setup.fake.take = Int.MAX_VALUE
        play(setup.sink, floats(floatArrayOf(1f, 1f)), setup.fake)
        val at6 = DsdGainRules.dbToLinear(6f)
        assertEquals(at6, setup.fake.floats().last(), 0f)
        // A new track (configure) mid-ramp jumps too.
        setup.db = 0f
        play(setup.sink, floats(FloatArray(10) { 1f }), setup.fake)
        assertTrue(setup.fake.floats().last() < at6)
        setup.sink.configure(format(176_400, 1))
        setup.fake.received.clear()
        val unity = floats(floatArrayOf(1f, 1f))
        play(setup.sink, unity, setup.fake)
        // Settled at 0 dB: the input itself goes through.
        assertSame(unity, setup.fake.received.single())
    }
}
