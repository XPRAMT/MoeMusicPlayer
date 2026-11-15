# Vendored symphonia-bundle-flac

This crate is `symphonia-bundle-flac` 0.5.5, the FLAC decoder of Symphonia v0.5.5 (https://github.com/pdeljanov/Symphonia), copied from the crates.io package and patched to decode 32-bit FLAC. It is under MPL-2.0 (full text in [LICENSE](LICENSE)); the modified files stay under MPL-2.0. The root `Cargo.toml` replaces the crates.io crate through `[patch.crates-io]`, so every user of Symphonia's FLAC decoder in the workspace gets this copy: rodio on Windows (`player-audio-windows`), the Android converter (`crates/player-flac`) and the spectrogram (`player-tags`). The rest of Symphonia still comes from crates.io at the pinned `=0.5.5`. Design decision and alternatives: ADR 0043 (`docs/adr/0043-android-flac-decoding.md`).

## Why it is patched

RFC 9639 allows 4 to 32 bits per sample, and the reference encoder writes 32-bit files since libFLAC 1.4.0. Symphonia 0.5.5 refuses them in three places:

1. The frame header's sample size code `0b111` is treated as reserved; RFC 9639 (section 9.1.4) defines it as 32 bits.
2. In a left-side, right-side or mid-side stereo frame the side (difference) subframe has one more bit than the frame, so 33 bits for a 32-bit stream. The decoder reads it with `bits_per_sample + 1` into the `i32` channel buffer, which cannot hold it.
3. The fixed and LPC predictors add the prediction with `+=`, which overflows (a panic in debug builds) at full-scale 32-bit samples.

## Changes (each marked with a `MoeMusicPlayer:` comment)

- `src/frame.rs`
  - `read_frame_header`: sample size code `0x7` maps to 32 bits.
  - `is_likely_frame_header`: only `0b011` is a reserved sample size (`0b111` no longer rejects the header).
- `src/decoder.rs`
  - `FlacDecoder` gains a reusable `wide: Vec<i64>` buffer, resized by `wide_buf`.
  - `FlacDecoder::decode_inner`: for 32-bit frames with left-side, right-side or mid-side assignment, the side subframe is decoded by the new `read_subframe_wide` into `wide` (`i64`) and decorrelated in 64 bits (same equations as `decorrelate_left_side`, `decorrelate_mid_side`, `decorrelate_right_side`), using the side channel's `i32` buffer as residual scratch. Frames below 32 bits and independent channels take the original path unchanged.
  - New `read_subframe_wide` (constant, verbatim via the new `decode_verbatim_wide`, fixed and LPC prediction in `i64` with wrapping arithmetic; residuals still fit `i32` per RFC 9639 section 9.2.7.3, so `decode_residual` is shared).
  - New `read_subframe_header`, split out of `read_subframe` and shared by both paths; it also rejects a subframe that claims as many or more wasted bits than the frame has bits.
  - `fixed_predict` and `lpc_predict`: the residual is added with `wrapping_add`.
  - Output scaling is unchanged: samples are left-aligned in `i32` (32-bit samples need no shift), so `SampleBuffer<f32>` divides by 2^31 and full scale is ±1.0.

## Why not upgrade Symphonia

- Symphonia 0.6.1 accepts the `0b111` code but still decodes the 33-bit side subframe into `i32`, so 32-bit stereo files with stereo decorrelation still fail.
- 0.6 changes the public API substantially (formats, codecs, sample buffers), and rodio 0.22.2, which the Windows output is built on, depends on Symphonia 0.5. Upgrading would mean two Symphonia versions in the build or replacing rodio's decoder.

Drop this copy once a Symphonia version that rodio supports decodes all of the fixtures below.

## How to update

1. Copy the new upstream `symphonia-bundle-flac` package (from crates.io or the matching Symphonia tag) over this directory, keeping `LICENSE` and this file. Keep the crate version in its `Cargo.toml` equal to the Symphonia version pinned in the workspace.
2. Reapply every change marked `MoeMusicPlayer:` (search the old copy for the marker; `git show HEAD:vendor/symphonia-bundle-flac/src/decoder.rs` gives the previous version), and drop the ones upstream now covers.
3. Run the `crates/player-flac` tests (`cargo test -p player-flac`): they decode the reference-encoder fixtures in `crates/player-flac/tests/fixtures/`, including `s32_stereo_48000.flac`, `s32_mono_44100.flac`, `s32_wasted_stereo_48000.flac` and `s32_all_stereo_modes_48000.flac` (every stereo assignment and full-scale constants), and check the STREAMINFO MD5.
4. Update this file and ADR 0043.
