//! Regenerates `tests/fixtures/output-retry-vectors.json` from the Rust rules (the reference implementation).
//! The same file is checked by `tests/shared_vectors.rs` (Rust, which also checks that this generator reproduces it
//! byte for byte) and `OutputRetryVectorsTest.kt` (Android).
//! Usage: `cargo run -p player-output-rules --example generate_vectors`
//!
//! The output is `JSON.stringify(vectors, null, 1)` style: one-space indent, integers only.

use player_output_rules::*;

/// A JSON value with ordered keys.
pub enum J {
    Null,
    Bool(bool),
    Int(u64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(&'static str, J)>),
}

fn s(x: &str) -> J {
    J::Str(x.to_owned())
}
fn opt_int(x: Option<u64>) -> J {
    x.map_or(J::Null, J::Int)
}
fn opt_bool(x: Option<bool>) -> J {
    x.map_or(J::Null, J::Bool)
}

fn write(value: &J, depth: usize, out: &mut String) {
    let pad = |d: usize| " ".repeat(d);
    match value {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Int(x) => out.push_str(&x.to_string()),
        J::Str(x) => out.push_str(&format!("\"{x}\"")),
        J::Arr(items) if items.is_empty() => out.push_str("[]"),
        J::Arr(items) => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&pad(depth + 1));
                write(item, depth + 1, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(depth));
            out.push(']');
        }
        J::Obj(fields) => {
            out.push_str("{\n");
            for (i, (key, item)) in fields.iter().enumerate() {
                out.push_str(&pad(depth + 1));
                out.push_str(&format!("\"{key}\": "));
                write(item, depth + 1, out);
                out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(depth));
            out.push('}');
        }
    }
}

fn expected(action: Action) -> J {
    J::Obj(vec![
        ("action", s(action.name())),
        ("delayMs", opt_int(action.delay_ms())),
    ])
}

#[allow(clippy::too_many_arguments)]
fn case(
    name: &'static str,
    trigger: Trigger,
    failure: FailureClass,
    target_present: Option<bool>,
    target_changed: bool,
    ms_since_trigger: u64,
    ms_since_last_attempt: Option<u64>,
    attempts_for_trigger: u32,
    auto_failures_in_row: u32,
) -> J {
    let input = DecideInput {
        trigger,
        failure,
        target_present,
        target_changed,
        ms_since_trigger,
        ms_since_last_attempt,
        attempts_for_trigger,
        auto_failures_in_row,
    };
    J::Obj(vec![
        ("name", s(name)),
        ("trigger", s(trigger.as_str())),
        ("failure", s(failure.as_str())),
        ("targetPresent", opt_bool(target_present)),
        ("targetChanged", J::Bool(target_changed)),
        ("msSinceTrigger", J::Int(ms_since_trigger)),
        ("msSinceLastAttempt", opt_int(ms_since_last_attempt)),
        (
            "attemptsForTrigger",
            J::Int(u64::from(attempts_for_trigger)),
        ),
        ("autoFailuresInRow", J::Int(u64::from(auto_failures_in_row))),
        ("expected", expected(decide(&input))),
    ])
}

enum Event {
    Trigger(Trigger, u64, FailureClass, Option<bool>, bool),
    Poll(u64),
    Attempt(bool, u64),
}

