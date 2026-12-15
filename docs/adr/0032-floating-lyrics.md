# Floating lyrics on Windows and Android

Status: Accepted and implemented on 2026-10-23

Decision date: 2026-10-23, Asia/Taipei (UTC+08:00)

Builds on [ADR 0018](0018-taskbar-lyrics.md) and [ADR 0031](0031-multi-monitor-taskbar-lyrics.md).

> **部分取代：** 本 ADR 中 Windows 以 WebView2 繪製的部分（`floating-lyrics` WebView 視窗、`TaskbarLyricsView.svelte`／`FloatingLyricsView.svelte`、CSS `text-shadow`、`startDragging` 拖曳、WebView2 GPU 行程的性能討論）已被 [ADR 0034](0034-native-lyrics-rendering-research.md) 的原生繪製取代；行為規則（版面、時間、透明度、動畫）仍有效。Android 的「狀態列」模式已改為一次性的「移動到狀態列」動作，見下方 “「移動到狀態列」 is a move only” 修訂。

> **Android 渲染現況：** 只有專用執行緒上的 OpenGL ES 繪製（見文末 “Android overlay rendering notes”）；Views 路徑（`LyricLineView`／`EdgeFadeLayout`／`LineRasterCache`、100 ms／Choreographer 輪詢）已刪除，下文提到它們的描述只是歷史脈絡。

> **現況（以程式碼為準）：** 透明度已改為每個分頁各自的「主要」「次要」兩個值（`mainOpacityPercent`／`secondaryOpacityPercent`，見文末 “main and secondary opacity”）；下方 `opacityPercent`、`inactiveOpacityPercent`、`lyrics-inactive-opacity` 事件、200 ms 行淡化與連續模式的邊緣淡出已被取代，原文保留為歷史。連續模式現在用靜態置中遮罩（見該節末 “連續動畫與透明度” 目前設計）；逐字歌詞的滑動曲線見 ADR 0041 D10。

## Context

Taskbar lyrics only exist on Windows and are tied to the taskbar. The maintainer wants a desktop-style floating line
of lyrics that can be placed anywhere, on Windows and on the phone, with the same look options as the taskbar lyrics but
configured separately, and a way to make it ignore the mouse or finger once it is placed.

## Decision

- Settings: `settings.floatingLyrics` (`FloatingLyricsSettings`): `enabled` (off by default, also for older settings
  files), the same look fields as `taskbarLyrics` (align, font size, translation scale, custom colour, translation,
  text effect) with the same clamps, plus `locked`, `position` and the Android-only `landscapePosition` (the lyric
  area's top-left as a ratio of the screen on both platforms; see “Position as a screen ratio in settings.json”).
  Repaired field by field like the taskbar settings. Both features can be on at once.
- Settings UI: the lyrics panel has tabs 播放頁 (formerly 一般) / 工作列歌詞 / 浮動歌詞 (the taskbar tab only on Windows); the last tab is
  kept in `settings.json` (`uiPreferences.lyricsSettingsTab`). The look controls are one component (`LyricsLookSettings.svelte`)
  used by both tabs.
- Windows: one transparent always-on-top window `floating-lyrics` (`?view=floating-lyrics`, 800 CSS px wide, tool
  window, no activation) rendering through `TaskbarLyricsView` with `variant="floating"`, so the line selection,
  scrolling and effects are the same code as the taskbar lyrics. Move mode: drag anywhere (`startDragging`), the
  position is saved 700 ms after the last move; a padlock button appears on hover. Fixed mode: the whole window ignores
  the cursor; a 100 ms watcher reads the cursor position and turns cursor events back on only while it is over the
  unlock button (DPI-scaled), which is shown on hover. The window is kept inside the work area of a connected monitor
  (re-checked every 2 s), so an unplugged monitor does not strand it.
- Android: a native `TYPE_APPLICATION_OVERLAY` window (`FloatingLyricsOverlay.kt`). The page pushes the settings and
  the current track's timed lines (`floatingLyricsUpdate`, with the lyrics' own offset only); Rust folds the per-track
  delay into `data.offsetMs` before the overlay gets them and resends them when the delay is stored, the same delay
  path as the Windows windows (`lyrics_timing_offset.rs`, ADR 0034); the overlay picks the line every 100 ms from the playback
  service's own player position, so it keeps going while the app is in the background. The permission is granted by
  the user on the system page (`openOverlayPermissionSettings`), never by adb or the app. Move mode: finger drag, a
  lock button. Fixed mode: `FLAG_NOT_TOUCHABLE`; Android 12+ only lets touches through windows at most 80% opaque, so
  the overlay is drawn at that opacity; it is unlocked from the player's settings only. Lock state and positions are
  kept in `settings.json` like on Windows, written by Rust only (see “Position as a screen ratio in settings.json”).

## Consequences

- Only synced (timed) lyrics are shown; unsynced lyrics show nothing.
- Android: if the track changes while the WebView is suspended, the new track's lines arrive when the page runs again;
  until then the overlay shows nothing for the new track (it never shows the old track's lines).
- Android stroke is approximated with a tight shadow.
## Amendment (2026-10-23): reset, opacity, translation, Android drawing

- Reset position: Windows puts the window at the exact centre of the primary monitor (its full bounds, then clamped
  to the work area); the first placement without a saved position is the same. Android clears the saved overlay
  position (`floatingLyricsUpdate { resetPosition: true }`) and centres the overlay on the screen; a first overlay
  without a saved position is centred too. The mode buttons and "Reset position" share one row on both platforms.
- The translation line is no longer faded: the 80% opacity of `.taskbar-lyrics-translation` (shared by the taskbar
  and Windows floating lyrics) and the `alpha = 0.8` of the Android translation view were removed.
- `opacityPercent` (1–100, default 100; superseded by `mainOpacityPercent`/`secondaryOpacityPercent`) is saved separately in `taskbarLyrics` and `floatingLyrics` and applies to
  the main line and the translation alike (Windows: opacity of the lyric container; Android: window alpha). It
  replaces the fixed 80% of Android fixed mode. Android 12+ still blocks touches through an overlay above the
  system's maximum obscuring opacity (normally 0.8), so in fixed mode the window alpha is the setting capped at that
  limit; in move mode it is the setting as is.
- Android lines are drawn by `LyricLineView` instead of a single-line `TextView` (whose horizontally scrolling layout
  put short centred or right-aligned lines outside the view, so nothing was shown). A line that fits follows the
  alignment; a longer one slides with a fractional offset updated every display frame (`Choreographer`) while it
  slides during playback, otherwise every 100 ms.

## Amendment (2026-10-23): width, fitted height, status bar, 1–100% opacity

- `widthPx` (200–4000, default 800) is saved in `floatingLyrics`: CSS px on Windows, dp on Android, narrowed to the
  screen. A slider 「寬度」 on the floating tab sets it.
- The height is not a setting. Each line box is the text's own height with a 10% buffer (Windows: line-height
  1.375 em = 1.25 em × 1.1; Android `LyricLineView`: (descent − ascent) × 1.1). The window holds the main line plus
  the translation line only while the current line has one: the floating page calls `floating_lyrics_fit
  { hasTranslation }` and `floating_lyrics::fit_lines` resizes (top-left kept, then kept on the work area); the
  Android window wraps its content. The floor is the lock button (44 CSS px).
