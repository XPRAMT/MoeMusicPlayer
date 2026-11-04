import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_STYLE_KEYS,
  normalizeVisualizerSettings,
  visualizerShownSliderKeys,
  visualizerStyleSettings,
  withVisualizerStyleValues,
} from '../src/lib/now-playing-visualizer.js';
import {
  WAVEFORM_FRAGMENT_SHADER,
  WAVEFORM_MAX_DPR,
  WAVEFORM_PEAK_DOWN,
  WAVEFORM_PEAK_UP,
  WAVEFORM_ROW_LEFT,
  WAVEFORM_ROW_MIXED,
  WAVEFORM_ROW_RIGHT,
  WAVEFORM_TEXTURE_BYTES,
  WAVEFORM_UNIFORMS,
  WAVEFORM_VERTEX_SHADER,
  createWaveformUniforms,
  waveformCanvasSize,
  waveformTextureBytes,
  waveformUniforms,
} from '../src/lib/waveform-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const component = read('../src/lib/WaveformVisualizer.svelte');
const milkdrop = read('../src/lib/MilkdropVisualizer.svelte');
const fixture = JSON.parse(readFileSync(new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url), 'utf8'));
const defaults = JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS.waveform));
/** The waveform settings with a patch applied (normalized like a stored value). */
const wave = (patch = {}) => normalizeVisualizerSettings({ waveform: patch }).waveform;
const uniformsOf = (patch = {}) => waveformUniforms(wave(patch), createWaveformUniforms());

test('waveform defaults: the shared fixture, one filled lane near the bottom, the second rest line near the top', () => {
  assert.deepEqual(defaults, fixture.defaults.waveform);
  assert.deepEqual(defaults, {
    heightPercent: 18, speedPercent: 100, sensitivityPercent: 100, opacityPercent: 85, smoothingPercent: 60,
    laneCount: 1, fill: true, fillStyle: 'center', fillDirection: 'down',
    lanes: [{ positionPercent: 75 }, { positionPercent: 25 }],
  });
  assert.deepEqual(fixture.styleKeys.waveform, ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'laneCount', 'fill', 'fillStyle', 'fillDirection', 'lanes']);
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS.waveform)), fixture.styleKeys.waveform);
  assert.deepEqual(fixture.laneKeys, ['positionPercent']);
  assert.deepEqual(fixture.laneKeys, Object.keys(defaults.lanes[0]));
  assert.deepEqual(fixture.fillStyles, ['center', 'edge']);
  assert.deepEqual(fixture.fillDirections, ['up', 'down']);
  assert.deepEqual(fixture.ranges.heightPercent, [1, 30]);
  assert.deepEqual(fixture.ranges.positionPercent, [0, 100]);
  assert.deepEqual(fixture.ranges.laneCount, [1, 2]);
});

