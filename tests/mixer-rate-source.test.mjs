import assert from 'node:assert/strict';
import test from 'node:test';

import { mixerPanelShouldClose, mixerRatePanel, mixerRateSummary } from '../src/lib/mixer-rate-source.js';

const status = (state, extra = {}) => ({
  state,
  root: 'unknown',
  shizuku: 'not_installed',
  shizukuInstalled: false,
  source: 'platform',
  ...extra,
});

const STATES = ['none', 'shizukuNotRunning', 'shizukuDenied', 'shizukuNeedsPermission', 'shizukuActive', 'rootActive', 'disabled'];

test('every state has a title, text and a summary line', () => {
  for (const state of STATES) {
    const panel = mixerRatePanel(status(state));
    assert.equal(panel.state, state);
    assert.ok(panel.title.length > 0);
    assert.ok(panel.paragraphs.length >= 1 && panel.paragraphs.every((text) => text.length > 0), state);
    assert.ok(panel.summary.length > 0);
  }
});

test('no root and no Shizuku: the explanation offers the root check first', () => {
  const panel = mixerRatePanel(status('none'));
  assert.deepEqual(panel.buttons.map((b) => b.action), ['checkRoot']);
  assert.equal(panel.buttons[0].primary, true);
  assert.equal(panel.buttons[0].label, '授權');
  const installed = mixerRatePanel(status('none', { shizukuInstalled: true }));
  assert.deepEqual(installed.buttons.map((b) => b.action), ['checkRoot', 'openShizuku']);
});

test('Shizuku installed but not running offers to open it', () => {
  const panel = mixerRatePanel(status('shizukuNotRunning', { shizukuInstalled: true }));
  assert.equal(panel.buttons[0].action, 'openShizuku');
  assert.ok(panel.buttons[0].primary);
});

test('a permission the user can still give is requested only by a button', () => {
  const panel = mixerRatePanel(status('shizukuNeedsPermission'));
  assert.equal(panel.buttons[0].action, 'requestShizuku');
  assert.equal(panel.buttons[0].label, '授權');
});

test('denied for good points to the Shizuku app, not to a request', () => {
  const panel = mixerRatePanel(status('shizukuDenied'));
  assert.ok(!panel.buttons.some((b) => b.action === 'requestShizuku'));
  assert.equal(panel.buttons[0].action, 'openShizuku');
});

test('granted states only offer a re-check, and a disabled lookup offers nothing', () => {
  assert.deepEqual(mixerRatePanel(status('rootActive')).buttons.map((b) => b.action), ['recheck']);
  assert.deepEqual(mixerRatePanel(status('shizukuActive')).buttons.map((b) => b.action), ['recheck']);
  assert.deepEqual(mixerRatePanel(status('disabled')).buttons, []);
});

test('there is no circuit-breaker state any more: no text says the lookup stopped until a restart', async () => {
  const { readFile } = await import('node:fs/promises');
  const source = await readFile(new URL('../src/lib/mixer-rate-source.js', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /tripped/);
  assert.doesNotMatch(source, /重新啟動本程式後會恢復/);
  assert.doesNotMatch(source, /已暫停讀取實際值/);
  const kotlin = await readFile(
    new URL('../plugins/tauri-plugin-media-index/android/src/main/java/com/moemusicplayer/mediaindex/MixerRateRules.kt', import.meta.url),
    'utf8',
  );
  assert.doesNotMatch(kotlin, /TRIPPED|DumpBreaker/);
});

test('the summary names the source in use', () => {
  assert.match(mixerRateSummary(status('rootActive')), /root/);
  assert.match(mixerRateSummary(status('shizukuActive')), /Shizuku/);
  assert.match(mixerRateSummary(status('none')), /串流值/);
  assert.equal(mixerRateSummary(null), null);
});

test('the settings entry shows only while root and an authorized Shizuku are both missing', async () => {
  const { mixerRateEntryVisible } = await import('../src/lib/mixer-rate-source.js');
  assert.equal(mixerRateEntryVisible(null), false);
  for (const state of ['none', 'shizukuNotRunning', 'shizukuDenied', 'shizukuNeedsPermission']) {
    assert.equal(mixerRateEntryVisible(status(state)), true, state);
  }
  for (const state of ['rootActive', 'shizukuActive', 'disabled']) {
    assert.equal(mixerRateEntryVisible(status(state)), false, state);
  }
});

test('the one panel names all three features that need root or Shizuku and no button is labelled 設定', () => {
  for (const state of ['none', 'shizukuNotRunning', 'shizukuDenied', 'shizukuNeedsPermission']) {
    const panel = mixerRatePanel(status(state));
    const text = panel.paragraphs.join('\n');
    assert.match(text, /系統（混音）取樣率/, state);
    assert.match(text, /藍牙取樣率跟隨系統/, state);
    assert.match(text, /藍牙編碼切換/, state);
    assert.equal(panel.buttons[0].label, '授權', state);
    assert.ok(panel.buttons.every((b) => b.label !== '設定' && b.label !== '前往授權'), state);
  }
});

test('the panel closes by itself once root or Shizuku is available, and only then', () => {
  assert.equal(mixerPanelShouldClose(status('rootActive')), true);
  assert.equal(mixerPanelShouldClose(status('shizukuActive')), true);
  for (const state of ['none', 'shizukuNotRunning', 'shizukuDenied', 'shizukuNeedsPermission', 'disabled']) {
    assert.equal(mixerPanelShouldClose(status(state)), false, state);
  }
  assert.equal(mixerPanelShouldClose(null), false);
  // The 「關閉」 button stays for the states that are not granted yet: the component draws it for every panel.
});