- Android: `FLAG_LAYOUT_IN_SCREEN | FLAG_LAYOUT_NO_LIMITS` and cutout mode SHORT_EDGES; clamping and centring use
  the real display size, so the overlay can be dragged over the status bar. Windows still clamps to the work area.
- `opacityPercent` for taskbar and floating lyrics is 1–100 (Rust `OPACITY_RANGE_PERCENT`, JS `LYRICS_OPACITY_PERCENT`,
  Kotlin `FloatingLyricsRules.opacityPercent`). Android fixed mode is still capped at the system limit (~0.8).
- Android keeps portrait and landscape apart: `widthPx` is the portrait width and `landscapeWidthPx` the landscape
  one (the slider, labelled 「寬度（直向）／（橫向）」, edits the current orientation); the position is saved per
  orientation (`floatingLyrics.position` portrait, `landscapePosition` landscape; see the screen-ratio section). A rotation
  (`ComponentCallbacks.onConfigurationChanged`) applies that orientation's width and saved position; with none it is
  centred. Reset clears only the current orientation. Windows has one width (`widthPx`); with no saved position the
  window is centred on the primary monitor, as an Android orientation without one is centred on the screen.
- Settings layout: the floating tab's 「對齊」 row is labelled 「文字排版」 (text alignment inside the panel,
  `LyricsLookSettings` `alignLabel`). The 「模式」 row is gone. A 「面板」 item, the same on both
  platforms except that 「移動到狀態列」 is Android only (originally a 「狀態列」 mode; now a one-shot move, see the
  later amendment), holds 「移動到狀態列」, a D-pad (↑ ↓ ← →, 1 px per tap, saved per
  orientation on Android) whose centre is the lock toggle (lock icon only: locked = 固定模式, unlocked = 移動模式),
  「水平置中」 / 「垂直置中」 (one axis only, the other kept; Windows: the monitor holding the panel's centre point,
  `floating_lyrics_centre_axis { horizontal }` / `centre_axis`; Android: the screen, `floatingLyricsUpdate
  { centreAxis }`, saved for the current orientation), 「重設位置」 (Windows: still the primary monitor's centre) and
  the width slider. Windows arrows call `floating_lyrics_nudge { dx, dy }` (1 physical px, kept on the
  work area; the move event saves the position); Android sends `floatingLyricsUpdate { nudgeX, nudgeY }`.
- (Superseded: 「狀態列」 is no longer a mode; it is now the one-shot 「移動到狀態列」 action that only moves the panel so
  the lyric area's vertical centre lines up with the status bar, without changing font, translation or panel rules —
  see “「移動到狀態列」 is a move only” below. Original text kept for history:) Android 「狀態列」 toggled a
  per-orientation mode (`statusbar_portrait` / `statusbar_landscape`): no padding, lock button as tall as the status bar
  (`status_bar_height`), main line only, font sized so its line (text height × 1.1) equals the status bar height
  (`FloatingLyricsRules.fontForLineHeight`), and the panel moved to y = 0 beside the top cutout on the roomier side
  (`statusBarX`; centred with no cutout); the position is saved for that orientation. The D-pad moves the panel 1 px,
  saved for the current orientation. `floatingLyricsStatus`
  returns `statusBar` for the current orientation; the page refreshes it on rotation. Width stays the per-orientation
  width setting.

## Amendment (2026-10-23): lock gutter, no padding, width 100–screen, D-pad repeat, smooth Android scroll

- No padding and no minimum height: the panel is only the lines (text height × 1.1, line-height 1.375 em). The lock
  button is as tall as the main line (`ceil(font × 1.375)`; the status bar height in 狀態列 mode), so it scales with
  the font and DPI and never props the panel open.
- No left gutter. The lyric area, which alone carries the move-mode background, starts at the panel's left edge; the
  lock sits in a transparent gutter on the right, as wide as the lock. `widthPx` / `landscapeWidthPx` are the
  **lyric area** width; the panel is that width plus the gutter. 水平置中, 重設位置 and first use centre the lyric
  area (not the panel) on the monitor / screen, per orientation on Android.
- Width range 100–8192 stored (CSS px / dp); on screen the lyric area is narrowed so it and the gutter fit the
  current monitor (Windows: the one holding the panel, `floating_lyrics_screen_width`) or the current orientation's
  screen width (Android `floatingLyricsStatus.screenWidthDp`). The slider's maximum is that screen width.
- 面板 layout: 「移動到狀態列」 on its own row (Android only); then the D-pad (lock toggle in the centre) with a vertical
  stack 水平置中 / 垂直置中 / 重設位置 to its right; then the width slider. D-pad: a tap moves 1 px; held past 300 ms it
  repeats 1 px every 33.3 ms (30 px/s; the hold delay stays 300 ms) until pointer up / leave / cancel (`pressFloatingLyricsNudge`); the position is saved once
  on release (Android `nudgeX/nudgeY` with `save: false`, then `savePosition: true`).
- Android scroll fps: measured with `dumpsys gfxinfo` while playing on a 120 Hz display, the overlay (already
  hardware accelerated) drew ~7 frames/s at ~5 ms each with no jank, so it was not render bound. Root cause:
  `PlaybackService.overlaySample()` returns ExoPlayer `currentPosition`, which only advances in coarse steps, and
  `LyricLineView` only invalidates when the progress changes, so the line moved only at those steps. Fix: the
  overlay carries the position on from the last report by the elapsed `uptimeMillis` while playing
  (then `FloatingLyricsRules.smoothPositionMs`; replaced by the shared playback clock, see the GL clock below), so every
  Choreographer frame has new progress and is drawn.

## Amendment (2026-10-23): shadow room, 「移動到狀態列」 is a move only

- Text shadow / glow was clipped by the tight panel. The lyric area (move-mode background; where the text is drawn
  and aligned) stays text height × 1.1 (main line plus the translation line when drawn). The whole window / overlay
  is text height × 1.5 (Windows `FLOATING_PANEL_LINE_HEIGHT` 1.875 em of the line font sizes; Android `panelRoomPx` =
  area × 2 / 11 above and below) with the area vertically centred for a single row (see the 2026-10-25 amendment for
  the translation row); the room around it is transparent. A transparent side
  margin of 0.25 em (`SIDE_MARGIN_EM`, at least 1 px) sits left of the area and right of the lock gutter.
  The window is margin + area + lock + margin. `widthPx` / `landscapeWidthPx` are still the lyric area width;
  centring, reset and first use still centre the lyric area; the screen clamp and the slider maximum take the lock
  and both margins off the screen width. The lock keeps the main line height. Android lets the shadow draw past
  the line views (`clipChildren = false`; a line only clips its sides while it slides).
- 「移動到狀態列」 (Android) is no longer a mode. The old per-orientation status bar mode fitted the font to the bar,
  dropped the translation and set y = 0, so the first tap filled the bar regardless of the font size and the next
  tap behaved differently. Now the tap only moves the panel: the user's font size, translation line and the panel
  rules above are unchanged; y puts the panel's (hence the lyric area's) vertical centre on the status bar's
  (`centredOnBar`, may be above the screen top), x as before beside the cutout (`statusBarX`). It depends only on
  the current size, so every tap lands the same; the position is saved for the current orientation. The old
  `statusbar_<orientation>` preference and `floatingLyricsStatus.statusBar` are gone.