/// Runs the events through the tracker; each event records its result (`poll`: the action, the others: the
/// automatic-failure counter afterwards).
fn scenario(name: &'static str, events: &[Event]) -> J {
    let mut tracker = RetryTracker::new();
    let mut json_events = Vec::new();
    let mut results = Vec::new();
    for event in events {
        match *event {
            Event::Trigger(trigger, now, failure, present, changed) => {
                tracker.on_trigger(trigger, now, failure, present, changed);
                json_events.push(J::Obj(vec![
                    ("op", s("trigger")),
                    ("trigger", s(trigger.as_str())),
                    ("nowMs", J::Int(now)),
                    ("failure", s(failure.as_str())),
                    ("targetPresent", opt_bool(present)),
                    ("targetChanged", J::Bool(changed)),
                ]));
                results.push(J::Obj(vec![(
                    "autoFailures",
                    J::Int(u64::from(tracker.auto_failures_in_row())),
                )]));
            }
            Event::Poll(now) => {
                json_events.push(J::Obj(vec![("op", s("poll")), ("nowMs", J::Int(now))]));
                results.push(expected(tracker.poll(now)));
            }
            Event::Attempt(ok, now) => {
                tracker.on_attempt(ok, now);
                json_events.push(J::Obj(vec![
                    ("op", s("attempt")),
                    ("ok", J::Bool(ok)),
                    ("nowMs", J::Int(now)),
                ]));
                results.push(J::Obj(vec![(
                    "autoFailures",
                    J::Int(u64::from(tracker.auto_failures_in_row())),
                )]));
            }
        }
    }
    J::Obj(vec![
        ("name", s(name)),
        ("events", J::Arr(json_events)),
        ("expected", J::Arr(results)),
    ])
}

