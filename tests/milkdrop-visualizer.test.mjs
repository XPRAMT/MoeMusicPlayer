import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  MILKDROP_ROW_PX,
  MILKDROP_WAVEFORM_FRAME_BYTES,
  MILKDROP_WAVEFORM_LENGTH,
  createMilkdropCurrentReporter,
  createMilkdropCycleState,
  createMilkdropPaceState,
  createMilkdropPreviewState,
  filterMilkdropRows,
  isMilkdropActive,
  isMilkdropWaveformSilent,
  milkdropCurrentLine,
  milkdropDisplayName,
  milkdropFrameSeconds,
  milkdropInstalledRowInUse,
  milkdropPace,
  milkdropPreviewReducer,
  milkdropRenderSize,
  milkdropRowState,
  normalizeMilkdropNames,
  parseMilkdropName,
  parseMilkdropPreset,
  resolveButterchurn,
  resolveButterchurnExtraImages,
  splitMilkdropWaveform,
  stepMilkdropCycle,
} from '../src/lib/milkdrop-engine.js';
import * as engine from '../src/lib/milkdrop-engine.js';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_STYLE_KEYS,
  normalizeVisualizerSettings,
  visualizerShownSliderKeys,
  visualizerStyleSettings,
  withVisualizerStyleValues,
} from '../src/lib/now-playing-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const ipc = read('../src/lib/ipc.ts');
const effect = read('../src/lib/MilkdropVisualizer.svelte');
const library = read('../src/lib/MilkdropLibrary.svelte');
const fixture = JSON.parse(readFileSync(new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url), 'utf8'));

test('preset names: "author - title", first " - " splits, no author without it, .json dropped', () => {
  assert.deepEqual(parseMilkdropName('Flexi, martin + geiss - dedicated to the sherwin maxawow'), { author: 'Flexi, martin + geiss', title: 'dedicated to the sherwin maxawow' });
  assert.deepEqual(parseMilkdropName('a - b - c.json'), { author: 'a', title: 'b - c' });
  assert.deepEqual(parseMilkdropName('plain name'), { author: '', title: 'plain name' });
  assert.deepEqual(parseMilkdropName('- leading'), { author: '', title: '- leading' });
  assert.deepEqual(parseMilkdropName(null), { author: '', title: '' });
});

test('rows from Rust: plain names, no duplicates, junk ignored', () => {
  assert.deepEqual(normalizeMilkdropNames([{ name: 'a' }, 'b', { name: 'a' }, { name: '' }, null, 3]), [{ name: 'a' }, { name: 'b' }]);
  assert.deepEqual(normalizeMilkdropNames(undefined), []);
});

test('list filtering: every word must match, case-insensitive, author or title', () => {
  const rows = [{ name: 'Flexi - Reality Tunnel' }, { name: 'Geiss - Cosmic Dust' }, { name: 'Flexi - Dust' }];
  assert.equal(filterMilkdropRows(rows, '').length, 3);
  assert.equal(filterMilkdropRows(rows, '  ').length, 3);
  assert.deepEqual(filterMilkdropRows(rows, 'flexi').map((row) => row.name), ['Flexi - Reality Tunnel', 'Flexi - Dust']);
  assert.deepEqual(filterMilkdropRows(rows, 'DUST flexi').map((row) => row.name), ['Flexi - Dust']);
  assert.deepEqual(filterMilkdropRows(rows, 'nothing'), []);
});

test('infinite list: no paging helper is left; the list box is half the window height', () => {
  assert.equal(typeof engine.pageOfMilkdropRows, 'undefined');
  assert.ok(MILKDROP_ROW_PX > 0);
});

function sequenceRandom(values) {
  let i = 0;
  return () => values[i++ % values.length];
}

test('scheduler, fixed mode: the fixed preset when installed, nothing otherwise, switches when the choice changes', () => {
  const base = { nowMs: 0, installed: ['a', 'b', 'c'], presetMode: 'fixed', fixedPreset: 'b', cycleSeconds: 30 };
  let step = stepMilkdropCycle(createMilkdropCycleState(), base);
  assert.deepEqual([step.name, step.switched], ['b', true]);
  step = stepMilkdropCycle(step.state, { ...base, nowMs: 999999 });
  assert.deepEqual([step.name, step.switched], ['b', false], 'time does not change a fixed preset');
  step = stepMilkdropCycle(step.state, { ...base, fixedPreset: 'c' });
  assert.deepEqual([step.name, step.switched], ['c', true]);
  step = stepMilkdropCycle(step.state, { ...base, fixedPreset: 'gone' });
  assert.deepEqual([step.name, step.switched], [null, true]);
  step = stepMilkdropCycle(step.state, { ...base, fixedPreset: null });
  assert.deepEqual([step.name, step.switched], [null, false]);
});

