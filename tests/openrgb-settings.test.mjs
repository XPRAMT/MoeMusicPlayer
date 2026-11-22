import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  DEFAULT_OPENRGB_COLOR_MODE,
  DEFAULT_OPENRGB_EFFECT_KIND,
  DEFAULT_OPENRGB_FLOW_SPEED_PERCENT,
  DEFAULT_OPENRGB_PERFORMANCE_PART,
  DEFAULT_OPENRGB_RHYTHM_PERCENT,
  DEFAULT_OPENRGB_SETTINGS,
  OPENRGB_BRIGHTNESS_PERCENT_RANGE,
  OPENRGB_COLOR_MODES,
  OPENRGB_EFFECT_KINDS,
  OPENRGB_FLOW_SPEED_PERCENT_RANGE,
  OPENRGB_PORT_RANGE,
  OPENRGB_RHYTHM_PERCENT_RANGE,
  OPENRGB_SHOWN_EFFECT_KINDS,
  OPENRGB_SMOOTHING_PERCENT_RANGE,
  OUTPUT_SETTINGS_TABS,
  describeOpenRgbDevice,
  isOpenRgbEffectKindHidden,
  isOpenRgbDeviceChecked,
  isOpenRgbDeviceReversed,
  normalizeOutputSettingsTab,
  openRgbPaletteSwatches,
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
  assert.deepEqual([...OPENRGB_SMOOTHING_PERCENT_RANGE], fixture.ranges.smoothingPercent);
  assert.deepEqual([...OPENRGB_EFFECT_KINDS], fixture.effectKinds);
  assert.deepEqual([...OPENRGB_SHOWN_EFFECT_KINDS], fixture.shownEffectKinds);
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
  assert.match(settingsRs, /#\[serde\(alias = "gradient", alias = "accent"\)\]\s*Palette,/);
  assert.ok(!OPENRGB_COLOR_MODES.includes('accent'), 'the accent-only mode was removed (a stored one reads as palette)');
  assert.ok(!/OpenRgbColorMode::Accent|^\s*Accent,/m.test(settingsRs), 'Rust settings have no accent mode');
  assert.match(ipc, /export type OpenRgbEffectKind = 'performance' \| 'flow' \| 'pulse' \| 'comet' \| 'spectrum';/);
  assert.match(ipc, /export type OpenRgbColorMode = 'palette' \| 'rainbow';/);
});

test('the lighting has no sound sensitivity (fixed at 100 % in the backend) and starts at the visual effect smoothing', () => {
  // Removed (the owner's decision), like the page effect's: nothing stores, types or shows it.
  assert.ok(!('sensitivityPercent' in DEFAULT_OPENRGB_SETTINGS.effect));
  assert.ok(!('sensitivityPercent' in fixture.defaults.effect) && !('sensitivityPercent' in fixture.ranges));
  const effectType = ipc.slice(ipc.indexOf('export interface OpenRgbEffectSettings'), ipc.indexOf('export interface OpenRgbDeviceChoice'));
  assert.ok(effectType.length > 0 && !/sensitivity/i.test(effectType), 'the IPC type has no sensitivity');
  assert.ok(!/sensitivity/i.test(component) && !component.includes('聲音靈敏度'), 'no sensitivity slider');
  const struct = settingsRs.match(/pub struct OpenRgbEffect \{[^}]*\}/)?.[0];
  assert.ok(struct && !/sensitivity_percent/.test(struct), 'Rust OpenRgbEffect has no sensitivity');
  assert.ok(!/OpenRgbEffect::SENSITIVITY_PERCENT_RANGE|pub const SENSITIVITY_PERCENT_RANGE/.test(settingsRs), 'Rust has no sensitivity range');
  // The fixed 100 % is a named constant where the bands are scaled.
  assert.match(openrgbRs, /const OPENRGB_SENSITIVITY_PERCENT: f64 = 100\.0;/);
  assert.match(openrgbRs, /self\.follower\.step\(\s*&bands,\s*dt,\s*OPENRGB_SENSITIVITY_PERCENT,/);
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.smoothingPercent, DEFAULT_VISUALIZER_SETTINGS.particles.smoothingPercent);
});

