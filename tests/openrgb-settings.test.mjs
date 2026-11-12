import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  DEFAULT_OPENRGB_SETTINGS,
  OPENRGB_BRIGHTNESS_PERCENT_RANGE,
  OPENRGB_COLOR_MODES,
  OPENRGB_FLOOR_PERCENT_RANGE,
  OPENRGB_PORT_RANGE,
  OPENRGB_SENSITIVITY_PERCENT_RANGE,
  OPENRGB_SMOOTHING_PERCENT_RANGE,
  OUTPUT_SETTINGS_TABS,
  describeOpenRgbDevice,
  isOpenRgbDeviceChecked,
  normalizeOutputSettingsTab,
  parseOpenRgbHost,
  parseOpenRgbPort,
  withOpenRgbDeviceChoice,
} from '../src/lib/openrgb-settings.js';
import { UI_PREFERENCE_KEYS } from '../src/lib/ui-preferences.js';
import { DEFAULT_VISUALIZER_SETTINGS } from '../src/lib/now-playing-visualizer.js';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/openrgb-settings-defaults.json', import.meta.url), 'utf8'));

test('the page defaults of the OpenRGB lighting match the shared fixture', () => {
  assert.deepEqual(JSON.parse(JSON.stringify(DEFAULT_OPENRGB_SETTINGS)), fixture.defaults);
  assert.deepEqual([...OPENRGB_COLOR_MODES], fixture.colorModes);
  assert.deepEqual([...OPENRGB_PORT_RANGE], fixture.ranges.port);
  assert.deepEqual([...OPENRGB_BRIGHTNESS_PERCENT_RANGE], fixture.ranges.brightnessPercent);
  assert.deepEqual([...OPENRGB_SENSITIVITY_PERCENT_RANGE], fixture.ranges.sensitivityPercent);
  assert.deepEqual([...OPENRGB_SMOOTHING_PERCENT_RANGE], fixture.ranges.smoothingPercent);
  assert.deepEqual([...OPENRGB_FLOOR_PERCENT_RANGE], fixture.ranges.floorPercent);
});

test('the lighting starts at the visual effect sensitivity and smoothing', () => {
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.sensitivityPercent, DEFAULT_VISUALIZER_SETTINGS.particles.sensitivityPercent);
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.smoothingPercent, DEFAULT_VISUALIZER_SETTINGS.particles.smoothingPercent);
});

