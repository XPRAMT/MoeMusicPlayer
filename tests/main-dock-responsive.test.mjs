import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';

test('main dock keeps its cover full size and hides controls in ordered stages', async () => {
  const css = await readFile(new URL('../src/app.css', import.meta.url), 'utf8');
  const baseArt = css.match(/\.dock-art\s*\{([^}]*)\}/)?.[1] ?? '';

  assert.match(baseArt, /width:\s*64px/);
  assert.match(baseArt, /height:\s*64px/);
  assert.match(baseArt, /min-width:\s*64px/);
  assert.match(baseArt, /min-height:\s*64px/);
  assert.match(baseArt, /max-width:\s*64px/);
  assert.match(baseArt, /max-height:\s*64px/);
  assert.match(baseArt, /flex:\s*0 0 64px/);
  assert.match(baseArt, /border-radius:\s*0/);
  assert.doesNotMatch(css, /\.app-shell\[data-active-view="(?:albums|album-detail)"\] \.dock-art/);
  assert.doesNotMatch(css, /\.app-shell:not\(\.has-now-playing-backdrop\) \.dock-art-image\s*\{[^}]*border-radius/s);

  const stageVolume = css.match(/\/\* Main dock stage 1:[\s\S]*?@media \(max-width: 659px\)\s*\{([^]*?)\n\}/)?.[1] ?? '';
  const stageQueue = css.match(/\/\* Main dock stage 2:[\s\S]*?@media \(max-width: 579px\)\s*\{([^]*?)\n\}/)?.[1] ?? '';
  const stageShuffle = css.match(/\/\* Main dock stage 3:[\s\S]*?@media \(max-width: 497px\)\s*\{([^]*?)\n\}/)?.[1] ?? '';
  const stageTwo = css.match(/\/\* Main dock stage 4:[\s\S]*?@media \(max-width: 409px\)\s*\{([^]*?)\n\}/)?.[1] ?? '';

  // The track column keeps its cover block + a 120px title; below that the controls stop being centered (the right column
  // shrinks) instead of hiding icons. Icons hide only when there is no room left: volume, favorite + queue, shuffle + repeat.
  const reserveRule = css.match(/\.app-shell:not\(\.has-now-playing-backdrop\) \.player-dock \{\s*--dock-track-reserve: 231px;([^}]*)\}/)?.[1] ?? '';
  assert.match(reserveRule, /grid-template-columns:\s*minmax\(var\(--dock-track-reserve\), 1fr\) auto minmax\(0, 1fr\)/);
  // The title column ends 4px before the controls, with no right padding of its own.
  assert.match(reserveRule, /column-gap:\s*var\(--sidebar-item-gap\)/);
  assert.match(stageVolume, /\.dock-spacer \.dock-volume/);
  assert.match(stageQueue, /\.favorite-control/);
  assert.match(stageQueue, /\.dock-queue/);
  assert.doesNotMatch(stageQueue, /\.secondary-control/);
  assert.match(stageShuffle, /\.dock-controls \.secondary-control/);
  assert.match(stageTwo, /\.dock-controls \.secondary-control/);
  assert.match(stageTwo, /grid-template-columns:\s*minmax\(0, 1fr\) auto/);
  assert.match(stageTwo, /justify-self:\s*end/);
  assert.match(stageTwo, /width:\s*var\(--dock-hide-height\)/);
  assert.match(stageTwo, /min-width:\s*var\(--dock-hide-height\)/);
  assert.match(stageTwo, /flex:\s*0 0 var\(--dock-hide-height\)/);

  const compactViewportRules = css.match(/@media \(max-width: 820px\)\s*\{([^]*?)\n\}/)?.[1] ?? '';
  assert.doesNotMatch(compactViewportRules, /\.dock-art\s*\{[^}]*?(?:width|height):\s*(?:5\d|[1-6]\d)px/s);
});

test('the volume button sits in the right column left of the duration label, and the queue button takes its old place', async () => {
  const css = (await readFile(new URL('../src/app.css', import.meta.url), 'utf8')).replace(/\r\n/g, '\n');
  const app = (await readFile(new URL('../src/App.svelte', import.meta.url), 'utf8')).replace(/\r\n/g, '\n');

  const controls = app.match(/<div class="dock-controls">([\s\S]*?)\n      <\/div>\n      <PlaybackProgress/)?.[1] ?? '';
  const spacer = app.match(/<div class="dock-spacer">([\s\S]*?)\n    <\/div>\n  <\/footer>/)?.[1] ?? '';
  assert.doesNotMatch(controls, /dock-volume/);
  assert.match(spacer, /class="dock-volume"/);
  // The queue button closes the player page first, then opens the queue page.
  assert.match(controls, /openQueueFromDock/);
  assert.match(app, /async function openQueueFromDock[\s\S]*?await closeNowPlaying\(\);[\s\S]*?activeView = 'queue'/);

  // Room for the button is decided by the column's own width, in every layout (no forced display of the volume).
  assert.match(css, /container: dock-spacer \/ inline-size/);
  assert.match(css, /@container dock-spacer \(max-width: 37px\)\s*\{[^}]*\.dock-volume\s*\{[^}]*display:\s*none/);
  assert.doesNotMatch(css, /has-now-playing-backdrop \.dock-volume\s*\{\s*display:\s*flex !important/);
  // The label's text width is reserved in the column; the icon is as large as the other dock icons (23px).
  assert.match(css, /padding-right: calc\(var\(--dock-duration-width, 0px\) \+ var\(--settings-item-gap\)\)/);
  assert.match(css, /\.volume-toggle svg \{\s*width: 23px;/);
  assert.doesNotMatch(css, /\.volume-toggle svg,\s*\.dock-volume > svg/);
});
