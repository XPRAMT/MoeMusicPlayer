import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_SHUFFLE_MODE,
  NOW_PLAYING_SETTINGS_TABS,
  SHUFFLE_FIRST_PREFERENCE,
  SHUFFLE_PREFERENCES,
  SHUFFLE_PREFERENCE_GROUPS,
  SHUFFLE_RANDOMNESS_DEFAULT_PERCENT,
  SHUFFLE_RANDOMNESS_MAX_PERCENT,
  SHUFFLE_RANDOMNESS_MIN_PERCENT,
  normalizeNowPlayingSettingsTab,
  normalizeShuffleMode,
  normalizeShufflePreference,
  normalizeShuffleRandomnessPercent,
} from '../src/lib/shuffle-mode.js';
import { UI_PREFERENCE_KEYS } from '../src/lib/ui-preferences.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const queueRs = read('../crates/player-core/src/playback_queue.rs');
const settingsRs = read('../src-tauri/src/settings.rs');
const ipc = read('../src/lib/ipc.ts');

test('the front-end defaults equal the Rust defaults (less, 20 %)', () => {
  assert.equal(DEFAULT_SHUFFLE_MODE.preference, 'less');
  assert.equal(DEFAULT_SHUFFLE_MODE.randomnessPercent, 20);
  assert.match(queueRs, /SHUFFLE_RANDOMNESS_DEFAULT_PERCENT: u8 = 20;/);
  assert.match(queueRs, /SHUFFLE_RANDOMNESS_MIN_PERCENT: u8 = 1;/);
  assert.match(queueRs, /SHUFFLE_RANDOMNESS_MAX_PERCENT: u8 = 100;/);
  assert.match(queueRs, /pub enum ShufflePreference \{\n[^}]*#\[default\]\n\s*Less,/);
  assert.equal(SHUFFLE_RANDOMNESS_MIN_PERCENT, 1);
  assert.equal(SHUFFLE_RANDOMNESS_MAX_PERCENT, 100);
  assert.equal(SHUFFLE_RANDOMNESS_DEFAULT_PERCENT, 20);
});

test('the six preference keys are the same in Rust and the front-end', () => {
  const rustKeys = [...queueRs.matchAll(/"(\w+)" => Self::\w+,/g)].map((match) => match[1]);
  assert.deepEqual([...new Set(rustKeys)].sort(), [...SHUFFLE_PREFERENCES].sort());
  assert.deepEqual([...SHUFFLE_PREFERENCES], ['less', 'more', 'newest', 'oldest', 'latest_added', 'earliest_added', 'random']);
  assert.match(ipc, /preference: 'less' \| 'more' \| 'newest' \| 'oldest' \| 'latest_added' \| 'earliest_added' \| 'random';/);
});

test('unknown preferences fall back to less and the percent is clamped to 1..100', () => {
  assert.equal(normalizeShufflePreference('sideways'), 'less');
  assert.equal(normalizeShufflePreference(undefined), 'less');
  assert.equal(normalizeShufflePreference('latest_added'), 'latest_added');
  assert.equal(normalizeShuffleRandomnessPercent(0), 1);
  assert.equal(normalizeShuffleRandomnessPercent(-4), 1);
  assert.equal(normalizeShuffleRandomnessPercent(250), 100);
  assert.equal(normalizeShuffleRandomnessPercent('37.4'), 37);
  assert.equal(normalizeShuffleRandomnessPercent('x'), 20);
  assert.deepEqual(normalizeShuffleMode(null), { preference: 'less', randomnessPercent: 20 });
  assert.deepEqual(normalizeShuffleMode({ preference: 'oldest', randomnessPercent: 500 }), { preference: 'oldest', randomnessPercent: 100 });
});

test('the 純隨機 card sits above the groups listening, release date, date added and cover every preference once', () => {
  assert.deepEqual(SHUFFLE_PREFERENCE_GROUPS.map((group) => group.id), ['listening', 'release', 'added']);
  assert.equal(SHUFFLE_FIRST_PREFERENCE, 'random');
  assert.deepEqual(SHUFFLE_PREFERENCE_GROUPS.flatMap((group) => [...group.preferences]), ['less', 'more', 'newest', 'oldest', 'latest_added', 'earliest_added']);
  assert.equal(normalizeShufflePreference('random'), 'random');
});

test('settings -> 播放 keeps its section id, is renamed and has the 外觀, 隨機模式, 特效 and RGB sub-tabs', () => {
  assert.match(app, /id="\{scope\}now-playing-tab"[\s\S]{0,300}onclick=\{\(\) => selectSettingsSection\('now-playing'\)\}\n\s*>播放<\/button>/);
  assert.match(app, /const NOW_PLAYING_SETTINGS_TAB_LABELS = \[\['appearance', '外觀'\], \['shuffle', '隨機模式'\], \['effects', '特效'\], \['rgb', 'RGB'\]\] as const;/);
  assert.ok(app.includes('播放設定分頁'));
  assert.deepEqual([...NOW_PLAYING_SETTINGS_TABS], ['appearance', 'shuffle', 'effects', 'rgb']);
  assert.equal(normalizeNowPlayingSettingsTab('shuffle'), 'shuffle');
  assert.equal(normalizeNowPlayingSettingsTab('effects'), 'effects');
  assert.equal(normalizeNowPlayingSettingsTab('rgb'), 'rgb');
  assert.equal(normalizeNowPlayingSettingsTab('x'), 'appearance');
  // The lyrics sub-tab "播放頁" is a different tab and stays.
  assert.match(app, /\['general', '播放頁'\]/);
});

test('the 外觀 sub-tab holds all of the old tab content and the 隨機模式 sub-tab does not', () => {
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'appearance'}");
  const middle = app.indexOf("{#if visibleNowPlayingSettingsTab === 'shuffle'}");
  const end = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}", middle);
  assert.ok(start > 0 && middle > start && end > middle);
  const appearance = app.slice(start, middle);
  const shuffle = app.slice(middle, end);
  for (const part of ['封面與歌詞排列', 'groups="playback"', 'NowPlayingQuickSettingsControls', '快速設定面板', '面板透明度', '面板模糊']) {
    assert.ok(appearance.includes(part), `外觀 keeps ${part}`);
    assert.ok(!shuffle.includes(part), `隨機模式 does not hold ${part}`);
  }
});

