import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  DEFAULT_OPENRGB_COLOR_MODE,
  DEFAULT_OPENRGB_EFFECT_KIND,
  DEFAULT_OPENRGB_FLOW_SPEED_PERCENT,
  DEFAULT_OPENRGB_RHYTHM_PERCENT,
  DEFAULT_OPENRGB_SETTINGS,
  OPENRGB_BRIGHTNESS_PERCENT_RANGE,
  OPENRGB_COLOR_MODES,
  OPENRGB_EFFECT_KINDS,
  OPENRGB_FLOOR_PERCENT_RANGE,
  OPENRGB_FLOW_SPEED_PERCENT_RANGE,
  OPENRGB_PORT_RANGE,
  OPENRGB_RHYTHM_PERCENT_RANGE,
  OPENRGB_SENSITIVITY_PERCENT_RANGE,
  OPENRGB_SMOOTHING_PERCENT_RANGE,
  OUTPUT_SETTINGS_TABS,
  describeOpenRgbDevice,
  isOpenRgbDeviceChecked,
  isOpenRgbDeviceReversed,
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
  assert.deepEqual([...OPENRGB_EFFECT_KINDS], fixture.effectKinds);
  assert.deepEqual([...OPENRGB_RHYTHM_PERCENT_RANGE], fixture.ranges.rhythmPercent);
  assert.deepEqual([...OPENRGB_FLOW_SPEED_PERCENT_RANGE], fixture.ranges.flowSpeedPercent);
});

test('the lighting effect defaults are named constants on both sides (provisional, ADR 0066)', () => {
  const effect = DEFAULT_OPENRGB_SETTINGS.effect;
  assert.equal(effect.kind, DEFAULT_OPENRGB_EFFECT_KIND);
  assert.equal(effect.colorMode, DEFAULT_OPENRGB_COLOR_MODE);
  assert.equal(effect.rhythmPercent, DEFAULT_OPENRGB_RHYTHM_PERCENT);
  assert.equal(effect.flowSpeedPercent, DEFAULT_OPENRGB_FLOW_SPEED_PERCENT);
  assert.ok(OPENRGB_EFFECT_KINDS.includes(effect.kind));
  assert.ok(OPENRGB_COLOR_MODES.includes(effect.colorMode));
  assert.ok(!OPENRGB_COLOR_MODES.includes('gradient'), 'gradient became palette');
  for (const name of ['DEFAULT_KIND', 'DEFAULT_COLOR_MODE', 'DEFAULT_RHYTHM_PERCENT', 'DEFAULT_FLOW_SPEED_PERCENT']) {
    assert.match(settingsRs, new RegExp(`pub const ${name}: `), name);
  }
  assert.match(settingsRs, /#\[serde\(alias = "gradient"\)\]\s*Palette,/);
  assert.match(ipc, /export type OpenRgbEffectKind = 'flow' \| 'pulse' \| 'comet' \| 'spectrum';/);
  assert.match(ipc, /export type OpenRgbColorMode = 'accent' \| 'palette' \| 'rainbow';/);
});

test('the lighting starts at 100 % sensitivity (what the page effect always uses) and the visual effect smoothing', () => {
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.sensitivityPercent, 100);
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
  // The first entry is from before 反轉方向 existed (no `reversed`): it reads as not reversed.
  const choices = [{ name: 'A', location: 'x', enabled: false }];
  assert.equal(isOpenRgbDeviceChecked(choices, { name: 'A', location: 'x' }), false);
  assert.equal(isOpenRgbDeviceChecked(choices, { name: 'A', location: 'y' }), true);
  const next = withOpenRgbDeviceChoice(choices, { name: 'B', location: 'z' }, { enabled: false });
  assert.deepEqual(next, [{ name: 'A', location: 'x', enabled: false, reversed: false }, { name: 'B', location: 'z', enabled: false, reversed: false }]);
  assert.deepEqual(withOpenRgbDeviceChoice(next, { name: 'A', location: 'x' }, { enabled: true }).filter((entry) => entry.name === 'A'), [{ name: 'A', location: 'x', enabled: true, reversed: false }]);
});

