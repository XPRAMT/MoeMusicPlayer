//! Compiles the vendored libopus 1.6.1 (BSD-3-Clause, `vendor/COPYING`) with `cc`: no cmake, no assembly, no SIMD
//! intrinsics, the floating-point build with the default options of upstream's CMake (no DNN, DRED or OSCE). The same
//! C code builds the same way for Windows and Android, so both decode Opus with the same arithmetic.
//!
//! The source lists are upstream's own (`vendor/*_sources.mk`), read here rather than copied.

use std::path::Path;

/// The lists of `vendor/*.mk` this build compiles: the portable C sources and the floating-point ones.
const LISTS: [&str; 5] = [
    "CELT_SOURCES",
    "SILK_SOURCES",
    "SILK_SOURCES_FLOAT",
    "OPUS_SOURCES",
    "OPUS_SOURCES_FLOAT",
];

fn sources() -> Vec<String> {
    let mut files = Vec::new();
    for mk in ["celt_sources.mk", "silk_sources.mk", "opus_sources.mk"] {
        let path = Path::new("vendor").join(mk);
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(&path).expect("read the vendored source list");
        let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
        for line in joined.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            if LISTS.contains(&name.trim()) {
                files.extend(value.split_whitespace().map(str::to_owned));
            }
        }
    }
    assert!(files.len() > 100, "the vendored source lists look empty");
    files
}

fn main() {
    let mut build = cc::Build::new();
    build
        .include("vendor/include")
        .include("vendor")
        .include("vendor/celt")
        .include("vendor/silk")
        .include("vendor/silk/float")
        .include("vendor/src")
        .define("OPUS_BUILD", None)
        .define("ENABLE_HARDENING", None)
        .define("DISABLE_DEBUG_FLOAT", None)
        .define("HAVE_LRINTF", "1")
        .define("HAVE_LRINT", "1")
        .warnings(false);
    if build.get_compiler().is_like_msvc() {
        // MSVC has no variable-length arrays.
        build
            .define("USE_ALLOCA", None)
            .define("_CRT_SECURE_NO_WARNINGS", None);
    } else {
        build
            .define("VAR_ARRAYS", None)
            .flag_if_supported("-std=gnu99");
    }
    for source in sources() {
        let path = format!("vendor/{source}");
        println!("cargo:rerun-if-changed={path}");
        build.file(path);
    }
    build.compile("opus");
}
