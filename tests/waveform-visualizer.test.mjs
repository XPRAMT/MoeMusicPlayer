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
  WAVEFORM_BYTE_COUNT,
  WAVEFORM_FRAGMENT_SHADER,
  WAVEFORM_MAX_DPR,
  WAVEFORM_UNIFORMS,
  WAVEFORM_VERTEX_SHADER,
  createWaveformAnalysis,
  createWaveformLaneUniforms,
  createWaveformSmoother,
  stepWaveformAnalysis,
  stepWaveformSmoothing,
  waveformCanvasSize,
  waveformGain,
  waveformLanePlan,
  waveformLaneUniforms,
  waveformSampleValue,
} from '../src/lib/waveform-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const component = read('../src/lib/WaveformVisualizer.svelte');
const fixture = JSON.parse(readFileSync(new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url), 'utf8'));
const defaults = JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS.waveform));
const lane = (patch = {}) => ({ enabled: true, positionPercent: 50, fill: true, fillStyle: 'center', fillDirection: 'down', ...patch });

test('waveform defaults: the shared fixture, the first lane on near the bottom, the second off near the top', () => {
  assert.deepEqual(defaults, fixture.defaults.waveform);
  assert.deepEqual(defaults.lanes, [
    { enabled: true, positionPercent: 75, fill: true, fillStyle: 'center', fillDirection: 'down' },
    { enabled: false, positionPercent: 25, fill: true, fillStyle: 'center', fillDirection: 'up' },
  ]);
  assert.equal(defaults.heightPercent, 6);
  assert.deepEqual(fixture.styleKeys.waveform, ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'lanes']);
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS.waveform)), fixture.styleKeys.waveform);
  assert.deepEqual(fixture.laneKeys, Object.keys(defaults.lanes[0]));
  assert.deepEqual(fixture.fillStyles, ['center', 'edge']);
  assert.deepEqual(fixture.fillDirections, ['up', 'down']);
  assert.deepEqual(fixture.ranges.heightPercent, [1, 30]);
  assert.deepEqual(fixture.ranges.positionPercent, [0, 100]);
  // There is no symmetry setting.
  assert.ok(!/symmetr|sym\b/i.test(JSON.stringify(fixture.defaults.waveform)));
});

test('waveform settings normalize like the Rust lenient_visualizer: clamped, per-field and per-lane defaults, own object only', () => {
  assert.deepEqual(normalizeVisualizerSettings().waveform, defaults);
  assert.equal(normalizeVisualizerSettings({ style: 'waveform' }).style, 'waveform');
  // A flat old file never seeds it.
  assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ style: 'ring', opacityPercent: 40, speedPercent: 150 })).waveform, defaults);
  const read = normalizeVisualizerSettings(/** @type {any} */ ({
    waveform: {
      heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
      lanes: [
        { enabled: false, positionPercent: 10, fill: false, fillStyle: 'edge', fillDirection: 'up' },
        { enabled: true, positionPercent: 90, fill: true, fillStyle: 'edge', fillDirection: 'down' },
        { enabled: true, positionPercent: 1 },
      ],
    },
  })).waveform;
  assert.deepEqual(read, {
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    lanes: [
      { enabled: false, positionPercent: 10, fill: false, fillStyle: 'edge', fillDirection: 'up' },
      { enabled: true, positionPercent: 90, fill: true, fillStyle: 'edge', fillDirection: 'down' },
    ],
  });
  const clamped = normalizeVisualizerSettings(/** @type {any} */ ({
    waveform: { heightPercent: 500, speedPercent: 1, sensitivityPercent: 0, opacityPercent: 900, smoothingPercent: -4, lanes: [{ positionPercent: 400 }, { positionPercent: -7 }] },
  })).waveform;
  assert.deepEqual([clamped.heightPercent, clamped.speedPercent, clamped.sensitivityPercent, clamped.opacityPercent, clamped.smoothingPercent], [30, 10, 1, 100, 0]);
  assert.deepEqual([clamped.lanes[0].positionPercent, clamped.lanes[1].positionPercent], [100, 0]);
  assert.equal(normalizeVisualizerSettings(/** @type {any} */ ({ waveform: { heightPercent: 0 } })).waveform.heightPercent, 1);
  for (const lanes of ['x', {}, [], [1, null], [{ enabled: 'yes', positionPercent: 'top', fill: 1, fillStyle: 'x', fillDirection: 3 }]]) {
    assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ waveform: { heightPercent: 'tall', lanes } })).waveform, defaults, JSON.stringify(lanes));
  }
  // One bad lane leaves the other alone.
  const mixed = normalizeVisualizerSettings(/** @type {any} */ ({ waveform: { lanes: [7, { enabled: true, positionPercent: 33 }] } })).waveform.lanes;
  assert.deepEqual(mixed[0], defaults.lanes[0]);
  assert.deepEqual(mixed[1], { ...defaults.lanes[1], enabled: true, positionPercent: 33 });
});

