import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_BAND_COUNT,
  VISUALIZER_CONTENT_GAP_SPACE_STEP,
  VISUALIZER_MIN_ZONE_SPACE_STEP,
  computeVisualizerZoneWidth,
  isVisualizerActive,
  normalizeVisualizerSettings,
  parseRgbToken,
  stepVisualizerBands,
  stepVisualizerEnergy,
  visualizerQuadVertices,
  visualizerTargetsFromBands,
  visualizerTimeConstants,
} from '../src/lib/now-playing-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const ipc = read('../src/lib/ipc.ts');
const component = read('../src/lib/NowPlayingVisualizer.svelte');
const settingsRs = read('../src-tauri/src/settings.rs');
const fixtureUrl = new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url);

test('front-end defaults equal the shared fixture and the Rust Default', () => {
  assert.deepEqual({ ...DEFAULT_VISUALIZER_SETTINGS }, {
    enabled: true, widthMode: 'auto', widthPercent: 12, intensityPercent: 100, opacityPercent: 85, smoothingPercent: 60,
  });
  if (existsSync(fixtureUrl)) {
    const fixture = JSON.parse(readFileSync(fixtureUrl, 'utf8'));
    assert.deepEqual({ ...DEFAULT_VISUALIZER_SETTINGS }, fixture.defaults);
    assert.deepEqual(fixture.ranges, {
      widthPercent: [1, 50], intensityPercent: [1, 100], opacityPercent: [1, 100], smoothingPercent: [0, 100],
    });
  }
  const block = settingsRs.match(/impl Default for VisualizerSettings \{[\s\S]*?\n\}/)?.[0];
  assert.ok(block, 'Rust has impl Default for VisualizerSettings');
  assert.match(block, /enabled: true,/);
  assert.match(block, /width_mode: VisualizerWidthMode::Auto,/);
  assert.match(block, /width_percent: 12,/);
  assert.match(block, /intensity_percent: 100,/);
  assert.match(block, /opacity_percent: 85,/);
  assert.match(block, /smoothing_percent: 60,/);
});

test('settings normalize: defaults for missing or malformed values, clamped and rounded ranges', () => {
  assert.deepEqual(normalizeVisualizerSettings(), { ...DEFAULT_VISUALIZER_SETTINGS });
  assert.deepEqual(normalizeVisualizerSettings(null), { ...DEFAULT_VISUALIZER_SETTINGS });
  assert.deepEqual(normalizeVisualizerSettings({
    enabled: false, widthMode: 'manual', widthPercent: 80, intensityPercent: 0, opacityPercent: 140, smoothingPercent: -5,
  }), { enabled: false, widthMode: 'manual', widthPercent: 50, intensityPercent: 1, opacityPercent: 100, smoothingPercent: 0 });
  assert.deepEqual(normalizeVisualizerSettings({
    enabled: 'yes', widthMode: 'wide', widthPercent: 0.2, intensityPercent: Number.NaN, opacityPercent: '42.6', smoothingPercent: null,
  }), { enabled: true, widthMode: 'auto', widthPercent: 1, intensityPercent: 100, opacityPercent: 43, smoothingPercent: 60 });
});

const body = { bodyLeft: 0, bodyRight: 1000, windowWidth: 1000, gapPx: 8, minPx: 16 };

test('auto width: the largest symmetric zone that keeps the gap from the cover and lyrics', () => {
  // Cover 300..500, lyrics 520..820: left gap 300, right gap 180 -> 180 - 8.
  const contentRects = [{ left: 300, right: 500, width: 200 }, { left: 520, right: 820, width: 300 }];
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, contentRects, ...body }), 172);
  // A body offset from the window is measured from its own edges.
  assert.equal(computeVisualizerZoneWidth({
    mode: 'auto', widthPercent: 12, ...body, bodyLeft: 100, bodyRight: 1100,
    contentRects: [{ left: 400, right: 800, width: 400 }],
  }), 292);
  // Zero-width (hidden) content is ignored.
  assert.equal(computeVisualizerZoneWidth({
    mode: 'auto', widthPercent: 12, ...body,
    contentRects: [{ left: 0, right: 0, width: 0 }, { left: 400, right: 600, width: 200 }],
  }), 392);
});

