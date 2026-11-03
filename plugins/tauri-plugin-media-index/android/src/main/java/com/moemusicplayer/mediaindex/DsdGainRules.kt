package com.moemusicplayer.mediaindex

import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.pow

/**
 * Kotlin mirror of `crates/player-dsd/src/gain.rs`: the DSD gain curve both platforms share (ADR 0016). Windows applies
 * it while converting, Android at the output stage ([DsdOutputGain] in [OutputEffectsAudioSink]); the curve, the constants and the `f32`
 * arithmetic are the same, so a change sounds the same. `tests/fixtures/dsd-gain-vectors.json` is checked by both
 * (`DsdGainVectorsTest`).
 */
object DsdGainRules {
    /** Time constant of the easing toward a changed gain. */
    const val GAIN_SMOOTHING_SECONDS = 0.3

    /** The eased gain jumps to the target in one step once the remaining difference is at most this many dB. */
    const val GAIN_SNAP_DB = 0.05f

    /** [GAIN_SNAP_DB] as a relative linear tolerance, `10^(GAIN_SNAP_DB / 20) - 1` (the same `f32` literal as Rust). */
    const val GAIN_SNAP_RELATIVE = 0.005773063f

    /** Linear factor of a gain in dB. */
    fun dbToLinear(db: Float): Float = 10f.pow(db / 20f)

    /** Per-frame coefficient of the one-pole smoothing at [rate] frames per second (computed in double, as Rust). */
    fun smoothingCoefficient(rate: Int): Float = (1.0 - exp(-1.0 / (GAIN_SMOOTHING_SECONDS * rate))).toFloat()

    /** One frame of easing from the linear gain [now] toward [target] (a no-op once they match). */
    fun step(now: Float, target: Float, coefficient: Float): Float {
        if (now == target) return now
        if (target > 0f && abs(now - target) <= target * GAIN_SNAP_RELATIVE) return target
        return now + (target - now) * coefficient
    }
}
