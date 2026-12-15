//! Regenerates `tests/fixtures/playback-clock-vectors.json` from the Rust playback-clock rule
//! (`player_output_rules::clock`) and the position advance (`player_output_rules::position`), the reference
//! implementations. The same file is checked by `tests/clock_vectors.rs` (Rust, which also checks that this generator
//! reproduces it byte for byte), `tests/playback-clock-vectors.test.mjs` (`src/lib/playback-clock.ts`) and
//! `PlaybackClockVectorsTest.kt` (Android, `PlaybackClockRules.kt`).
//! Usage: `cargo run -p player-output-rules --example generate_clock_vectors`

use player_output_rules::clock::{
    correct, ClockSample, PlaybackClock, CONVERGE_MS, IGNORE_DEVIATION_MS, JUMP_DEVIATION_MS,
    MAX_CONVERGE_RATE, MIN_CONVERGE_RATE, SAMPLE_INTERVAL_MS,
};
use player_output_rules::position::{
    extrapolate_position_ms, reading_interval_ms, MAX_AGE_INTERVALS,
};

/// One sample: (at, track, position, playing, duration, force).
type Step = (f64, &'static str, f64, bool, Option<f64>, bool);

const D: Option<f64> = Some(200_000.0);

fn play(at: f64, position: f64) -> Step {
    (at, "a", position, true, D, false)
}

fn hold(at: f64, position: f64) -> Step {
    (at, "a", position, false, D, false)
}

/// The sample sequences the clock is pinned for (every 500 ms like the readers, unless a case needs otherwise).
fn cases() -> Vec<(&'static str, Vec<Step>)> {
    vec![
        (
            "exact samples change nothing",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_500.0),
                play(1_000.0, 2_000.0),
            ],
        ),
        (
            "a deviation under 30 ms is ignored",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_529.0),
                play(1_000.0, 1_975.0),
            ],
        ),
        (
            "behind by 200 ms speeds up for 750 ms",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_700.0),
                play(1_000.0, 2_200.0),
            ],
        ),
        (
            "ahead by 200 ms slows down for 750 ms",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_300.0),
                play(1_000.0, 1_800.0),
            ],
        ),
        (
            "ahead by 600 ms is clamped at a third and takes longer",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 900.0),
                play(1_000.0, 1_400.0),
            ],
        ),
        (
            "ahead by exactly a second still only slows",
            vec![play(0.0, 1_000.0), play(500.0, 500.0)],
        ),
        (
            "behind by exactly a second still only speeds up",
            vec![play(0.0, 1_000.0), play(500.0, 2_500.0)],
        ),
        (
            "more than a second either way jumps",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 2_501.0),
                play(1_000.0, 1_400.0),
            ],
        ),
        (
            "a forced sample jumps however small the deviation",
            vec![
                play(0.0, 1_000.0),
                (500.0, "a", 1_600.0, true, D, true),
                play(1_000.0, 2_100.0),
            ],
        ),
        (
            "another track jumps",
            vec![play(0.0, 50_000.0), (500.0, "b", 0.0, true, D, false)],
        ),
        (
            "a repeat back to the start jumps",
            vec![
                (0.0, "a", 9_800.0, true, Some(10_000.0), false),
                (500.0, "a", 300.0, true, Some(10_000.0), false),
            ],
        ),
        (
            "a correction is restarted from where it is shown",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_800.0),
                play(1_000.0, 2_300.0),
                play(1_500.0, 2_800.0),
            ],
        ),
        (
            "a pause holds where it is shown and a resume starts from there",
            vec![
                play(0.0, 1_000.0),
                hold(500.0, 1_450.0),
                hold(1_000.0, 1_450.0),
                hold(1_500.0, 1_800.0),
                play(3_000.0, 1_450.0),
                play(3_500.0, 1_950.0),
            ],
        ),
        (
            "a resume applies its own deviation at once",
            vec![
                play(0.0, 1_000.0),
                hold(500.0, 1_500.0),
                play(2_000.0, 1_700.0),
            ],
        ),
        (
            "a seek while paused past a second jumps",
            vec![
                play(0.0, 1_000.0),
                hold(500.0, 1_500.0),
                hold(1_000.0, 5_000.0),
            ],
        ),
        (
            "a stall slows to a third and jumps back only past a second",
            vec![
                play(0.0, 1_000.0),
                play(500.0, 1_000.0),
                play(1_000.0, 1_000.0),
                play(1_500.0, 1_000.0),
                play(2_000.0, 1_000.0),
                play(2_500.0, 1_000.0),
            ],
        ),
        (
            "buffering holds and playing again carries on",
            vec![
                play(0.0, 1_000.0),
                hold(500.0, 1_480.0),
                play(1_000.0, 1_480.0),
                play(1_500.0, 1_980.0),
            ],
        ),
        (
            "a new duration is taken over without a jump and the estimate stays within it",
            vec![
                (0.0, "a", 9_000.0, true, None, false),
                (500.0, "a", 9_500.0, true, Some(9_700.0), false),
                (1_000.0, "a", 9_700.0, true, Some(9_700.0), false),
            ],
        ),
        (
            "an unknown duration does not clamp",
            vec![
                (0.0, "a", 1_000.0, true, None, false),
                (500.0, "a", 1_500.0, true, None, false),
            ],
        ),
        (
            "a sample past the end is clamped to the duration",
            vec![(0.0, "a", 12_000.0, true, Some(10_000.0), false)],
        ),
        (
            "no track yet",
            vec![
                (0.0, "", 0.0, false, None, false),
                (500.0, "a", 0.0, true, D, false),
            ],
        ),
    ]
}