test('反轉方向 is kept per device and does not touch the check box', () => {
  const choices = [{ name: 'A', location: 'x', enabled: false }];
  assert.equal(isOpenRgbDeviceReversed(choices, { name: 'A', location: 'x' }), false);
  assert.equal(isOpenRgbDeviceReversed([], { name: 'A', location: 'x' }), false);
  const reversed = withOpenRgbDeviceChoice(choices, { name: 'A', location: 'x' }, { reversed: true });
  assert.deepEqual(reversed, [{ name: 'A', location: 'x', enabled: false, reversed: true }]);
  assert.equal(isOpenRgbDeviceReversed(reversed, { name: 'A', location: 'x' }), true);
  // A device that was not listed stays checked when only its direction is changed.
  const added = withOpenRgbDeviceChoice(reversed, { name: 'B', location: 'z' }, { reversed: true });
  assert.deepEqual(added[1], { name: 'B', location: 'z', enabled: true, reversed: true });
  // Changing the check box keeps the direction.
  assert.deepEqual(withOpenRgbDeviceChoice(added, { name: 'B', location: 'z' }, { enabled: false })[1], { name: 'B', location: 'z', enabled: false, reversed: true });
});

test('the RGB pages have a control for every stored key', () => {
  // Effect page: one choice row per enumerated key, one slider per percentage.
  assert.match(component, /const EFFECT_CHOICES = \[\s*\['flow', tr\('流光'\)[^\n]*\n\s*\['pulse', tr\('脈衝'\)[^\n]*\n\s*\['comet', tr\('流星'\)[^\n]*\n\s*\['spectrum', tr\('頻譜'\)/);
  assert.match(component, /const COLOR_CHOICES = \[\s*\['accent', tr\('主色'\)[^\n]*\n\s*\['palette', tr\('色盤'\)[^\n]*\n\s*\['rainbow', tr\('彩虹'\)/);
  assert.match(component, /onclick=\{\(\) => saveEffect\(\{ kind \}, true\)\}/);
  assert.match(component, /onclick=\{\(\) => saveEffect\(\{ colorMode \}, true\)\}/);
  const sliderKeys = [...component.matchAll(/\{ key: '(\w+)', label: tr\('([^']+)'\)/g)].map((match) => match[1]);
  const choiceKeys = ['kind', 'colorMode'];
  assert.deepEqual([...choiceKeys, ...sliderKeys].sort(), Object.keys(fixture.defaults.effect).sort());
  assert.match(component, /\{ key: 'rhythmPercent', label: tr\('律動強度'\)/);
  assert.match(component, /\{ key: 'flowSpeedPercent', label: tr\('流動速度'\)/);
  // 燈效 comes first, then the colour, then the sliders.
  const order = ['{#each EFFECT_CHOICES', '{#each COLOR_CHOICES', '{#each SLIDERS'].map((text) => component.indexOf(text));
  assert.ok(order.every((index) => index > 0) && order[0] < order[1] && order[1] < order[2], String(order));
  // Connection page: every device (no device-specific rule) has both of its boxes inside the device loop.
  const loop = component.slice(component.indexOf('{#each shownDevices'), component.indexOf('{/each}', component.indexOf('{#each shownDevices')));
  assert.match(loop, /checked=\{isOpenRgbDeviceChecked\(s\.settings\.devices, device\)\}/);
  assert.match(loop, /<label class="settings-check-inline">\s*<input\s+type="checkbox"\s+checked=\{isOpenRgbDeviceReversed\(s\.settings\.devices, device\)\}/);
  assert.match(loop, /tr\("反轉方向"\)/);
  assert.ok(!/\{#if/.test(loop), 'no condition on the device');
  for (const key of ['enabled', 'host', 'port']) assert.match(component, new RegExp(`s\\.settings\\.${key}\\b`), key);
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
        'cover-corner-setting-label', 'text-field', 'source-error-message', 'source-muted-note', 'choice-button-row', 'lyrics-preference-range', 'settings-check-inline'].includes(name), name);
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