test('waveform settings normalize like the Rust lenient_visualizer: clamped, whole lane count, per-lane defaults, old lane keys ignored', () => {
  assert.deepEqual(normalizeVisualizerSettings().waveform, defaults);
  assert.equal(normalizeVisualizerSettings({ style: 'waveform' }).style, 'waveform');
  // A flat old file never seeds it.
  assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ style: 'ring', opacityPercent: 40, speedPercent: 150 })).waveform, defaults);
  const stored = wave({
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up',
    lanes: [{ positionPercent: 10 }, { positionPercent: 90 }, { positionPercent: 1 }],
  });
  assert.deepEqual(stored, {
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up',
    lanes: [{ positionPercent: 10 }, { positionPercent: 90 }],
  });
  const clamped = wave({
    heightPercent: 500, speedPercent: 1, sensitivityPercent: 0, opacityPercent: 900, smoothingPercent: -4, laneCount: 9,
    lanes: [{ positionPercent: 400 }, { positionPercent: -7 }],
  });
  assert.deepEqual([clamped.heightPercent, clamped.speedPercent, clamped.sensitivityPercent, clamped.opacityPercent, clamped.smoothingPercent], [30, 10, 1, 100, 0]);
  assert.deepEqual([clamped.lanes[0].positionPercent, clamped.lanes[1].positionPercent], [100, 0]);
  assert.equal(clamped.laneCount, 2);
  assert.equal(wave({ heightPercent: 0, laneCount: 0 }).heightPercent, 1);
  assert.equal(wave({ laneCount: 0 }).laneCount, 1);
  assert.equal(wave({ laneCount: -3 }).laneCount, 1);
  assert.equal(wave({ laneCount: 2 }).laneCount, 2);
  // A lane count that is not a whole number takes the default.
  for (const laneCount of [1.5, '2', null, true, [2], {}, Number.NaN]) assert.equal(wave({ laneCount }).laneCount, 1, JSON.stringify(laneCount));
  // The per-lane keys of the first version are dropped; a missing lane takes its default.
  const legacy = wave({
    lanes: [
      { enabled: false, positionPercent: 10, fill: false, fillStyle: 'edge', fillDirection: 'up' },
      { enabled: true, fill: false, fillStyle: 'edge' },
    ],
  });
  assert.deepEqual(legacy, { ...defaults, lanes: [{ positionPercent: 10 }, { positionPercent: 25 }] });
  assert.deepEqual(Object.keys(legacy.lanes[0]), ['positionPercent']);
  for (const lanes of ['x', {}, [], [1, null], [{ positionPercent: 'top' }, 'x']]) {
    const bad = wave({ heightPercent: 'tall', fill: 1, fillStyle: 'x', fillDirection: 3, lanes });
    assert.deepEqual(bad, defaults, JSON.stringify(lanes));
  }
  // One bad lane leaves the other alone.
  assert.deepEqual(wave({ lanes: [7, { positionPercent: 33 }] }).lanes, [defaults.lanes[0], { positionPercent: 33 }]);
});

test('the waveform style keeps its own values and the tab shows its sliders (height first) with a neutral view for the shared code', () => {
  const start = normalizeVisualizerSettings({ style: 'waveform', ring: { opacityPercent: 25 } });
  const changed = withVisualizerStyleValues(start, 'waveform', { heightPercent: 20, laneCount: 2, fill: false });
  assert.equal(changed.waveform.heightPercent, 20);
  assert.equal(changed.waveform.laneCount, 2);
  assert.equal(changed.waveform.fill, false);
  assert.deepEqual(changed.ring, start.ring);
  assert.deepEqual(changed.ribbons, start.ribbons);
  const sliderKeys = ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'cycleSeconds', 'blendSeconds'];
  assert.deepEqual(visualizerShownSliderKeys(start, sliderKeys), ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent']);
  assert.equal(visualizerStyleSettings(start).sensitivityPercent, 100);
  assert.equal(visualizerStyleSettings(normalizeVisualizerSettings({ style: 'waveform', waveform: { sensitivityPercent: 40 } })).sensitivityPercent, 40);
});

