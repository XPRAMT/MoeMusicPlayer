//! The Rust playback-clock rule and position advance match `tests/fixtures/playback-clock-vectors.json`, which
//! `examples/generate_clock_vectors.rs` generates from them (the TypeScript clock and the Kotlin mirror
//! `PlaybackClockRules.kt` check the same file).
use player_output_rules::clock::{correct, ClockSample, PlaybackClock};
use player_output_rules::position::extrapolate_position_ms;
use serde_json::Value;

#[path = "../examples/generate_clock_vectors.rs"]
mod generate_clock_vectors;

fn vectors() -> Value {
    serde_json::from_str(&std::fs::read_to_string(generate_clock_vectors::vectors_path()).unwrap())
        .unwrap()
}

/// The committed file is exactly what the generator writes (rerun it after changing the rule or a case).
#[test]
fn the_committed_vectors_are_the_generated_ones() {
    let committed = std::fs::read_to_string(generate_clock_vectors::vectors_path())
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        committed == generate_clock_vectors::render(),
        "tests/fixtures/playback-clock-vectors.json is stale: run `cargo run -p player-output-rules --example generate_clock_vectors`"
    );
}

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < 1e-9, "{what}: {a} != {b}");
}

/// Replaying the parsed file (as the other languages do) gives the pinned clocks and estimates.
#[test]
fn the_rule_replays_the_parsed_vectors() {
    let v = vectors();
    for case in v["clock"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut clock: Option<PlaybackClock> = None;
        for step in case["steps"].as_array().unwrap() {
            let s = &step["sample"];
            let sample = ClockSample {
                track_id: s["trackId"].as_str().map(str::to_owned),
                position_ms: s["positionMs"].as_f64().unwrap(),
                playing: s["playing"].as_bool().unwrap(),
                duration_ms: s["durationMs"].as_f64(),
            };
            let at = step["at"].as_f64().unwrap();
            let next = correct(
                clock.as_ref(),
                &sample,
                at,
                step["force"].as_bool().unwrap(),
            );
            let c = &step["clock"];
            close(next.base_ms, c["baseMs"].as_f64().unwrap(), name);
            close(next.rate, c["rate"].as_f64().unwrap(), name);
            close(
                next.converge_until,
                c["convergeUntil"].as_f64().unwrap(),
                name,
            );
            assert_eq!(next.jump_id, c["jumpId"].as_u64().unwrap(), "{name}");
            assert_eq!(
                next.converge_id,
                c["convergeId"].as_u64().unwrap(),
                "{name}"
            );
            for e in step["estimates"].as_array().unwrap() {
                close(
                    next.estimate(e[0].as_f64().unwrap()),
                    e[1].as_f64().unwrap(),
                    name,
                );
            }
            clock = Some(next);
        }
    }
    for a in v["advance"].as_array().unwrap() {
        let got = extrapolate_position_ms(
            a["reportedMs"].as_u64().unwrap(),
            a["atNanos"].as_u64().unwrap(),
            a["nowNanos"].as_u64().unwrap(),
            a["speed"].as_f64().unwrap(),
            a["durationMs"].as_u64(),
            a["playing"].as_bool().unwrap(),
            a["intervalMs"].as_u64().unwrap(),
        );
        assert_eq!(got, a["expected"].as_u64().unwrap(), "{}", a["name"]);
    }
}