- **Amendment (2026-10-25): the saved position is the lyric area's top-left; the room above comes from the main row
  alone.** Turning 「顯示譯文」 on moved the first row down: the room above the area was 2/11 of the *whole* area, so it
  grew with the translation row while the window's top stayed. Now the room above (`panelTopRoomPx`; Windows
  `floating_top_room_px`) is 2/15 of the main row's slot (text height × 1.1) and never changes with the translation; the
  translation row hangs below the main row and only the room *below* follows the whole area (Android keeps the fixed
  window height with the row reserved for the track; Windows still fits the height to the rows drawn). The saved
  position (`floatingLyrics.position` / `landscapePosition`, a ratio of the screen since the screen-ratio section) is
  the lyric area's top-left, and the window is that less (side margin, room above): Android `FloatingLyricsRules.windowOrigin` /
  `areaOrigin`, `clampWindowToArea`, `lockTop`; Windows `Gutters::window_from_area` / `area_from_window` (`Gutters`
  now also carries `top` and `bottom`; `text_insets(gutter)`). Placement at start, drag, nudge, centre, reset, status-bar
  mode, clamps, the width slider and font changes all go through them; a font change moves the window by the change of
  margin and room so the area stays put (Android `syncPanelOrigin`, Windows `apply_target` with the gutters the window
  was placed with). The first row sits in a slot derived from the chosen font only (`floating_main_slot_css`), so even
  sub-pixel rounding cannot move it. The lock stays centred on the lyric area (`floating_lock_top_px`). Positions saved
  before this amendment were the window's top-left and were not converted (a few pixels off until nudged or reset).
- 「動畫」 setting (taskbar and floating lyrics, saved apart as `animation`: `none` default / `continuous`; older
  files and unknown values read as `none`). `none` is the one-line-at-a-time look above. `continuous` joins every
  timed line with some text into one strip, lines separated by U+3000 (one em of the main line), and the translations
  into a second strip with the same cells (a cell is as wide as the wider of its line and its translation; the text is
  aligned inside it), so each translation stays under its line. The strip is shifted so the current line's anchor
  (left edge / middle / right edge for left / centre / right) sits on the same point of the lyric area, gliding
  linearly to the next line's anchor until that line starts. Amended (superseded by the centre rule further down): the strip always uses the right anchor
  (`LYRICS_STRIP_ALIGN` / `FloatingLyricsRules.STRIP_ALIGN` = right; cells' text right-aligned too), whatever the
  文字排版 setting, whose buttons stay enabled and apply to 「無」; before the first line it rests on the first, after the
  last on the last (Rust `player-lyrics-rules::strip_offset`, Kotlin `FloatingLyricsRules.stripOffset`; the JS copy `lyrics-strip.js` is deleted). The shift is
  a pure function of the lyrics time (position + offsets), so seek and pause follow the playback clock at once.
  Amended (2026-10-23, measured): only the cells that can show during the current glide plus one lyric area of margin
  on each side are drawn (`lyricsStripWindow`, Kotlin `FloatingLyricsRules.stripWindow`); each keeps its layout offset
  (absolutely placed on Windows, widths measured with a canvas), so the swap at a line change moves nothing. A strip of
  the whole song cost about 20x the CPU/GPU per frame (Edge test: 120 lines ~2.5 s CPU/s vs 9 lines ~0.13 s/s) and,
  since all WebView2 windows share one GPU process, slowed the main window, more so with a taskbar window per monitor.
  Amended (2026-10-23, user decision; supersedes the right anchor): the anchor is the lyric area's horizontal CENTRE. When
  a line starts, its LEFT edge sits exactly on the centre, and the strip slides left linearly so the next line's left
  edge reaches the centre exactly when that line starts (`LYRICS_STRIP_ALIGN` = left, `LYRICS_STRIP_TARGET` = center;
  Kotlin `STRIP_ALIGN` / `STRIP_TARGET`; `lyricsStripOffset` / `stripOffset` take the target apart from the anchor). It
  depends only on the lyric area's width, not on the panel width, and ignores the 文字排版 setting (buttons stay
  enabled); cells' text is left-aligned. The lines before the current one fill the left half, so the window margin
  still covers both sides.
  Windows runs each glide as a linear CSS animation re-planned at every line start and clock correction; Android
  redraws the strip in `LyricLineView` every display frame while playing. The strip is cut at the lyric area's sides.

## Amendment (2026-10-23): continuous animation dims the lines that are not current

（已被取代：`inactiveOpacityPercent`、`lyricsStripFocus`／`lyricsLineWeight`／`lyricsLineOpacityFactor` 的 200 ms 行淡化和 `lyrics-inactive-opacity` 廣播在原生視窗與 Android 連續模式都不再使用——連續模式的透明度只來自靜態遮罩的主要／次要兩個值；Android 的 `cellWeight` 僅殘留於舊程式路徑。以下為當時的決定，保留作歷史。）

- In the continuous animation the current line keeps the window's own 「透明度」 (taskbar / floating `opacityPercent`,
  applied to the whole window as before). Every other line that can be seen (the previous and next one, and any
  further ones in view) is also multiplied by the shared lyrics setting 「非目前歌詞透明度」
  (`lyricsPreferences.inactiveOpacityPercent`, 10–100, default 50, the one Now Playing already uses; no new setting).
  Example: main 80%, not-current 50% -> 40%. The translation strip follows its own line. The animation 「無」 is
  unchanged (`lyricsLineOpacityFactor` returns 1 for it).