/// (reported, at nanos, now nanos, speed, duration, playing, interval).
type Advance = (u64, u64, u64, f64, Option<u64>, bool, u64);

const MS: u64 = 1_000_000;

fn advances() -> Vec<(&'static str, Advance)> {
    vec![
        (
            "playing advances by the age",
            (1_000, 5_000 * MS, 5_133 * MS, 1.0, Some(9_000), true, 100),
        ),
        (
            "half a millisecond rounds up",
            (1_000, 0, MS / 2 + 1, 1.0, None, true, 100),
        ),
        (
            "the speed scales the advance",
            (1_000, 0, 200 * MS, 1.5, Some(9_000), true, 250),
        ),
        (
            "a speed that is not positive leaves it",
            (1_000, 0, 200 * MS, 0.0, Some(9_000), true, 250),
        ),
        (
            "not playing leaves it",
            (1_000, 0, 500 * MS, 1.0, Some(9_000), false, 250),
        ),
        (
            "a clock before the reading leaves it",
            (1_000, 500 * MS, 400 * MS, 1.0, Some(9_000), true, 250),
        ),
        (
            "it stops at the duration",
            (8_900, 0, 500 * MS, 1.0, Some(9_000), true, 300),
        ),
        (
            "a reported position past the duration stays",
            (9_100, 0, 500 * MS, 1.0, Some(9_000), true, 300),
        ),
        (
            "within two intervals nothing is capped",
            (1_000, 0, 99 * MS, 1.0, Some(9_000), true, 50),
        ),
        (
            "past two intervals it stands still",
            (1_000, 0, 700 * MS, 1.0, Some(9_000), true, 50),
        ),
        (
            "the cap counts time, the speed still scales it",
            (1_000, 0, 700 * MS, 2.0, Some(9_000), true, 50),
        ),
        (
            "an interval of zero never advances",
            (1_000, 0, 700 * MS, 1.0, Some(9_000), true, 0),
        ),
    ]
}

fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn opt(v: Option<f64>) -> String {
    v.map_or("null".to_owned(), num)
}

fn track(t: &Option<String>) -> String {
    t.as_ref().map_or("null".to_owned(), |t| format!("\"{t}\""))
}

fn clock_json(c: &PlaybackClock) -> String {
    format!(
        "{{\"trackId\": {}, \"baseMs\": {}, \"baseAt\": {}, \"rate\": {}, \"convergeUntil\": {}, \"playing\": {}, \"durationMs\": {}, \"jumpId\": {}, \"convergeId\": {}}}",
        track(&c.track_id),
        num(c.base_ms),
        num(c.base_at),
        num(c.rate),
        num(c.converge_until),
        c.playing,
        opt(c.duration_ms),
        c.jump_id,
        c.converge_id
    )
}

