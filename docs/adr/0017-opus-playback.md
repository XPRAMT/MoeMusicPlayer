# Opus playback: our own Ogg demuxer over libopus

Status: Accepted

Decision date: 2026-10-17, Asia/Taipei (UTC+08:00)

## Context

Opus files (`.opus`, and `.ogg`/`.oga` files that hold an Opus stream) are scanned into the library and their tags can be read, but the player cannot decode them: rodio's Symphonia has no Opus decoder and Symphonia 0.6.1 still has none. Android already plays Ogg Opus through Media3, so this is a Windows decoder. The project is source-available under PolyForm Noncommercial (no GPL code); libopus is BSD-3-Clause.

## Decision

- New crate `crates/player-opus` (Windows playback, and the spectrogram on Windows and Android): an Ogg page/packet reader, an `OpusHead` parser, and `OpusReader`, which decodes with libopus to interleaved `f32` at 48 kHz; `PacketDecoder` decodes the Opus packets another demuxer reads (Matroska/WebM, for the spectrogram).
- **libopus is vendored and compiled with `cc`** (`crates/player-opus/vendor`, libopus 1.6.1; `build.rs` reads upstream's own `*_sources.mk` lists): the portable floating-point C code with upstream's default options (no DNN/DRED/OSCE), no assembly and no SIMD intrinsics, the same way for Windows (MSVC, `USE_ALLOCA`) and Android (NDK clang, `VAR_ARRAYS`). A thin FFI of our own (`src/ffi.rs`: decoder create/decode/reset, and the encoder for test files) replaces the `opus`/`opusic-sys` crates, whose bundled build needs cmake and an NDK toolchain file (the Android build has neither), so the spectrogram on Android used to refuse Opus. `player-audio-windows` wraps it in a rodio `Source` and adds an `AudioDecoder::Opus` variant, selected like DSD through the format table (`DecodeEngine::Opus`).
- **Own Ogg demuxer, not the `ogg` crate for reading.** At open, one pass over the page headers (27 bytes plus the segment table each, bodies skipped) builds an index of `(file offset, granule position, continued flag)` for the first logical stream. That index gives the exact duration (last granule minus pre-skip) and makes seeking exact: a seek target is mapped to the last page that is not a continuation and whose start position (the previous page's granule) is at least 200 ms before the target (RFC 7845 suggests 80 ms, but a pure tone still differed by about 3% from sequential decoding after 80 ms), decoding resumes there, and output before the target is dropped. The `ogg` crate stays a dev-dependency to write test files.
- **Mono and stereo only** (channel mapping family 0). Multichannel (family 1/255) is refused with a reason, like multichannel DSD.
- **Gain and trimming follow RFC 7845**: the header output gain is applied; the first `pre-skip` frames are dropped; output stops at the final granule position, so the length is exact. `R128_*` tags are not applied.
- **Ogg sniffing.** `.opus` goes to this decoder. `.ogg`/`.oga` files are opened with rodio unless their first packet is `OpusHead`, in which case they use this decoder too.
- **Tags.** Reading, scanning and writing go through lofty, which already supports Ogg Opus (Vorbis comments, embedded pictures). Opus is therefore editable in the details panel with the existing flow; a test writes a synthetic Opus file and edits it.
- Spectrogram: `player-tags` decodes Opus (and Ogg files whose first packet is `OpusHead`) with this reader instead of Symphonia, and Opus tracks in Matroska/WebM with `PacketDecoder`, on every platform; the rest of the spectrogram pipeline is shared (ADR 0038).

## Considered options

- **`ogg` crate for reading:** its `seek_absgp` lands on the first page at or after a granule, and where a packet starts inside that page is not exposed, which makes exact positions awkward. Our index is smaller than the work to work around it.
- **Pure-Rust Opus decoders (`opus-pure`, `moosicbox_opus_native`):** no C build, but very young (weeks old, few downloads) and not conformance-tested here; libopus is the reference implementation.
- **FFmpeg:** same licensing, size and build objections as for DSD (ADR 0016 discussion).
- **The `opus` crate over `opusic-sys` (used first):** builds libopus with cmake (and, for Android, the NDK's cmake toolchain file through `ANDROID_NDK_HOME`), with SIMD runtime detection on x86. Replaced by the `cc` build so one build works on both platforms without extra tools. Without intrinsics the decoder is plain C (decoding Opus costs little CPU) and gives the same arithmetic on both platforms.

## Consequences

- Windows and Android compile libopus (a one-time cost) and link it statically; the binaries grow by the size of libopus. libopus is in the credits and `NOTICE`.
- Seeking needs the page index, built once when a file is opened (about a thousand page headers for a five-minute track).
- Chained Ogg streams play only their first link.
