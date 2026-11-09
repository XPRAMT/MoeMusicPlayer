import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_LYRICS_LOCAL_SEARCH,
  DEFAULT_LYRICS_SEARCH_SOURCES,
  LYRICS_SEARCH_SOURCES,
  lyricsSearchSourceAvailable,
} from '../src/lib/lyrics-search-sources.js';

test('the fallback equals the backend contract defaults (all on)', () => {
  assert.deepEqual({ ...DEFAULT_LYRICS_SEARCH_SOURCES }, { enabled: true, netease: true, qqmusic: true, hanserLyrics: true, amllQrc: true });
});

test('four sources from one list; AMLL depends on QQ Music only', () => {
  assert.deepEqual(LYRICS_SEARCH_SOURCES.map((s) => s.key), ['netease', 'qqmusic', 'amllQrc', 'hanserLyrics']);
  assert.deepEqual(LYRICS_SEARCH_SOURCES.map((s) => s.requires), [null, null, 'qqmusic', null]);
  const amll = LYRICS_SEARCH_SOURCES[2];
  assert.equal(amll.key, 'amllQrc');
  assert.equal(lyricsSearchSourceAvailable(amll, { ...DEFAULT_LYRICS_SEARCH_SOURCES }), true);
  assert.equal(lyricsSearchSourceAvailable(amll, { ...DEFAULT_LYRICS_SEARCH_SOURCES, qqmusic: false }), false);
  assert.equal(lyricsSearchSourceAvailable(LYRICS_SEARCH_SOURCES[0], { ...DEFAULT_LYRICS_SEARCH_SOURCES, qqmusic: false }), true);
});

test('the master switch greys every source without touching their values', () => {
  for (const source of LYRICS_SEARCH_SOURCES) {
    assert.equal(lyricsSearchSourceAvailable(source, { ...DEFAULT_LYRICS_SEARCH_SOURCES, enabled: false }), false);
  }
});

test('the lyrics settings panel has no 歌詞顯示 heading and mounts the search tab', () => {
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  const start = app.indexOf('id="{scope}lyrics-panel"');
  const panel = app.slice(start, start + 1500);
  assert.ok(!/<h3>[^<]*歌詞顯示/.test(panel));
  assert.match(panel, /\['search', (tr\()?'搜尋'\)?\]/);
  assert.ok(app.includes("visibleLyricsSettingsTab === 'search'"));
});

test('local default equals the backend contract (sidecar on); embedded has no switch', () => {
  assert.deepEqual({ ...DEFAULT_LYRICS_LOCAL_SEARCH }, { sidecar: true });
  const ipc = readFileSync(new URL('../src/lib/ipc.ts', import.meta.url), 'utf8');
  const iface = ipc.slice(ipc.indexOf('export interface LyricsLocalSearchSettings'), ipc.indexOf('export interface ShuffleModeSettings'));
  assert.match(iface, /sidecar: boolean;/);
  assert.ok(!/enabled|embedded/.test(iface.replace(/\/\*\*[\s\S]*?\*\//g, '')));
});

test('the search tab has one local card (sidecar), mounts local before online and reloads lyrics after a local save', () => {
  const tab = readFileSync(new URL('../src/lib/LyricsSearchSettings.svelte', import.meta.url), 'utf8');
  const local = tab.indexOf('本地歌詞來源');
  const online = tab.indexOf('線上歌詞來源');
  assert.ok(local > 0 && online > local);
  assert.ok(tab.includes('LYRICS_SEARCH_SOURCES'));
  assert.ok(!tab.includes('LYRICS_LOCAL_SOURCES') && !tab.includes('本地歌詞搜尋') && !tab.includes('內嵌</') && !tab.includes('"內嵌"'));
  assert.equal((tab.slice(local, online).match(/type="checkbox"/g) ?? []).length, 1);
  assert.ok(tab.slice(local, online).includes('旁檔'));
  assert.match(tab, /settings_set_lyrics_local_search[\s\S]*onLocalChanged\(\)/);
  assert.ok(!tab.slice(tab.indexOf('async function setSource(')).includes('onLocalChanged'));
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(app, /<LyricsSearchSettings onLocalChanged=\{\(\) => void lyricsController\.reload\(\)\} \/>/);
});

test('the lyrics picker is always available: manual actions ignore every search switch', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  const state = readFileSync(new URL('../src/lib/lyrics-search-state.svelte.ts', import.meta.url), 'utf8');
  const sources = readFileSync(new URL('../src/lib/lyrics-search-sources.js', import.meta.url), 'utf8');
  for (const text of [view, app, state, sources]) assert.ok(!/pickerAvailable|lyricsPickerAvailable|lyricsPickerEnabled/.test(text));
  assert.match(view, /<button type="button" class="soft-button" onclick=\{searchAgain\}>線上搜尋<\/button>/);
  assert.match(view, /<button type="button" class="soft-button" onclick=\{searchAgain\}>重試搜尋<\/button>/);
  assert.match(view, /openManualSelection: \(\) => \{\s*if \(!trackId\) return;/);
  assert.match(app, /disabled=\{!playback\?\.currentTrack\}\s*onclick=\{\(\) => lyricsTopbarStatus\?\.openManualSelection\(\)\}/);
});

test('the picker opens by itself only while the online master switch is on; the user can always open it', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.match(view, /pickerMayOpen = \$derived\(viewState\.manualOpen \|\| lyricsSearchState\.settings\.enabled\)/);
  assert.match(view, /showCandidatePicker = \$derived\(\s*pickerMayOpen\s*&& !viewState\.pickerClosed/);
  assert.match(view, /ensureLyricsSearchSettingsLoaded\(\)/);
  const controller = readFileSync(new URL('../src/lib/lyrics-controller.js', import.meta.url), 'utf8');
  const searchAgain = controller.slice(controller.indexOf('async searchAgain('));
  assert.match(searchAgain.slice(0, 600), /manualOpen: true/);
  assert.match(controller, /manualOpen: manual \|\| state\.manualOpen/);
});

test('automatic online search availability follows the shared source rule; reading shows no text', async () => {
  const { lyricsOnlineSearchAvailable } = await import('../src/lib/lyrics-search-sources.js');
  assert.equal(lyricsOnlineSearchAvailable({ ...DEFAULT_LYRICS_SEARCH_SOURCES }), true);
  assert.equal(lyricsOnlineSearchAvailable({ ...DEFAULT_LYRICS_SEARCH_SOURCES, enabled: false }), false);
  assert.equal(lyricsOnlineSearchAvailable({ ...DEFAULT_LYRICS_SEARCH_SOURCES, netease: false, qqmusic: false, hanserLyrics: false }), false);
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.ok(!view.includes('正在讀取本機與已保存的歌詞'));
  assert.match(view, /autoSearchAllowed: autoOnlineSearchAllowed/);
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(app, /autoSearchAllowed: autoOnlineSearchAllowed/);
});