test('the lighting has no floor glow setting: one fixed dimmest brightness in the engine for every effect', () => {
  // Removed (the owner's decision): nothing stores, types or shows it.
  assert.ok(!('floorPercent' in DEFAULT_OPENRGB_SETTINGS.effect));
  assert.ok(!('floorPercent' in fixture.defaults.effect) && !('floorPercent' in fixture.ranges));
  const effectType = ipc.slice(ipc.indexOf('export interface OpenRgbEffectSettings'), ipc.indexOf('export interface OpenRgbDeviceChoice'));
  assert.ok(effectType.length > 0 && !/floor/i.test(effectType), 'the IPC type has no floor glow');
  assert.ok(!/floor/i.test(component) && !component.includes('底光'), 'no floor glow slider or wording');
  const struct = settingsRs.match(/pub struct OpenRgbEffect \{[^}]*\}/)?.[0];
  assert.ok(struct && !/floor/.test(struct), 'Rust OpenRgbEffect has no floor glow');
  assert.ok(!/floor_percent|FLOOR_PERCENT_RANGE/.test(settingsRs + openrgbRs), 'Rust reads no floor glow setting');
  // The dimmest brightness is one tuning field of the shared engine. Every effect reads it through one function:
  // the moving effects in their painter, the spectrum as the argument the engine passes to its drawing. The palette
  // (what the app hands the engine) does not carry it, so there is no second number.
  const effectsRs = readFileSync(new URL('../crates/player-openrgb/src/effects.rs', import.meta.url), 'utf8');
  const lightingRs = readFileSync(new URL('../crates/player-openrgb/src/lighting.rs', import.meta.url), 'utf8');
  assert.equal(effectsRs.match(/^ {4}glow_min = /gm)?.length, 1, 'one tuning field');
  assert.equal(effectsRs.match(/tuning\.glow_min\b/g)?.length, 1, 'read in one place');
  assert.match(effectsRs, /fn glow_min\(tuning: &EffectTuning\) -> f32 \{\s*unit\(tuning\.glow_min\)\s*\}/);
  assert.match(effectsRs, /floor: glow_min\(tuning\),/);
  assert.match(effectsRs, /lighting::render_spectrum_into\(\s*device,\s*&spectrum,\s*&palette,\s*glow_min\(tuning\),/);
  assert.match(effectsRs, /lighting::draw_zone\(zone, &spectrum, &palette, glow_min\(tuning\), fade, out\)/);
  const paletteStruct = lightingRs.match(/pub struct Palette \{[^}]*\}/)?.[0];
  assert.ok(paletteStruct && !/floor/.test(paletteStruct), 'the palette carries no floor glow');
});

