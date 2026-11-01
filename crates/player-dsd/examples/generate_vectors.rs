//! Regenerates `tests/fixtures/dsd-gain-vectors.json` from the Rust gain curve (`player_dsd::gain`, the reference).
//! The same file is checked by `tests/gain_vectors.rs` (Rust: this generator reproduces it byte for byte) and
//! `DsdGainVectorsTest.kt` (Android, the output-stage processor's mirror `DsdGainRules`).
//! Usage: `cargo run -p player-dsd --example generate_vectors`
//!
//! The output is `JSON.stringify(vectors, null, 1)` style: one-space indent; `f32` values in Rust's shortest
//! round-trip form (never an exponent), so parsing one as a double and narrowing it gives the same `f32`.

use player_dsd::gain::*;

/// A JSON value with ordered keys.
pub enum J {
    Bool(bool),
    Int(u64),
    F32(f32),
    F64(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(&'static str, J)>),
}

fn s(x: &str) -> J {
    J::Str(x.to_owned())
}

fn write(value: &J, depth: usize, out: &mut String) {
    let pad = |d: usize| " ".repeat(d);
    match value {
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Int(x) => out.push_str(&x.to_string()),
        J::F32(x) => out.push_str(&x.to_string()),
        J::F64(x) => out.push_str(&x.to_string()),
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

/// A gain change while playing, from the linear gain `from` toward `to`: the eased gain at some frames, and the frame
/// after which it no longer changes (`settleFrame`, `settled`). It settles either by snapping to the target (closer
/// than [`GAIN_SNAP_EPSILON`]) or, in `f32`, where one frame's step is below half a unit in the last place and rounds
/// away (a few thousandths short of the target at these rates: inaudible, and the same on both platforms).
fn ramp(name: &str, rate: u32, from: f32, to: f32) -> J {
    let coefficient = smoothing_coefficient(rate);
    let tau = (GAIN_SMOOTHING_SECONDS * f64::from(rate)).round() as u64;
    let checkpoints = [1, 2, 10, 100, 1_000, tau, 2 * tau, 5 * tau];
    let mut values = Vec::new();
    let mut gain = from;
    let mut frame = 0_u64;
    let mut settle = None;
    while frame < 40 * tau {
        let next = step(gain, to, coefficient);
        if next == gain && settle.is_none() {
            settle = Some(frame);
        }
        gain = next;
        frame += 1;
        if checkpoints.contains(&frame) {
            values.push(J::Obj(vec![
                ("frame", J::Int(frame)),
                ("gain", J::F32(gain)),
            ]));
        }
        if settle.is_some() && frame > 5 * tau {
            break;
        }
    }
    let settle = settle.expect("the ramp settles");
    J::Obj(vec![
        ("name", s(name)),
        ("rate", J::Int(u64::from(rate))),
        ("from", J::F32(from)),
        ("to", J::F32(to)),
        ("coefficient", J::F32(coefficient)),
        ("checkpoints", J::Arr(values)),
        ("settleFrame", J::Int(settle)),
        ("settled", J::F32(gain)),
        ("snapped", J::Bool(gain == to)),
    ])
}

fn ramp_db(rate: u32, from_db: f32, to_db: f32) -> J {
    ramp(
        &format!("{from_db} dB to {to_db} dB at {rate} Hz"),
        rate,
        db_to_linear(from_db),
        db_to_linear(to_db),
    )
}

/// A stream whose output restarts (a seek, a new configuration): the gain jumps to the target, no easing.
fn flush_case() -> J {
    let rate = 176_400;
    let mut ramp = GainRamp::new(rate, 3.0);
    let mut events = Vec::new();
    let run = |ramp: &mut GainRamp, frames: u64, target_db: f32| {
        let target = db_to_linear(target_db);
        let mut gain = ramp.now();
        for _ in 0..frames {
            gain = ramp.next(target);
        }
        J::Obj(vec![
            ("op", s("step")),
            ("frames", J::Int(frames)),
            ("targetDb", J::F32(target_db)),
            ("gain", J::F32(gain)),
        ])
    };
    events.push(run(&mut ramp, 1_000, 0.0));
    ramp.reset(0.0);
    events.push(J::Obj(vec![
        ("op", s("flush")),
        ("targetDb", J::F32(0.0)),
        ("gain", J::F32(ramp.now())),
    ]));
    events.push(run(&mut ramp, 100, 0.0));
    events.push(run(&mut ramp, 5_000, -6.0));
    ramp.reset(6.0);
    events.push(J::Obj(vec![
        ("op", s("flush")),
        ("targetDb", J::F32(6.0)),
        ("gain", J::F32(ramp.now())),
    ]));
    events.push(run(&mut ramp, 10, 6.0));
    J::Obj(vec![
        ("name", s("a flush mid-ramp jumps to the target")),
        ("rate", J::Int(u64::from(rate))),
        ("startDb", J::F32(3.0)),
        ("events", J::Arr(events)),
    ])
}

pub fn render() -> String {
    let db_cases = [-12.0_f32, -6.0, 0.0, 3.0, 6.0]
        .into_iter()
        .map(|db| {
            J::Obj(vec![
                ("db", J::F32(db)),
                ("linear", J::F32(db_to_linear(db))),
            ])
        })
        .collect();
    let rates = [44_100_u32, 48_000, 176_400]
        .into_iter()
        .map(|rate| {
            J::Obj(vec![
                ("rate", J::Int(u64::from(rate))),
                ("coefficient", J::F32(smoothing_coefficient(rate))),
            ])
        })
        .collect();
    let root =
        J::Obj(vec![
        (
            "note",
            s("Generated by crates/player-dsd/examples/generate_vectors.rs; do not edit by hand."),
        ),
        (
            "constants",
            J::Obj(vec![
                ("smoothingSeconds", J::F64(GAIN_SMOOTHING_SECONDS)),
                ("snapEpsilon", J::F32(GAIN_SNAP_EPSILON)),
            ]),
        ),
        ("dbToLinear", J::Arr(db_cases)),
        ("coefficients", J::Arr(rates)),
        (
            "ramps",
            J::Arr(vec![
                ramp_db(44_100, 0.0, 3.0),
                ramp_db(48_000, 3.0, -6.0),
                ramp_db(176_400, -12.0, 6.0),
                ramp_db(176_400, 3.0, 0.0),
                ramp("within the snap distance snaps at once", 176_400, 1.0 - 9e-7, 1.0),
                ramp("just past the snap distance stalls short of it", 176_400, 1.0 - 2e-6, 1.0),
            ]),
        ),
        ("flush", J::Arr(vec![flush_case()])),
    ]);
    let mut out = String::new();
    write(&root, 0, &mut out);
    out.push('\n');
    out
}

pub fn vectors_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/dsd-gain-vectors.json")
}

#[allow(dead_code)]
fn main() {
    let path = vectors_path();
    std::fs::write(&path, render()).unwrap();
    println!("wrote {}", path.display());
}
