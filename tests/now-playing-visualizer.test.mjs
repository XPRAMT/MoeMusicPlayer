import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_BAND_COUNT,
  VISUALIZER_DEFAULT_EFFECT,
  VISUALIZER_EFFECTS,
  VISUALIZER_RIBBONS_FRAGMENT_SHADER,
  VISUALIZER_SHADER_PRELUDE,
  VISUALIZER_UNIFORMS,
  isVisualizerActive,
  normalizeVisualizerSettings,
  parseRgbToken,
  stepVisualizerBands,
  stepVisualizerEnergy,
  visualizerEffect,
  visualizerQuadVertices,
  visualizerTargetsFromBands,
  visualizerTimeConstants,
} from '../src/lib/now-playing-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const css = read('../src/app.css');
const ipc = read('../src/lib/ipc.ts');
const component = read('../src/lib/NowPlayingVisualizer.svelte');
const settingsRs = read('../src-tauri/src/settings.rs');
const fixtureUrl = new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url);

test('front-end defaults equal the shared fixture and the Rust Default', () => {
  assert.deepEqual({ ...DEFAULT_VISUALIZER_SETTINGS }, {
    enabled: true, intensityPercent: 100, opacityPercent: 85, smoothingPercent: 60,
  });
  if (existsSync(fixtureUrl)) {
    const fixture = JSON.parse(readFileSync(fixtureUrl, 'utf8'));
    assert.deepEqual({ ...DEFAULT_VISUALIZER_SETTINGS }, fixture.defaults);
    assert.deepEqual(fixture.ranges, {
      intensityPercent: [1, 100], opacityPercent: [1, 100], smoothingPercent: [0, 100],
    });
  }
  const block = settingsRs.match(/impl Default for VisualizerSettings \{[\s\S]*?\n\}/)?.[0];
  assert.ok(block, 'Rust has impl Default for VisualizerSettings');
  assert.match(block, /enabled: true,/);
  assert.match(block, /intensity_percent: 100,/);
  assert.match(block, /opacity_percent: 85,/);
  assert.match(block, /smoothing_percent: 60,/);
  assert.ok(!/width_mode|width_percent|VisualizerWidthMode/.test(settingsRs), 'the side-zone width settings are gone');
});

test('settings normalize: defaults for missing or malformed values, clamped and rounded ranges, old fields dropped', () => {
  assert.deepEqual(normalizeVisualizerSettings(), { ...DEFAULT_VISUALIZER_SETTINGS });
  assert.deepEqual(normalizeVisualizerSettings(null), { ...DEFAULT_VISUALIZER_SETTINGS });
  assert.deepEqual(normalizeVisualizerSettings({
    enabled: false, intensityPercent: 0, opacityPercent: 140, smoothingPercent: -5,
  }), { enabled: false, intensityPercent: 1, opacityPercent: 100, smoothingPercent: 0 });
  assert.deepEqual(normalizeVisualizerSettings({
    enabled: 'yes', intensityPercent: Number.NaN, opacityPercent: '42.6', smoothingPercent: null,
  }), { enabled: true, intensityPercent: 100, opacityPercent: 43, smoothingPercent: 60 });
  // A value saved before the side zones were removed.
  assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ enabled: false, widthMode: 'manual', widthPercent: 30 })),
    { ...DEFAULT_VISUALIZER_SETTINGS, enabled: false });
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

test('activation needs every condition (no width condition)', () => {
  const on = { enabled: true, overlayOpen: true, playing: true, documentVisible: true, drawable: true };
  assert.equal(isVisualizerActive(on), true);
  for (const key of ['enabled', 'overlayOpen', 'playing', 'documentVisible', 'drawable']) {
    assert.equal(isVisualizerActive({ ...on, [key]: false }), false, key);
  }
});

test('one full-window quad and theme colors', () => {
  const vertices = visualizerQuadVertices();
  assert.equal(vertices.length, 24);
  assert.deepEqual([...vertices.slice(0, 4)], [-1, -1, 0, 0]);
  assert.deepEqual([...vertices.slice(20, 24)], [1, 1, 1, 1]);
  assert.deepEqual(parseRgbToken('255, 0, 51'), [1, 0, 0.2]);
  assert.deepEqual(parseRgbToken(''), [1, 1, 1]);
});