test('the waveform style keeps its own values and the tab shows its sliders (height first) with a neutral view for the shared code', () => {
  const start = normalizeVisualizerSettings({ style: 'waveform', ring: { opacityPercent: 25 } });
  const changed = withVisualizerStyleValues(start, 'waveform', { heightPercent: 20, lanes: [lane({ enabled: false }), lane()] });
  assert.equal(changed.waveform.heightPercent, 20);
  assert.equal(changed.waveform.lanes[0].enabled, false);
  assert.deepEqual(changed.ring, start.ring);
  assert.deepEqual(changed.ribbons, start.ribbons);
  const sliderKeys = ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'cycleSeconds', 'blendSeconds'];
  assert.deepEqual(visualizerShownSliderKeys(start, sliderKeys), ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent']);
  assert.equal(visualizerStyleSettings(start).sensitivityPercent, 100);
  assert.equal(visualizerStyleSettings(normalizeVisualizerSettings({ style: 'waveform', waveform: { sensitivityPercent: 40 } })).sensitivityPercent, 40);
});

test('lane rows follow how many lanes are on: both = left and right, one (either) = mixed, none = nothing', () => {
  assert.deepEqual(waveformLanePlan([{ enabled: true }, { enabled: true }]), { count: 2, on: [1, 1], row: [1, 2] });
  assert.deepEqual(waveformLanePlan([{ enabled: true }, { enabled: false }]), { count: 1, on: [1, 0], row: [0, 0] });
  assert.deepEqual(waveformLanePlan([{ enabled: false }, { enabled: true }]), { count: 1, on: [0, 1], row: [0, 0] });
  assert.deepEqual(waveformLanePlan([{ enabled: false }, { enabled: false }]), { count: 0, on: [0, 0], row: [0, 0] });
  assert.deepEqual(waveformLanePlan(undefined), { count: 0, on: [0, 0], row: [0, 0] });
});

test('lane uniforms: rest line from the top, fill on/off, fill style and direction', () => {
  const out = createWaveformLaneUniforms();
  waveformLaneUniforms([
    lane({ positionPercent: 75, fill: true, fillStyle: 'center', fillDirection: 'down' }),
    lane({ positionPercent: 25, fill: false, fillStyle: 'edge', fillDirection: 'up' }),
  ], out);
  assert.deepEqual([...out.on], [1, 1]);
  assert.deepEqual([...out.row], [1, 2]);
  assert.deepEqual([...out.centre], [0.75, 0.25]);
  assert.deepEqual([...out.fill], [1, 0]);
  assert.deepEqual([...out.grad], [0, 1], 'edge = 1');
  assert.deepEqual([...out.dirUp], [0, 1], 'up = 1');
  waveformLaneUniforms([lane({ enabled: false }), lane({ positionPercent: 0, fillStyle: 'edge' })], out);
  assert.deepEqual([...out.on], [0, 1]);
  assert.deepEqual([...out.row], [0, 0], 'one lane on = the mixed row, whichever lane it is');
  assert.deepEqual([...out.centre], [0.5, 0]);
  assert.deepEqual([...out.grad], [0, 1]);
});

