//! The Rust gain curve matches `tests/fixtures/dsd-gain-vectors.json`, which `examples/generate_vectors.rs` generates
//! from it (the Kotlin mirror `DsdGainRules` checks the same file).

#[path = "../examples/generate_vectors.rs"]
mod generate_vectors;

/// The committed file is exactly what the generator writes (rerun it after changing the curve or a case).
#[test]
fn the_committed_vectors_are_the_generated_ones() {
    let committed = std::fs::read_to_string(generate_vectors::vectors_path())
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        committed == generate_vectors::render(),
        "tests/fixtures/dsd-gain-vectors.json is stale: run `cargo run -p player-dsd --example generate_vectors`"
    );
}