test('styles share one prelude (uniforms and the 5-tap band blur); ribbons are the approved background preview', () => {
  assert.deepEqual(Object.keys(VISUALIZER_EFFECTS), ['ribbons']);
  assert.equal(VISUALIZER_DEFAULT_EFFECT, 'ribbons');
  assert.equal(visualizerEffect('unknown'), VISUALIZER_EFFECTS.ribbons);
  assert.match(VISUALIZER_SHADER_PRELUDE,
    /float band\(float x\)\{ return \(tap\(x - 0\.04\) \+ tap\(x - 0\.02\) \* 2\. \+ tap\(x\) \* 3\. \+ tap\(x \+ 0\.02\) \* 2\. \+ tap\(x \+ 0\.04\)\) \/ 9\.; \}/);
  for (const name of VISUALIZER_UNIFORMS) assert.match(VISUALIZER_SHADER_PRELUDE, new RegExp(`uniform \\w+ ${name};`), name);
  for (const effect of Object.values(VISUALIZER_EFFECTS)) {
    assert.ok(effect.fragmentShader.startsWith(VISUALIZER_SHADER_PRELUDE));
    assert.equal(effect.fragmentShader.split('float band(').length, 2, 'band() only in the prelude');
  }
  const shader = VISUALIZER_RIBBONS_FRAGMENT_SHADER;
  assert.match(shader, /float a = band\(x\);/);
  assert.match(shader, /float base = 0\.12 \+ fi \* 0\.19;/);
  assert.match(shader, /sin\(x \* \(4\. \+ fi \* 1\.3\) \+ t \* \(0\.5 \+ fi \* 0\.19\) \+ fi \* 1\.9\) \* \(0\.03 \+ 0\.20 \* a\)/);
  assert.match(shader, /sin\(x \* \(9\. \+ fi \* 2\.1\) - t \* \(0\.9 \+ fi \* 0\.13\)\) \* 0\.10 \* a/);
  assert.match(shader, /float d = abs\(y - c\) \/ px\.y;/);
  assert.match(shader, /float w = 1\.5 \+ 7\. \* a;/);
  assert.match(shader, /\(w \/ \(d \+ w\)\) \* 0\.10 \* \(0\.3 \+ a\)/);
  assert.match(shader, /smoothstep\(0\., \.06, x\) \* smoothstep\(1\., \.94, x\) \* smoothstep\(0\., \.1, y\) \* smoothstep\(1\., \.9, y\)/);
  assert.match(shader, /mix\(cText, cAccent, clamp\(x \* 0\.9 \+ a \* 0\.4, 0\., 1\.\)\)/);
});

test('IPC contract names match the Rust agreement', () => {
  assert.match(ipc, /export const VISUALIZER_BANDS_EVENT = 'visualizer-bands';/);
  assert.match(ipc, /invokeCommand\('get_visualizer_settings', \{\}\)/);
  assert.match(ipc, /invokeCommand\('set_visualizer_settings', \{ settings \}\)/);
  assert.match(ipc, /invokeCommand\('set_visualizer_active', \{ active \}\)/);
  assert.ok(!/widthMode|widthPercent/.test(ipc));
});

