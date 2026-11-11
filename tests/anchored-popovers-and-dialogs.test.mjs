// Popovers (volume, sleep timer, favorite) are placed by CSS anchor positioning, and every modal <dialog> closes on an
// outside click through the native `closedby="any"` (it fires the existing `cancel` handler, like Esc).
import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const css = read('src/app.css');
const app = read('src/App.svelte');
const favorite = read('src/lib/FavoritePopover.svelte');

function rule(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const bodies = [...css.matchAll(new RegExp(`(?:^|\\n)${escaped} \\{([^}]*)\\}`, 'g'))].map((match) => match[1]);
  assert.ok(bodies.length > 0, `missing rule ${selector}`);
  return bodies.join(' ');
}

/** Opening tags of every <dialog>; a `>` inside a `{...}` expression (arrow functions) does not end the tag. */
function dialogTags(source) {
  const tags = [];
  for (let start = source.indexOf('<dialog'); start >= 0; start = source.indexOf('<dialog', start + 1)) {
    if (!/[\s>]/.test(source[start + 7])) continue;
    let depth = 0;
    let end = start;
    for (; end < source.length; end += 1) {
      const char = source[end];
      if (char === '{') depth += 1;
      else if (char === '}') depth -= 1;
      else if (char === '>' && depth === 0) break;
    }
    tags.push(source.slice(start, end + 1));
  }
  return tags;
}

test('the shared anchored-popover rule centers on the anchor and stays inside the window', () => {
  const shared = rule('.anchored-popover');
  assert.match(shared, /position: fixed;/);
  assert.match(shared, /justify-self: anchor-center;/);
  assert.match(shared, /position-try-fallbacks: flip-block;/);
  assert.match(shared, /inset-block: 0;/);
  assert.match(shared, /--android-safe-left/);
  assert.match(shared, /--android-safe-right/);
  assert.match(shared, /transform: none;/);
  assert.doesNotMatch(css, /safe anchor-center/, '`safe anchor-center` overflows the inset');
  assert.match(rule('.anchored-popover-above'), /position-area: top;[^}]*align-self: end;/);
  assert.match(rule('.anchored-popover-below'), /position-area: bottom;[^}]*align-self: start;/);
});

test('each popover names its own anchor and no JS measures them', () => {
  assert.match(rule('.dock-volume'), /anchor-name: --volume-popover-anchor;/);
  assert.match(rule('.volume-popover'), /position-anchor: --volume-popover-anchor;/);
  assert.match(rule('.sleep-timer-anchor'), /anchor-name: --sleep-timer-popover-anchor;/);
  assert.match(rule('.sleep-timer-popover'), /position-anchor: --sleep-timer-popover-anchor;/);
  assert.match(favorite, /\.favorite-control \{[^}]*anchor-name: --favorite-popover-anchor;/);
  assert.match(favorite, /\.favorite-popover \{[^}]*position-anchor: --favorite-popover-anchor;/);
  assert.equal(existsSync(new URL('../src/lib/volume-popover-position.js', import.meta.url)), false);
  for (const source of [app, favorite]) {
    assert.doesNotMatch(source, /volume-popover-position|getPopoverHorizontalShiftPx|getVolumePopoverLeftShiftPx/);
    assert.doesNotMatch(source, /volumePopoverLeftShiftPx|sleepTimerPopoverShiftX|favoritePopoverShiftX|updateVolumePopoverAlignment/);
  }
  assert.doesNotMatch(css, /--volume-popover-shift-left|--sleep-timer-popover-shift-x|--favorite-popover-shift-x/);
});

test('the favorite popover still closes when the dock hides its heart button', () => {
  assert.match(favorite, /getComputedStyle\(favoriteButtonElement\)\.display === 'none'\) open = false/);
});

test('every modal dialog closes on an outside click (closedby="any"); the quick-settings drawer stays non-modal', () => {
  const files = {
    'src/App.svelte': 2,
    'src/lib/AboutPage.svelte': 2,
    'src/lib/AndroidOutputDevicesSettings.svelte': 2,
    'src/lib/FolderBrowserDialog.svelte': 1,
    'src/lib/RemoteSourcesSettings.svelte': 5,
    'src/lib/UpdateCenter.svelte': 1,
  };
  let total = 0;
  for (const [path, expected] of Object.entries(files)) {
    const source = read(path);
    const modalTags = dialogTags(source).filter((tag) => !/^<dialog open[\s>]/.test(tag));
    assert.equal(modalTags.length, expected, `${path}: modal dialog count`);
    for (const tag of modalTags) assert.match(tag, /closedby="any"/, `${path}: ${tag.slice(0, 60)}`);
    total += modalTags.length;
  }
  assert.equal(total, 13);
  const drawer = dialogTags(app).find((tag) => /^<dialog open[\s>]/.test(tag)) ?? '';
  assert.ok(drawer, 'quick-settings drawer dialog');
  assert.doesNotMatch(drawer, /closedby/);
});

test('no script closes dialogs by hand on a backdrop click', () => {
  for (const path of ['src/App.svelte', 'src/lib/AboutPage.svelte', 'src/lib/AndroidOutputDevicesSettings.svelte', 'src/lib/FolderBrowserDialog.svelte', 'src/lib/RemoteSourcesSettings.svelte', 'src/lib/UpdateCenter.svelte']) {
    assert.doesNotMatch(read(path), /target === (?:\w+Dialog|dialog)\b|getBoundingClientRect\(\)[^;]*dialog/i, path);
  }
});