test('uniforms: one lane draws the mix at lane 1, two lanes draw the left channel at lane 1 and the right channel at lane 2', () => {
  const one = uniformsOf({ laneCount: 1, lanes: [{ positionPercent: 60 }, { positionPercent: 10 }] });
  assert.equal(one.two, 0);
  assert.equal(one.row[0], WAVEFORM_ROW_MIXED);
  assert.ok(Math.abs(one.pos[0] - 0.6) < 1e-6, 'the position of lane 1 only');
  const two = uniformsOf({ laneCount: 2, lanes: [{ positionPercent: 20 }, { positionPercent: 80 }] });
  assert.equal(two.two, 1);
  assert.deepEqual([...two.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
  assert.deepEqual([...two.pos].map((value) => Math.round(value * 100)), [20, 80]);
  assert.ok(Math.abs(one.amp - 0.18) < 1e-6, 'the height setting is a share of the window height');
  assert.ok(Math.abs(one.opacity - 0.85) < 1e-6);
  assert.equal(uniformsOf({ heightPercent: 30, opacityPercent: 40 }).amp, 0.3);
});

test('uniforms: the upper line is the smaller position, whichever channel it draws; a tie keeps lane 1 on top', () => {
  const swapped = uniformsOf({ laneCount: 2, lanes: [{ positionPercent: 80 }, { positionPercent: 20 }] });
  assert.deepEqual([...swapped.row], [WAVEFORM_ROW_RIGHT, WAVEFORM_ROW_LEFT], 'the right channel is the upper line');
  assert.deepEqual([...swapped.pos].map((value) => Math.round(value * 100)), [20, 80]);
  const tie = uniformsOf({ laneCount: 2, lanes: [{ positionPercent: 50 }, { positionPercent: 50 }] });
  assert.deepEqual([...tie.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
});

test('uniforms: the peak direction follows the fill style, the fill direction and the lane count', () => {
  const signs = (patch) => [...uniformsOf(patch).sign];
  // Thin lines always peak up (one or two).
  assert.deepEqual(signs({ fill: false, laneCount: 1, fillDirection: 'up' }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP]);
  assert.deepEqual(signs({ fill: false, laneCount: 2, fillStyle: 'edge' }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP]);
  assert.deepEqual(signs({ fill: false, laneCount: 2, fillStyle: 'center' }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP]);
  // One filled line: fill down = peaks up; fill up = hanging down.
  assert.equal(signs({ laneCount: 1, fillDirection: 'down' })[0], WAVEFORM_PEAK_UP);
  assert.equal(signs({ laneCount: 1, fillDirection: 'up' })[0], WAVEFORM_PEAK_DOWN);
  assert.equal(signs({ laneCount: 1, fillDirection: 'up', fillStyle: 'edge' })[0], WAVEFORM_PEAK_DOWN);
  // Two filled lines: edge = peaks towards the centre (upper down, lower up); center = away from it (upper up, lower down).
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'edge' }), [WAVEFORM_PEAK_DOWN, WAVEFORM_PEAK_UP]);
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'center' }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_DOWN]);
  // The fill direction means nothing with two lines.
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'edge', fillDirection: 'up' }), signs({ laneCount: 2, fillStyle: 'edge', fillDirection: 'down' }));
  assert.equal(uniformsOf({ laneCount: 2, fillDirection: 'up' }).dirUp, 0);
});

test('uniforms: the flags the shader branches on', () => {
  const flags = (patch) => { const u = uniformsOf(patch); return [u.two, u.fill, u.grad, u.dirUp]; };
  assert.deepEqual(flags({}), [0, 1, 0, 0], 'the defaults: one filled lane, centre shading, fill down');
  assert.deepEqual(flags({ fillStyle: 'edge', fillDirection: 'up' }), [0, 1, 1, 1]);
  assert.deepEqual(flags({ fill: false, fillDirection: 'up' }), [0, 0, 0, 0], 'thin lines have no fill direction');
  assert.deepEqual(flags({ laneCount: 2, fillStyle: 'edge' }), [1, 1, 1, 0]);
  assert.deepEqual(flags({ laneCount: 2, fill: false }), [1, 0, 0, 0]);
});

test('texture bytes: row 0 the mix of both channels, row 1 the left, row 2 the right', () => {
  assert.equal(WAVEFORM_TEXTURE_BYTES, 144);
  const shown = new Float32Array(96);
  for (let i = 0; i < 48; i += 1) { shown[i] = 1; shown[48 + i] = 0.5; }
  shown[0] = 2; // clamped
  shown[48] = -1;
  const out = new Uint8Array(144);
  assert.equal(waveformTextureBytes(shown, out), out);
  assert.equal(out[0], Math.round(((1 + 0) / 2) * 255), 'the mix row averages the clamped-nowhere raw levels');
  assert.equal(out[1], Math.round(0.75 * 255));
  assert.equal(out[48], 255, 'the left row');
  assert.equal(out[49], 255);
  assert.equal(out[96], 0, 'the right row, clamped at 0');
  assert.equal(out[97], Math.round(0.5 * 255));
  assert.equal(out[143], Math.round(0.5 * 255));
});

