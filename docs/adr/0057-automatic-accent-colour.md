# Automatic accent colour from the visible image

Status: Accepted; implemented with unit and node tests. Not yet checked in the running app on Windows or Android.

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
5. Hue = circular mean of the raw histogram within ±15 bins of the peak; saturation = mean saturation of those bins, clamped to [0.30, 1.00].
6. Value = 1.0. Then, while the OKLab L of hsv(hue, sat, 1) is below 0.78 and sat > 0.05, sat −= 0.01: a perceived-lightness floor, so red, blue and purple are lightened towards white instead of looking dark on a dark interface. Yellow, green and cyan pass the floor at full saturation.
7. Output `#RRGGBB`.

Examples (tests): an all-white image gives none; a brown-haired figure on white gives an orange around 15°; pure red gives a light red with saturation ≈ 0.41; pure blue ≈ 0.31; pure yellow keeps 1.00 (`#FFFF00`); a large dull green area wins over a small vivid blue ribbon.

#### Why a hue vote with a lightness floor

The owner wants "the colour of the image", recognisable at a glance. Counting hues by area keeps the colour that covers the most of the picture; ignoring white, grey and black keeps backgrounds and line art from voting; taking the colour's own saturation keeps pastel covers pastel. HSV value 1 plus an OKLab lightness floor makes every pick readable as an accent on the dark default theme without darkening it.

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