test('analysis: auto gain lifts quiet music up to 4x, the colour flow runs on silence and faster with loudness', () => {
  const silence = new Uint8Array(WAVEFORM_BYTE_COUNT).fill(128);
  const state = createWaveformAnalysis();
  for (let i = 0; i < 200; i += 1) stepWaveformAnalysis(state, silence, 1 / 60, 100);
  assert.equal(state.peakEnv, 0.15, 'the peak follower never goes below its floor');
  assert.equal(waveformGain(state.peakEnv, 100), 4, 'capped at 4x');
  assert.ok(Math.abs(state.flow - (200 / 60) * 0.15) < 1e-9, 'silence flows at the base rate');
  assert.equal(state.beatEnv, 0);
  assert.equal(waveformGain(0.9, 100), 1);
  assert.equal(waveformGain(0.9, 50), 0.5);
  const loud = new Uint8Array(WAVEFORM_BYTE_COUNT);
  for (let i = 0; i < WAVEFORM_BYTE_COUNT; i += 1) loud[i] = i % 2 === 0 ? 228 : 28;
  const quiet = createWaveformAnalysis();
  const strong = createWaveformAnalysis();
  stepWaveformAnalysis(quiet, silence, 0.1, 100);
  stepWaveformAnalysis(strong, loud, 0.1, 100);
  assert.ok(strong.flow > quiet.flow * 3);
  assert.ok(strong.beatEnv > 0, 'a sudden loud frame is a beat');
  assert.ok(strong.peakEnv > 0.7);
  const slow = createWaveformAnalysis();
  stepWaveformAnalysis(slow, loud, 0.1, 50);
  assert.ok(Math.abs(slow.flow * 2 - strong.flow) < 1e-9, 'the speed scales the flow');
});

test('smoothing: the shared follower on both signs of a sample; 0 follows the data exactly, higher values fall back slower', () => {
  const frame = (value) => new Uint8Array(WAVEFORM_BYTE_COUNT).fill(value);
  const out = new Uint8Array(WAVEFORM_BYTE_COUNT);
  const exact = createWaveformSmoother();
  stepWaveformSmoothing(exact, frame(228), 1 / 60, 0, out);
  assert.equal(out[0], 228);
  stepWaveformSmoothing(exact, frame(28), 1 / 60, 0, out);
  assert.equal(out[0], 28, 'smoothing 0 = the raw sample, both signs');
  stepWaveformSmoothing(exact, frame(128), 1 / 60, 0, out);
  assert.equal(out[100], 128);
  // A peak falls back softly with smoothing, faster with less of it.
  const fall = (smoothing) => {
    const smoother = createWaveformSmoother();
    for (let i = 0; i < 30; i += 1) stepWaveformSmoothing(smoother, frame(228), 1 / 60, smoothing, out);
    stepWaveformSmoothing(smoother, frame(128), 1 / 60, smoothing, out);
    return out[0] - 128;
  };
  assert.ok(fall(60) > fall(20), 'more smoothing holds the peak longer');
  assert.ok(fall(100) > fall(60));
  // Across a zero crossing the curve stays continuous: the old lobe fades as the new one rises, no jump to the other sign.
  const smoother = createWaveformSmoother();
  for (let i = 0; i < 30; i += 1) stepWaveformSmoothing(smoother, frame(228), 1 / 60, 60, out);
  const before = out[0];
  stepWaveformSmoothing(smoother, frame(28), 1 / 60, 60, out);
  assert.ok(out[0] < before && out[0] > 28, 'between the old and the new value');
  assert.ok(Math.abs(waveformSampleValue(228) - 100 / 127.5) < 1e-9);
  assert.equal(waveformSampleValue(0), -1);
  assert.ok(Math.abs(waveformSampleValue(255) - 127 / 127.5) < 1e-9);
});

test('canvas size: device pixels with the pixel ratio capped', () => {
  assert.deepEqual(waveformCanvasSize(1000, 600, 1.5), { width: 1500, height: 900, dpr: 1.5 });
  assert.deepEqual(waveformCanvasSize(1000, 600, 4), { width: 1000 * WAVEFORM_MAX_DPR, height: 600 * WAVEFORM_MAX_DPR, dpr: WAVEFORM_MAX_DPR });
  assert.deepEqual(waveformCanvasSize(0, 0, 0), { width: 1, height: 1, dpr: 1 });
});