test('scheduler, cycle: every preset once per round, never the same twice in a row, switches after cycleSeconds', () => {
  const installed = ['a', 'b', 'c', 'd'];
  const input = { installed, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 30, random: sequenceRandom([0.1, 0.7, 0.4, 0.9, 0.2]) };
  let step = stepMilkdropCycle(createMilkdropCycleState(), { ...input, nowMs: 1000 });
  assert.equal(step.switched, true);
  const shown = [step.name];
  let now = 1000;
  for (let i = 0; i < 11; i += 1) {
    now += 29999;
    let held = stepMilkdropCycle(step.state, { ...input, nowMs: now });
    assert.deepEqual([held.name, held.switched], [step.name, false], 'not due yet');
    now += 1;
    step = stepMilkdropCycle(step.state, { ...input, nowMs: now });
    assert.equal(step.switched, true, 'due');
    assert.notEqual(step.name, shown[shown.length - 1]);
    shown.push(step.name);
  }
  for (let round = 0; round < 3; round += 1) {
    assert.deepEqual([...shown.slice(round * 4, round * 4 + 4)].sort(), installed, `round ${round} shows each once`);
  }
});

test('scheduler, cycle: empty list, one preset, removed preset', () => {
  const input = { nowMs: 0, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 5 };
  let step = stepMilkdropCycle(createMilkdropCycleState(), { ...input, installed: [] });
  assert.deepEqual([step.name, step.switched], [null, false]);
  step = stepMilkdropCycle(step.state, { ...input, installed: ['only'] });
  assert.deepEqual([step.name, step.switched], ['only', true]);
  step = stepMilkdropCycle(step.state, { ...input, installed: ['only'], nowMs: 10 ** 7 });
  assert.deepEqual([step.name, step.switched], ['only', false], 'a single preset stays');
  step = stepMilkdropCycle(step.state, { ...input, installed: ['x', 'y'], nowMs: 10 ** 7 + 1 });
  assert.equal(step.switched, true, 'the shown one was removed: switch at once, before the time is up');
  assert.ok(['x', 'y'].includes(step.name));
  step = stepMilkdropCycle(step.state, { ...input, installed: [], nowMs: 10 ** 7 + 2 });
  assert.deepEqual([step.name, step.switched], [null, true]);
});

test('waveform: 3072 bytes split into mixed, left, right views; anything else is silence (128)', () => {
  assert.equal(MILKDROP_WAVEFORM_FRAME_BYTES, 3 * MILKDROP_WAVEFORM_LENGTH);
  const bytes = new Uint8Array(MILKDROP_WAVEFORM_FRAME_BYTES);
  bytes.fill(1, 0, 1024);
  bytes.fill(2, 1024, 2048);
  bytes.fill(3, 2048);
  const { timeByteArray, timeByteArrayL, timeByteArrayR } = splitMilkdropWaveform(bytes.buffer);
  for (const [window, value] of [[timeByteArray, 1], [timeByteArrayL, 2], [timeByteArrayR, 3]]) {
    assert.equal(window.length, MILKDROP_WAVEFORM_LENGTH);
    assert.ok(window.every((byte) => byte === value));
  }
  assert.equal(timeByteArray.buffer, bytes.buffer, 'views, no copy');
  for (const bad of [null, undefined, new ArrayBuffer(100), new Uint8Array(3071), new ArrayBuffer(3073)]) {
    const silent = splitMilkdropWaveform(bad);
    for (const window of Object.values(silent)) {
      assert.equal(window.length, MILKDROP_WAVEFORM_LENGTH);
      assert.ok(window.every((byte) => byte === 128));
    }
  }
});

test('size, frame time and engine module shapes', () => {
  assert.deepEqual(milkdropRenderSize(1280.2, 720, 1.5), { width: 1920, height: 1080 });
  assert.deepEqual(milkdropRenderSize(0, 0, Number.NaN), { width: 1, height: 1 });
  assert.equal(milkdropFrameSeconds(0, 5), 1 / 60);
  assert.equal(milkdropFrameSeconds(1000, 1016), 0.016);
  assert.equal(milkdropFrameSeconds(1000, 9000), 0.1);
  assert.ok(milkdropFrameSeconds(1000, 1000) > 0, 'never 0: the engine reads 0 as unknown');
  const factory = { createVisualizer() {} };
  assert.equal(resolveButterchurn(factory), factory);
  assert.equal(resolveButterchurn({ default: factory }), factory);
  assert.equal(resolveButterchurn({ default: { default: factory } }), factory);
  assert.equal(resolveButterchurn({}), null);
  assert.deepEqual(resolveButterchurnExtraImages({ default: { getImages: () => ({ a: 1 }) } }), { a: 1 });
  assert.equal(resolveButterchurnExtraImages({}), null);
  assert.equal(parseMilkdropPreset('nope'), null);
  assert.equal(parseMilkdropPreset('{"baseVals":{}}'), null);
  assert.ok(parseMilkdropPreset('{"baseVals":{},"shapes":[],"waves":[]}'));
});