test('auto width hides the effect when the gap is below the minimum or there is no content', () => {
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, ...body, contentRects: [{ left: 20, right: 980, width: 960 }] }), 0);
  // 23 px gap - 8 = 15 < 16: hidden; 24 - 8 = 16: shown.
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, ...body, contentRects: [{ left: 23, right: 977, width: 954 }] }), 0);
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, ...body, contentRects: [{ left: 24, right: 976, width: 952 }] }), 16);
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, ...body, contentRects: [] }), 0);
  assert.equal(computeVisualizerZoneWidth({ mode: 'auto', widthPercent: 12, ...body, bodyRight: 0, contentRects: [] }), 0);
});

test('manual width is widthPercent of the window width per side, hidden below the minimum', () => {
  assert.equal(computeVisualizerZoneWidth({ mode: 'manual', widthPercent: 12, ...body, contentRects: [] }), 120);
  assert.equal(computeVisualizerZoneWidth({ mode: 'manual', widthPercent: 50, ...body, windowWidth: 1200, contentRects: [] }), 500);
  assert.equal(computeVisualizerZoneWidth({ mode: 'manual', widthPercent: 1, ...body, contentRects: [] }), 0);
});

test('the minimum zone and the content gap come from the shared spacing tokens', () => {
  assert.equal(VISUALIZER_MIN_ZONE_SPACE_STEP, 16);
  assert.equal(VISUALIZER_CONTENT_GAP_SPACE_STEP, 8);
  assert.match(component, /readSpaceTokenPx\(VISUALIZER_CONTENT_GAP_SPACE_STEP\)/);
  assert.match(component, /readSpaceTokenPx\(VISUALIZER_MIN_ZONE_SPACE_STEP\)/);
});

test('band smoothing is frame-rate independent and attacks faster than it releases', () => {
  const run = (frames, total, smoothing, goal) => {
    const shown = new Float32Array(4).fill(goal === 1 ? 0 : 1);
    const target = new Float32Array(4).fill(goal);
    for (let i = 0; i < frames; i += 1) stepVisualizerBands(shown, target, total / frames, smoothing);
    return shown[0];
  };
  for (const smoothing of [10, 60, 100]) {
    for (const goal of [0, 1]) {
      const at60 = run(6, 0.1, smoothing, goal);
      const at120 = run(12, 0.1, smoothing, goal);
      const at240 = run(24, 0.1, smoothing, goal);
      assert.ok(Math.abs(at60 - at120) < 1e-5 && Math.abs(at60 - at240) < 1e-5, `smoothing ${smoothing} goal ${goal}`);
    }
  }
  const { attackSec, releaseSec } = visualizerTimeConstants(60);
  assert.ok(attackSec > 0 && attackSec < releaseSec);
  assert.ok(visualizerTimeConstants(100).releaseSec > releaseSec);
  // 0 % follows at once; dt 0 does not move.
  assert.equal(run(1, 0.016, 0, 1), 1);
  assert.equal(run(1, 0, 60, 1), 0);
  // Energy follower is frame-rate independent too.
  let a = 0; let b = 0;
  for (let i = 0; i < 6; i += 1) a = stepVisualizerEnergy(a, 1, 0.1 / 6);
  for (let i = 0; i < 12; i += 1) b = stepVisualizerEnergy(b, 1, 0.1 / 12);
  assert.ok(Math.abs(a - b) < 1e-9);
});

test('band bytes, intensity scaling and mean level', () => {
  const shown = new Float32Array(3);
  const bytes = new Uint8Array(3);
  const mean = stepVisualizerBands(shown, new Float32Array([1, 0.5, 0]), 1, 0, bytes);
  assert.deepEqual([...bytes], [255, 128, 0]);
  assert.equal(mean, 0.5);
  const out = new Float32Array(VISUALIZER_BAND_COUNT);
  visualizerTargetsFromBands([255, 102, 'x', -3], 50, out);
  assert.equal(out[0], 0.5);
  assert.ok(Math.abs(out[1] - 0.2) < 1e-6);
  assert.equal(out[2], 0);
  assert.equal(out[3], 0);
  assert.equal(out[47], 0);
  visualizerTargetsFromBands(null, 100, out);
  assert.ok(out.every((value) => value === 0));
});

test('activation needs every condition', () => {
  const on = { enabled: true, overlayOpen: true, playing: true, documentVisible: true, zoneWidthPx: 40, drawable: true };
  assert.equal(isVisualizerActive(on), true);
  for (const key of ['enabled', 'overlayOpen', 'playing', 'documentVisible', 'drawable']) {
    assert.equal(isVisualizerActive({ ...on, [key]: false }), false, key);
  }
  assert.equal(isVisualizerActive({ ...on, zoneWidthPx: 0 }), false);
});