pub fn render() -> String {
    use FailureClass::{None as NoFail, Permanent, Transient};
    use Trigger::*;
    let decide_cases = vec![
        case(
            "resume transient retries now",
            Resume,
            Transient,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "resume permanent, target unchanged stops",
            Resume,
            Permanent,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "devicesChanged transient waits the settle time",
            DevicesChanged,
            Transient,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "devicesChanged transient waits the gap since the last attempt",
            DevicesChanged,
            Transient,
            None,
            false,
            600,
            Some(400),
            0,
            0,
        ),
        case(
            "devicesChanged transient, 3 auto failures in a row stops",
            DevicesChanged,
            Transient,
            None,
            false,
            600,
            None,
            0,
            3,
        ),
        case(
            "devicesChanged transient, target absent stops",
            DevicesChanged,
            Transient,
            Some(false),
            false,
            600,
            None,
            0,
            0,
        ),
        case(
            "settingChanged permanent retries now",
            SettingChanged,
            Permanent,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "devicesChanged permanent, target changed, settled retries now",
            DevicesChanged,
            Permanent,
            None,
            true,
            800,
            None,
            0,
            0,
        ),
        case(
            "routeChanged already attempted stops",
            RouteChanged,
            Transient,
            None,
            false,
            800,
            Some(300),
            1,
            0,
        ),
        case(
            "deviceFreed transient waits the rest of the settle time",
            DeviceFreed,
            Transient,
            None,
            false,
            100,
            None,
            0,
            0,
        ),
        case(
            "failure none stops",
            Resume,
            NoFail,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "newTrack permanent retries now",
            NewTrack,
            Permanent,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "permissionGranted permanent, target unchanged stops",
            PermissionGranted,
            Permanent,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "permissionGranted transient retries now even after auto failures",
            PermissionGranted,
            Transient,
            Some(true),
            false,
            0,
            Some(10),
            0,
            5,
        ),
        case(
            "resume with target absent stops",
            Resume,
            Transient,
            Some(false),
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "routeChanged transient exactly settled and spaced retries now",
            RouteChanged,
            Transient,
            Some(true),
            false,
            500,
            Some(1000),
            0,
            2,
        ),
        case(
            "routeChanged transient, long wait is the gap",
            RouteChanged,
            Transient,
            None,
            false,
            500,
            Some(100),
            0,
            0,
        ),
        case(
            "deviceFreed permanent, target unchanged stops",
            DeviceFreed,
            Permanent,
            None,
            false,
            900,
            None,
            0,
            0,
        ),
        case(
            "devicesChanged transient, 2 failures still allowed",
            DevicesChanged,
            Transient,
            None,
            false,
            700,
            Some(2000),
            0,
            2,
        ),
        case(
            "streamSlowed transient waits the settle time",
            StreamSlowed,
            Transient,
            None,
            false,
            0,
            None,
            0,
            0,
        ),
        case(
            "streamSlowed transient waits the gap after the last reopen",
            StreamSlowed,
            Transient,
            None,
            false,
            500,
            Some(300),
            0,
            0,
        ),
        case(
            "streamSlowed transient settled and spaced retries now",
            StreamSlowed,
            Transient,
            None,
            false,
            500,
            Some(5000),
            0,
            0,
        ),
        case(
            "streamSlowed already attempted stops",
            StreamSlowed,
            Transient,
            None,
            false,
            2000,
            Some(1500),
            1,
            0,
        ),
        case(
            "streamSlowed after 3 automatic failures stops",
            StreamSlowed,
            Transient,
            None,
            false,
            700,
            None,
            0,
            3,
        ),
    ];

    let burst = scenario(
        "four device notifications within 100 ms are one attempt",
        &[
            Event::Trigger(DevicesChanged, 0, Transient, None, false),
            Event::Trigger(DevicesChanged, 30, Transient, None, false),
            Event::Trigger(DevicesChanged, 60, Transient, None, false),
            Event::Trigger(DevicesChanged, 100, Transient, None, false),
            Event::Poll(100),
            Event::Poll(499),
            Event::Poll(500),
            Event::Attempt(false, 500),
            Event::Poll(501),
            Event::Poll(2000),
        ],
    );
    let resume = scenario(
        "resume after 3 auto failures retries and resets the counter",
        &[
            Event::Trigger(DevicesChanged, 0, Transient, None, false),
            Event::Poll(500),
            Event::Attempt(false, 500),
            Event::Trigger(DevicesChanged, 2000, Transient, None, false),
            Event::Poll(2500),
            Event::Attempt(false, 2500),
            Event::Trigger(DevicesChanged, 4000, Transient, None, false),
            Event::Poll(4500),
            Event::Attempt(false, 4500),
            Event::Trigger(DevicesChanged, 6000, Transient, None, false),
            Event::Poll(6500),
            Event::Trigger(Resume, 7000, Transient, None, false),
            Event::Poll(7000),
            Event::Attempt(false, 7000),
            Event::Poll(7001),
        ],
    );
    let spacing = scenario(
        "a trigger right after an attempt waits for the minimum gap",
        &[
            Event::Trigger(RouteChanged, 0, Transient, None, false),
            Event::Poll(500),
            Event::Attempt(false, 500),
            Event::Trigger(DeviceFreed, 700, Transient, None, false),
            Event::Poll(700),
            Event::Poll(1200),
            Event::Poll(1500),
            Event::Attempt(true, 1500),
            Event::Poll(1501),
        ],
    );
    let late = scenario(
        "a trigger after the settle time is a new attempt",
        &[
            Event::Trigger(DevicesChanged, 0, Transient, None, false),
            Event::Trigger(DevicesChanged, 600, Transient, None, false),
            Event::Poll(600),
            Event::Poll(1100),
        ],
    );

    let slowed = scenario(
        "a slowed stream reopens once, a second slowdown right after waits the gap",
        &[
            Event::Trigger(StreamSlowed, 10_000, Transient, None, false),
            Event::Poll(10_000),
            Event::Poll(10_500),
            Event::Attempt(true, 10_500),
            Event::Poll(10_501),
            Event::Trigger(StreamSlowed, 10_600, Transient, None, false),
            Event::Poll(10_600),
            Event::Poll(11_500),
        ],
    );

    let root = J::Obj(vec![
        (
            "note",
            s("Generated by crates/player-output-rules/examples/generate_vectors.rs; do not edit by hand."),
        ),
        (
            "constants",
            J::Obj(vec![
                ("minGapMs", J::Int(MIN_GAP_MS)),
                ("settleMs", J::Int(SETTLE_MS)),
                ("maxAutoFailures", J::Int(u64::from(MAX_AUTO_FAILURES))),
            ]),
        ),
        ("decide", J::Arr(decide_cases)),
        ("scenarios", J::Arr(vec![burst, resume, spacing, late, slowed])),
    ]);
    let mut out = String::new();
    write(&root, 0, &mut out);
    out.push('\n');
    out
}

pub fn vectors_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/output-retry-vectors.json")
}

#[allow(dead_code)]
fn main() {
    let path = vectors_path();
    std::fs::write(&path, render()).unwrap();
    println!("wrote {}", path.display());
}