test('activation: MilkDrop style, a preset to show, and the shared conditions (paused playback still runs)', () => {
  const on = { enabled: true, style: 'milkdrop', overlayOpen: true, documentVisible: true, drawable: true, hasPreset: true };
  assert.equal(isMilkdropActive(on), true);
  for (const key of ['enabled', 'overlayOpen', 'documentVisible', 'drawable', 'hasPreset']) assert.equal(isMilkdropActive({ ...on, [key]: false }), false, key);
  assert.equal(isMilkdropActive({ ...on, style: 'ring' }), false);
  assert.equal(isMilkdropActive({ ...on, playing: false }), true);
});

test('settings: defaults equal the fixture, ranges are clamped and rounded, per-style independence', () => {
  assert.deepEqual(JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS.milkdrop)), fixture.defaults.milkdrop);
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS.milkdrop)), fixture.styleKeys.milkdrop);
  assert.deepEqual(Object.keys(DEFAULT_VISUALIZER_SETTINGS.milkdrop), fixture.styleKeys.milkdrop);
  assert.deepEqual(fixture.presetModes, ['cycle', 'fixed']);
  const range = (key) => fixture.ranges[key];
  const low = normalizeVisualizerSettings({ style: 'milkdrop', milkdrop: { opacityPercent: -5, presetMode: 'x', fixedPreset: '', cycleSeconds: 1, blendSeconds: -2 } });
  assert.equal(low.style, 'milkdrop');
  assert.deepEqual(low.milkdrop, { opacityPercent: range('opacityPercent')[0], presetMode: 'cycle', fixedPreset: null, cycleSeconds: range('cycleSeconds')[0], blendSeconds: range('blendSeconds')[0] });
  const high = normalizeVisualizerSettings({ milkdrop: { opacityPercent: 900, presetMode: 'fixed', fixedPreset: 'Flexi - x', cycleSeconds: 9999.4, blendSeconds: 99 } });
  assert.deepEqual(high.milkdrop, { opacityPercent: range('opacityPercent')[1], presetMode: 'fixed', fixedPreset: 'Flexi - x', cycleSeconds: range('cycleSeconds')[1], blendSeconds: range('blendSeconds')[1] });
  assert.equal(normalizeVisualizerSettings({ milkdrop: { fixedPreset: 'x'.repeat(fixture.ranges.fixedPresetMaxChars) } }).milkdrop.fixedPreset?.length, fixture.ranges.fixedPresetMaxChars);
  assert.equal(normalizeVisualizerSettings({ milkdrop: { fixedPreset: 'x'.repeat(fixture.ranges.fixedPresetMaxChars + 1) } }).milkdrop.fixedPreset, null);
  assert.equal(normalizeVisualizerSettings({ milkdrop: { fixedPreset: 7 } }).milkdrop.fixedPreset, null);
  // A change to the shown style touches only that style.
  const start = normalizeVisualizerSettings({ style: 'milkdrop', ring: { opacityPercent: 33 } });
  const changed = withVisualizerStyleValues(start, 'milkdrop', { presetMode: 'fixed', cycleSeconds: 90 });
  assert.equal(changed.milkdrop.presetMode, 'fixed');
  assert.equal(changed.milkdrop.cycleSeconds, 90);
  assert.deepEqual(changed.ring, start.ring);
  assert.deepEqual(changed.ribbons, start.ribbons);
  // Neutral shared values for the drawing code.
  assert.deepEqual({ ...visualizerStyleSettings(changed) }.opacityPercent, 100);
});