test('mirrored quads and theme colors', () => {
  const vertices = visualizerQuadVertices(100, 1000);
  assert.equal(vertices.length, 48);
  // Left quad spans -1..-0.8, right quad 1..0.8; u is 0 at the outer edge on both sides.
  assert.ok(vertices[0] === -1 && vertices[2] === 0 && Math.abs(vertices[4] + 0.8) < 1e-6 && vertices[6] === 1);
  assert.ok(Math.abs(vertices[24] - 1) < 1e-6 && vertices[26] === 0);
  assert.ok(Math.abs(vertices[28] - 0.8) < 1e-6 && vertices[30] === 1);
  assert.deepEqual(parseRgbToken('255, 0, 51'), [1, 0, 0.2]);
  assert.deepEqual(parseRgbToken(''), [1, 1, 1]);
});

test('IPC contract names match the Rust agreement', () => {
  assert.match(ipc, /export const VISUALIZER_BANDS_EVENT = 'visualizer-bands';/);
  assert.match(ipc, /invokeCommand\('get_visualizer_settings', \{\}\)/);
  assert.match(ipc, /invokeCommand\('set_visualizer_settings', \{ settings \}\)/);
  assert.match(ipc, /invokeCommand\('set_visualizer_active', \{ active \}\)/);
});

test('the component: one canvas, no pointer events, loop only while active, colors read on theme change', () => {
  assert.equal((component.match(/<canvas\b/g) ?? []).length, 1);
  assert.match(component, /pointer-events: none;/);
  assert.match(component, /requestAnimationFrame\(frame\)/);
  assert.match(component, /cancelAnimationFrame\(frameId\)/);
  assert.match(component, /if \(active\) untrack\(startLoop\);\s*else untrack\(stopLoop\);/);
  assert.match(component, /setVisualizerActive\(next\)/);
  assert.match(component, /'--text-rgb'/);
  assert.match(component, /'--accent-rgb'/);
  assert.match(component, /attributeFilter: \['style', 'class'\]/);
  assert.match(component, /new ResizeObserver/);
  assert.match(component, /webglcontextlost/);
  assert.match(component, /webglcontextrestored/);
  // Colors and layout are not read inside the frame.
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop('));
  assert.ok(!/getComputedStyle|getBoundingClientRect/.test(frame));
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(component));
});

test('App places the effect in the now-playing overlay and the 特效 sub-tab holds its controls', () => {
  assert.match(app, /<div bind:this=\{nowPlayingOverlayBody\} class="now-playing-overlay-body"/);
  assert.match(app, /<NowPlayingVisualizer\s+body=\{nowPlayingOverlayBody\}\s+open=\{isNowPlayingOpen\}/);
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  assert.ok(start > 0 && end > start);
  const tab = app.slice(start, end);
  assert.match(tab, /<label class="settings-check">[\s\S]*checked=\{visualizerSettings\.enabled\}/);
  assert.match(tab, /<div class="layout-choice-row">/);
  assert.match(tab, /widthMode: 'auto'/);
  assert.match(tab, /widthMode: 'manual'/);
  assert.match(tab, /\{#if visualizerSettings\.widthMode === 'manual'\}\s*<label class="lyrics-preference-range">[\s\S]*?min=\{VISUALIZER_WIDTH_PERCENT_MIN\}\s+max=\{VISUALIZER_WIDTH_PERCENT_MAX\}/);
  for (const field of ['intensityPercent', 'opacityPercent', 'smoothingPercent']) {
    assert.match(tab, new RegExp(`<output>\\{visualizerSettings\\.${field}\\}%</output>`), field);
  }
  for (const label of ['流動光帶', '寬度', '自動', '手動', '強度', '透明度', '平滑']) assert.match(tab, new RegExp(`<strong>${label}</strong>`), label);
  // Only shared classes.
  for (const match of tab.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['settings-panel-header', 'settings-check', 'settings-check-copy', 'cover-corner-setting', 'cover-corner-setting-label',
        'layout-choice-row', 'lyrics-preference-range', 'source-muted-note', 'source-error-message'].includes(name), name);
    }
  }
  // Saved through the shared debounced writer.
  assert.match(app, /createNowPlayingAppearanceWriter<VisualizerSettings>\(\{\s*write: setVisualizerSettings,\s*normalize: normalizeVisualizerSettings,/);
  assert.match(app, /loadVisualizerSettings\(\),/);
  assert.ok(!/localStorage[^\n]*visualizer/i.test(app));
});