test('stacking: the canvas is fixed over the whole window, behind every now-playing control', () => {
  const style = component.slice(component.indexOf('<style>'));
  const rule = style.match(/\.now-playing-visualizer \{([^}]*)\}/)?.[1] ?? '';
  assert.match(rule, /position: fixed;/);
  assert.match(rule, /z-index: -1;/);
  assert.match(rule, /inset: 0;/);
  assert.match(rule, /pointer-events: none;/);
  // The canvas is mounted inside the overlay section, so the negative z-index puts it under the overlay's children.
  const section = app.slice(app.indexOf('class="now-playing-overlay"'), app.indexOf('{#if trackDetailsTrackId}'));
  assert.match(section, /<NowPlayingVisualizer\s+open=\{isNowPlayingOpen\}/);
  // The overlay is the stacking context above the cover backdrop and below the dock and the title bar.
  const zIndex = (selector) => Number(css.match(new RegExp(`\\n${selector.replace(/[.-]/g, (c) => `\\${c}`)} \\{[^}]*?z-index: (\\d+);`))?.[1]);
  const overlay = zIndex('.now-playing-overlay');
  assert.ok(overlay > 0);
  assert.ok(zIndex('.now-playing-backdrop') < overlay, 'cover backdrop under the overlay');
  assert.ok(overlay < zIndex('.app-shell.has-now-playing-backdrop .player-dock'), 'dock above the overlay');
  assert.ok(overlay < zIndex('.window-titlebar'), 'title bar above the overlay');
  // The overlay must stay a positioned stacking context and must not become the fixed canvas's containing block.
  const overlayRule = css.match(/\n\.now-playing-overlay \{([^}]*)\}/)?.[1] ?? '';
  assert.match(overlayRule, /position: relative;/);
  assert.ok(!/transform|filter|contain|will-change|perspective/.test(overlayRule));
  // Children of the overlay that must stay above the canvas never use a negative z-index themselves.
  assert.ok(!/z-index: -/.test(css), 'no other negative z-index in app.css');
});

test('the component: one canvas, no pointer events, loop only while active, colors read on theme change', () => {
  assert.equal((component.match(/<canvas\b/g) ?? []).length, 1);
  assert.match(component, /requestAnimationFrame\(frame\)/);
  assert.match(component, /cancelAnimationFrame\(frameId\)/);
  assert.match(component, /if \(active\) untrack\(startLoop\);\s*else untrack\(stopLoop\);/);
  assert.match(component, /setVisualizerActive\(next\)/);
  assert.match(component, /'--text-rgb'/);
  assert.match(component, /'--accent-rgb'/);
  assert.match(component, /attributeFilter: \['style', 'class'\]/);
  assert.match(component, /addEventListener\('resize', measure\)/);
  assert.match(component, /webglcontextlost/);
  assert.match(component, /webglcontextrestored/);
  // One program per style, built from VISUALIZER_EFFECTS on first use; the band data and the loop are shared.
  assert.match(component, /programs\.get\(id\)/);
  assert.match(component, /visualizerEffect\(id\)\.fragmentShader/);
  // Colors and layout are not read inside the frame.
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop('));
  assert.ok(!/getComputedStyle|getBoundingClientRect|innerWidth|innerHeight/.test(frame));
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(component));
});

test('App places the effect in the now-playing overlay and the 特效 sub-tab holds its controls', () => {
  assert.match(app, /<NowPlayingVisualizer\s+open=\{isNowPlayingOpen\}/);
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  assert.ok(start > 0 && end > start);
  const tab = app.slice(start, end);
  assert.match(tab, /<label class="settings-check">[\s\S]*checked=\{visualizerSettings\.enabled\}/);
  assert.ok(!/widthMode|widthPercent|layout-choice-row/.test(tab), 'no width controls');
  for (const field of ['intensityPercent', 'opacityPercent', 'smoothingPercent']) {
    assert.match(tab, new RegExp(`<output>\\{visualizerSettings\\.${field}\\}%</output>`), field);
  }
  for (const label of ['流動光帶', '強度', '透明度', '平滑']) assert.match(tab, new RegExp(`<strong>${label}</strong>`), label);
  // Only shared classes.
  for (const match of tab.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['settings-panel-header', 'settings-check', 'settings-check-copy',
        'lyrics-preference-range', 'source-muted-note', 'source-error-message'].includes(name), name);
    }
  }
  // Saved through the shared debounced writer.
  assert.match(app, /createNowPlayingAppearanceWriter<VisualizerSettings>\(\{\s*write: setVisualizerSettings,\s*normalize: normalizeVisualizerSettings,/);
  assert.match(app, /loadVisualizerSettings\(\),/);
  assert.ok(!/localStorage[^\n]*visualizer/i.test(app));
});