/// What a step pins after its sample: the clock, the estimates over the next sample interval, the bend and the times at
/// which a few positions are reached.
fn step_json(step: &Step, c: &PlaybackClock) -> String {
    let (at, t, position, playing, duration, force) = *step;
    let estimates: Vec<String> = [0.0, 100.0, 250.0, 499.0, 1_600.0]
        .iter()
        .map(|dt| format!("[{}, {}]", num(at + dt), num(c.estimate(at + dt))))
        .collect();
    let shown = c.estimate(at);
    let time_at: Vec<String> = [-50.0, 100.0, 1_000.0, 3_000.0]
        .iter()
        .map(|d| format!("[{}, {}]", num(shown + d), num(c.time_at(at, shown + d))))
        .collect();
    let bend = c.bend(at).map_or("null".to_owned(), |b| {
        format!(
            "{{\"positionMs\": {}, \"ms\": {}}}",
            num(b.position_ms),
            num(b.ms)
        )
    });
    format!(
        "{{\"at\": {}, \"sample\": {{\"trackId\": {}, \"positionMs\": {}, \"playing\": {playing}, \"durationMs\": {}}}, \"force\": {force}, \"clock\": {}, \"pastEnd\": {}, \"estimates\": [{}], \"bend\": {bend}, \"timeAt\": [{}]}}",
        num(at),
        if t.is_empty() { "null".to_owned() } else { format!("\"{t}\"") },
        num(position),
        opt(duration),
        clock_json(c),
        c.past_end(at + 1_600.0),
        estimates.join(", "),
        time_at.join(", ")
    )
}

pub fn render() -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(" \"note\": \"Generated by crates/player-output-rules/examples/generate_clock_vectors.rs (cargo run -p player-output-rules --example generate_clock_vectors); do not edit by hand.\",\n");
    out.push_str(&format!(
        " \"constants\": {{\"IGNORE_DEVIATION_MS\": {}, \"JUMP_DEVIATION_MS\": {}, \"CONVERGE_MS\": {}, \"MIN_CONVERGE_RATE\": {}, \"MAX_CONVERGE_RATE\": {}, \"SAMPLE_INTERVAL_MS\": {}, \"MAX_AGE_INTERVALS\": {MAX_AGE_INTERVALS}}},\n",
        num(IGNORE_DEVIATION_MS),
        num(JUMP_DEVIATION_MS),
        num(CONVERGE_MS),
        num(MIN_CONVERGE_RATE),
        num(MAX_CONVERGE_RATE),
        num(SAMPLE_INTERVAL_MS)
    ));
    out.push_str(" \"clock\": [\n");
    let cases = cases();
    for (i, (name, steps)) in cases.iter().enumerate() {
        let mut clock: Option<PlaybackClock> = None;
        let mut rendered = Vec::new();
        for step in steps {
            let (at, t, position, playing, duration, force) = *step;
            let sample = ClockSample {
                track_id: (!t.is_empty()).then(|| t.to_owned()),
                position_ms: position,
                playing,
                duration_ms: duration,
            };
            let next = correct(clock.as_ref(), &sample, at, force);
            rendered.push(format!("    {}", step_json(step, &next)));
            clock = Some(next);
        }
        out.push_str(&format!(
            "  {{\"name\": \"{name}\", \"steps\": [\n{}\n  ]}}{}\n",
            rendered.join(",\n"),
            if i + 1 < cases.len() { "," } else { "" }
        ));
    }
    out.push_str(" ],\n");
    out.push_str(&format!(
        " \"readingInterval\": [{{\"measureMs\": 10, \"deliveryMs\": 40, \"intervalMs\": {}}}, {{\"measureMs\": 0, \"deliveryMs\": 250, \"intervalMs\": {}}}],\n",
        reading_interval_ms(10, 40),
        reading_interval_ms(0, 250)
    ));
    out.push_str(" \"advance\": [\n");
    let advances = advances();
    for (i, (name, (reported, at, now, speed, duration, playing, interval))) in
        advances.iter().enumerate()
    {
        let expected =
            extrapolate_position_ms(*reported, *at, *now, *speed, *duration, *playing, *interval);
        out.push_str(&format!(
            "  {{\"name\": \"{name}\", \"reportedMs\": {reported}, \"atNanos\": {at}, \"nowNanos\": {now}, \"speed\": {}, \"durationMs\": {}, \"playing\": {playing}, \"intervalMs\": {interval}, \"expected\": {expected}}}{}\n",
            num(*speed),
            duration.map_or("null".to_owned(), |d| d.to_string()),
            if i + 1 < advances.len() { "," } else { "" }
        ));
    }
    out.push_str(" ]\n}\n");
    out
}

pub fn vectors_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/playback-clock-vectors.json")
}

#[allow(dead_code)]
fn main() {
    let path = vectors_path();
    std::fs::write(&path, render()).unwrap();
    println!("wrote {}", path.display());
}
