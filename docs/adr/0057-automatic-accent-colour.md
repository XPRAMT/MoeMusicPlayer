# Automatic accent colour from the visible image

Status: Accepted; implemented with unit and node tests. The HCT pick with tone 70–90 (replacing the HSV value-1 pick with an OKLab lightness floor) is checked against the reference implementation in unit tests; not yet checked in the running app after that change.

## Context

The interface has one accent colour (`--accent` and the variables derived from it). The owner wants it to follow the image that is on screen: on the Now Playing page the current track's cover (the cover backdrop), elsewhere the main background image when the main background shows an image (single image, slideshow, album cover, system wallpaper). Without an image, or when the image has no usable colour, the user's fixed accent (`accentHex`) stays.

A CDP preview in the running app (a script injected into the page) was approved by the owner. It also showed two problems that this design must avoid by construction:

1. **Late switch.** The preview read the `<img>` after it had loaded, so the accent changed a moment after the image.
2. **Flash of the fixed accent.** The theme is re-applied whenever the automatic background opacity is recalculated (for example after a cover change) and wrote the fixed `accentHex` back; the preview then put its pick back, so the fixed colour flashed.

## Decision

### Setting

`theme.accentMode`: `fixed` | `auto`, default `auto` (Rust `settings.rs` `AccentMode`, serde default plus a lenient reader: a missing or unknown value loads as `auto`; front-end copy in `theme.js`). Settings → 主介面 → 顏色 has a `.layout-choice-row` 「固定主色」／「自動取色」 above the accent picker; the picker stays, it is the fallback.

### Algorithm (`crates/player-accent`, one implementation for both platforms)

`pick_accent_from_image_bytes` decodes the image (`image` 0.25), downscales it to 96×96 (`imageops::thumbnail`, an area average), and `pick_accent_rgba` picks:

1. Pixels with alpha < 200 are not counted.
2. Each counted pixel in HSV; pixels with saturation < 0.25 or value < 0.2 (white, grey, black, very dark) do not vote.
3. Coloured pixels < 2 % of the counted pixels: no colour (`None`, the fixed accent is used).
4. Hue histogram of 360 one-degree bins, one vote per pixel (so the vote is area-weighted), with the per-bin sum of saturation. Circular triangular smoothing ±10 bins (weight 11 − |k|); the peak is the argmax of the smoothed histogram.
5. Voted colour = circular mean of the raw histogram within ±15 bins of the peak (hue) with the mean saturation of those bins, at HSV value 1.
6. That colour's HCT hue (`material-colors` 0.4.2, `Hct::new`) is the accent hue. For each tone from 70 to 90 in steps of 1 (`ACCENT_TONE_RANGE`, `ACCENT_TONE_STEP`) the accent candidate is `Hct::from(hue, 200, tone)`: chroma 200 is far above what sRGB can show, so the solver returns the most colourful sRGB colour of that hue at that tone — "the closest available colour". The candidate with the largest chroma wins (the first one on a tie). The hue covers the whole circle; the tone is chosen inside the range, the chroma is the gamut's maximum.
7. Output `#RRGGBB`.

