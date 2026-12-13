# Vendored symphonia-format-isomp4

This crate is `symphonia-format-isomp4` 0.5.5, the ISO/MP4 demuxer of Symphonia v0.5.5 (https://github.com/pdeljanov/Symphonia), copied from the crates.io package and patched to tolerate non-standard `ilst -> gnre` metadata atoms and prevent integer underflow on short metadata atoms. It is under MPL-2.0 (full text in [LICENSE](LICENSE)); the modified files stay under MPL-2.0. The root `Cargo.toml` replaces the crates.io crate through `[patch.crates-io]`, so every user of Symphonia's MP4 demuxer in the workspace gets this copy: rodio on Windows (`player-audio-windows`) and the spectrogram (`player-tags`). The rest of Symphonia still comes from crates.io at the pinned `=0.5.5`.

## Why it is patched

Some real-world `.m4a` files write the `moov -> udta -> meta -> ilst -> gnre` atom with UTF-8/text data types and arbitrary lengths (including 1-byte values such as `" "`), instead of a 2-byte big-endian ID3v1 genre code.

1. Symphonia 0.5.5's `add_id3v1_genre_tag` blindly calls `BufReader::new(&value.data).read_be_u16()?`, which returns `UnexpectedEof("buffer underrun")` on 0/1-byte payloads and aborts the entire `IsoMp4Reader::try_new()` container probe. It also casts `(index - 1) as u8` without range checking.
2. `MetaAtom::read`, `MetaTagDataAtom::read`, and `MetaTagNamespaceAtom::read` subtract header extra-data sizes directly from `header.data_len` without underflow checks on malformed short atoms.

## Changes (each marked with a `MoeMusicPlayer:` comment)

- `src/atoms/ilst.rs`
  - `add_id3v1_genre_tag`: parse text `DataType` payloads (`Utf8`, `Utf8Sort`, `Utf16`, `Utf16Sort`, `ShiftJis`) via `parse_tag_value` and add them as `StandardTagKey::Genre`; for numeric/other types, read the 16-bit ID3v1 index non-fatally, check bounds with `checked_sub(1)` + `TryFrom::try_from` (no wrapping cast), and log a warning and skip when the payload is shorter than 2 bytes.
  - `MetaTagDataAtom::read` & `MetaTagNamespaceAtom::read`: use `checked_sub` on `header.data_len` and return `decode_error` if shorter than the fixed header bytes.
  - Added `#[cfg(test)] mod tests` covering 1-byte UTF-8 `gnre`, short non-text `gnre`, valid/out-of-range ID3v1 indices, and short metadata atom errors.
- `src/atoms/meta.rs`
  - `MetaAtom::read`: use `checked_sub(AtomHeader::EXTRA_DATA_SIZE)` on `header.data_len` and return `decode_error("isomp4: meta atom too short")` if shorter.

## Why not upgrade Symphonia

- `rodio 0.22.2` (Windows playback) depends on Symphonia 0.5 (`0.5.x`), so upgrading only a crate to Symphonia 0.6 is not API-compatible and would bring two Symphonia versions into the build.

Drop this copy once a Symphonia version that rodio supports includes safe handling for text/short `gnre` atoms and short metadata atom bounds.

## How to update

1. Copy the new upstream `symphonia-format-isomp4` package (from crates.io or the matching Symphonia tag) over this directory, keeping `LICENSE` and this file. Keep the crate version in its `Cargo.toml` equal to the Symphonia version pinned in the workspace.
2. Reapply every change marked `MoeMusicPlayer:` (search the old copy for the marker), and drop the ones upstream now covers.
3. Run `cargo test -p symphonia-format-isomp4 --lib`, `cargo test -p player-tags`, and `cargo test -p player-audio-windows` to verify both metadata/spectrogram and rodio decoding on M4A fixtures.
4. Update this file and `docs/status/formats-and-decoding.md`.
