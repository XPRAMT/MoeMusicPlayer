//! The Rust rules match `tests/fixtures/output-retry-vectors.json`, which `examples/generate_vectors.rs` generates
//! from them (the Kotlin mirror checks the same file).
use player_output_rules::*;
use serde_json::Value;

#[path = "../examples/generate_vectors.rs"]
mod generate_vectors;

/// The committed file is exactly what the generator writes (rerun it after changing a rule or a case).
#[test]
fn the_committed_vectors_are_the_generated_ones() {
    let committed = std::fs::read_to_string(generate_vectors::vectors_path())
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        committed == generate_vectors::render(),
        "tests/fixtures/output-retry-vectors.json is stale: run `cargo run -p player-output-rules --example generate_vectors`"
    );
}

fn vectors() -> Value {
    serde_json::from_str(&std::fs::read_to_string(generate_vectors::vectors_path()).unwrap())
        .unwrap()
}

fn parse_failure(v: &Value) -> FailureClass {
    FailureClass::parse(v.as_str().unwrap()).unwrap()
}

fn same_action(actual: Action, expected: &Value, what: &str) {
    assert_eq!(
        actual.name(),
        expected["action"].as_str().unwrap(),
        "{what}"
    );
    assert_eq!(actual.delay_ms(), expected["delayMs"].as_u64(), "{what}");
}

#[test]
fn constants_match() {
    let v = vectors();
    assert_eq!(v["constants"]["minGapMs"].as_u64(), Some(MIN_GAP_MS));
    assert_eq!(v["constants"]["settleMs"].as_u64(), Some(SETTLE_MS));
    assert_eq!(
        v["constants"]["maxAutoFailures"].as_u64(),
        Some(u64::from(MAX_AUTO_FAILURES))
    );
}

#[test]
fn decide_matches_the_shared_vectors() {
    let v = vectors();
    let cases = v["decide"].as_array().unwrap();
    assert!(cases.len() >= 11);
    for c in cases {
        let input = DecideInput {
            trigger: Trigger::parse(c["trigger"].as_str().unwrap()).unwrap(),
            failure: parse_failure(&c["failure"]),
            target_present: c["targetPresent"].as_bool(),
            target_changed: c["targetChanged"].as_bool().unwrap(),
            ms_since_trigger: c["msSinceTrigger"].as_u64().unwrap(),
            ms_since_last_attempt: c["msSinceLastAttempt"].as_u64(),
            attempts_for_trigger: c["attemptsForTrigger"].as_u64().unwrap() as u32,
            auto_failures_in_row: c["autoFailuresInRow"].as_u64().unwrap() as u32,
        };
        same_action(decide(&input), &c["expected"], &c.to_string());
    }
}

#[test]
fn scenarios_match_the_shared_vectors() {
    let v = vectors();
    for sc in v["scenarios"].as_array().unwrap() {
        let mut tracker = RetryTracker::new();
        let expected = sc["expected"].as_array().unwrap();
        for (e, exp) in sc["events"].as_array().unwrap().iter().zip(expected) {
            let what = format!("{} {e}", sc["name"]);
            let now = e["nowMs"].as_u64().unwrap();
            match e["op"].as_str().unwrap() {
                "trigger" => {
                    tracker.on_trigger(
                        Trigger::parse(e["trigger"].as_str().unwrap()).unwrap(),
                        now,
                        parse_failure(&e["failure"]),
                        e["targetPresent"].as_bool(),
                        e["targetChanged"].as_bool().unwrap(),
                    );
                    assert_eq!(
                        u64::from(tracker.auto_failures_in_row()),
                        exp["autoFailures"].as_u64().unwrap(),
                        "{what}"
                    );
                }
                "poll" => same_action(tracker.poll(now), exp, &what),
                "attempt" => {
                    tracker.on_attempt(e["ok"].as_bool().unwrap(), now);
                    assert_eq!(
                        u64::from(tracker.auto_failures_in_row()),
                        exp["autoFailures"].as_u64().unwrap(),
                        "{what}"
                    );
                }
                other => panic!("unknown op {other}"),
            }
        }
    }
}