test('canvas size: device pixels with the pixel ratio capped at 2', () => {
  assert.equal(WAVEFORM_MAX_DPR, 2);
  assert.deepEqual(waveformCanvasSize(1000, 600, 1.5), { width: 1500, height: 900, dpr: 1.5 });
  assert.deepEqual(waveformCanvasSize(1000, 600, 4), { width: 2000, height: 1200, dpr: 2 });
  assert.deepEqual(waveformCanvasSize(0, 0, 0), { width: 1, height: 1, dpr: 1 });
});

test('shaders: GLSL ES 3.00, one program for one and two lines, the approved look, every uniform declared', () => {
  assert.match(WAVEFORM_VERTEX_SHADER, /^#version 300 es\n/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /^#version 300 es\nprecision highp float;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /out vec4 outColor;/);
  for (const name of WAVEFORM_UNIFORMS) assert.match(WAVEFORM_FRAGMENT_SHADER, new RegExp(`\\b${name}\\b`), name);
  // 48 bands in a 48 x 3 texture, fetched exactly and interpolated with a Catmull-Rom cubic across the window.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /texelFetch\(uBands, ivec2\(clamp\(i, 0, 47\), row\), 0\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /clamp\(x \/ uRes\.x, 0\.0, 1\.0\) \* 47\.0/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /\(2\.0 \* p0 - 5\.0 \* p1 \+ 4\.0 \* p2 - p3\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /return max\(h, 0\.0\);/);
  // The curve: rest line plus a signed level, the height setting being a share of the window height.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uPos\[k\] \* uRes\.y \+ uSign\[k\] \* level\(x, int\(uRow\[k\] \+ 0\.5\)\) \* uAmp \* uRes\.y/);
  // Thin lines: 12 segments of 8 device pixels, a core and a glow.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float s = 8\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float px = x - 6\.0 \* s;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /for \(int i = 0; i < 12; i\+\+\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(2\.2 \* uDpr, 0\.4 \* uDpr, best\) \+ exp\(-best \/ \(14\.0 \* uDpr\)\) \* 0\.35/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /strength = lineStrength\(0, x, y\);\s*if \(uTwo > 0\.5\) strength \+= lineStrength\(1, x, y\);/);
  // The edge shading, the 26-pixel feather and the centre shadings.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float feather = 26\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /0\.04 \+ 0\.62 \* exp\(-d \/ \(uRes\.y \* 0\.2\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(0\.0, feather, y0 - y\) \* edgeWeight\(y\) \+ smoothstep\(0\.0, feather, y - y1\) \* edgeWeight\(uRes\.y - y\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(0\.0, feather, min\(y - y0, y1 - y\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /inside \* \(0\.18 \+ 0\.5 \* \(1\.0 - clamp\(abs\(y - 0\.5 \* \(y0 \+ y1\)\) \/ halfBand, 0\.0, 1\.0\)\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /f \* \(0\.22 \+ 0\.5 \* exp\(-depth \/ \(uRes\.y \* 0\.22\)\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uDirUp > 0\.5 \? yc - y : y - yc/);
  // One flowing colour, premultiplied alpha, no colour-contrast handling.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /sin\(x \/ uRes\.x \* 9\.4248 \+ uFlow\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /mix\(uA, uB, t\) \* \(1\.0 \+ uBeat \* 0\.6\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /outColor = vec4\(col \* a, a\);/);
});

test('the component: bands from the shared event and functions, never visualizer_waveform, own WebGL 2 canvas, released on destroy', () => {
  assert.equal((component.match(/<canvas\b/g) ?? []).length, 1);
  assert.match(component, /getContext\('webgl2'/);
  assert.ok(!/getContext\('(experimental-)?webgl'/.test(component), 'no WebGL 1');
  assert.ok(!/Butterchurn|milkdrop|presetMode|fixedPreset|cycleSeconds/i.test(component), 'nothing of MilkDrop');
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(component), 'no browser storage');
  // The data path of every band style; the MilkDrop-only waveform command is not used.
  assert.ok(!/visualizer_waveform|getVisualizerWaveform/.test(component), 'no visualizer_waveform');
  assert.match(component, /listen<VisualizerBandsEvent>\(VISUALIZER_BANDS_EVENT,/);
  assert.match(component, /visualizerTargetsFromBands\(payload\?\.bands, values\.sensitivityPercent, rawTarget\)/);
  assert.match(component, /if \(now - lastBandsAt > VISUALIZER_STALE_MS\) rawTarget\.fill\(0\);/);
  for (const shared of ['visualizerMixTargets(rawTarget, target, true)', 'stepVisualizerBands(shown, target, dt, values.smoothingPercent)', 'stepVisualizerEnergy(energy, mean, dt)', 'stepVisualizerBass(bass, visualizerLowMean(shown, true), dt)', 'visualizerFlowStep(dt, visualizerSpeedFactor(values), energy, bass)']) {
    assert.ok(component.includes(shared), shared);
  }
  assert.ok(!/\b(rms|meanRms|beatEnv|peakEnv|autoGain)\b/i.test(component), 'no sampled-waveform analysis');
  assert.match(component, /isVisualizerActive\(\{\s*enabled: settings\.enabled,\s*overlayOpen: open,\s*documentVisible,\s*drawable,\s*\}\)/);
  assert.match(component, /requestAnimationFrame\(frame\)/);
  assert.match(component, /cancelAnimationFrame\(frameId\)/);
  assert.match(component, /if \(active\) untrack\(startLoop\);\s*else untrack\(stopLoop\);/);
  assert.match(component, /setVisualizerActive\(next\)/);
  assert.match(component, /texImage2D\(context\.TEXTURE_2D, 0, context\.R8, bandWidth, WAVEFORM_ROW_COUNT,/);
  assert.match(component, /new Uint8Array\(WAVEFORM_TEXTURE_BYTES\)/);
  assert.match(component, /'--text-rgb'/);
  assert.match(component, /'--accent-rgb'/);
  assert.match(component, /new MutationObserver\(readColors\)/);
  assert.match(component, /window\.addEventListener\('resize', markSize\)/);
  // Fixed arrays, no allocation in the frame.
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop'));
  assert.ok(!/new (Float32Array|Uint8Array|Array|Object)|\[\.\.\.|\.map\(|\.filter\(|\{ \.\.\./.test(frame), 'nothing is allocated per frame');
  assert.match(frame, /if \(uniformsDirty\)/);
  assert.match(frame, /if \(colorsDirty\)/);
  assert.match(frame, /if \(sizeDirty \|\| window\.devicePixelRatio !== canvasDpr\)/);
  // Destroy: stop, unsubscribe, release the GL resources and the context, report inactive.
  const destroy = component.slice(component.indexOf('onDestroy('));
  for (const call of ['stopLoop()', 'unlistenBands?.()', 'deleteTexture', 'deleteProgram', 'WEBGL_lose_context', 'setVisualizerActive(false)', "removeEventListener('resize', markSize)", 'themeObserver?.disconnect()']) {
    assert.ok(destroy.includes(call), call);
  }
});

test('the canvas rule: fixed over the window under every overlay child, the same as the MilkDrop canvas', () => {
  const rule = (source) => source.slice(source.indexOf('<style>')).match(/\.now-playing-visualizer \{([^}]*)\}/)?.[1] ?? '';
  const mine = rule(component);
  for (const declaration of ['position: fixed;', 'z-index: -1;', 'inset: 0;', 'pointer-events: none;']) {
    assert.ok(mine.includes(declaration), declaration);
    assert.ok(rule(milkdrop).includes(declaration), `MilkDrop: ${declaration}`);
  }
  assert.match(component, /class="now-playing-visualizer" aria-hidden="true" hidden=\{!active\}/);
});

test('App mounts exactly one effect component, the waveform one as the first child of the overlay', () => {
  assert.match(app, /import WaveformVisualizer from '\.\/lib\/WaveformVisualizer\.svelte';/);
  assert.match(app, /class="now-playing-overlay"[^>]*?inert=\{!isNowPlayingOpen\}\s*>\s*\{#if visualizerSettings\.style === 'milkdrop'\}\s*<MilkdropVisualizer[\s\S]*?\/>\s*\{:else if visualizerSettings\.style === 'waveform'\}\s*<WaveformVisualizer open=\{isNowPlayingOpen\} settings=\{visualizerSettings\} \/>\s*\{:else\}\s*<NowPlayingVisualizer\s+cover=\{coverStageElement\}/);
  assert.equal((app.match(/<WaveformVisualizer\b/g) ?? []).length, 1);
  assert.equal((app.match(/<MilkdropVisualizer\b/g) ?? []).length, 1);
});

test('the 特效 tab: the waveform style shows 條數, 填滿, the fill choices only while it applies, and the position sliders by lane count', () => {
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  const tab = app.slice(start, end);
  const block = tab.slice(tab.indexOf("{#if visualizerSettings.style === 'waveform'}"), tab.indexOf("{#if visualizerSettings.style === 'milkdrop'}\n                    {#if milkdropUnavailable}"));
  assert.ok(block.length > 500);
  // The old per-lane controls and the two-lane note are gone.
  assert.ok(!/lane\.(enabled|fill)|啟用|兩條都開時|填滿方向/.test(block));
  // 條數: two shared choice buttons, saved at once.
  assert.match(block, /<strong>條數<\/strong>/);
  assert.match(block, /\{#each WAVE_LANE_COUNT_CHOICES as \[laneCount, label, hint\] \(laneCount\)\}/);
  assert.match(block, /updateVisualizerStyleValues\(\{ laneCount \}, true\)/);
  // 填滿 switch; its hint.
  assert.match(block, /checked=\{wave\.fill\}/);
  assert.match(block, /updateVisualizerStyleValues\(\{ fill: event\.currentTarget\.checked \}, true\)/);
  assert.match(block, /<small>關閉時只畫細線<\/small>/);
  // 填色方式 only while 填滿 is on; 填色方向 only for one filled lane.
  const fillBlock = block.slice(block.indexOf('{#if wave.fill}'), block.indexOf('{#snippet wavePosition'));
  assert.ok(fillBlock.includes('WAVE_FILL_STYLE_CHOICES[wave.laneCount]'));
  assert.ok(fillBlock.includes('{#if wave.laneCount === 1}') && fillBlock.includes('WAVE_FILL_DIRECTION_CHOICES'));
  assert.ok(fillBlock.indexOf('{#if wave.laneCount === 1}') > fillBlock.indexOf('WAVE_FILL_STYLE_CHOICES'));
  assert.ok(block.slice(0, block.indexOf('{#if wave.fill}')).indexOf('WAVE_FILL') < 0, 'the fill choices are not shown while 填滿 is off');
  assert.match(block, /updateVisualizerStyleValues\(\{ fillStyle \}, true\)/);
  assert.match(block, /updateVisualizerStyleValues\(\{ fillDirection \}, true\)/);
  // Position sliders: one titled 垂直位置 with one lane, two titled groups with two.
  assert.match(block, /\{#if wave\.laneCount === 2\}\s*\{#each WAVE_LANE_LABELS as laneLabel, index \(index\)\}[\s\S]*?\{@render wavePosition\(index as 0 \| 1\)\}[\s\S]*?\{:else\}\s*\{@render wavePosition\(0\)\}/);
  assert.match(block, /<p class="source-muted-note">0% 在視窗最上方，100% 在最下方<\/p>/);
  assert.match(block, /min=\{VISUALIZER_POSITION_PERCENT_MIN\}\s+max=\{VISUALIZER_POSITION_PERCENT_MAX\}/);
  assert.match(app, /function updateWaveLane\(index: 0 \| 1, patch: Partial<VisualizerWaveLaneSettings>, immediate = false\): void \{/);
  // Only shared classes and no literal pixel sizes.
  for (const match of block.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['cover-corner-setting', 'cover-corner-setting-label', 'settings-check', 'settings-check-copy', 'lyrics-preference-range', 'layout-choice-row', 'source-muted-note'].includes(name), name);
    }
  }
  assert.ok(!/\d\s*px|style=/.test(block), 'no literal px and no inline style');
  const choices = app.slice(app.indexOf('const VISUALIZER_STYLE_CHOICES'), app.indexOf('const VISUALIZER_SLIDERS'));
  assert.match(choices, /\['waveform', '水平波形',/);
  assert.match(choices, /\[1, '1 條', '畫左右混合的一條波形'\]/);
  assert.match(choices, /\[2, '2 條', '第 1 條畫左聲道、第 2 條畫右聲道'\]/);
  // The fill hints depend on the lane count.
  assert.match(choices, /1: \[\s*\['edge', '邊緣到中心', '靠視窗邊緣最濃，往波形線漸淡'\],\s*\['center', '中心', '靠波形線最濃，往視窗邊緣漸淡'\],\s*\],/);
  assert.match(choices, /2: \[\s*\['edge', '邊緣到中心', '從視窗上下邊緣填到兩條線，中間留空'\],\s*\['center', '中心', '兩條線之間填色'\],\s*\],/);
  assert.match(choices, /\['up', '向上', '波形線以上，填到視窗最上緣'\]/);
  assert.match(choices, /\['down', '向下', '波形線以下，填到視窗最下緣'\]/);
  assert.match(choices, /\['波形 1（左聲道）', '波形 2（右聲道）'\]/);
});

test('every new string is in the English, Japanese and Simplified catalogs and no removed string is left in them', () => {
  const strings = [
    '水平波形', '波形高度', '條數', '1 條', '2 條', '畫左右混合的一條波形', '第 1 條畫左聲道、第 2 條畫右聲道', '填滿', '關閉時只畫細線',
    '填色方式', '邊緣到中心', '中心', '靠視窗邊緣最濃，往波形線漸淡', '靠波形線最濃，往視窗邊緣漸淡', '從視窗上下邊緣填到兩條線，中間留空',
    '兩條線之間填色', '填色方向', '向上', '向下', '垂直位置', '波形 1（左聲道）', '波形 2（右聲道）', '0% 在視窗最上方，100% 在最下方',
    '頻帶滿刻度時，波形離基準線的高度，占視窗高度的百分比',
  ];
  const removed = ['兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。', '關閉時只畫一條細線', '填滿方向', '中心填色', '邊緣到中間', '波形 1', '波形 2', '波形上下擺動的幅度，占視窗高度的百分比'];
  for (const language of ['en', 'ja', 'zh-CN']) {
    const catalog = JSON.parse(readFileSync(new URL(`../src/lib/i18n/${language}.json`, import.meta.url), 'utf8'));
    for (const text of strings) assert.ok(typeof catalog[text] === 'string' && catalog[text].length > 0, `${language}: ${text}`);
    for (const text of removed) assert.ok(!(text in catalog), `${language}: ${text} should be gone`);
  }
});
