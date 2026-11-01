package com.moemusicplayer.mediaindex

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor.AudioFormat
import androidx.media3.common.audio.AudioProcessor.StreamMetadata
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * The DSD gain (`dsd.gainDb`) at the output stage (ADR 0016). The Rust converter serves DSD as float PCM at a fixed
 * 0 dB because Media3 prebuffers many seconds of it; this processor, after the float converter in
 * [FloatAwareAudioProcessorChain], multiplies the gain in as the samples leave for the output, so a change is heard
 * within the output buffer. It eases toward a changed gain frame by frame with the curve Windows uses
 * ([DsdGainRules], mirror of `player_dsd::gain`), reading the setting from Rust for every buffer, and jumps to it
 * where the output restarts (configure, flush: a new track, a seek, a switch of the DSD form).
 *
 * It is active only for a DSD track converted to PCM ([applies]: `UsbExclusiveEngine.source.dsd` and not
 * `nativeDsd`, which is set before Media3 configures for the track) with float samples; Media3 configures it for every
 * track, so any other track bypasses it. Native DSD passthrough (raw slots) never reaches it: the chain leaves it out.
 */
@UnstableApi
class DsdGainAudioProcessor(
    private val applies: () -> Boolean = { UsbExclusiveEngine.source.let { it.dsd && !it.nativeDsd } },
    private val targetDb: () -> Float = { DsdBridge.nativeDsdGainDb() },
) : BaseAudioProcessor() {
    private var coefficient = 0f
    private var now = 1f
    private var cachedDb = Float.NaN
    private var cachedLinear = 1f

    override fun onConfigure(inputAudioFormat: AudioFormat): AudioFormat =
        if (inputAudioFormat.encoding == C.ENCODING_PCM_FLOAT && applies()) inputAudioFormat else AudioFormat.NOT_SET

    override fun onFlush(streamMetadata: StreamMetadata) {
        coefficient = DsdGainRules.smoothingCoefficient(inputAudioFormat.sampleRate)
        now = target()
    }

    override fun onReset() {
        coefficient = 0f
        now = 1f
        cachedDb = Float.NaN
        cachedLinear = 1f
    }

    private fun target(): Float {
        val db = targetDb()
        if (db != cachedDb) {
            cachedDb = db
            cachedLinear = DsdGainRules.dbToLinear(db)
        }
        return cachedLinear
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val start = inputBuffer.position()
        val end = inputBuffer.limit()
        val size = end - start
        if (size == 0) return
        val target = target()
        val channels = inputAudioFormat.channelCount
        val input = inputBuffer.duplicate().order(ByteOrder.nativeOrder())
        val output = replaceOutputBuffer(size)
        var position = start
        val frameBytes = 4 * channels
        while (position + frameBytes <= end) {
            now = DsdGainRules.step(now, target, coefficient)
            for (channel in 0 until channels) {
                output.putFloat(input.getFloat(position) * now)
                position += 4
            }
        }
        inputBuffer.position(end)
        output.flip()
    }
}