test('the tab shows exactly the MilkDrop controls: opacity, mode, fixed picker (fixed only), interval (cycle only), blend', () => {
  const sliderKeys = ['speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'cycleSeconds', 'blendSeconds'];
  const cycle = normalizeVisualizerSettings({ style: 'milkdrop' });
  assert.deepEqual(visualizerShownSliderKeys(cycle, sliderKeys), ['opacityPercent', 'cycleSeconds', 'blendSeconds']);
  const fixed = normalizeVisualizerSettings({ style: 'milkdrop', milkdrop: { presetMode: 'fixed' } });
  assert.deepEqual(visualizerShownSliderKeys(fixed, sliderKeys), ['opacityPercent', 'blendSeconds']);
  // The other styles keep theirs and never show the MilkDrop ones.
  assert.deepEqual(visualizerShownSliderKeys({ ...normalizeVisualizerSettings(), style: 'ribbons' }, sliderKeys), ['speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent']);
  assert.deepEqual(visualizerShownSliderKeys(normalizeVisualizerSettings({ style: 'ring' }), sliderKeys), ['speedPercent', 'opacityPercent', 'smoothingPercent']);
  assert.deepEqual(visualizerShownSliderKeys(normalizeVisualizerSettings({ style: 'particles' }), sliderKeys), ['speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent']);
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  const tab = app.slice(start, end);
  // 樣式 choice has the 4th option, with the owner's wording.
  assert.match(app, /\['milkdrop', 'MilkDrop 預設', '社群的 MilkDrop 特效預設，需先在預設庫安裝'\]/);
  assert.match(tab, /\{#if visualizerSettings\.style === 'milkdrop'\}\s*<div class="cover-corner-setting" role="group" aria-label="播放方式">/);
  assert.match(tab, /\{#if visualizerSettings\.milkdrop\.presetMode === 'fixed'\}\s*\{#if visualizerSettings\.milkdrop\.fixedPreset\}\s*\{@render milkdropNameNote\([^\n]*目前固定：/);
  assert.match(app, /\['cycle', '輪播'[^\]]*\],\s*\['fixed', '固定'/);
  assert.match(app, /key: 'cycleSeconds', label: '切換間隔'/);
  assert.match(app, /key: 'blendSeconds', label: '轉場時間'/);
  assert.match(tab, /<MilkdropLibrary[\s\S]*?onchanged=\{loadMilkdropInstalled\}/);
  assert.match(tab, /milkdropUnavailable/);
});

test('the preview / install state machine', () => {
  let state = createMilkdropPreviewState();
  const act = (action) => { state = milkdropPreviewReducer(state, action); return state; };
  assert.deepEqual(act({ type: 'select', name: 'A' }), { name: 'A', phase: 'loading', error: null });
  assert.equal(act({ type: 'loaded', name: 'B' }).phase, 'loading', 'a late answer for another name is ignored');
  assert.equal(act({ type: 'install', name: 'A' }).phase, 'loading', 'cannot install before the preview is ready');
  assert.equal(act({ type: 'loaded', name: 'A' }).phase, 'ready');
  assert.equal(act({ type: 'select', name: 'B' }).name, 'B', 'another row replaces the preview');
  assert.equal(act({ type: 'loaded', name: 'A' }).phase, 'loading', 'the old download finishing is ignored');
  act({ type: 'loaded', name: 'B' });
  assert.equal(act({ type: 'install', name: 'B' }).phase, 'installing');
  assert.equal(act({ type: 'fail', name: 'B', error: 'disk' }).phase, 'ready', 'a failed install keeps the preview');
  assert.equal(state.error, 'disk');
  act({ type: 'install', name: 'B' });
  assert.deepEqual(act({ type: 'installed', name: 'B' }), createMilkdropPreviewState(), 'installed ends the preview');
  act({ type: 'select', name: 'C' });
  assert.deepEqual(act({ type: 'fail', name: 'C', error: 'net' }), { name: null, phase: 'idle', error: 'net' }, 'a failed download ends the preview');
  act({ type: 'select', name: 'D' });
  assert.deepEqual(act({ type: 'clear' }), createMilkdropPreviewState());

  const installed = new Set(['I']);
  const row = (name, preview) => milkdropRowState(name, installed, preview);
  assert.equal(row('I', createMilkdropPreviewState()), 'installed');
  assert.equal(row('X', createMilkdropPreviewState()), 'available');
  assert.equal(row('X', { name: 'X', phase: 'loading', error: null }), 'loading');
  assert.equal(row('X', { name: 'X', phase: 'ready', error: null }), 'previewing');
  assert.equal(row('X', { name: 'X', phase: 'installing', error: null }), 'installing');
  assert.equal(row('Y', { name: 'X', phase: 'ready', error: null }), 'available');
});

test('IPC wrappers use the back-end command names and argument names', () => {
  assert.match(ipc, /invokeCommand\('visualizer_waveform', \{\}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_online_list', \{\}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_online_fetch', \{ name \}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_installed', \{\}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_install', \{ name, json \}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_remove', \{ name \}\)/);
  assert.match(ipc, /invokeCommand\('milkdrop_read', \{ name \}\)/);
  assert.match(ipc, /visualizer_waveform: \{\s*args: Record<string, never>;\s*result: ArrayBuffer;/);
});

test('the effect component: own canvas, lazy engine, one waveform call at a time, loop only while active, same stacking', () => {
  assert.equal((effect.match(/<canvas\b/g) ?? []).length, 1);
  const rule = effect.slice(effect.indexOf('<style>')).match(/\.now-playing-visualizer \{([^}]*)\}/)?.[1] ?? '';
  for (const part of ['position: fixed;', 'z-index: -1;', 'inset: 0;', 'pointer-events: none;']) assert.ok(rule.includes(part), part);
  // The engine bundle is loaded by a dynamic import, never statically.
  assert.match(effect, /import\('butterchurn'\)/);
  assert.match(effect, /import\('butterchurn\/lib\/butterchurnExtraImages\.min\.js'\)/);
  assert.ok(!/^\s*import [^\n]*from 'butterchurn/m.test(effect), 'no static import of the engine');
  assert.ok(!/from 'butterchurn/.test(app + library), 'only the effect component loads the engine');
  // One call at a time, never queued; the render uses the last waveform that arrived.
  assert.match(effect, /if \(waveformPending\) return;\s*waveformPending = true;/);
  assert.match(effect, /\.finally\(\(\) => \{ waveformPending = false; \}\)/);
  assert.match(effect, /current\.render\(\{ audioLevels: splitMilkdropWaveform\(latest\), elapsedTime: dt \}\)/);
  // Pace: elapsedTime is the real seconds times the ramped scale; render only every Nth display frame; blend on real time.
  assert.match(effect, /const dt = pendingSeconds \* step\.timeScale;/);
  assert.match(effect, /if \(frameCounter % renderEvery !== 0\) return;/);
  assert.match(effect, /milkdropPace\(pace, isMilkdropWaveformSilent\(latest\), pendingSeconds\)/);
  assert.match(effect, /engine\.loadPreset\(parsed, blendSeconds \* pace\.timeScale\)/);
  assert.match(effect, /choosePreset\(now\);\n\s+pendingSeconds/, 'the cycle timer runs on every display frame, before the skip');
  // The rAF loop only while active; Rust is told on a change only; context loss stops quietly.
  assert.match(effect, /requestAnimationFrame\(frame\)/);
  assert.match(effect, /cancelAnimationFrame\(frameId\)/);
  assert.match(effect, /if \(active\) untrack\(startLoop\);\s*else untrack\(stopLoop\);/);
  assert.match(effect, /if \(next === reportedActive\) return;/);
  assert.match(effect, /setVisualizerActive\(next\)/);
  assert.match(effect, /webglcontextlost/);
  assert.match(effect, /webglcontextrestored/);
  // Size is measured on resize only, never inside the frame; opacity is the canvas's CSS opacity.
  const frame = effect.slice(effect.indexOf('function frame('), effect.indexOf('function startLoop('));
  assert.ok(!/getBoundingClientRect|innerWidth|innerHeight|devicePixelRatio|getComputedStyle/.test(frame));
  assert.match(effect, /addEventListener\('resize', measure\)/);
  assert.match(effect, /style:opacity=\{values\.opacityPercent \/ 100\}/);
  assert.match(effect, /createVisualizer\(null, canvas, \{ width, height, pixelRatio: 1, textureRatio: 1 \}\)/);
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(effect + library));
  // Playback is not a condition: the effect keeps running on silence while paused.
  assert.ok(!/(?<![-\w])playing(?![-\w])/.test(effect.replace(/\/\/[^\n]*/g, '')));
});

test('App mounts exactly one effect component by style, and the stacking order of both canvases is the same', () => {
  const css = read('../src/app.css');
  assert.match(app, /\{#if visualizerSettings\.style === 'milkdrop'\}\s*<MilkdropVisualizer[\s\S]*?\{:else\}\s*<NowPlayingVisualizer[\s\S]*?\{\/if\}/);
  const style = (source) => source.slice(source.indexOf('<style>')).match(/\.now-playing-visualizer \{([^}]*)\}/)?.[1].replace(/\s+/g, ' ').trim();
  assert.equal(style(effect), style(read('../src/lib/NowPlayingVisualizer.svelte')), 'identical canvas rule');
  assert.ok(!/z-index: -/.test(css), 'no other negative z-index in app.css');
});

test('the online list box is 50dvh and the list fills it', () => {
  assert.match(read('../src/app.css'), /\.milkdrop-list-box \{[^}]*height: 50dvh/);
  assert.match(library, /<PagedVirtualList[\s\S]*?fillAvailable/);
});

test('the library: infinite virtual list, attribution note, install only after a ready preview, shared classes only', () => {
  // The shared virtual list over in-memory rows; the search resets the scroll position; no paging is left.
  assert.match(library, /<PagedVirtualList[\s\S]*?totalCount=\{filtered\.length\}/);
  assert.match(library, /scrollResetKey=\{query\}/);
  assert.match(library, /itemAt/);
  assert.ok(!/\bpage\b|上一頁|下一頁|pageOfMilkdropRows/.test(library.replace(/\/\/[^\n]*/g, '')), 'no paging left');
  assert.ok(!/<select/.test(library + app.slice(app.indexOf('<MilkdropLibrary') - 6000, app.indexOf('<MilkdropLibrary') + 400)), 'no native select in the milkdrop controls');
  assert.match(app, /目前固定：/);
  assert.match(library, /filterMilkdropRows\(online, query\)/);
  assert.match(library, /預設由 MilkDrop 社群作者創作，從 jberg\/butterchurn-presets 線上取得；作者若要求移除請聯絡我們。/);
  assert.match(library, /previewState\.phase !== 'ready'/);
  assert.match(library, /onDestroy\(\(\) => onpreview\(null\)\)/);
  for (const text of ['已安裝', '線上瀏覽', '預覽中', '安裝', '移除', '預覽']) assert.ok(library.includes(text), text);
  assert.ok(!/<style>/.test(library), 'no component CSS');
  const allowed = new Set(['settings-tabs', 'content-tabs', 'soft-button', 'settings-tab', 'configured-sources', 'configured-sources-heading', 'configured-sources-title',
    'configured-source', 'configured-source-copy', 'is-fluid', 'configured-source-location', 'configured-source-actions', 'text-field', 'source-muted-note', 'source-error-message', 'is-active', 'milkdrop-list-box', 'loop-marquee', 'loop-marquee-track', 'loop-marquee-content']);
  for (const match of library.matchAll(/class="([^"]+)"/g)) for (const name of match[1].split(/\s+/)) assert.ok(allowed.has(name), name);
  assert.ok(!/style="|style:|\d+px/.test(library));
});

// ---- Pace (playing vs paused / silent) ----

const frameOf = (fill) => new Uint8Array(MILKDROP_WAVEFORM_FRAME_BYTES).fill(fill);

test('milkdrop silence: 128 fill and +-1 noise are silent, one loud byte or a missing frame are not', () => {
  assert.equal(isMilkdropWaveformSilent(frameOf(128)), true);
  assert.equal(isMilkdropWaveformSilent(frameOf(128).buffer), true);
  const noisy = frameOf(128);
  for (let i = 0; i < MILKDROP_WAVEFORM_LENGTH; i += 1) noisy[i] = 127 + (i % 3);
  assert.equal(isMilkdropWaveformSilent(noisy), true);
  const loud = frameOf(128);
  loud[1023] = 131;
  assert.equal(isMilkdropWaveformSilent(loud), false);
  const low = frameOf(128);
  low[0] = 126;
  assert.equal(isMilkdropWaveformSilent(low), false);
  assert.equal(isMilkdropWaveformSilent(null), false);
  assert.equal(isMilkdropWaveformSilent(new Uint8Array(10)), false);
  // Only the mixed window counts.
  const sideOnly = frameOf(128);
  sideOnly[MILKDROP_WAVEFORM_LENGTH + 5] = 200;
  assert.equal(isMilkdropWaveformSilent(sideOnly), true);
});

/** Runs the pace over a timeline of [seconds, isSilent] segments at 1/60 s steps; returns every step. */
function simulatePace(state, segments) {
  const steps = [];
  for (const [seconds, silent] of segments) {
    for (let t = 0; t < Math.round(seconds * 60); t += 1) {
      const result = milkdropPace(state, silent, 1 / 60);
      state = result.state;
      steps.push(result);
    }
  }
  return { steps, state };
}

test('milkdrop pace: sound keeps full speed; short silences change nothing', () => {
  const { steps } = simulatePace(createMilkdropPaceState(), [[2, false], [0.25, true], [2, false]]);
  for (const step of steps) {
    assert.equal(step.timeScale, 1);
    assert.equal(step.renderEvery, 1);
  }
});

test('milkdrop pace: 0.3 s of silence ramps the scale down to 0.2 and renders every 2nd frame; sound ramps back', () => {
  let run = simulatePace(createMilkdropPaceState(), [[1, false], [0.29, true]]);
  assert.equal(run.steps.at(-1).timeScale, 1, 'not yet 0.3 s');
  run = simulatePace(run.state, [[0.05, true]]);
  assert.ok(run.steps.at(-1).timeScale < 1, 'the ramp has started');
  run = simulatePace(run.state, [[1.5, true]]);
  const settled = run.steps.at(-1);
  assert.equal(settled.timeScale, 0.2);
  assert.equal(settled.renderEvery, 2);
  // No step moves the scale by more than the ramp allows (a single 1/60 s step is at most 10 % of the distance).
  const downward = simulatePace(createMilkdropPaceState(), [[0.3, true], [2, true]]).steps;
  let previous = 1;
  for (const step of downward) {
    assert.ok(previous - step.timeScale <= 0.8 * 0.1 + 1e-9, 'no jump');
    assert.ok(step.timeScale >= 0.2 - 1e-9 && step.timeScale <= 1);
    previous = step.timeScale;
  }
  // Sound returns: back to 1 and every frame within about 0.5 s, without a jump.
  const back = simulatePace(run.state, [[1.5, false]]).steps;
  previous = 0.2;
  for (const step of back) {
    assert.ok(step.timeScale - previous <= 0.8 * 0.1 + 1e-9, 'no jump');
    previous = step.timeScale;
  }
  const last = back.at(-1);
  assert.equal(last.timeScale, 1);
  assert.equal(last.renderEvery, 1);
  assert.equal(back[Math.round(0.5 * 60) - 1].renderEvery, 1, 'every frame again by 0.5 s');
  assert.ok(back[Math.round(0.5 * 60) - 1].timeScale > 0.95, 'about 95 % by 0.5 s');
});

test('milkdrop pace: a sound blip during the silence restarts the 0.3 s wait; bad dt is ignored', () => {
  const run = simulatePace(createMilkdropPaceState(), [[0.25, true], [1 / 60, false], [0.25, true]]);
  assert.equal(run.steps.at(-1).timeScale, 1);
  const bad = milkdropPace(createMilkdropPaceState(), true, Number.NaN);
  assert.deepEqual(bad.state, { silentSeconds: 0, timeScale: 1 });
});

test('the cycle interval slider moves in steps of 5 seconds', () => {
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8').replaceAll(String.fromCharCode(13), '');
  assert.match(app, /key: 'cycleSeconds'[^\n]*step: 5,/);
  assert.match(app, /step=\{'step' in slider \? slider\.step : 1\}/);
});

test('what is shown now: display name, the line under the play mode, and the installed-row 使用中 rule', () => {
  assert.equal(milkdropDisplayName('Geiss - Cauldron.json'), 'Geiss - Cauldron');
  assert.equal(milkdropDisplayName('No Author'), 'No Author');
  assert.deepEqual(milkdropCurrentLine(null), { kind: 'none', name: '' });
  assert.deepEqual(milkdropCurrentLine({ name: 'A - B', preview: false }), { kind: 'shown', name: 'A - B' });
  assert.deepEqual(milkdropCurrentLine({ name: 'A - B', preview: true }), { kind: 'preview', name: 'A - B' });
  const inUse = (input) => milkdropInstalledRowInUse({ fixedPreset: null, current: null, ...input });
  const shown = { name: 'X', preview: false };
  // Cycle: the rendered row reads 使用中, the others 使用; a preview marks no installed row; nothing shown marks none.
  assert.equal(inUse({ name: 'X', presetMode: 'cycle', current: shown }), true);
  assert.equal(inUse({ name: 'Y', presetMode: 'cycle', current: shown }), false);
  assert.equal(inUse({ name: 'X', presetMode: 'cycle', current: { name: 'X', preview: true } }), false);
  assert.equal(inUse({ name: 'X', presetMode: 'cycle' }), false);
  // Fixed: only the fixed row, whatever is rendered.
  assert.equal(inUse({ name: 'X', presetMode: 'fixed', fixedPreset: 'X', current: shown }), true);
  assert.equal(inUse({ name: 'Y', presetMode: 'fixed', fixedPreset: 'X', current: { name: 'Y', preview: false } }), false);
  assert.equal(inUse({ name: 'Y', presetMode: 'fixed', fixedPreset: null }), false);
});

test('the current-preset reporter calls back only on a change and starts silent at "nothing shown"', () => {
  const calls = [];
  const report = createMilkdropCurrentReporter((name, options) => calls.push([name, options.preview]));
  report(null);
  assert.deepEqual(calls, []);
  report('A', false); report('A', false);
  report('A', true); report('A', true);
  report('B', true);
  report(null); report(null, true);
  report('A');
  assert.deepEqual(calls, [['A', false], ['A', true], ['B', true], [null, false], ['A', false]]);
});

test('the shown preset is reported by the effect component and listed in the tab and the installed list', () => {
  assert.match(effect, /oncurrent: \(name: string \| null, options: \{ preview: boolean \}\) => void;/);
  assert.match(effect, /createMilkdropCurrentReporter\(/);
  assert.match(effect, /if \(applyPreset\(json, blendSeconds\)\) reportCurrent\(name, false\);/);
  assert.match(effect, /if \(applyPreset\(preview\.json, values\.blendSeconds\)\) reportCurrent\(preview\.name, true\);/);
  const stop = effect.slice(effect.indexOf('function stopLoop('), effect.indexOf('$effect('));
  assert.match(stop, /reportCurrent\(null\)/, 'stopping (inactive, context lost, destroyed) reports nothing shown');
  assert.match(app, /let milkdropCurrent = \$state</);
  assert.match(app, /oncurrent=\{\(name, options\) => \{ milkdropCurrent = /);
  assert.match(app, /current=\{milkdropCurrent\}/);
  const tab = app.slice(app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}"), app.indexOf("{:else if settingsSection === 'lyrics'}"));
  assert.match(tab, /milkdropCurrentLine\(milkdropCurrent\)[\s\S]*?class="source-muted-note">[^<]*目前沒有顯示預設[\s\S]*?milkdropNameNote\(currentLine\.kind === 'preview' \? [^\n]*預覽中：[^\n]*目前顯示：[^\n]*currentLine\.name[\s\S]*?presetMode === 'fixed'/);
  // 使用: fixed mode writes the fixed preset; cycle mode only sends a one-shot jump (no setting change).
  assert.match(app, /onpickfixed=\{useMilkdropPreset\}/);
  assert.match(app, /function useMilkdropPreset\(name: string\): void \{\s*if \(visualizerSettings\.milkdrop\.presetMode === 'fixed'\) updateVisualizerStyleValues\(\{ fixedPreset: name \}, true\);\s*else milkdropJump = \{ name, id: /);
  assert.match(app, /jump=\{milkdropJump\}/);
  assert.match(effect, /jump\.id !== handledJumpId/);
  assert.match(effect, /jump: pending\?\.name \?\? null/);
  assert.match(library, /milkdropInstalledRowInUse\(/);
  for (const text of ['使用中', '使用']) assert.ok(library.includes(`"${text}"`), text);
  assert.ok(!/<select/.test(library + tab));
});

test('cycle jump: shows the preset now, restarts the clock, keeps the round going, ignores unknown names and fixed mode', () => {
  const installed = ['A', 'B', 'C', 'D'];
  const input = { installed, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 30, random: () => 0 };
  const first = stepMilkdropCycle(createMilkdropCycleState(), { ...input, nowMs: 1000 });
  const shown = first.name;
  const target = installed.find((name) => name !== shown);
  // 20 s into the preset a jump shows `target` now, with the full interval again from this moment.
  const jumped = stepMilkdropCycle(first.state, { ...input, nowMs: 21000, jump: target });
  assert.equal(jumped.name, target);
  assert.equal(jumped.switched, true);
  assert.equal(jumped.state.shownAtMs, 21000);
  assert.ok(!jumped.state.bag.includes(target), 'the jumped preset leaves the rest of the round');
  assert.equal(stepMilkdropCycle(jumped.state, { ...input, nowMs: 50999 }).switched, false, 'the full interval runs for it');
  const next = stepMilkdropCycle(jumped.state, { ...input, nowMs: 51000 });
  assert.equal(next.switched, true);
  assert.notEqual(next.name, target, 'the round continues without repeating it at once');
  // Jumping to the preset already shown only restarts its clock.
  const same = stepMilkdropCycle(first.state, { ...input, nowMs: 29000, jump: shown });
  assert.equal(same.switched, false);
  assert.equal(same.state.shownAtMs, 29000);
  // Unknown / removed names and fixed mode ignore the jump.
  assert.equal(stepMilkdropCycle(first.state, { ...input, nowMs: 2000, jump: 'Z' }).switched, false);
  const fixed = stepMilkdropCycle(createMilkdropCycleState(), { ...input, presetMode: 'fixed', fixedPreset: 'B', nowMs: 1, jump: 'C' });
  assert.equal(fixed.name, 'B');
  // A single installed preset stays; an emptied round refills without showing the jumped one first.
  assert.equal(stepMilkdropCycle(createMilkdropCycleState(), { ...input, installed: ['A'], nowMs: 1, jump: 'A' }).name, 'A');
  const last = stepMilkdropCycle({ name: 'A', shownAtMs: 0, bag: [] }, { ...input, nowMs: 5, jump: 'B' });
  const refill = stepMilkdropCycle(last.state, { ...input, nowMs: 5 + 30000 });
  assert.notEqual(refill.name, 'B');
});