- The fade is a function of the lyrics position, not an event timer. Over the last 200 ms before a line starts
  (`LYRICS_FADE_MS`; shortened to the current line's own length when that is shorter) the current line fades linearly
  from 1 to the not-current factor and the next from the factor to 1, so both finish at the very moment the glide
  reaches the next line. Before the first line nothing is dimmed (every line is 1, like Now Playing). So
  that the first line's start is no jump, the same 200 ms rule applies to it: in the 200 ms before the first line
  starts (shortened so it never begins before position 0) every line except the first fades from 1 to the
  not-current factor, and the first stays 1; at its start it is the current line and the others are already at the
  factor. From the last line's start nothing fades (it stays 1). Android computes the same weights from its own position (`FloatingLyricsRules.cellWeight`), so a prelude shorter than 200 ms starts already part-way through the first-line lead-in at position 0, whereas Windows shortens the fade so it never begins before position 0. Pure functions (then in `lyrics-strip.js`, now only Rust `strip_focus` / `line_weight`):
  `lyricsStripFocus(startTimesMs, positionMs)` -> `{ current, incoming, progress, fadeStartMs, fadeMs }`,
  `lyricsLineWeight(focus, index)` (0 not current ... 1 current) and
  `lyricsLineOpacityFactor(weight, inactiveOpacityPercent, animation)` = `inactive + (1 - inactive) * weight` (the
  percent goes through the existing normalize). A seek, a pause or a resume re-plans like the glide does: while
  playing, the cells whose weight changes in the fade (the two lines, or before the first line every line but the first) get one opacity-only CSS animation (delay = fadeStart - position, negative when
  already in progress, fill both; names alternate a/b so a re-plan restarts it); when paused the static value at
  that position is shown. All other cells carry a static `opacity`.
- Cost: opacity only (no layout, no text repaint); one `opacity` per cell of the already windowed strip (about 9
  cells), no `will-change` per cell (no extra layer per line); the compositor makes a layer for the two animated
  cells only during their 200 ms. The window opacity stays on the container, so main x not-current needs no second
  multiplication.
- How the value reaches the windows (Windows): the main window (the settings live there) broadcasts the event
  `lyrics-inactive-opacity` (payload: the integer percent) whenever `lyricsPreferences.inactiveOpacityPercent`
  changes (so the slider's unsaved preview shows live) and when a lyrics window may have opened; each window also reads
  `settings_get_lyrics_preferences` once when it starts and runs the value through `normalizeLyricsPreferences`. No Rust
  change.
- Android contract (the overlay draws natively): the page sends `floating_lyrics_android` / `floatingLyricsUpdate` with
  the payload `{ "inactiveOpacityPercent": <integer 10..100> }` as its own top-level key (next to `settings`, `data`,
  `setLocked`...), on every change of the lyrics general setting and when the app starts (it is not part of
  `settings`, which stays the floating look). Unknown to an older overlay, which ignores it. The overlay must run the
  same rule on its own smoothed position (`position + offsetMs`): factor of a line = `inactive + (1 - inactive) *
  weight`, weight from the focus above with a 200 ms fade ending at the next line's start, multiplied by the overlay's own
  opacity.

## Amendment (2026-10-23): text-shadow on the text, no parent filter

- Decision: the text shadow of the taskbar lyrics and the Windows floating lyrics (one component,
  `src/lib/TaskbarLyricsView.svelte`) is a single-layer `text-shadow` on the text elements themselves
  (`.taskbar-lyrics-track`, `.taskbar-lyrics-strip-text`); there is no `filter` / `drop-shadow` on any parent. The blur radius
  is `--taskbar-lyrics-shadow-blur` (0.3em, the old filter's standard deviation) x 2 to keep the old look. In shadow mode
  the clipping containers (`.taskbar-lyrics-main`, `-translation`) use `overflow: clip` with `overflow-clip-margin` equal
  to the shadow radius and no padding (scrolling and alignment measure `clientWidth`).
  `tests/taskbar-lyrics-single-shadow.test.mjs` checks: no filter / drop-shadow, a single `text-shadow` layer, the animated
  cells are not under a filter, no new `will-change`.
- Reason: in the continuous animation a parent filter recomputes the blur of the whole area on every frame (and whenever the
  fading opacity changes), and all WebView2 windows share one GPU process. The maintainer measured that, with continuous
  lyrics open, the album-detail cover collapse in the main window dropped frames badly (one lyrics window: low frame rate;
  two: frozen), while animation 「無」 was fine.
- Trade-off: the shadow shape differs slightly from the old filter; the shadow at a clipped edge is kept at most 0.6em.
  Android is not affected (native drawing).
- Status: not yet verified on the maintainer's machine. If it still drops frames, the next candidates are giving the lyrics
  windows their own `data_directory` (a separate WebView2 process group including its own GPU process) and lowering the lyrics
  windows' update rate.

## Amendment (2026-10-23): continuous-mode outline and terminal line glide

- When the selected text effect is `shadow` and animation is `continuous`, render a crisp outline instead of a blur to
  avoid re-rasterizing blur during motion. This is a rendering override only: the saved choice stays `shadow`; animation
  `none` and explicit `stroke`/`none` choices keep their selected appearance. Windows uses the existing stroke style;
  Android draws a stroke pass before the fill pass.
- The last line keeps gliding from its left-edge anchor at line start. Estimate its travel time per Unicode
  grapheme: 500 ms when its base code point is East Asian Wide / Fullwidth, 250 ms otherwise (user decision, ADR 0041
  D10, which replaced the earlier flat 500 ms); if the track ends sooner, cap the glide at track end. At arrival, measure the final
  grapheme's visual bounds and put that glyph-bounds centre at the lyric-area centre. Lyrics display offset is included
  in the lyric-time endpoint. When track duration is unknown, use the grapheme estimate without a duration cap.
- Validation: JavaScript geometry tests cover line start, midpoint, estimated arrival, track-end cap and grapheme-centre
  position; Android `FloatingLyricsRulesTest` covers the per-grapheme estimate, cap, grapheme counting and effect selection.
  Release WebView2 / device runtime check is tracked with the current build status in `docs/status/lyrics-windows.md`.

## 更新（2026-10-23，ADR 0034）

Windows 的浮動歌詞與工作列歌詞改為原生 DirectComposition 繪製（見 ADR 0034），WebView 視窗已移除；行為規則不變，唯一刻意的改變：連續模式選陰影時，Windows 原生版照畫陰影（點陣化一次，沒有每幀成本）。2026-10-24 起 Android 也一樣：每種模式都畫使用者選的效果；`LyricLineView` 把每行連同陰影／描邊點陣化成一張 Bitmap（`LineRasterCache`，外觀〔字級、顏色、效果、密度〕改變就全部重建，只保留目前條狀視窗內的行），滑動與淡化只以新位置與透明度畫該圖，不每幀模糊；陰影對齊 Windows（σ 0.3 em、文字反色 75%），描邊不變；EdgeFadeLayout 的 DST_IN 照樣淡化陰影。

## Amendment 2026-10-23: C1 glide curve

The continuous strip no longer glides piecewise linearly (the speed jumped at every line start). The offset is a
monotone C1 cubic Hermite (`lyricsStripCubic` / `strip_cubic` / `FloatingLyricsRules.stripOffset`) through the knots
(line start, that line's left edge on the lyric-area centre) plus the terminal knot (final arrival, last glyph centre):

- Knots are exact: at each line start that line's left edge is on the centre; at the final arrival (the per-grapheme
  estimate of ADR 0041 D10, clipped by the track end) the last glyph centre is.
- Tangents: 0 at the first knot (the strip rests before the first line, so the lead-in starts from rest) and at the
  last knot (it eases to a stop at the terminal arrival, or at the last line start when there is no terminal glide).
  Inside, the weighted harmonic mean of the two neighbouring slopes (Fritsch-Butland, as in PCHIP; weights
  `2h1+h0`, `h1+2h0`), and 0 when either slope is 0 or a neighbour has the same time (a jump). The harmonic mean is
  pulled toward the smaller slope and never exceeds 3x it, which satisfies Fritsch-Carlson, so the glide never goes
  backwards and a very short line (huge slope) does not make its neighbours rush; a long instrumental gap (tiny slope)
  makes the strip slow down around it instead of carrying the previous speed into it.
- Locality: a segment depends only on its four nearest knots, so the curve is one global function of the lyrics time.
  Seeks and pauses evaluate it at the new position as before, and the Windows plan (which covers the next three line
  starts) samples the same curve at every re-plan, so hand-overs have no kink.
- The 200 ms opacity crossfades are unchanged (superseded: no per-line fades remain, see the static mask in 目前設計細節). Word-timed lines no longer use this per-line knot set: they have two knots per line (line start and the last word's end), see ADR 0041 D10. Non-left anchors (not used by the app) take
  max(last anchor, last cell start + glyph centre) as the terminal value so the curve stays monotone.

## Edge fade (2026-10-23)

The taskbar and floating lyric areas (Windows and Android; since the static mask, only animation 「無」; continuous mode uses the static centre mask instead) fade out at the left and right: a
square zone on each side, as wide as the area is high (half the width when the area is narrower than twice its height),
where everything the lyrics draw (main line, translation, shadow, outline) falls linearly from opaque at the inner
edge to transparent at the outer edge. The padlock column and the move-mode background are not faded. Since the outer
edge is transparent, the horizontal clip room kept for the shadow at the area's sides is gone. Rules:
`player-lyrics-rules::edge_fade_*` (shared vectors `edgeFade`),
`FloatingLyricsRules.edgeFade*`. Android masks the lyric column (`EdgeFadeLayout`) with a `LinearGradient` in
`DST_IN` on a saved layer. Windows (from 2026-10-23) renders the lyric content once per window into a `CompositionVisualSurface`
and paints it through a `CompositionMaskBrush` whose mask is a static horizontal gradient from the same rule, which
needs Windows.UI.Composition and so Windows 10 1809 or later (older systems get no lyrics windows). The first Windows
version used static clipped bands, each with its own copy of the lyrics (about 1,300 visuals per window). With 3
windows on a 120 Hz display, dwm.exe used about 95% of one core and composed only 33 frames/s. With the mask it is
within noise of having no fade (about 25% vs 28% here, at full 120/60 Hz; see ADR 0034). Since 2026-10-24 the
Windows renderer samples the glide, fades and scroll itself on every composition frame and commits only values that
changed by at least one device pixel (or 1/255 opacity); see ADR 0034.

## Placement clamp and width changes (2026-10-24)

The floating panel is kept on screen by its lyric text area, not by the whole window: the transparent side margin
left of the lyric area, the margin right of the padlock (so the padlock itself stays reachable) and the room above
and below the lyric area may hang past the work area (Windows `place_on_monitors_with` with `text_insets`, used by
every placement: drag check, saved position restore, nudge, centre-axis, reset and the 2 s monitor check; Android
`FloatingLyricsRules.clampPosition` with insets, `textVerticalInset`). A width change (寬度) keeps the lyric area's
horizontal centre (`resize_around_centre` / `resizeAroundCentre`, the centre that 水平置中 aligns), then the clamp
shifts the panel just enough and the result is saved like a drag; on Android per orientation, and a rotation's own
width change does not count as a resize.

Mouse dragging in move mode (Windows, 2026-10-24) no longer goes through `HTCAPTION`: the system caption drag keeps the
window on screen and stopped before the transparent margins could leave it. The window now captures the mouse on a
button press outside the padlock and follows the cursor with `SetWindowPos`; on release (`WM_CAPTURECHANGED`) the app
applies the placement rule once (`settle_after_drag`), and the move events still save the position 700 ms after moving
stops. Android's drag already clamps with the text insets on every move.

## 目前設計細節（自 AGENTS.md 移入）

以下是目前仍有效的實作細節；AGENTS.md 只保留摘要與指向本節的連結。

浮動歌詞（ADR 0032，Windows 置頂透明視窗與 Android 系統懸浮窗）：`settings.floatingLyrics`（`FloatingLyricsSettings`，外觀欄位與夾值同 `taskbarLyrics`，另有 `enabled` 預設關、`locked`、`position`）；可與工作列歌詞同時開啟。Windows：`src-tauri/src/floating_lyrics.rs`；移動模式由我們自己捕捉滑鼠並以 `SetWindowPos` 移動（可越過螢幕邊），放開時套用擺位規則，移動停止 700 ms 後存位置；擺位規則：只有歌詞區必須留在工作區內，透明邊與陰影空間可超出、鎖頭仍可點；固定模式整窗穿透（`WS_EX_TRANSPARENT`），100 ms 監看游標，只有游標在解鎖按鈕上時才接收滑鼠。指令 `settings_get/set_floating_lyrics`、`floating_lyrics_set_locked`、`floating_lyrics_reset_position`（主螢幕正中央）、`floating_lyrics_fit`、`floating_lyrics_nudge { dx, dy }`、`floating_lyrics_centre_axis`（以面板中心所在螢幕為準）。版面：`widthPx`（儲存範圍 100–8192，Windows CSS px、Android dp，預設 800；畫面上歌詞區會縮到目前螢幕寬內，滑桿上限＝該螢幕寬；Android 另有 `landscapeWidthPx`）是**歌詞區**寬；面板＝左右各 0.25 em 透明邊＋歌詞區＋右側透明鎖頭欄（邊長＝主行行高）；歌詞區高＝文字高×1.1（背景與對齊處）；上方透明空間只由主行決定（顯示譯文不會讓第一行移動），下方空間隨整個歌詞區；儲存的位置是歌詞區左上角（不是視窗的）占螢幕的比例；無內距、無最小高度；移動模式背景只在歌詞區；寬度改變保持歌詞區中心並如拖曳般存檔；水平置中、重設、首次使用都以歌詞區置中。鎖頭圖示表示目前狀態（可移動＝開鎖、鎖定＝閉鎖）。設定頁「面板」：Android 獨有一列「移動到狀態列」（只把面板移到歌詞區垂直中心對齊狀態列、水平避開鏡頭，`centredOnBar`，不改字級與規則，依方向儲存），下一列左為十字鍵（中心為鎖頭；單擊 1 px，按住 300 ms 後每 1/30 秒（約 33.3 ms，`FLOATING_LYRICS_NUDGE_REPEAT`）1 px，放開才存檔）、右為直排「水平置中／垂直置中／重設位置」，其後寬度滑桿；「對齊」在浮動頁叫「文字排版」。Android：`FloatingLyricsOverlay.kt`（`TYPE_APPLICATION_OVERLAY`，`FLAG_LAYOUT_IN_SCREEN | FLAG_LAYOUT_NO_LIMITS`，可拖到狀態列上），頁面以 `floating_lyrics_android` 送 `floatingLyricsUpdate`（settings／data／setLocked／resetPosition／nudge／centreAxis 等頂層鍵）、`floatingLyricsStatus`、`openOverlayPermissionSettings`；行由 OpenGL ES 渲染執行緒繪製（`GlLyricsRenderer`，時鐘取自 `PlaybackService` 發布的 `ClockSnapshot`，陰影連同行點陣化成紋理，1/8 px 次像素位移；翻譯列整首固定預留，視窗高度固定；沒有備援，GL 失敗就什麼都不顯示，關閉再開啟才重試）；直向／橫向各存寬度（`widthPx`／`landscapeWidthPx`）與位置；鎖定與位置兩平台都存在 `settings.json`（Rust 唯一寫入者，比例單位，見下方 “Position as a screen ratio in settings.json”）；權限只能由使用者在系統設定頁開啟（禁止 adb 授權）；固定模式 `FLAG_NOT_TOUCHABLE`，Android 12+ 穿透視窗 alpha 取設定值與系統上限（通常 0.8）較小者。每首延遲由 Rust 讀曲庫資料庫並併進 `data.offsetMs`（頁面只送歌詞自己的偏移），儲存時 Rust 直接重送，與 Windows 同一條路（`lyrics_timing_offset.rs`）。限制：只顯示有時間軸的歌詞；WebView 暫停時換歌，新歌詞要等頁面恢復才送到。待使用者實機驗收。

連續動畫與透明度（兩種歌詞視窗共用，`animation`：`none` 預設／`continuous`，工作列與浮動分開儲存）：連續＝所有歌詞以 U+3000 接成一條、譯文同寬格並排成第二條；目前行左緣在該行開始時對齊歌詞區水平中心（`LYRICS_STRIP_ALIGN`＝left、`LYRICS_STRIP_TARGET`＝center，只看歌詞區寬），滑動曲線是穿過各節點的單調 C1 三次 Hermite（`lyricsStripCubic`／Rust `strip_cubic`／Kotlin `stripOffset`；首末切線 0，中間為 Fritsch–Butland 加權調和平均），末句依字元叢集數估算滑動時間（全形字元 500 ms、其他 250 ms，見 ADR 0041 D10；曲目結束更早時提前收住），抵達時最後一個字形中心對準歌詞區中心。只繪製會出現的行加左右各一個歌詞區寬（`lyricsStripWindow`／`FloatingLyricsRules.stripWindow`），不可把整首歌放進捲動條。透明度（現況）：每個分頁各自存「主要透明度」`mainOpacityPercent`（1–100、預設 100）與「次要透明度」`secondaryOpacityPercent`（1–100、預設 50，可大於主要）；動畫「無」時整條歌詞以主要透明度繪製；連續模式（行級與逐字）以固定在歌詞區的靜態置中遮罩承載兩個值（中心 1 em 為主要、向兩端線性降到次要、最外 1 em 降到 0；`player-lyrics-rules` 的 `centre_mask_stops`，Kotlin `WordLyricsRules.centreMaskStops`），沒有逐行淡化與邊緣淡出，原生視窗每個格子的透明度係數恆為 1，Android 的 `lineViewAlpha` 在連續模式為 1。舊的 `inactiveOpacityPercent`、200 ms 行淡化與 `lyrics-inactive-opacity` 廣播已不存在。連續模式選陰影時 Windows 與 Android 都照畫陰影（Android 待平板實機驗收）。邊緣淡出（動畫「無」；連續模式改用上述遮罩）：歌詞區左右各一個正方形淡出區（寬＝歌詞區高，歌詞區寬不足兩倍高時各取一半），由內緣 1 線性降到外緣 0，文字與陰影／描邊都套用，鎖頭欄與移動模式背景不淡出；規則 `edge_fade_width`／`edge_fade_opacity`（JS `lyricsEdgeFadeWidth`／`lyricsEdgeFadeOpacity`，Kotlin 同名）；Windows 以 `CompositionVisualSurface`＋`CompositionMaskBrush`＋靜態水平漸層（`sampling::edge_fade_stops`）遮罩，只在尺寸／DPI／歌詞區改變時重建；Android `EdgeFadeLayout` 以 saveLayer＋`DST_IN` 遮罩。工作列與浮動歌詞同時開連續動畫有性能負擔，建議一次只開一種。

## Amendment: main and secondary opacity

`opacityPercent` and the shared `inactiveOpacityPercent` described above are replaced by a per-tab pair,
`mainOpacityPercent` (1-100, default 100) and `secondaryOpacityPercent` (1-100, default 50), saved separately for the
playing page, the taskbar lyrics and the floating lyrics (old keys are ignored, nothing is migrated; see ADR 0041 5.4).
Animation none draws the line at the main opacity; continuous passes both into the static mask. The
`lyrics-inactive-opacity` broadcast and Android's separate `inactiveOpacityPercent` payload are gone: the pair rides
with the window's own settings. Android's window alpha is 1, or min(1, system maximum obscuring opacity) while locked on
Android 12+, with no compensation (locked brightness is capped by the system limit).

## Amendment: font weight

`fontWeight` (100-1000, default 500) is saved apart for the floating lyrics like the other look fields; the translation
row is 50 lighter. Windows draws it through DirectWrite (ADR 0034 amendment). Android sets it with
`Typeface.create(DEFAULT, weight, false)` on API 28+ and bold from 600 below that (minSdk is 24); it is part of
`LineLook`, so a change re-rasterises every line. See ADR 0041 5.5.

## Amendment: 「暫停時隱藏」

`floatingLyrics.hideWhenPaused` (default on, saved apart from the taskbar's) reaches the overlay with the other look
fields (`floatingLyricsUpdate` settings). The rules are the Windows ones (ADR 0034 amendment) in `PauseHide.kt`
(`PauseHide.activity`, `PauseGate`, `PauseHideTest`): `ClockSnapshot` now carries `wantsPlay` (`playWhenReady`) and
`buffering`, and `PlaybackService` also publishes on `onPlayWhenReadyChanged` (a pause while buffering changes no
`isPlaying`). Playing shows; not wanted (paused) hides at once; buffering while wanted holds (a manual switch is
buffering after `setMediaItem`, seeking too); ended, idle, no player and ready-but-held-back (audio focus) hide after
3 s, which covers a natural end while the next file is checked by `MediaPreflight`. On both platforms the input is
the native player, never the page: Android reads `PlaybackService`'s `ClockSnapshot`, Windows wakes on the audio
engine's state listener and reads its state (ADR 0034 amendment). `LyricsClock.onPlayState` runs the
overlay's check on the main thread after every wake publication and `clear()`. Hiding animates the window's
`LayoutParams.alpha` from its current value to 0 (showing: to 1, or to the locked cap on Android 12+) over 200 ms with a
`ValueAnimator` (the system animator scale applies, so "remove animations" makes it instant), sets
`FLAG_NOT_TOUCHABLE` and hides the lock button at once, and once faded out the render thread stops asking for frames
(`LyricsRenderThread.setSuspended`); showing resumes frames with a full redraw before the alpha rises. A new overlay
starts hidden until the player is seen playing. A stop clears the clock (no snapshot), so on Android it hides after the
3 s delay rather than at once.

## Amendment: position as a screen ratio in settings.json

Context: Android kept the overlay's lock state and positions in the plugin's SharedPreferences (`moe_floating_lyrics`:
`locked`, `x_/y_<orientation>` in px) while Windows kept `floatingLyrics.locked` / `position` in `settings.json`, so a
backup could not carry the Android values and a feature both platforms have was stored per platform. Decisions (the
maintainer's):

- **One store, one writer.** `settings.json` keeps `floatingLyrics.locked`, `position` and `landscapePosition` on both
  platforms; Rust is the only writer. The page's command protocol is unchanged (Windows: `floating_lyrics_set_locked`,
  `floating_lyrics_reset_position`, the window's own moves; Android: `floatingLyricsUpdate { setLocked, resetPosition,
  savePosition, nudgeX/Y, centreAxis, moveToStatusBar }`); only the storage behind it changed. `settings_set_floating_lyrics`
  keeps the stored `locked`, `position` and `landscapePosition` whatever the page sends (a stale page copy can never
  overwrite them), on every platform (`settings::page_floating_lyrics`).
- **Android path.** `android_floating.rs` holds a copy of the three values, seeded at startup. The overlay
  (`FloatingLyricsStore.kt`) reads it over JNI (`nativeState`; null until the settings were read in this process: the
  overlay keeps its in-memory values, initially unlocked and centred, and asks again on the next read) and reports every
  change over JNI (`nativeSave`, only the keys that changed, `null` clears a position). The copy changes at once and a
  worker thread writes `settings.json` and emits `floating-lyrics-settings`, so the Android main thread never waits for
  the disk; changes made before Rust answered are sent once it does.
- **Unit: a ratio of the screen.** Stored value = lyric area origin / screen size: `x = (areaX - screenLeft) /
  screenWidth`, `y` likewise (not divided by the screen less the area). Screen = the whole virtual desktop on Windows
  (bounding box of every monitor; chosen over the monitor holding the panel) and the display in the current
  orientation on Android. Reasons: a pixel position means nothing on another screen size or monitor layout, and one
  unit lets both platforms share the rule and the vectors. Since a ratio does not promise the area stays visible, a
  restored position is always clamped: only the lyric area (and the lock column right of it) must stay inside the
  work area / screen, the transparent margins and rooms may hang past it (the earlier placement semantics). Android's
  new window, rotation and carry-over all use the same restore path (ratio -> px -> clamp -> window origin).
- **Shared rules and vectors.** `player-lyrics-rules` `placement` is the reference: `position_ratio`, `position_px`
  (`origin + floor(ratio * extent + 0.5)`, so a save after a restore gives back the same pixel), `clamp_kept_box` and
  `restore_area_origin`; the generator writes `placementRatio`, `placementPx`, `placementClamp`, `placementRestore`
  (example accepted by the maintainer: a 1080 x 2400 screen and ratio (0.5, 0.1) put the area at (540, 240)). Kotlin
  (`FloatingLyricsRules`, `FloatingLyricsPlacementTest`) and the Windows placement (`place_on_monitors_with` through
  `clamp_kept_box`, test against `placementClamp`) are checked against them.
- **Field names.** `position` and `locked` are kept; `landscapePosition` is added for Android (like `landscapeWidthPx`);
  on Android `position` is the portrait position; Windows ignores `landscapePosition`. Missing = centred.
- **Old Windows pixels.** Files written before this change hold `position` as integer desktop pixels. Every file now
  carries `floatingLyrics.positionUnit: "screenRatio"`; the unit is told by that marker, never guessed from the values
  (a ratio of exactly 0 or 1 is not taken for pixels). A file without it is read as pixels, converted once with the
  virtual desktop at that moment and written back with the marker; on Android such a value (only ever a Windows
  desktop position) is dropped. An older build reading a new file fails to read the ratio as pixels and centres the
  panel; what it writes back has no marker and is read as pixels again.
- **Old Android values.** `FloatingLyricsLegacyPrefs` carries `locked` and `x_/y_<orientation>` over once, each
  orientation converted with that orientation's screen at that moment, through `nativeImportLegacy`, which writes the
  file before it returns (it runs on a thread of its own). A position already in `settings.json` is kept; the lock
  state is taken from the old store when it had one (the `settings.json` value was never used on Android before). Only
  after Rust has written them are all keys but the debug flag `trace` cleared and the `migrated` marker set; when Rust
  cannot take them yet nothing is cleared and the next overlay update tries again.
- **Backups.** `manifest.json` records the platform and a zip from the other platform is refused, so a desktop position
  never becomes a phone position (or the reverse) through a zip. A `settings.json` imported on its own carries no
  platform; its positions are kept (and clamped when restored). `locked` is a plain bool.

Consequences: 「移動到狀態列」 may put the area above the screen top; after a restart or rotation the clamp brings it back
to y = 0. Not verified on the devices yet (phone, tablet, Windows multi-monitor).

## Android overlay rendering notes (frame cost)

### Current renderer: OpenGL ES on a render thread (default)

The overlay window keeps Views only for the lock button and touch handling. The lyrics are drawn by `GlLyricsRenderer`
into a `SurfaceView` (translucent, default z-order, so the real lock `ImageButton` sits above it) on a thread of its
own: the app's main thread, which the WebView shares, pays nothing per frame.

- **Threads.** Main: window add/remove/`updateViewLayout` (drag, nudge, resize, rotation), the lock button, JSON parse,
  `SurfaceHolder.Callback`. `moe-lyrics-render` (`LyricsRenderThread`, display priority): EGL context and window
  surface, its own `Choreographer`, the planner, GL. `moe-lyrics-build` (`GlLyricsPanel`, low priority): `RenderBuilder`
  turns the overlay's `RenderInputs` into the immutable `RenderState` (`RenderModel`: lines, widths, strip cells, glyph
  centres, knots, karaoke glides; `RenderLook`: raster looks with a generation, the layout, the mask stops).
  `moe-lyrics-raster` (`RasterWorker`): line images. The render thread follows whatever refresh rate the display is
  set to; nothing asks for one.
- **Clock.** `PlaybackService` publishes an immutable `ClockSnapshot` (track, generation, position, anchor, playing,
  speed, active, duration) into `LyricsClock.snapshot` on the player's (main) thread on every player event
  (`onIsPlayingChanged`, `onPositionDiscontinuity`, `onMediaItemTransition`, `onPlaybackStateChanged`,
  `onPlaybackParametersChanged`) and, while the GL overlay exists, every 40 ms (`CLOCK_POLL_MS`) with the newest position.
  The position is the one the service reports to Rust (`reportedPosition`: the output sink's own record and its time;
  not sounding yet = held at the start of the course, not carried), with its interval (the sink's measured update
  interval plus the poll's). The anchor is `System.nanoTime()`, the same base as `Choreographer`'s frame time
  (CLOCK_MONOTONIC; `elapsedRealtimeNanos` is CLOCK_BOOTTIME and would differ after a suspend). The render thread
  (`ClockModel`) runs the shared playback clock (`PlaybackClockRules`, ADR 0028, the same rule as the page and the
  Windows renderer): every `SAMPLE_INTERVAL_MS`, and at once after a wake publication, it advances the reading to the
  frame time (`extrapolatePositionMs`, at most two intervals) and applies it as a sample; a seek discontinuity is a
  manual jump.
- **Planning** is a pure function, `LyricsFramePlanner`: clock + model + look -> `FrameParams` (strip offset and cell
  window, line indices and x, karaoke edge x, whether anything moves, the lyrics time of the next change). Same rules
  and shared vectors as the Windows planner, on a fractional clock. Positions are rounded to 1/8 px while moving and to whole
  pixels at rest (a still line stays crisp). A frame equal to the last one is not drawn; when nothing moves no frame is
  requested and the thread sleeps until the next line's time, a clock event, a new state or a finished texture.
- **Drawing** is GLES 2.0 (EGL14, RGBA8888 with alpha), one clear and one draw per frame. A line image is a
  premultiplied texture made by `LineRasteriser.renderTiles` (text with its shadow or outline baked in); a line wider
  than a texture is cut into tiles of at most 2046 columns, each with a one-pixel apron so linear filtering at a
  sub-pixel position shows no seam (`TilePlan`). The fragment shader samples the line at the sub-pixel position and
  multiplies by a mask computed from six gradient stops (the edge fade times the main opacity for animation none, the
  centre mask for continuous); a karaoke line mixes the text-colour and the accent image at the edge. The move-mode
  background is a rounded-rectangle shader drawn first: the SurfaceView sits behind the window, so anything the window
  itself drew would cover the text. Uploads are limited to about 1.5 MB per frame; textures are kept for the prefetch
  window (strip: two area widths each side of the view, nearest the centre first; none: the shown line, the next, the
  previous, the one after the next) under a 48 MB least-recently-used cap (`TextureStore`, `LruBytes`). A look change
  (generation) drops everything and discards results in flight. A lost context is rebuilt, a lost surface waits for the
  next one, three failures in a row (or a set-up that cannot work) end in `onFatal`: the overlay logs the reason (tag `MoeMediaIndex`), takes its window down and shows nothing until it is switched off and on again.
- **Window.** The height is fixed by `LyricsLayout`: the room above (from the main row alone), the main row, the
  translation row when it is reserved, and the room below (2/11 of the whole area). The translation row is reserved for the whole track when the track has
  any translation and the switch is on, so the window never resizes when lines change. Locked: `FLAG_NOT_TOUCHABLE`
  and, on Android 12+, `LayoutParams.alpha` = min(1, `maximumObscuringOpacityForTouch`). That is the window's alpha, so
  it covers the SurfaceView's layer too (children inherit the parent layer's alpha in SurfaceFlinger; to be confirmed on
  the device); the drawn values are not compensated.
- **No fallback.** The Views renderer (`LyricLineView`, `EdgeFadeLayout`, `LineRasterCache`, the 100 ms tick and the
  Choreographer chain on the main thread, `FloatingLyricsOverlay.Sample`, `PlaybackService.floatingLyricsSample`) and the
  hidden `debug.moe.lyrics.renderer` switch were deleted once GL was validated on the phone. If EGL or the render thread
  cannot work, the overlay logs the reason and shows nothing; it does not try again until the user switches it off and on
  again. `LineLook` and `LineRasteriser.renderTiles` stay for the GL path.
- Not decided here: a user-visible renderer option (there is none).

### Diagnostics

- **Diagnostics** (`LyricsTrace.kt`, free when off): system property `debug.moe.lyrics.trace` = 1 or the
  `moe_floating_lyrics` boolean `trace`, read when the overlay window is created. Trace sections `moeLyrics.render`,
  `moeLyrics.draw`, `moeLyrics.applyData`, `moeLyrics.raster`; every 5 s one logcat line (tag `MoeMediaIndex`) with the
  rasterise calls and ms. The GL thread reports (`lyrics gl 5s`): frames drawn and skipped as unchanged, planner + draw
  time per drawn frame (p50 / p99, the swap is not included), texture uploads and bytes, and the texture cache size.