test('shaders: GLSL ES 3.00, the approved look, no symmetry, every uniform declared', () => {
  assert.match(WAVEFORM_VERTEX_SHADER, /^#version 300 es\n/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /^#version 300 es\nprecision highp float;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /out vec4 outColor;/);
  for (const name of WAVEFORM_UNIFORMS) assert.match(WAVEFORM_FRAGMENT_SHADER, new RegExp(`\\b${name}\\b`), name);
  assert.ok(!/uSym|uSoft|abs\(/.test(WAVEFORM_FRAGMENT_SHADER), 'no symmetric drawing, the feather is fixed');
  // 16 segments of 6 device pixels, a core line and a glow.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /for \(int i = -8; i < 8; i\+\+\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float s = 6\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(2\.2 \* uDpr, 0\.4 \* uDpr, best\) \* \(1\.0 - filled\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /exp\(-best \/ \(14\.0 \* uDpr\)\) \* 0\.35 \* \(1\.0 - 0\.7 \* filled\)/);
  // The two fill shadings and the 26-pixel feather.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(0\.0, 26\.0 \* uDpr, depth\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /feather \* \(0\.22 \+ 0\.5 \* exp\(-depth \/ \(uRes\.y \* 0\.22\)\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /feather \* \(0\.04 \+ 0\.62 \* exp\(-dEdge \/ \(uRes\.y \* 0\.2\)\)\)/);
  // The lanes add up (clamped) and share one flowing colour; premultiplied alpha output.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /clamp\(lane\(0, x, yTop\) \+ lane\(1, x, yTop\), 0\.0, 1\.0\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /sin\(x \/ uRes\.x \* 9\.4248 \+ uFlow\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /outColor = vec4\(col \* a, a\);/);
  // The texture is 1024 x 3 with 128 as zero.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /\(row \+ 0\.5\) \/ 3\.0/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /- 0\.50196\) \* 2\.0 \* uGain/);
});

test('the component: its own WebGL 2 canvas, no WebGL 1, loop only while active, shared stacking, released on destroy', () => {
  assert.equal((component.match(/<canvas\b/g) ?? []).length, 1);
  assert.match(component, /getContext\('webgl2'/);
  assert.ok(!/getContext\('(experimental-)?webgl'/.test(component), 'no WebGL 1');
  assert.ok(!/Butterchurn|milkdrop|presetMode|fixedPreset|cycleSeconds/i.test(component), 'nothing of MilkDrop');
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(component), 'no browser storage');
  assert.match(component, /requestAnimationFrame\(frame\)/);
  assert.match(component, /cancelAnimationFrame\(frameId\)/);
  assert.match(component, /if \(active\) untrack\(startLoop\);\s*else untrack\(stopLoop\);/);
  assert.match(component, /enabled: settings\.enabled && hasLane/, 'no lane on = no loop');
  assert.match(component, /setVisualizerActive\(next\)/);
  assert.match(component, /getVisualizerWaveform\(\)/);
  assert.match(component, /if \(waveformPending\) return;/, 'a waveform request is never queued');
  assert.match(component, /'--text-rgb'/);
  assert.match(component, /'--accent-rgb'/);
  assert.match(component, /new MutationObserver\(readColors\)/);
  assert.match(component, /window\.addEventListener\('resize', markSize\)/);
  // Fixed arrays, no allocation in the frame.
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop'));
  assert.ok(!/new (Float32Array|Uint8Array|Array)|\[\.\.\.|\.map\(|\.filter\(/.test(frame), 'nothing is allocated per frame');
  assert.match(frame, /if \(uniformsDirty\)/);
  assert.match(frame, /if \(colorsDirty\)/);
  assert.match(frame, /if \(sizeDirty \|\| window\.devicePixelRatio !== canvasDpr\)/);
  // Destroy: stop, release the GL resources and the context, report inactive.
  const destroy = component.slice(component.indexOf('onDestroy('));
  for (const call of ['stopLoop()', 'deleteTexture', 'deleteProgram', 'WEBGL_lose_context', "setVisualizerActive(false)", "removeEventListener('resize', markSize)", 'themeObserver?.disconnect()']) {
    assert.ok(destroy.includes(call), call);
  }
  // Stacking is the shared rule.
  const style = component.slice(component.indexOf('<style>'));
  const rule = style.match(/\.now-playing-visualizer \{([^}]*)\}/)?.[1] ?? '';
  assert.match(rule, /position: fixed;/);
  assert.match(rule, /z-index: -1;/);
  assert.match(rule, /inset: 0;/);
  assert.match(rule, /pointer-events: none;/);
  assert.match(component, /class="now-playing-visualizer" aria-hidden="true" hidden=\{!active\}/);
});

test('App mounts exactly one effect component, the waveform one as the first child of the overlay', () => {
  assert.match(app, /import WaveformVisualizer from '\.\/lib\/WaveformVisualizer\.svelte';/);
  assert.match(app, /class="now-playing-overlay"[^>]*?inert=\{!isNowPlayingOpen\}\s*>\s*\{#if visualizerSettings\.style === 'milkdrop'\}\s*<MilkdropVisualizer[\s\S]*?\/>\s*\{:else if visualizerSettings\.style === 'waveform'\}\s*<WaveformVisualizer open=\{isNowPlayingOpen\} settings=\{visualizerSettings\} \/>\s*\{:else\}\s*<NowPlayingVisualizer\s+cover=\{coverStageElement\}/);
  assert.equal((app.match(/<WaveformVisualizer\b/g) ?? []).length, 1);
});

test('the 特效 tab: the waveform style shows the note, two lane groups, and the fill options only while 填滿 is on', () => {
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  const tab = app.slice(start, end);
  const block = tab.slice(tab.indexOf("{#if visualizerSettings.style === 'waveform'}"), tab.indexOf("{#if visualizerSettings.style === 'milkdrop'}\n                    {#if milkdropUnavailable}"));
  assert.ok(block.length > 500);
  assert.match(block, /^\{#if visualizerSettings\.style === 'waveform'\}\s*<p class="source-muted-note">兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。<\/p>/);
  assert.match(block, /\{#each visualizerSettings\.waveform\.lanes as lane, index \(index\)\}/);
  assert.match(block, /<p class="source-muted-note">0% 在視窗最上方，100% 在最下方<\/p>/);
  for (const label of ['啟用', '垂直位置', '填滿', '填色方式', '填滿方向']) assert.ok(block.includes(`<strong>${label}</strong>`) || block.includes(`aria-label="${label}"`), label);
  assert.match(block, /min=\{VISUALIZER_POSITION_PERCENT_MIN\}\s+max=\{VISUALIZER_POSITION_PERCENT_MAX\}/);
  // The two fill choice rows sit inside the 填滿 condition.
  const fillBlock = block.slice(block.indexOf('{#if lane.fill}'));
  assert.ok(fillBlock.includes('WAVE_FILL_STYLE_CHOICES') && fillBlock.includes('WAVE_FILL_DIRECTION_CHOICES'));
  assert.ok(block.slice(0, block.indexOf('{#if lane.fill}')).indexOf('WAVE_FILL') < 0, 'the fill choices are not shown while 填滿 is off');
  assert.match(block, /updateWaveLane\(laneIndex, \{ fillStyle \}, true\)/);
  assert.match(block, /updateWaveLane\(laneIndex, \{ fillDirection \}, true\)/);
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
  assert.match(choices, /\['center', '中心填色',/);
  assert.match(choices, /\['edge', '邊緣到中間',/);
  assert.match(choices, /\['up', '向上',/);
  assert.match(choices, /\['down', '向下',/);
  assert.match(choices, /\['波形 1', '波形 2'\]/);
});

test('every new string is in the English, Japanese and Simplified catalogs', () => {
  const strings = [
    '水平波形', '波形高度', '波形 1', '波形 2', '垂直位置', '填滿', '填色方式', '填滿方向', '中心填色', '邊緣到中間', '向上', '向下',
    '0% 在視窗最上方，100% 在最下方', '兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。',
  ];
  for (const language of ['en', 'ja', 'zh-CN']) {
    const catalog = JSON.parse(readFileSync(new URL(`../src/lib/i18n/${language}.json`, import.meta.url), 'utf8'));
    for (const text of strings) assert.ok(typeof catalog[text] === 'string' && catalog[text].length > 0, `${language}: ${text}`);
  }
});