test('the 隨機模式 sub-tab uses the shared choice cards and slider card with a 1..100 range', () => {
  const middle = app.indexOf("{#if visibleNowPlayingSettingsTab === 'shuffle'}");
  const end = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}", middle);
  const shuffle = app.slice(middle, end);
  assert.match(shuffle, /<div class="cover-corner-setting" role="group"/);
  assert.match(shuffle, /<div class="layout-choice-row">/);
  assert.match(shuffle, /<label class="lyrics-preference-range">/);
  assert.match(shuffle, /<output>\{shuffleMode\.randomnessPercent\}%<\/output>/);
  assert.match(shuffle, /min=\{SHUFFLE_RANDOMNESS_MIN_PERCENT\}\s+max=\{SHUFFLE_RANDOMNESS_MAX_PERCENT\}\s+step="1"/);
  assert.match(shuffle, /隨機程度/);
  // The slider stays enabled for every preference (純隨機 just ignores it); the 純隨機 card is a plain choice row above the labelled groups.
  assert.ok(!/disabled=\{shuffleMode/.test(shuffle));
  assert.ok(shuffle.indexOf('SHUFFLE_FIRST_PREFERENCE') < shuffle.indexOf('SHUFFLE_PREFERENCE_GROUPS'));
  assert.match(shuffle, /<div class="layout-choice-row">\s*<button/);
  assert.ok(app.includes("random: [tr('純隨機'), tr('完全隨機，不看聆聽、發行或加入時間。')]") || app.includes("random: ['純隨機', '完全隨機，不看聆聽、發行或加入時間。']"));
  assert.match(shuffle, /1% 幾乎完全依下面的選擇排序，100% 完全隨機。/);
  assert.match(shuffle, /在下次產生隨機順序時生效/);
  // Only shared styles: no class of its own for this tab.
  assert.ok(!/class="[^"]*shuffle/.test(shuffle));
  for (const name of ['少聽優先', '常聽優先', '新歌優先', '老歌優先', '晚加入優先', '早加入優先', '聆聽', '發行時間', '加入時間']) {
    assert.ok(app.includes(`'${name}'`), `label ${name}`);
  }
  assert.ok(app.includes('發行時間較新的歌排在前面；沒有發行時間的歌純隨機'));
  assert.ok(app.includes('以檔案建立時間（沒有則用修改時間）較晚的歌排在前面；兩者都沒有的歌純隨機'));
});

test('the selected sub-tab and the shuffle mode live in settings.json, not in browser storage', () => {
  assert.ok(UI_PREFERENCE_KEYS.includes('nowPlayingSettingsTab'));
  assert.match(app, /saveUiPreferences\(\{ nowPlayingSettingsTab: tab \}\)/);
  assert.match(app, /invokeCommand\('settings_set_shuffle_mode', \{ mode: shuffleMode \}\)/);
  assert.match(app, /invokeCommand\('settings_get_shuffle_mode', \{\}\)/);
  assert.ok(!/localStorage[^\n]*(shuffle|nowPlayingSettingsTab)/i.test(app));
  assert.match(ipc, /nowPlayingSettingsTab: 'appearance' \| 'shuffle' \| 'effects' \| 'rgb' \| null;/);
  // Rust only remembers tabs it knows; every front-end sub-tab must be in its list.
  assert.match(settingsRs, /NOW_PLAYING_SETTINGS_TABS: \[&str; 4\] = \["appearance", "shuffle", "effects", "rgb"\]/);
  assert.match(settingsRs, /pub shuffle_mode: ShuffleMode,/);
});

test('the 播放 settings have no heading above the sub-tabs, and the randomness card sits above the six preference cards', () => {
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  const panel = app.match(/id="\{scope\}now-playing-layout-panel"[^>]*>\n([\s\S]*?)\n\s*\{:else if settingsSection === 'lyrics'\}/)?.[1] ?? '';
  assert.match(panel.trimStart(), /^<div class="settings-tabs content-tabs" role="tablist"/);
  const range = panel.indexOf('<label class="lyrics-preference-range">');
  const groups = panel.indexOf('{#each SHUFFLE_PREFERENCE_GROUPS');
  assert.ok(range > 0 && groups > range, 'the randomness slider card comes before the preference groups');
});

test('a choice row with a single card (純隨機) spans the full width through one shared rule', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  assert.match(css, /\.layout-choice-row > button:only-child \{\s*grid-column: 1 \/ -1;\s*\}/);
});
