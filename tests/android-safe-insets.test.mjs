// Edge content keeps clear of the Android system bars on all four sides (landscape side navigation bar
// included), using the single --android-safe-* mechanism set from MainActivity's WindowInsets.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
const favorite = readFileSync(new URL('../src/lib/FavoritePopover.svelte', import.meta.url), 'utf8');
const policy = readFileSync(
  new URL('../src-tauri/gen/android/app/src/main/java/com/moemusicplayer/app/AndroidInsetsPolicy.kt', import.meta.url),
  'utf8',
);
const activity = readFileSync(
  new URL('../src-tauri/gen/android/app/src/main/java/com/moemusicplayer/app/MainActivity.kt', import.meta.url),
  'utf8',
);

/** @param {string} selector */
function rule(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = css.match(new RegExp(`(?:^|\\n)${escaped} \\{([^}]*)\\}`));
  assert.ok(match, `missing rule ${selector}`);
  return match[1];
}

test('native insets cover left, top and right from systemBars | displayCutout, and reach the page on every change', () => {
  for (const side of ['left', 'top', 'right']) {
    assert.match(policy, new RegExp(`${side} = maxOf\\(systemBars\\.${side}, displayCutout\\.${side}, tappableElement\\.${side}\\)`));
  }
  assert.match(policy, /bottom = tappableElement\.bottom/);
  assert.match(activity, /setOnApplyWindowInsetsListener/);
  assert.match(activity, /\.put\("safeLeftPx", insets\.controls\.left\)/);
  assert.match(activity, /\.put\("safeRightPx", insets\.controls\.right\)/);
  assert.match(activity, /moe:android-insets/);
  for (const property of ['--android-safe-left', '--android-safe-top', '--android-safe-right', '--android-safe-bottom']) {
    assert.ok(app.includes(`['${property}', insets.`), `App.svelte must set ${property}`);
  }
});

test('the app shell pads all four sides, so the top bars, sidebar, drawer, dock and lists sit inside the safe area', () => {
  assert.match(rule('.app-shell'), /padding: var\(--android-safe-top\) var\(--android-safe-right\) var\(--android-safe-bottom\) var\(--android-safe-left\);/);
  // Children of the shell grid (no fixed positioning): the main top bar lives in .workspace, the Now Playing bar
  // in the overlay, the drawer is absolute inside the overlay and every .locate-fab is absolute inside its list.
  assert.match(rule('.workspace'), /grid-row: 1;/);
  assert.doesNotMatch(rule('.workspace'), /position: fixed/);
  assert.match(rule('.now-playing-overlay'), /position: relative;[^]*grid-row: 1;/);
  assert.match(rule('.now-playing-quick-settings-drawer'), /position: absolute;/);
  assert.match(rule('.now-playing-quick-settings-drawer'), /inset: calc\(-1 \* var\(--android-safe-top, 0px\)\) 0 0 auto;/);
  assert.match(rule('.locate-fab'), /position: absolute;/);
  assert.match(rule('.sidebar'), /grid-column: 1;/);
});

test('window-fixed edge surfaces apply the safe insets themselves', () => {
  const panel = css.match(/\.app-shell \.sidebar\.floating-surface \{([^}]*)\}/)?.[1] ?? '';
  assert.match(panel, /padding-top: calc\(var\(--sidebar-brand-inset\) \+ var\(--android-safe-top, 0px\)\);/);
  assert.match(panel, /bottom: calc\(var\(--dock-height\) \+ var\(--android-safe-bottom, 0px\)/);
  assert.match(panel, /padding-left: calc\(var\(--sidebar-pad-x\) \+ var\(--android-safe-left, 0px\)\);/);
  assert.match(panel, /calc\(100vw - var\(--android-safe-right, 0px\) - 16px\)/);
  const notice = rule('.playback-notice');
  assert.match(notice, /left: calc\(50% \+ \(var\(--android-safe-left, 0px\) - var\(--android-safe-right, 0px\)\) \/ 2\);/);
  assert.match(notice, /max-width: calc\(100% - 32px - var\(--android-safe-left, 0px\) - var\(--android-safe-right, 0px\)\);/);
});

test('the Now Playing tools never shrink below their buttons, so none overflow past the safe edge', () => {
  assert.match(rule('.now-playing-topbar-tools'), /flex: 0 0 auto;/);
  assert.match(rule('.now-playing-header-track'), /min-width: 0;[^]*flex: 1 1 auto;/);
});

test('popovers and tooltips clamp to the safe area, not the raw window', () => {
  // The popovers are CSS-anchored (no JS measuring): the shared rule insets them by 8px plus the safe insets.
  assert.match(rule('.anchored-popover'), /inset-inline: calc\(var\(--space-8\) \+ var\(--android-safe-left, 0px\)\) calc\(var\(--space-8\) \+ var\(--android-safe-right, 0px\)\);/);
  assert.doesNotMatch(app, /getPopoverHorizontalShiftPx|getVolumePopoverLeftShiftPx/);
  assert.doesNotMatch(favorite, /getPopoverHorizontalShiftPx|getVolumePopoverLeftShiftPx/);
  assert.match(rule('.app-tooltip'), /inset-inline: calc\(var\(--space-8\) \+ var\(--android-safe-left, 0px\)\) calc\(var\(--space-8\) \+ var\(--android-safe-right, 0px\)\);/);
});
