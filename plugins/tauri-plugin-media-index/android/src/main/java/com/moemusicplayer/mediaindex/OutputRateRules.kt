package com.moemusicplayer.mediaindex

/**
 * Mirror of `player_output_rules::rates` (ADR 0063): the one rule for "the output takes these sample rates → play the
 * track at which rate", shared with Windows exclusive and the Android USB exclusive output. The track's own rate first;
 * when the output refuses it, integer multiples in the same family (44.1 kHz or 48 kHz), then every standard rate above
 * it (closest first), then the lower ones (closest first). Checked against `tests/fixtures/output-rate-vectors.json`,
 * which the Rust reference generates.
 */
internal object OutputRateRules {
    val FAMILY_44 = intArrayOf(44_100, 88_200, 176_400, 352_800, 705_600)
    val FAMILY_48 = intArrayOf(48_000, 96_000, 192_000, 384_000)

    /** The rates to try for a track at [native], best first; empty for an unknown (non-positive) rate. */
    fun candidateRates(native: Int): List<Int> {
        if (native <= 0) return emptyList()
        val (same, other) = if (native % 44_100 == 0) FAMILY_44 to FAMILY_48 else FAMILY_48 to FAMILY_44
        val rates = ArrayList<Int>()
        fun push(rate: Int) {
            if (rate !in rates) rates.add(rate)
        }
        push(native)
        same.filter { it > native && it % native == 0 }.forEach(::push)
        (same + other).filter { it > native }.sorted().forEach(::push)
        (same + other).filter { it < native }.sortedDescending().forEach(::push)
        return rates
    }

    /** The first of [candidateRates] the output [accepts], or null when it takes none of them. */
    fun chooseRate(native: Int, accepts: (Int) -> Boolean): Int? = candidateRates(native).firstOrNull(accepts)

    /** [chooseRate] for an output that lists the rates it takes. */
    fun chooseRateFrom(native: Int, accepted: Collection<Int>): Int? = chooseRate(native) { it in accepted }
}