test('the performance is the default effect; the page offers only the performance and the spectrum', () => {
  assert.equal(DEFAULT_OPENRGB_EFFECT_KIND, 'performance');
  assert.deepEqual([...OPENRGB_SHOWN_EFFECT_KINDS], ['performance', 'spectrum']);
  assert.ok(OPENRGB_SHOWN_EFFECT_KINDS.every((kind) => OPENRGB_EFFECT_KINDS.includes(kind)));
  // Hidden effects stay valid stored values (no migration) on both sides.
  for (const kind of ['flow', 'pulse', 'comet']) {
    assert.ok(OPENRGB_EFFECT_KINDS.includes(kind), kind);
    assert.equal(isOpenRgbEffectKindHidden(kind), true, kind);
  }
  for (const kind of OPENRGB_SHOWN_EFFECT_KINDS) assert.equal(isOpenRgbEffectKindHidden(kind), false, kind);
  assert.match(settingsRs, /pub enum OpenRgbEffectKind \{\s*Performance,\s*Flow,\s*Pulse,\s*Comet,\s*Spectrum,\s*\}/);
  assert.match(settingsRs, /pub const DEFAULT_KIND: OpenRgbEffectKind = OpenRgbEffectKind::Performance;/);
  // The row lists exactly the shown effects, in order, and nothing names the hidden ones.
  const row = component.slice(component.indexOf('const EFFECT_CHOICES = ['), component.indexOf('] as const;', component.indexOf('const EFFECT_CHOICES = [')));
  assert.deepEqual([...row.matchAll(/^\s*\['(\w+)', tr\(/gm)].map((match) => match[1]), [...OPENRGB_SHOWN_EFFECT_KINDS]);
  for (const gone of ['流光', '脈衝', '流星']) assert.ok(!component.includes(`tr('${gone}')`), gone);
  // A stored hidden effect: no button is pressed (each compares with its own kind) and one shared-class note says so.
  assert.match(component, /aria-pressed=\{s\.settings\.effect\.kind === kind\}/);
  assert.match(component, /\{#if isOpenRgbEffectKindHidden\(s\.settings\.effect\.kind\)\}\s*<p class="source-muted-note">\{tr\("目前使用的燈效暫時不在選單中，仍會照常運作；選擇上方任一種即可切換。"\)\}<\/p>\s*\{\/if\}/);
});

const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const component = readFileSync(new URL('../src/lib/OpenRgbSettings.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const ipc = readFileSync(new URL('../src/lib/ipc.ts', import.meta.url), 'utf8');
const settingsRs = readFileSync(new URL('../src-tauri/src/settings.rs', import.meta.url), 'utf8');
const openrgbRs = readFileSync(new URL('../src-tauri/src/openrgb.rs', import.meta.url), 'utf8');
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
  assert.match(component, /const EFFECT_CHOICES = \[\s*\['performance', tr\('表演'\)[^\n]*\n\s*\['spectrum', tr\('頻譜'\)/);
  assert.match(component, /const COLOR_CHOICES = \[\s*\['palette', tr\('色盤'\)[^\n]*\n\s*\['rainbow', tr\('彩虹'\)[^\n]*\n\s*\] as const;/);
  assert.ok(!component.includes("['accent'"), 'no accent-only choice');
  assert.match(component, /onclick=\{\(\) => saveEffect\(\{ kind \}, true\)\}/);
  assert.match(component, /onclick=\{\(\) => saveEffect\(\{ colorMode \}, true\)\}/);
  const sliderKeys = [...component.matchAll(/\{ key: '(\w+)', label: tr\('([^']+)'\)/g)].map((match) => match[1]);
  const choiceKeys = ['kind', 'colorMode'];
  const partKeys = [...component.matchAll(/\['(performance\w+)', tr\('/g)].map((match) => match[1]);
  assert.deepEqual([...choiceKeys, ...sliderKeys, ...partKeys].sort(), Object.keys(fixture.defaults.effect).sort());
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

test('表演 › 聲部: three check boxes under the colour, only for the performance, each on by default on both sides', () => {
  const effect = DEFAULT_OPENRGB_SETTINGS.effect;
  for (const key of ['performanceDrums', 'performanceVoice', 'performanceShimmer']) {
    assert.equal(effect[key], DEFAULT_OPENRGB_PERFORMANCE_PART, key);
    assert.match(ipc, new RegExp(`\\b${key}: boolean;`), `${key} in the IPC type`);
  }
  assert.equal(DEFAULT_OPENRGB_PERFORMANCE_PART, true);
  assert.match(settingsRs, /pub const DEFAULT_PERFORMANCE_PART: bool = true;/);
  for (const name of ['performance_drums', 'performance_voice', 'performance_shimmer']) {
    assert.match(settingsRs, new RegExp(`${name}: Self::DEFAULT_PERFORMANCE_PART,`), `${name} default in Rust`);
    assert.match(openrgbRs, new RegExp(`: effect\\.${name},`), `${name} reaches the engine`);
  }
  assert.match(
    component,
    /const PART_CHOICES = \[\s*\['performanceDrums', tr\('鼓'\)[^\n]*\n\s*\['performanceVoice', tr\('人聲'\)[^\n]*\n\s*\['performanceShimmer', tr\('高音閃爍'\)[^\n]*\n\s*\] as const;/,
  );
  const start = component.indexOf("{#if s.settings.effect.kind === 'performance'}");
  const group = component.slice(start, component.indexOf('{/if}', start));
  assert.ok(start > component.indexOf('{#each COLOR_CHOICES') && start < component.indexOf('{#each SLIDERS'), 'right under the colour');
  assert.match(group, /<div class="cover-corner-setting" role="group" aria-label=\{tr\("RGB 燈效聲部"\)\}>\s*<span class="cover-corner-setting-label"><strong>\{tr\("聲部"\)\}<\/strong><\/span>/);
  assert.match(group, /\{#each PART_CHOICES as \[key, label, hint\] \(key\)\}\s*<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{s\.settings\.effect\[key\]\}\s+onchange=\{\(event\) => saveEffect\(\{ \[key\]: event\.currentTarget\.checked \}, true\)\}/);
  assert.match(group, /<span class="settings-check-copy">\s*<strong>\{label\}<\/strong>\s*<small>\{hint\}<\/small>/);
  assert.match(group, /<p class="source-muted-note">\{tr\("只用在「表演」燈效；全部取消時只剩底層的流光。"\)\}<\/p>/);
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
        'cover-corner-setting-label', 'text-field', 'source-error-message', 'source-muted-note', 'choice-button-row', 'lyrics-preference-range', 'settings-check-inline',
        'openrgb-palette-title', 'openrgb-palette-swatches', 'openrgb-palette-swatch'].includes(name), name);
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

test('色盤 shows the two colours the lights use now, from the pushed status, only while connected', () => {
  const palette = { primary: '#A9C3FE', secondary: '#123456' };
  assert.deepEqual(openRgbPaletteSwatches({ state: 'connected', palette }), ['#A9C3FE', '#123456']);
  for (const state of ['disabled', 'connecting', 'disconnected']) assert.equal(openRgbPaletteSwatches({ state, palette }), null, state);
  assert.equal(openRgbPaletteSwatches({ state: 'connected', palette: null }), null);
  assert.equal(openRgbPaletteSwatches({ state: 'connected', palette: { primary: 'red', secondary: '#123456' } }), null);
  assert.equal(openRgbPaletteSwatches(null), null);
  // The colours come with the openrgb-status event (no polling, not the debug command); only 色盤 gets them.
  assert.match(component, /let paletteSwatches = \$derived\(openRgbPaletteSwatches\(s\.status\)\);/);
  assert.ok(!/openRgbDebugStatus|openrgb_debug_status|setInterval/i.test(component), 'no debug command, no polling');
  assert.match(component, /\{#if colorMode === 'palette' && paletteSwatches\}\s*<strong class="openrgb-palette-title">\{label\}<span class="openrgb-palette-swatches" aria-hidden="true">/);
  assert.match(component, /style:background-color=\{paletteSwatches\[0\]\}[\s\S]*style:background-color=\{paletteSwatches\[1\]\}/);
  const start = component.indexOf('class="openrgb-palette-swatches"');
  const swatches = component.slice(start, component.indexOf('</strong>', start));
  assert.ok(!/title=|use:appTooltip/.test(swatches), 'decorative: no tooltip');
  assert.match(ipc, /export interface OpenRgbStatus \{[^}]*palette: OpenRgbPalette \| null;/);
  assert.match(openrgbRs, /palette: palette_status\(state == "connected", self\.accent, self\.secondary\),/);
  // The swatches use shared tokens only.
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  const rule = (selector) => {
    const at = css.indexOf(`${selector} {`);
    assert.ok(at >= 0, selector);
    return css.slice(at, css.indexOf('}', at));
  };
  assert.match(rule('.layout-choice-row button strong.openrgb-palette-title'), /display: flex;\s*align-items: center;\s*gap: var\(--space-8\);/);
  assert.match(rule('.openrgb-palette-swatches'), /display: inline-flex;\s*gap: var\(--space-4\);/);
  const swatch = rule('.openrgb-palette-swatch');
  for (const line of ['box-sizing: border-box;', 'width: var(--font-body);', 'height: var(--font-body);', 'border: var(--divider-width) solid var(--line);']) {
    assert.ok(swatch.includes(line), line);
  }
  assert.ok(!/radius|\d+px/.test(swatch), 'square, no literal px');
});