Examples (tests, expected values from Google's `material-color-utilities` 0.3.0): pure red gives `#FF8A78` (tone 70, chroma 51), pure blue `#9DA3FF` (tone 70), pure yellow `#EAEA00` (tone 90), a mid green `#00FF52` (tone 88, chroma 96); a pale pink gives the same kind of colour as a vivid one (`#FF888C`), because the image's own saturation no longer matters. Reds, blues and purples are most colourful below tone 70 and greens, yellows and cyans at tone 85–94, so inside the range they sit at its lower or upper edge respectively; reds, purples and blues therefore stay pale (chroma 50 at tone 70 against 102 at their own peak, tone 55).

#### The lighting's colours from the same vote

The same vote also gives the OpenRGB lighting its two colours (`LightColours`, ADR 0066 D4); the interface accent above is not affected (its result is bit-for-bit what it was). The lighting does **not** use the accent rule: the owner wants the lights to show the image's own colours. The light primary is the mean of the pixels of the primary peak (the same ±15 bins as step 5): circular mean of their exact HSV hues (`hue_cos_sums`/`hue_sin_sums`, not the bin index), mean HSV saturation and mean HSV value (`value_sums`), back to sRGB. The light secondary is the same over the secondary peak (ADR 0066 D4); without one it is the light primary's complement (HSV hue + 180°, same saturation and value). The only adjustment: a colour whose HSV value is below `LED_MIN_VALUE` (owner-approved provisional value; live key `accent.ledMinValue`) is raised to it, keeping hue and saturation; brighter colours are output unchanged. When the accent in use is not an image's pick (fixed accent, fallback), the lights use that accent and its `complement_accent` unchanged (`AccentService::light_colours_for`).

#### Why a hue vote with a tone range

The owner wants "the colour of the image", recognisable at a glance. Counting hues by area keeps the colour that covers the most of the picture; ignoring white, grey and black keeps backgrounds and line art from voting. HCT tone is perceptual lightness, so a tone range keeps every accent light enough to read on the dark interface, and taking the largest chroma the gamut allows inside it keeps the accent as vivid as that hue can be there.

#### Tone choice

The owner compared, on a blue and a lime cover: tone 40–60 and 50–70 (maximum chroma inside the range), a fixed tone 80, a fixed tone 75, a user slider, the tone of the cover's own pixels clamped to a range, and the hue's peak-chroma tone without a range.

- Tone 40–60 made the selected-button text and the progress bar hard to read on the dark interface (the selected button text is the accent itself, `--accent`, so a darker tone lowers its contrast).
- A fixed tone 75 gives every hue the same contrast (about 10.7 against black) but turns a lime cover (`#ADFE00`, tone ≈ 91) into a duller `#8FCA00`, because yellow-greens and cyans are most colourful at tone 85–94. A fixed tone discards the cover's own lightness.
- The hue's peak-chroma tone without a range is the most vivid, but purples peak at tone 33–49 (contrast against black 2.5–4.5) and become hard to read.
- A slider was dropped.
- The decision is **tone 70–90, maximum chroma inside the range**: greens, cyans and yellows reach their own brightness (the lime cover gives a colour close to its original), and every accent stays light enough to read; reds, blues and purples are paler than their peak because their peak is below 70.

#### Alternatives tried in the preview

- **k-means with 10 clusters in OKLab**, best cluster by chroma and share: the cluster centres are averages, and the chosen colour was often one that does not appear in the image.
- **Most saturated cluster** (k = 32, farthest-point start): picked a tiny blue ribbon over the dominant colour of the cover.
- **Area-weighted mix of the coloured clusters**: different hues cancel out into a dull brown or near white.

### Data flow and no-flash design

The accent is computed in Rust from the **same bytes** the page already loads, on a blocking worker, and the page publishes the image and its accent **in one state change**:

- `AccentService` (in the crate) holds one slot per image source: `cover` (tag = track ID) and `mainBackground`. The commands that hand the page an image stash the same bytes in their slot: `library_get_track_artwork` when called with `accent: true` (only the Now Playing cover controller does; album cards do not), and `appearance_get_main_background` / `appearance_next_slideshow_background` (single image, slideshow steps, system wallpaper re-checks).
- One small command, `appearance_image_accent { slot, tag }`, returns the slot's accent (`null` = no usable colour, or the slot now holds another image). It runs on `spawn_blocking`; the pick is cached by image content (a hash of the bytes, 64 entries), so a repeated cover, a slideshow that comes round again or an unchanged wallpaper is not decoded again. The bytes are read once, by the command that already read them; nothing is sent back to Rust.
- The page asks for the accent right after the bytes arrive, **in parallel** with its own decode (`createDecodedImageObjectUrl`), and waits for both: `active-track-artwork.ts` (`fetchAccent`) publishes `{ objectUrl, accentHex }` together; `setMainBackgroundBytes` sets `mainBackgroundUrl` and `mainBackgroundAccentHex` in the same synchronous step. While the next image loads, the old image and its accent both stay.
- `theme.js` `selectAccentHex` chooses the effective accent: fixed mode → `accentHex`; auto → the Now Playing page with a cover uses the cover's pick, otherwise the main background image's pick (a track without a cover shows the main background on the Now Playing page, so its pick); no visible image or a `null` pick → `accentHex`; an image without a known pick keeps the accent last applied. Both picks are kept, so opening and closing the Now Playing page switches between them at once with no recomputation.
- `createThemeCssVariables` derives `--accent`, `--accent-rgb`, `--accent-bright` and `--accent-foreground` from the effective accent. `applyActiveTheme` (the only place that writes the theme) always passes it, so re-applying the theme for the opacity recalculation writes the same accent and never the fixed one.
- The switch is instant (no fade): the Svelte state change updates the image and runs the theme effect in the same flush, before the frame is painted.

## Consequences

- One more IPC call per image change and one decode per new image on a blocking worker (96×96 sampling after a full decode); the page never waits longer than its own decode unless the Rust pick is slower.
- The native lyrics windows (Windows taskbar/floating lyrics, Android floating lyrics) still receive the fixed `accentHex`; following the automatic accent there is not part of this decision.
- On Android, the system wallpaper without All files access is composed natively and has no bytes, so the fixed accent is used there.

## Unverified

- Not yet checked in the running app (Windows, Android): the same-frame switch, no fixed-accent flash, and the time of the Rust pick for large covers on the phones.
- Android system wallpaper bytes (`readSystemWallpaper` with All files access) go through the same path but were not tried.
