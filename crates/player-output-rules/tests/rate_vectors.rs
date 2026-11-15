//! The Rust rate rule matches `tests/fixtures/output-rate-vectors.json`, which `examples/generate_rate_vectors.rs`
//! generates from it (the Kotlin mirror `OutputRateRules.kt` checks the same file).
use player_output_rules::rates::{candidate_rates, choose_rate_from, FAMILY_44, FAMILY_48};
use serde_json::Value;

#[path = "../examples/generate_rate_vectors.rs"]
mod generate_rate_vectors;

fn rates(value: &Value) -> Vec<u32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|rate| rate.as_u64().unwrap() as u32)
        .collect()
}

fn vectors() -> Value {
    serde_json::from_str(&std::fs::read_to_string(generate_rate_vectors::vectors_path()).unwrap())
        .unwrap()
}

/// The committed file is exactly what the generator writes (rerun it after changing the rule or a case).
#[test]
fn the_committed_vectors_are_the_generated_ones() {
    let committed = std::fs::read_to_string(generate_rate_vectors::vectors_path())
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        committed == generate_rate_vectors::render(),
        "tests/fixtures/output-rate-vectors.json is stale: run `cargo run -p player-output-rules --example generate_rate_vectors`"
    );
}

#[test]
fn the_rule_matches_the_shared_vectors() {
    let v = vectors();
    assert_eq!(rates(&v["family44"]), FAMILY_44);
    assert_eq!(rates(&v["family48"]), FAMILY_48);
    let candidates = v["candidates"].as_array().unwrap();
    assert!(candidates.len() >= 10);
    for case in candidates {
        let native = case["native"].as_u64().unwrap() as u32;
        assert_eq!(candidate_rates(native), rates(&case["rates"]), "{native}");
    }
    let choose = v["choose"].as_array().unwrap();
    assert!(choose.len() >= 10);
    for case in choose {
        let native = case["native"].as_u64().unwrap() as u32;
        let chosen = case["chosen"].as_u64().map(|rate| rate as u32);
        assert_eq!(
            choose_rate_from(native, &rates(&case["accepted"])),
            chosen,
            "{}",
            case["name"]
        );
    }
}
