//! The one shared rule for "the output takes these sample rates → play the track at which rate" (Windows exclusive,
//! the Android USB exclusive output and the Android shared output where the app converts; ADR 0063).
//!
//! The track's own rate always comes first. When the output refuses it, the order is: integer multiples of it in the
//! same family (44.1 kHz or 48 kHz), then every standard rate above it (closest first, either family), then the lower
//! ones (closest first). The chosen rate is reached with the shared rubato FFT converter (`player-resample`).
//!
//! The reference implementation: `examples/generate_rate_vectors.rs` writes `tests/fixtures/output-rate-vectors.json`
//! (`cargo run -p player-output-rules --example generate_rate_vectors`); the Kotlin mirror `OutputRateRules.kt` is
//! checked against the same file.

/// The 44.1 kHz family, ascending.
pub const FAMILY_44: [u32; 5] = [44_100, 88_200, 176_400, 352_800, 705_600];
/// The 48 kHz family, ascending.
pub const FAMILY_48: [u32; 4] = [48_000, 96_000, 192_000, 384_000];

/// The rates to try for a track at `native`, best first (see the module docs). Empty for 0 (no rate known).
pub fn candidate_rates(native: u32) -> Vec<u32> {
    if native == 0 {
        return Vec::new();
    }
    let (same, other): (&[u32], &[u32]) = if native.is_multiple_of(44_100) {
        (&FAMILY_44, &FAMILY_48)
    } else {
        (&FAMILY_48, &FAMILY_44)
    };
    let mut rates = vec![native];
    let push = |rate: u32, rates: &mut Vec<u32>| {
        if !rates.contains(&rate) {
            rates.push(rate);
        }
    };
    for &rate in same
        .iter()
        .filter(|&&rate| rate > native && rate % native == 0)
    {
        push(rate, &mut rates);
    }
    let mut higher: Vec<u32> = same
        .iter()
        .chain(other.iter())
        .copied()
        .filter(|&rate| rate > native)
        .collect();
    higher.sort_unstable();
    for rate in higher {
        push(rate, &mut rates);
    }
    let mut lower: Vec<u32> = same
        .iter()
        .chain(other.iter())
        .copied()
        .filter(|&rate| rate < native)
        .collect();
    lower.sort_unstable_by(|a, b| b.cmp(a));
    for rate in lower {
        push(rate, &mut rates);
    }
    rates
}

/// The first of [`candidate_rates`] the output `accepts`, or `None` when it takes none of them.
pub fn choose_rate(native: u32, mut accepts: impl FnMut(u32) -> bool) -> Option<u32> {
    candidate_rates(native)
        .into_iter()
        .find(|&rate| accepts(rate))
}

/// [`choose_rate`] for an output that lists the rates it takes.
pub fn choose_rate_from(native: u32, accepted: &[u32]) -> Option<u32> {
    choose_rate(native, |rate| accepted.contains(&rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_tried_native_first_then_same_family_multiples_then_the_other_family_then_lower() {
        assert_eq!(
            candidate_rates(44_100),
            [44_100, 88_200, 176_400, 352_800, 705_600, 48_000, 96_000, 192_000, 384_000]
        );
        assert_eq!(
            candidate_rates(96_000),
            [96_000, 192_000, 384_000, 176_400, 352_800, 705_600, 88_200, 48_000, 44_100]
        );
        // A rate outside both families is tried first, then its exact multiples (3x, 6x), then the standard rates.
        assert_eq!(
            candidate_rates(32_000)[..4],
            [32_000, 96_000, 192_000, 384_000]
        );
        assert_eq!(candidate_rates(22_050)[1], 44_100);
        assert!(candidate_rates(0).is_empty());
    }

    #[test]
    fn the_first_accepted_candidate_is_chosen() {
        assert_eq!(choose_rate_from(44_100, &[44_100, 48_000]), Some(44_100));
        assert_eq!(choose_rate_from(44_100, &[96_000, 192_000]), Some(96_000));
        // A Bluetooth codec up to 96 kHz: 176.4 kHz goes to the highest rate it takes.
        assert_eq!(
            choose_rate_from(176_400, &[44_100, 48_000, 88_200, 96_000]),
            Some(96_000)
        );
        assert_eq!(choose_rate_from(96_000, &[44_100]), Some(44_100));
        assert_eq!(choose_rate_from(44_100, &[]), None);
        assert_eq!(choose_rate_from(0, &[48_000]), None);
    }
}