const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const component = readFileSync(new URL('../src/lib/OpenRgbSettings.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const ipc = readFileSync(new URL('../src/lib/ipc.ts', import.meta.url), 'utf8');
const settingsRs = readFileSync(new URL('../src-tauri/src/settings.rs', import.meta.url), 'utf8');
/** Reads tr('…') as its text. */
const plain = (text, values = []) => text.replace(/\{(\d+)\}/g, (_, index) => String(values[Number(index)]));

test('the 輸出 sub-tab is 聲音 or RGB and is remembered in settings.json', () => {
  assert.deepEqual([...OUTPUT_SETTINGS_TABS], ['sound', 'rgb']);
  assert.equal(normalizeOutputSettingsTab('rgb'), 'rgb');
  assert.equal(normalizeOutputSettingsTab('sound'), 'sound');
  assert.equal(normalizeOutputSettingsTab('x'), 'sound');
  assert.equal(normalizeOutputSettingsTab(null), 'sound');
  assert.ok(UI_PREFERENCE_KEYS.includes('outputSettingsTab'));
  assert.match(app, /saveUiPreferences\(\{ outputSettingsTab: tab \}\)/);
  assert.match(ipc, /outputSettingsTab: 'sound' \| 'rgb' \| null;/);
  assert.match(settingsRs, /OUTPUT_SETTINGS_TABS: \[&str; 2\] = \["sound", "rgb"\]/);
});

test('a typed address and port are only kept when the backend would keep them', () => {
  assert.equal(parseOpenRgbHost(' 192.168.1.5 '), '192.168.1.5');
  assert.equal(parseOpenRgbHost('pc.local'), 'pc.local');
  assert.equal(parseOpenRgbHost(''), null);
  assert.equal(parseOpenRgbHost('a b'), null);
  assert.equal(parseOpenRgbHost('x'.repeat(254)), null);
  assert.equal(parseOpenRgbPort('6742'), 6742);
  assert.equal(parseOpenRgbPort(' 1 '), 1);
  assert.equal(parseOpenRgbPort('65535'), 65535);
  for (const bad of ['0', '65536', '-1', '67.5', '', 'abc']) assert.equal(parseOpenRgbPort(bad), null, bad);
});

test('device check boxes: unlisted devices are checked, a change replaces only that device', () => {
  const choices = [{ name: 'A', location: 'x', enabled: false }];
  assert.equal(isOpenRgbDeviceChecked(choices, { name: 'A', location: 'x' }), false);
  assert.equal(isOpenRgbDeviceChecked(choices, { name: 'A', location: 'y' }), true);
  const next = withOpenRgbDeviceChoice(choices, { name: 'B', location: 'z' }, false);
  assert.deepEqual(next, [{ name: 'A', location: 'x', enabled: false }, { name: 'B', location: 'z', enabled: false }]);
  assert.deepEqual(withOpenRgbDeviceChoice(next, { name: 'A', location: 'x' }, true).filter((entry) => entry.name === 'A'), [{ name: 'A', location: 'x', enabled: true }]);
});

test('the device line names how the lighting draws it', () => {
  const zone = (kind, ledCount, width = null, height = null) => ({ name: '', kind, ledCount, width, height });
  assert.equal(describeOpenRgbDevice({ ledCount: 1, zones: [zone('single', 1)] }, plain), '單顆燈 · 1 顆 LED');
  assert.equal(describeOpenRgbDevice({ ledCount: 126, zones: [zone('matrix', 126, 21, 6)] }, plain), '矩陣 21×6 · 126 顆 LED');
  assert.equal(describeOpenRgbDevice({ ledCount: 25, zones: [zone('linear', 5), zone('linear', 20)] }, plain), '燈條 · 25 顆 LED（2 個區域）');
  assert.equal(describeOpenRgbDevice({ ledCount: 12, zones: [zone('linear', 12)] }, plain), '燈條 · 12 顆 LED');
  assert.equal(describeOpenRgbDevice({ ledCount: 21, zones: [zone('single', 1), zone('linear', 20)] }, plain), '燈條 · 21 顆 LED（2 個區域）');
  assert.equal(describeOpenRgbDevice({ ledCount: 0, zones: [] }, plain), '0 顆 LED');
});

test('the RGB settings use only shared classes, one shared state, and ask Android for local network access first', () => {
  for (const match of component.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['settings-panel-header', 'soft-button', 'settings-check', 'settings-check-copy', 'layout-choice-row', 'cover-corner-setting',
        'cover-corner-setting-label', 'text-field', 'source-error-message', 'source-muted-note', 'choice-button-row', 'lyrics-preference-range'].includes(name), name);
    }
  }
  assert.ok(!/<style/.test(component), 'no styles of its own');
  assert.ok(!/\d+px/.test(component), 'no literal px');
  assert.match(component, /<script module lang="ts">[\s\S]*const s = \$state\(/);
  assert.match(component, /if \(enabled && !\(await ensureAndroidLocalNetworkAccess\(\)\)\)/);
  assert.ok(!/platform/.test(component), 'no platform branch');
  // The two pages sit under their sub-tabs, and each jump button opens the other.
  assert.match(app, /\{#if visibleOutputSettingsTab === 'rgb'\}\s*<OpenRgbSettings view="connection" onjump=\{\(from\) => jumpToRgbSettings\('now-playing', from\)\} \/>/);
  assert.match(app, /\{#if visibleNowPlayingSettingsTab === 'rgb'\}\s*<OpenRgbSettings view="effect" onjump=\{\(from\) => jumpToRgbSettings\('playback', from\)\} \/>/);
  assert.match(app, /function jumpToRgbSettings\([^)]*\): void \{\s*const scroller = findScrollParent\(from\);/);
});
