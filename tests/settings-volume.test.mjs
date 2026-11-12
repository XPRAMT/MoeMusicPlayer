import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';

const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

test('the output settings start with a volume section whose slider is the dock volume button\'s control', () => {
  const whole = app.match(/id="\{scope\}playback-panel"[^>]*>\n([\s\S]*?)\n\s*\{#if capabilities\?\.platform === 'windows'\}/)?.[1] ?? '';
  // The 聲音 / RGB sub-tab row comes first; the 聲音 page is everything after `{:else}`.
  assert.match(whole.trimStart(), /^<div class="settings-tabs content-tabs" role="tablist"/);
  const panel = whole.slice(whole.indexOf('{:else}') + '{:else}'.length);
  // (tests read the source through untr-fs, which turns tr('…') into the plain text)
  // First item of the panel (above the platform-specific devices): a 音量 section header, then the 播放音量 card.
  assert.match(panel.trimStart(), /^<div class="settings-panel-header">\s*<div>\s*<h3>音量<\/h3>/);
  assert.match(panel, /<label class="lyrics-preference-range">[\s\S]*播放音量/);
  // The same handlers and value as the dock popover slider, so both stay in step.
  for (const part of ['onpointerdown={startVolumeInteraction}', 'oninput={setPlaybackVolume}', 'onchange={finishVolumeChange}', 'value={volumeDraft ?? playback?.volume ?? confirmedVolume ?? 0}', 'disabled={!playbackReady}']) {
    assert.ok(panel.includes(part), `the settings slider must use ${part}`);
    assert.ok(app.includes(`class="volume-slider"`) && app.split(part).length > 2, `the dock slider must use ${part} too`);
  }
  assert.match(panel, /<output>\{volumeText\}<\/output>/);
  assert.match(app, /<span class="volume-value">\{volumeText\}<\/span>/);
});

test('the settings volume card shares the 50% disabled look while nothing can be played', () => {
  assert.match(css, /\.lyrics-preference-range:has\(> input:disabled\),/);
});

test('the sidebar playlist rows count tracks, with the same "{0} 首曲目" wording as the page headers', () => {
  // (read through untr-fs: tr("{0} 首曲目", [n]) shows up as the template literal)
  const tree = readFileSync(new URL('../src/lib/PlaylistTree.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  assert.match(tree, /<small>\{`\$\{playlist\.entryCount\.toLocaleString\(\)\} 首曲目`\}<\/small>/);
  assert.doesNotMatch(tree, /個項目/);
});
