import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_GAP_PERCENT_MAX,
  VISUALIZER_GAP_PERCENT_MIN,
  VISUALIZER_GLOW_PERCENT_MAX,
  VISUALIZER_GLOW_PERCENT_MIN,
  VISUALIZER_STYLE_KEYS,
  VISUALIZER_WAVE_INWARD_GAP_PERCENT,
  VISUALIZER_WAVE_INWARD_POSITION_PERCENT,
  VISUALIZER_WAVE_SHAPES,
  normalizeVisualizerSettings,
  visualizerShownSliderKeys,
  visualizerStyleSettings,
  visualizerWaveGapPercent,
  visualizerWaveLayoutIsFixed,
  visualizerWavePositionFromBottom,
  visualizerWavePositionPercent,
  visualizerWavePositionKey,
  withVisualizerStyleValues,
} from '../src/lib/now-playing-visualizer.js';
import {
  WAVEFORM_EXP_STRIP_MARGIN,
  WAVEFORM_FRAGMENT_SHADER,
  WAVEFORM_GLOW_FACTORS,
  WAVEFORM_GLOW_FIELD_EXP,
  WAVEFORM_GLOW_FIELD_SIGNED,
  WAVEFORM_GLOW_KINK,
  WAVEFORM_GLOW_SHADERS,
  WAVEFORM_GLOW_UNIFORMS,
  WAVEFORM_MAX_DPR,
  WAVEFORM_PAIR_HEIGHT_SHARE,
  WAVEFORM_PEAK_DOWN,
  WAVEFORM_PEAK_UP,
  WAVEFORM_ROW_LEFT,
  WAVEFORM_ROW_MIXED,
  WAVEFORM_ROW_RIGHT,
  WAVEFORM_SHAPE_CURVE,
  WAVEFORM_SHAPE_STEPS,
  WAVEFORM_TEXTURE_BYTES,
  WAVEFORM_UNIFORMS,
  WAVEFORM_VERTEX_SHADER,
  createWaveformUniforms,
  replaceOnce,
  shippedShaderFunction,
  waveformCanvasSize,
  waveformGlowFieldSize,
  waveformStripColumns,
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

test('waveform defaults: the shared fixture, one filled lane on its base edge (0 %), two lanes centred 50 % apart (rest lines 25 and 75)', () => {
  assert.deepEqual(defaults, fixture.defaults.waveform);
  assert.deepEqual(defaults, {
    heightPercent: 18, speedPercent: 100, opacityPercent: 85, smoothingPercent: 60,
    laneCount: 1, fill: true, singleDirection: 'up', pairDirection: 'outward', positionPercent: 0, pairPositionPercent: 50, gapPercent: 50,
    frequencyScale: false, orientation: 'horizontal', flip: false,
    shape: 'curve', glowPercent: 50,
  });
  assert.deepEqual(fixture.styleKeys.waveform, ['heightPercent', 'speedPercent', 'opacityPercent', 'smoothingPercent', 'laneCount', 'fill', 'singleDirection', 'pairDirection', 'positionPercent', 'pairPositionPercent', 'gapPercent', 'frequencyScale', 'orientation', 'flip', 'shape', 'glowPercent']);
  assert.deepEqual(fixture.orientations, ['horizontal', 'vertical']);
  assert.deepEqual(fixture.shapes, ['curve', 'steps']);
  assert.deepEqual([...VISUALIZER_WAVE_SHAPES], fixture.shapes);
  // The colour is always the gradient: there is no colour choice.
  assert.equal(fixture.colorModes, undefined);
  assert.ok(!('colorMode' in defaults) && !VISUALIZER_STYLE_KEYS.waveform.includes('colorMode'));
  // The thin line's thickness is fixed: there is no line-width setting.
  assert.equal(fixture.ranges.lineWidthPercent, undefined);
  assert.ok(!('lineWidthPercent' in defaults) && !VISUALIZER_STYLE_KEYS.waveform.includes('lineWidthPercent'));
  assert.deepEqual(fixture.ranges.glowPercent, [0, 100]);
  assert.deepEqual([VISUALIZER_GLOW_PERCENT_MIN, VISUALIZER_GLOW_PERCENT_MAX], fixture.ranges.glowPercent);
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS.waveform)), fixture.styleKeys.waveform);
  assert.equal(fixture.laneKeys, undefined, 'no per-lane settings any more');
  assert.equal(fixture.fillStyles, undefined, 'a fill is always dense at its far boundary');
  assert.ok(!('fillStyle' in defaults) && !VISUALIZER_STYLE_KEYS.waveform.includes('fillStyle'));
  assert.equal(fixture.fillDirections, undefined, 'the fill side follows the peak direction');
  assert.ok(!('fillDirection' in defaults) && !VISUALIZER_STYLE_KEYS.waveform.includes('fillDirection'));
  assert.deepEqual(fixture.singleDirections, ['up', 'down']);
  assert.deepEqual(fixture.pairDirections, ['outward', 'inward']);
  assert.deepEqual(fixture.ranges.heightPercent, [1, 100]);
  assert.deepEqual(fixture.ranges.positionPercent, [0, 100]);
  assert.deepEqual(fixture.ranges.pairPositionPercent, [0, 100]);
  assert.deepEqual(fixture.ranges.gapPercent, [0, 100]);
  assert.deepEqual([VISUALIZER_GAP_PERCENT_MIN, VISUALIZER_GAP_PERCENT_MAX], [0, 100]);
  assert.deepEqual(fixture.ranges.laneCount, [1, 2]);
  const two = uniformsOf({ laneCount: 2 });
  assert.deepEqual([...two.pos].map((value) => Math.round(value * 100)), [25, 75], 'the old default picture');
});

test('waveform settings normalize like the Rust lenient_visualizer: clamped, whole lane count, old per-lane keys ignored', () => {
  assert.deepEqual(normalizeVisualizerSettings().waveform, defaults);
  assert.equal(normalizeVisualizerSettings({ style: 'waveform' }).style, 'waveform');
  // A flat old file never seeds it.
  assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ style: 'ring', opacityPercent: 40, speedPercent: 150 })).waveform, defaults);
  const stored = wave({
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up', singleDirection: 'down', pairDirection: 'inward',
    positionPercent: 40, pairPositionPercent: 65, gapPercent: 30, frequencyScale: true, orientation: 'vertical', flip: true,
    shape: 'steps', glowPercent: 70, colorMode: 'accent',
  });
  assert.ok(!('fillDirection' in stored), 'a stored fillDirection (the removed fill side) is ignored and not written back');
  assert.ok(!('fillStyle' in stored), 'a stored fillStyle (the removed shading choice) is ignored and not written back');
  // Either removed shading reads as the one fill look: a stored fill stays filled.
  for (const fillStyle of ['center', 'edge']) assert.deepEqual(wave({ fill: true, fillStyle }), defaults, fillStyle);
  assert.ok(!('colorMode' in stored), 'a stored colorMode (the removed colour choice) is ignored');
  assert.ok(!('sensitivityPercent' in stored), 'a stored sensitivityPercent (the removed sound sensitivity) is ignored');
  assert.deepEqual(stored, {
    heightPercent: 12, speedPercent: 50, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, singleDirection: 'down', pairDirection: 'inward', positionPercent: 40, pairPositionPercent: 65, gapPercent: 30,
    frequencyScale: true, orientation: 'vertical', flip: true,
    shape: 'steps', glowPercent: 70,
  });
  // The two directions are their names; anything else is the default (like Rust).
  for (const singleDirection of ['left', 'Up', 'outward', 1, null, {}]) assert.equal(wave({ singleDirection }).singleDirection, 'up', JSON.stringify(singleDirection));
  for (const pairDirection of ['in', 'Inward', 'down', true, null, {}]) assert.equal(wave({ pairDirection }).pairDirection, 'outward', JSON.stringify(pairDirection));
  // Both are kept whatever the line count.
  assert.deepEqual([wave({ laneCount: 1, singleDirection: 'down', pairDirection: 'inward' })].map((w) => [w.singleDirection, w.pairDirection])[0], ['down', 'inward']);
  // The shape is one of its names; anything else, the removed bars included, is the default (like Rust).
  for (const shape of VISUALIZER_WAVE_SHAPES) assert.equal(wave({ shape }).shape, shape);
  for (const shape of ['bars', 'dots', 'Bars', 'Steps', 1, null, {}, ['steps']]) assert.equal(wave({ shape }).shape, 'curve', JSON.stringify(shape));
  // An older file with the bars shape and a line width: the shape is the curve, the width is dropped, the rest is kept.
  const oldLook = wave({ laneCount: 2, fill: false, shape: 'bars', lineWidthPercent: 250, glowPercent: 70 });
  assert.deepEqual(oldLook, { ...defaults, laneCount: 2, fill: false, glowPercent: 70 });
  assert.ok(!('lineWidthPercent' in oldLook), 'a stored lineWidthPercent is ignored and not written back');
  // The glow (0..100, owner's decision) is rounded and clamped; a value that is no number is the default 50. A stored
  // value above the range (the former 0..200) reads as 100; one within it is kept as it is (no rescaling).
  const glow = (glowPercent) => wave({ glowPercent }).glowPercent;
  assert.deepEqual([-5, 0, 100.4, 900, 12.6, null, Number.NaN, {}].map(glow), [0, 0, 100, 100, 13, 50, 50, 50]);
  assert.deepEqual([150, 200, 70, 100].map(glow), [100, 100, 70, 100]);
  // The frequency scale is a boolean; anything else is the default (like Rust).
  for (const frequencyScale of ['yes', 1, null, {}]) assert.equal(wave({ frequencyScale }).frequencyScale, false, JSON.stringify(frequencyScale));
  // The orientation is one of its two names and the flip a boolean; anything else is the default (like Rust).
  for (const orientation of ['diagonal', 'Vertical', 1, null, {}]) assert.equal(wave({ orientation }).orientation, 'horizontal', JSON.stringify(orientation));
  for (const flip of ['yes', 1, null, {}]) assert.equal(wave({ flip }).flip, false, JSON.stringify(flip));
  const clamped = wave({
    heightPercent: 500, speedPercent: 1, sensitivityPercent: 0, opacityPercent: 900, smoothingPercent: -4, laneCount: 9,
    positionPercent: 400, pairPositionPercent: -3, gapPercent: 101,
  });
  assert.deepEqual([clamped.heightPercent, clamped.speedPercent, clamped.opacityPercent, clamped.smoothingPercent], [100, 10, 100, 0]);
  assert.deepEqual([clamped.positionPercent, clamped.pairPositionPercent, clamped.gapPercent], [100, 0, 100]);
  assert.equal(wave({ pairPositionPercent: 101 }).pairPositionPercent, 100);
  assert.equal(clamped.laneCount, 2);
  assert.deepEqual([wave({ positionPercent: -5, gapPercent: -5 }).positionPercent, wave({ gapPercent: -5 }).gapPercent], [0, 0]);
  assert.equal(wave({ heightPercent: 0, laneCount: 0 }).heightPercent, 1);
  assert.equal(wave({ laneCount: 0 }).laneCount, 1);
  assert.equal(wave({ laneCount: -3 }).laneCount, 1);
  assert.equal(wave({ laneCount: 2 }).laneCount, 2);
  // A lane count that is not a whole number takes the default.
  for (const laneCount of [1.5, '2', null, true, [2], {}, Number.NaN]) assert.equal(wave({ laneCount }).laneCount, 1, JSON.stringify(laneCount));
  // The per-lane keys of the first version are dropped.
  const legacy = wave({
    lanes: [
      { enabled: false, positionPercent: 10, fill: false, fillStyle: 'edge', fillDirection: 'up' },
      { enabled: true, fill: false, fillStyle: 'edge' },
    ],
  });
  assert.deepEqual(legacy, { ...defaults, positionPercent: 10, gapPercent: 15 }, 'one lane: lane 1\'s line is the one-line centre; gap |10 - 25|');
  assert.ok(!('lanes' in legacy), 'the old lanes are not kept');
  // Old lanes that hold no usable line give the old defaults 75 and 25 (two lanes: centre 50, gap 50).
  for (const lanes of ['x', {}, [], [1, null], [{ positionPercent: 'top' }, 'x']]) {
    const bad = wave({ heightPercent: 'tall', laneCount: 2, fill: 1, fillStyle: 'x', fillDirection: 3, singleDirection: 'left', pairDirection: true, lanes });
    assert.deepEqual(bad, { ...defaults, laneCount: 2 }, JSON.stringify(lanes));
  }
});

test('a file with a rest line per lane is read as centre and gap so the picture does not jump (like Rust)', () => {
  // The old centre goes to the centre of the stored line count; the other centre is its default.
  const read = (laneCount, lanes) => {
    const w = wave({ laneCount, lanes });
    const [centre, other, otherDefault] = laneCount === 2
      ? [w.pairPositionPercent, w.positionPercent, defaults.positionPercent]
      : [w.positionPercent, w.pairPositionPercent, defaults.pairPositionPercent];
    assert.equal(other, otherDefault, 'the other centre is its default');
    return [centre, w.gapPercent];
  };
  const both = [{ positionPercent: 20 }, { positionPercent: 85 }];
  assert.deepEqual(read(1, both), [20, 65], 'one lane: the shown line stays where it was');
  assert.deepEqual(read(2, both), [53, 65], 'two lanes: the midpoint (52.5 rounds up) and the distance');
  assert.deepEqual(read(2, [{ positionPercent: 75 }, { positionPercent: 25 }]), [50, 50], 'the old default picture');
  assert.deepEqual(read(2, [{}, {}]), [50, 50]);
  assert.deepEqual(read(2, [7, { positionPercent: 33 }]), [54, 42], 'a malformed old lane is its old default');
  assert.deepEqual(read(2, [{ positionPercent: 400 }, { positionPercent: -7 }]), [50, 100], 'each old lane clamped first');
  // Present new keys win over the old lanes; a malformed one is the default.
  assert.deepEqual([wave({ laneCount: 2, positionPercent: 30, pairPositionPercent: 70, gapPercent: 0, lanes: [{ positionPercent: 0 }, { positionPercent: 100 }] })].map((w) => [w.positionPercent, w.pairPositionPercent, w.gapPercent])[0], [30, 70, 0]);
  assert.deepEqual([wave({ positionPercent: null, pairPositionPercent: 'low', gapPercent: null, lanes: [{ positionPercent: 0 }] })].map((w) => [w.positionPercent, w.pairPositionPercent, w.gapPercent])[0], [0, 50, 50]);
});

test('one line and two lines keep their own centre; a file saved before the split keeps positionPercent as the one-line centre (like Rust)', () => {
  // Before the split: the stored positionPercent stays the one-line centre as it is, whatever the line count; two lines
  // take the default 50.
  for (const laneCount of [1, 2]) {
    const w = wave({ laneCount, positionPercent: 30 });
    assert.deepEqual([w.positionPercent, w.pairPositionPercent], [30, 50], `${laneCount} line(s)`);
  }
  // Both stored: each mode draws with its own value (one line up: frame 100 - 30; two outward lines: frame 100 - 70).
  const stored = { positionPercent: 30, pairPositionPercent: 70 };
  assert.equal(visualizerWavePositionKey(wave({ ...stored, laneCount: 1 })), 'positionPercent');
  assert.equal(visualizerWavePositionKey(wave({ ...stored, laneCount: 2 })), 'pairPositionPercent');
  assert.equal(visualizerWavePositionPercent(wave({ ...stored, laneCount: 1 })), 70);
  assert.equal(visualizerWavePositionPercent(wave({ ...stored, laneCount: 1, singleDirection: 'down' })), 30);
  assert.equal(visualizerWavePositionPercent(wave({ ...stored, laneCount: 2 })), 30);
  assert.equal(visualizerWavePositionPercent(wave({ ...stored, laneCount: 2, pairDirection: 'inward' })), 50);
  // Writing one does not touch the other, and switching the line count keeps both.
  const start = normalizeVisualizerSettings({ style: 'waveform', waveform: stored });
  const pairMoved = withVisualizerStyleValues(withVisualizerStyleValues(start, 'waveform', { laneCount: 2 }), 'waveform', { pairPositionPercent: 80 });
  assert.deepEqual([pairMoved.waveform.positionPercent, pairMoved.waveform.pairPositionPercent], [30, 80]);
  const oneMoved = withVisualizerStyleValues(withVisualizerStyleValues(pairMoved, 'waveform', { laneCount: 1 }), 'waveform', { positionPercent: 10 });
  assert.deepEqual([oneMoved.waveform.positionPercent, oneMoved.waveform.pairPositionPercent], [10, 80]);
  // The defaults: one line up rests on the bottom edge (frame 100); two outward lines are centred (frame 50).
  assert.equal(visualizerWavePositionPercent(wave({})), 100);
  assert.deepEqual([...uniformsOf({}).pos].map((value) => Math.round(value * 100))[0], 100);
  assert.deepEqual([...uniformsOf({ laneCount: 2 }).pos].map((value) => Math.round(value * 100)), [25, 75]);
});

test('the waveform style keeps its own values and the tab shows its sliders (height first) with a neutral view for the shared code', () => {
  const start = normalizeVisualizerSettings({ style: 'waveform', ring: { opacityPercent: 25 } });
  const changed = withVisualizerStyleValues(start, 'waveform', { heightPercent: 20, laneCount: 2, fill: false });
  assert.equal(changed.waveform.heightPercent, 20);
  assert.equal(changed.waveform.laneCount, 2);
  assert.equal(changed.waveform.fill, false);
  assert.deepEqual(changed.ring, start.ring);
  assert.deepEqual(changed.ribbons, start.ribbons);
  const sliderKeys = ['heightPercent', 'speedPercent', 'opacityPercent', 'smoothingPercent', 'cycleSeconds', 'blendSeconds'];
  assert.deepEqual(visualizerShownSliderKeys(start, sliderKeys), ['heightPercent', 'speedPercent', 'opacityPercent', 'smoothingPercent']);
  // No sound sensitivity: a stored one is dropped and the drawing values carry none (the component passes 100 %).
  assert.ok(!('sensitivityPercent' in visualizerStyleSettings(normalizeVisualizerSettings({ style: 'waveform', waveform: { sensitivityPercent: 40 } }))));
});

test('uniforms: one lane draws the mix at the centre; two lanes draw the left channel above and the right channel below, gap apart', () => {
  // One line up and two outward lines count the stored position from the bottom: stored 40 rests at 0.6 from the top.
  const one = uniformsOf({ laneCount: 1, positionPercent: 40, gapPercent: 40 });
  assert.equal(one.two, 0);
  assert.equal(one.row[0], WAVEFORM_ROW_MIXED);
  assert.ok(Math.abs(one.pos[0] - 0.6) < 1e-6, 'the gap means nothing with one lane');
  assert.ok(Math.abs(one.opacity - 0.85) < 1e-6);
  const two = uniformsOf({ laneCount: 2, pairPositionPercent: 50, gapPercent: 40 });
  assert.equal(two.two, 1);
  assert.deepEqual([...two.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
  assert.deepEqual([...two.pos].map((value) => Math.round(value * 100)), [30, 70]);
  const touching = uniformsOf({ laneCount: 2, pairPositionPercent: 60, gapPercent: 0 });
  assert.deepEqual([...touching.pos].map((value) => Math.round(value * 100)), [40, 40], 'gap 0: both on the centre');
  assert.deepEqual([...touching.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
  // Past a window edge the line is drawn there (off screen), not moved.
  const past = uniformsOf({ laneCount: 2, pairPositionPercent: 10, gapPercent: 40 });
  assert.deepEqual([...past.pos].map((value) => Math.round(value * 100)), [70, 110]);
});

test('the gap: two inward lines always use 100 (rest lines at the centre ∓ 50 %), outward and one line the stored value', () => {
  assert.equal(VISUALIZER_WAVE_INWARD_GAP_PERCENT, 100);
  for (const gapPercent of [0, 30, 50, 100]) {
    const inward = wave({ laneCount: 2, pairDirection: 'inward', gapPercent });
    assert.equal(visualizerWaveLayoutIsFixed(inward), true);
    assert.equal(visualizerWaveGapPercent(inward), 100, `inward, stored ${gapPercent}`);
    assert.equal(inward.gapPercent, gapPercent, 'the stored gap is kept');
    const outward = wave({ laneCount: 2, pairDirection: 'outward', gapPercent });
    assert.equal(visualizerWaveLayoutIsFixed(outward), false);
    assert.equal(visualizerWaveGapPercent(outward), gapPercent, `outward, stored ${gapPercent}`);
    // One line: the pair direction means nothing, the gap is not fixed (and not used by the uniforms).
    assert.equal(visualizerWaveLayoutIsFixed(wave({ laneCount: 1, pairDirection: 'inward', gapPercent })), false);
  }
  // The uniforms use the same value: inward rests at the centre ∓ 0.5 whatever is stored; outward at ∓ gap / 2.
  const pos = (patch) => [...uniformsOf(patch).pos].map((value) => Math.round(value * 100));
  assert.deepEqual(pos({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: 50, gapPercent: 30 }), [0, 100]);
  assert.deepEqual(pos({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: 40, gapPercent: 0 }), [0, 100], 'the stored position is not used either');
  assert.deepEqual(pos({ laneCount: 2, pairDirection: 'outward', pairPositionPercent: 50, gapPercent: 30 }), [35, 65]);
  // Switching back to outward uses the stored gap again.
  const inward = withVisualizerStyleValues(normalizeVisualizerSettings({ style: 'waveform', waveform: { laneCount: 2, gapPercent: 30 } }), 'waveform', { pairDirection: 'inward' });
  const back = withVisualizerStyleValues(inward, 'waveform', { pairDirection: 'outward' });
  assert.equal(back.waveform.gapPercent, 30);
  assert.deepEqual([...waveformUniforms(back.waveform, createWaveformUniforms()).pos].map((value) => Math.round(value * 100)), [35, 65]);
  // The uniforms do not decide the gap themselves.
  const source = read('../src/lib/waveform-visualizer.js');
  assert.match(source, /const half = two \? visualizerWaveGapPercent\(values\) \/ 200 : 0;/);
  assert.ok(!/gapPercent\)/.test(source.replace(/\/\*\*[\s\S]*?\*\//g, '')), 'no other read of gapPercent in the drawing code');
});

test('the position: two inward lines always use 50 (rest lines on the window edges), outward and one line the stored value from their base', () => {
  assert.equal(VISUALIZER_WAVE_INWARD_POSITION_PERCENT, 50);
  const pos = (settings) => [...waveformUniforms(settings, createWaveformUniforms()).pos].map((value) => Math.round(value * 100));
  for (const positionPercent of [0, 30, 50, 85, 100]) {
    const inward = wave({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: positionPercent, gapPercent: 30 });
    assert.equal(visualizerWavePositionPercent(inward), 50, `inward, stored ${positionPercent}`);
    assert.equal(inward.pairPositionPercent, positionPercent, 'the stored position is kept');
    assert.deepEqual(pos(inward), [0, 100], `inward rests on the two edges, stored ${positionPercent}`);
    for (const orientation of ['horizontal', 'vertical']) {
      assert.deepEqual(pos(wave({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: positionPercent, gapPercent: 30, orientation })), [0, 100], orientation);
    }
    const outward = wave({ laneCount: 2, pairDirection: 'outward', pairPositionPercent: positionPercent, gapPercent: 30 });
    assert.equal(visualizerWavePositionPercent(outward), 100 - positionPercent, `outward, stored ${positionPercent}`);
    assert.deepEqual(pos(outward), [85 - positionPercent, 115 - positionPercent]);
    for (const singleDirection of ['up', 'down']) {
      // One line: the pair direction means nothing, the stored position is used (up: from the bottom).
      const one = wave({ laneCount: 1, pairDirection: 'inward', singleDirection, positionPercent });
      const frame = singleDirection === 'up' ? 100 - positionPercent : positionPercent;
      assert.equal(visualizerWaveLayoutIsFixed(one), false);
      assert.equal(visualizerWavePositionPercent(one), frame, `one line ${singleDirection}, stored ${positionPercent}`);
      assert.deepEqual(pos(one), [frame, frame]);
    }
  }
  // Switching back to outward (or to one line) uses the stored position again; the switch does not change it.
  const inward = withVisualizerStyleValues(normalizeVisualizerSettings({ style: 'waveform', waveform: { laneCount: 2, positionPercent: 30, pairPositionPercent: 30, gapPercent: 30 } }), 'waveform', { pairDirection: 'inward' });
  assert.equal(inward.waveform.pairPositionPercent, 30);
  assert.deepEqual(pos(inward.waveform), [0, 100]);
  const back = withVisualizerStyleValues(inward, 'waveform', { pairDirection: 'outward' });
  assert.equal(back.waveform.pairPositionPercent, 30);
  assert.deepEqual(pos(back.waveform), [55, 85]);
  const single = withVisualizerStyleValues(inward, 'waveform', { laneCount: 1 });
  assert.deepEqual(pos(single.waveform), [70, 70]);
  // The uniforms do not decide the position themselves, and nothing else in the drawing code reads it.
  const source = read('../src/lib/waveform-visualizer.js');
  assert.match(source, /const center = visualizerWavePositionPercent\(values\) \/ 100;/);
  assert.ok(!/positionPercent|PositionPercent/.test(source.replace(/\/\*\*[\s\S]*?\*\//g, '').replace(/visualizerWavePositionPercent/g, '')), 'no other read of a stored centre in the drawing code');
  assert.ok(!/positionPercent|pairPositionPercent/.test(read('../src/lib/WaveformVisualizer.svelte')), 'the component does not read the stored position');
});

test('the position counts from the waveform\'s base: 0 % is the side opposite the peaks, one rule for both orientations', () => {
  // Frame y (percent from the drawing frame's top; vertical: from the right edge) of the stored 0 % and 100 %.
  const frame = (patch) => [0, 100].map((value) => visualizerWavePositionPercent(wave({ ...patch, positionPercent: value, pairPositionPercent: value })));
  for (const orientation of ['horizontal', 'vertical']) {
    // Horizontal up / vertical 向右: 0 % at the bottom / left edge (frame 100); down / 向左: at the top / right (frame 0).
    assert.deepEqual(frame({ orientation, laneCount: 1, singleDirection: 'up' }), [100, 0], `${orientation} one line up`);
    assert.deepEqual(frame({ orientation, laneCount: 1, singleDirection: 'down' }), [0, 100], `${orientation} one line down`);
    // Two outward lines like one line up; two inward lines stay fixed at 50.
    assert.deepEqual(frame({ orientation, laneCount: 2, pairDirection: 'outward' }), [100, 0], `${orientation} two outward`);
    assert.deepEqual(frame({ orientation, laneCount: 2, pairDirection: 'inward' }), [50, 50], `${orientation} two inward`);
    assert.equal(visualizerWavePositionFromBottom(wave({ orientation, laneCount: 1, singleDirection: 'up' })), true);
    assert.equal(visualizerWavePositionFromBottom(wave({ orientation, laneCount: 1, singleDirection: 'down' })), false);
    assert.equal(visualizerWavePositionFromBottom(wave({ orientation, laneCount: 2, pairDirection: 'outward', singleDirection: 'down' })), true);
  }
  // The stored 50 is the same picture as before (frame 50) in every case; the stored number is not converted.
  for (const patch of [{}, { singleDirection: 'down' }, { laneCount: 2 }, { laneCount: 2, pairDirection: 'inward' }]) {
    assert.equal(visualizerWavePositionPercent(wave({ ...patch, positionPercent: 50, pairPositionPercent: 50 })), 50, JSON.stringify(patch));
  }
  assert.equal(wave({ positionPercent: 20 }).positionPercent, 20, 'the stored value is read as it is');
  // The drawing code turns nothing itself: the rule lives only in visualizerWavePositionPercent.
  const np = read('../src/lib/now-playing-visualizer.js');
  assert.match(np, /return visualizerWavePositionFromBottom\(wave\) \? 100 - stored : stored;/);
  const drawing = read('../src/lib/waveform-visualizer.js').replace(/\/\*\*[\s\S]*?\*\//g, '');
  assert.ok(!/visualizerWavePositionFromBottom|1 - center/.test(drawing), 'the uniforms do not flip the position again');
});

test('uniforms: the peaks point where 波形方向 says, in every style; the default is up / outward', () => {
  const signs = (patch) => [...uniformsOf(patch).sign];
  const outward = [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_DOWN];
  const inward = [WAVEFORM_PEAK_DOWN, WAVEFORM_PEAK_UP];
  for (const fillPatch of [{ fill: false }, { fill: true }]) {
    const label = JSON.stringify(fillPatch);
    // Two lines: outward = the upper line up, the lower line down; inward the other way.
    assert.deepEqual(signs({ ...fillPatch, laneCount: 2 }), outward, label);
    assert.deepEqual(signs({ ...fillPatch, laneCount: 2, pairDirection: 'outward', gapPercent: 0 }), outward, label);
    assert.deepEqual(signs({ ...fillPatch, laneCount: 2, pairDirection: 'inward' }), inward, label);
    // One line: up or down; the pair direction means nothing with one line and the single direction nothing with two.
    assert.deepEqual(signs({ ...fillPatch }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP], label);
    assert.deepEqual(signs({ ...fillPatch, singleDirection: 'down' }), [WAVEFORM_PEAK_DOWN, WAVEFORM_PEAK_DOWN], label);
    assert.deepEqual(signs({ ...fillPatch, singleDirection: 'down', pairDirection: 'inward' }), signs({ ...fillPatch, singleDirection: 'down' }), label);
    assert.deepEqual(signs({ ...fillPatch, laneCount: 2, singleDirection: 'down' }), outward, label);
  }
});

test('uniforms: the fill lies opposite the peaks; its far boundary is the window edge or the centre between outward lines', () => {
  const bounds = (patch) => [...uniformsOf(patch).bound].map((value) => Math.round(value * 100) / 100);
  // One line up: the fill reaches the bottom edge (1); down: the top edge (0).
  assert.deepEqual(bounds({ positionPercent: 30 })[0], 1);
  assert.deepEqual(bounds({ positionPercent: 30, singleDirection: 'down' })[0], 0);
  // Two lines outward: both fills end at the centre line (the band between the lines); inward: at their window edge.
  assert.deepEqual(bounds({ laneCount: 2, pairPositionPercent: 60, gapPercent: 30 }), [0.4, 0.4]);
  assert.deepEqual(bounds({ laneCount: 2, pairPositionPercent: 40, gapPercent: 30, pairDirection: 'inward' }), [0, 1]);
  // The boundary is on the side opposite the peaks: a peak up (sign -1) fills toward a larger y.
  // Centre 50: two inward lines (gap fixed at 100) rest on the window edges, not past them.
  for (const patch of [{}, { singleDirection: 'down' }, { laneCount: 2 }, { laneCount: 2, pairDirection: 'inward' }]) {
    const u = uniformsOf({ ...patch, positionPercent: 50, pairPositionPercent: 50, gapPercent: 30 });
    for (let slot = 0; slot < (u.two ? 2 : 1); slot += 1) {
      assert.ok(-u.sign[slot] * (u.bound[slot] - u.pos[slot]) >= 0, `${JSON.stringify(patch)} slot ${slot}`);
    }
  }
});

test('uniforms: one line\'s height is the setting times its space; two lines share one height, half the window times the setting, capped by the smaller space', () => {
  const amps = (patch) => [...uniformsOf(patch).amp].map((value) => Math.round(value * 1000) / 1000);
  // One line at 30 % from the top (up: stored 70, from the bottom; down: stored 30): up into 0.30, down into 0.70,
  // thin or filled alike.
  for (const fillPatch of [{ fill: false }, { fill: true }]) {
    assert.deepEqual(amps({ ...fillPatch, positionPercent: 70, heightPercent: 90 })[0], 0.27);
    assert.deepEqual(amps({ ...fillPatch, positionPercent: 30, heightPercent: 90, singleDirection: 'down' })[0], 0.63);
  }
  // Two lines (owner's decision): one height for both, the setting times half the window (target), but no more than
  // the smaller space of the two lines; the same in every style.
  assert.equal(WAVEFORM_PAIR_HEIGHT_SHARE, 0.5);
  // Outward at 30 % and 70 % (spaces 0.3 and 0.3): the target 0.25 fits.
  for (const patch of [{ fill: false }, { fill: true }]) {
    assert.deepEqual(amps({ ...patch, laneCount: 2, pairPositionPercent: 50, gapPercent: 40, heightPercent: 50 }), [0.25, 0.25], JSON.stringify(patch));
  }
  // The owner's examples, 60 % (target 0.30): centre 50, gap 50 rests at 25 / 75, each 0.25 from its edge, so 0.25;
  // a frame centre of 70 (stored 30) rests at 45 / 95, spaces 0.45 and 0.05, so both 0.05.
  assert.deepEqual(amps({ laneCount: 2, pairPositionPercent: 50, gapPercent: 50, heightPercent: 60 }), [0.25, 0.25]);
  assert.deepEqual(amps({ laneCount: 2, pairPositionPercent: 30, gapPercent: 50, heightPercent: 60 }), [0.05, 0.05]);
  // The smaller space wins on either side (frame centre 40: rests at 30 / 50, spaces 0.3 and 0.5).
  assert.deepEqual(amps({ fill: false, laneCount: 2, pairPositionPercent: 60, gapPercent: 20, heightPercent: 100 }), [0.3, 0.3]);
  assert.deepEqual(amps({ laneCount: 2, pairPositionPercent: 50, gapPercent: 0, heightPercent: 100 }), [0.5, 0.5]);
  // Symmetric: both slots always equal, and mirroring the centre gives the same height.
  for (const pairPositionPercent of [0, 10, 25, 40, 50, 63, 90, 100]) {
    for (const heightPercent of [1, 18, 60, 100]) {
      for (const pairDirection of ['outward', 'inward']) {
        const patch = { laneCount: 2, pairDirection, gapPercent: 30, heightPercent };
        const [upper, lower] = amps({ ...patch, pairPositionPercent });
        assert.equal(upper, lower, JSON.stringify({ ...patch, pairPositionPercent }));
        assert.equal(upper, amps({ ...patch, pairPositionPercent: 100 - pairPositionPercent })[0], 'mirrored centre');
      }
    }
  }
  // Two lines inward: each line's space is the distance to the centre line (gap / 2, the gap fixed at 100), so at
  // 100 % the two peaks just meet and never cross; the stored gap changes nothing.
  assert.deepEqual(amps({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: 40, gapPercent: 20, heightPercent: 100 }), [0.5, 0.5]);
  assert.deepEqual(amps({ laneCount: 2, pairDirection: 'inward', pairPositionPercent: 50, gapPercent: 60, heightPercent: 50 }), [0.25, 0.25]);
  assert.deepEqual(amps({ laneCount: 2, pairDirection: 'inward', gapPercent: 0, heightPercent: 100 }), [0.5, 0.5]);
  // A line at the edge it peaks towards (or past it) has no space and stays flat.
  assert.deepEqual(amps({ fill: false, positionPercent: 100, heightPercent: 100 })[0], 0);
  assert.deepEqual(amps({ fill: false, positionPercent: 0, heightPercent: 100 })[0], 1, 'up at 0 % rests on the bottom edge');
  assert.deepEqual(amps({ singleDirection: 'down', positionPercent: 100, heightPercent: 100 })[0], 0);
  assert.deepEqual(amps({ singleDirection: 'down', positionPercent: 0, heightPercent: 100 })[0], 1);
  // Two lines: when one has no space, both stay flat (one height for both).
  assert.deepEqual(amps({ laneCount: 2, pairPositionPercent: 10, gapPercent: 40, heightPercent: 100 }), [0, 0]);
  // The stored value and the slider keep the setting.
  const settings = normalizeVisualizerSettings({ style: 'waveform', waveform: { laneCount: 2, heightPercent: 40 } });
  waveformUniforms(settings.waveform, createWaveformUniforms());
  assert.equal(settings.waveform.heightPercent, 40);
});

test('uniforms: the flags the shader branches on', () => {
  const flags = (patch) => { const u = uniformsOf(patch); return [u.two, u.fill]; };
  assert.deepEqual(flags({}), [0, 1], 'the defaults: one filled lane');
  assert.deepEqual(flags({ singleDirection: 'down' }), [0, 1]);
  assert.deepEqual(flags({ fill: false }), [0, 0]);
  assert.deepEqual(flags({ laneCount: 2, pairDirection: 'inward' }), [1, 1]);
  assert.deepEqual(flags({ laneCount: 2, fill: false }), [1, 0]);
  assert.ok(!('dirUp' in createWaveformUniforms()), 'the removed fill side has no uniform');
  assert.ok(!('grad' in createWaveformUniforms()), 'the removed shading choice has no uniform');
  assert.ok(!('grad' in waveformUniforms(/** @type {any} */ ({ fill: true, fillStyle: 'center' }), createWaveformUniforms())));
});

test('uniforms: the shape and the glow; the defaults are the curve at half the original glow', () => {
  const look = (patch) => { const u = uniformsOf(patch); return [u.shape, u.glow]; };
  // The default glow 50 (owner's decision) is half the original glow.
  assert.deepEqual(look({}), [WAVEFORM_SHAPE_CURVE, 0.5]);
  // Two shapes, numbered without a gap; the shader tests uShape > 0.5, so only the curve is 0.
  assert.deepEqual([WAVEFORM_SHAPE_CURVE, WAVEFORM_SHAPE_STEPS], [0, 1]);
  assert.deepEqual(look({ shape: 'steps' }), [WAVEFORM_SHAPE_STEPS, 0.5]);
  // A value that skipped normalizing (the removed bars, anything unknown) draws the curve.
  for (const shape of ['bars', 'dots', undefined]) assert.equal(uniformsOf({ shape }).shape, WAVEFORM_SHAPE_CURVE, String(shape));
  // glow = glowPercent / 100 over the whole range (0 stays 0, 100 is the original glow, the default 50 half of it);
  // there is no thickness uniform.
  assert.deepEqual([0, 50, 70, 100].map((glowPercent) => uniformsOf({ glowPercent }).glow), [0, 0.5, 0.7, 1]);
  assert.ok(!('thick' in createWaveformUniforms()) && !('thick' in uniformsOf({ lineWidthPercent: 400 })));
  // A value without the new keys (not normalized) still draws the original picture.
  const bare = waveformUniforms(/** @type {any} */ ({ laneCount: 1, fill: false, positionPercent: 50, heightPercent: 18, opacityPercent: 85 }), createWaveformUniforms());
  assert.deepEqual([bare.shape, bare.glow], [0, 1]);
  // No colour choice: the uniforms carry none, whatever a value holds.
  assert.ok(!('colorMode' in createWaveformUniforms()));
  assert.ok(!('colorMode' in waveformUniforms(/** @type {any} */ ({ colorMode: 'accent' }), createWaveformUniforms())));
  // They never change the geometry.
  const geometry = (u) => JSON.stringify({ row: [...u.row], pos: [...u.pos], sign: [...u.sign], amp: [...u.amp], two: u.two, fill: u.fill, dirUp: u.dirUp, vertical: u.vertical, flip: u.flip, opacity: u.opacity });
  assert.equal(geometry(uniformsOf({ shape: 'steps', glowPercent: 0 })), geometry(uniformsOf({})));
});

test('uniforms: the orientation and the flip are two flags; every other uniform is the same in all four pictures', () => {
  const base = { laneCount: 2, pairPositionPercent: 40, gapPercent: 30, heightPercent: 70 };
  const of = (patch) => uniformsOf({ ...base, ...patch });
  assert.deepEqual([of({}).vertical, of({}).flip], [0, 0], 'the defaults: horizontal, not flipped');
  assert.deepEqual([of({ orientation: 'vertical' }).vertical, of({ orientation: 'vertical' }).flip], [1, 0]);
  assert.deepEqual([of({ flip: true }).vertical, of({ flip: true }).flip], [0, 1]);
  assert.deepEqual([of({ orientation: 'vertical', flip: true }).vertical, of({ orientation: 'vertical', flip: true }).flip], [1, 1]);
  const plain = (u) => JSON.stringify({ ...u, row: [...u.row], pos: [...u.pos], sign: [...u.sign], amp: [...u.amp], vertical: 0, flip: 0 });
  for (const patch of [{ orientation: 'vertical' }, { flip: true }, { orientation: 'vertical', flip: true }]) {
    assert.equal(plain(of(patch)), plain(of({})), JSON.stringify(patch));
  }
});

test('shaders: the drawing frame turns the horizontal picture 90° clockwise for vertical; the flip reverses the frequency axis', () => {
  const main = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));
  const lines = [
    'vec2 top = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);',
    'res = uVertical > 0.5 ? uRes.yx : uRes;',
    'float x = uVertical > 0.5 ? top.y : top.x;',
    'float y = uVertical > 0.5 ? uRes.x - top.x : top.y;',
    'if (uFlip > 0.5) x = res.x - x;',
  ];
  let at = 0;
  for (const line of lines) {
    const next = main.indexOf(line, at);
    assert.ok(next >= 0, line);
    at = next + line.length;
  }
  assert.ok(at < main.indexOf('float feather'), 'the frame is set before anything is drawn');
  // Below the mapping, everything is in the frame: the canvas size uRes is not used any more.
  assert.ok(!/uRes/.test(main.slice(at)), 'no uRes after the mapping');
  assert.ok(!/uRes/.test(WAVEFORM_FRAGMENT_SHADER.slice(0, WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){')).replace('uniform vec2 uRes;', '')), 'no uRes in the helpers');
  assert.match(WAVEFORM_FRAGMENT_SHADER, /\nvec2 res;\n/);
  // A JavaScript model of those five lines on a 300 x 200 canvas: where the frame's corners land on the window
  // (window px from the top-left; frame x = along the frequency axis, frame y = 0 where an up peak points).
  const frame = (vertical, flip, wx, wy) => {
    const W = 300; const H = 200;
    const res = vertical ? [H, W] : [W, H];
    let x = vertical ? wy : wx;
    const y = vertical ? W - wx : wy;
    if (flip) x = res[0] - x;
    return { res, x, y };
  };
  // Horizontal: low bands (x 0) at the left; the frame top (y 0, where an up peak points) is the window top.
  assert.deepEqual(frame(false, false, 0, 0), { res: [300, 200], x: 0, y: 0 });
  assert.deepEqual(frame(false, true, 0, 0), { res: [300, 200], x: 300, y: 0 }, 'flipped: low bands at the right');
  // Vertical: low bands at the top; the frame top (y 0) is the window's right edge, the frame bottom its left edge.
  assert.deepEqual(frame(true, false, 300, 0), { res: [200, 300], x: 0, y: 0 });
  assert.deepEqual(frame(true, false, 0, 200), { res: [200, 300], x: 200, y: 300 });
  assert.deepEqual(frame(true, true, 300, 0), { res: [200, 300], x: 200, y: 0 }, 'flipped: low bands at the bottom');
  // positionPercent p puts a rest line at y = p * res.y: vertical 0 % is the right edge, 100 % the left edge.
  assert.equal(frame(true, false, 300, 50).y / 300, 0);
  assert.equal(frame(true, false, 0, 50).y / 300, 1);
  // The thin-line grid and the dpr widths are in frame units, so they run along the frequency axis in both orientations.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /int c = int\(floor\(x \/ s\)\);/);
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

/** The text of one GLSL function of the fragment shader, from its signature to its closing brace. @param {string} signature */
function shaderFunction(signature) {
  assert.ok(WAVEFORM_FRAGMENT_SHADER.includes(signature), signature);
  const body = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf(signature));
  return body.slice(0, body.indexOf('\n}') + 2);
}

test('shaders: the thin-line polyline is aligned to a fixed grid, not to each pixel', () => {
  const fn = shaderFunction('float lineStrength(');
  // Vertex n sits at n·s with s = 2·dpr; the window is counted from the grid vertex at or left of x, so neighbouring
  // columns share every vertex.
  assert.match(fn, /float s = 2\.0 \* uDpr;/);
  assert.match(fn, /int c = int\(floor\(x \/ s\)\);/);
  assert.doesNotMatch(WAVEFORM_FRAGMENT_SHADER, /float px = x -/);
  assert.match(shaderFunction('float curveDist('), /float vx = float\(n\) \* s;/);
  assert.match(shaderFunction('float stepsDist('), /float ax = float\(a\) \* s, bx = float\(b - 1\) \* s;/);
  // Steps and the glow measure the same ±24-vertex window as always (±48·dpr); the core the 5 segments around x.
  assert.match(fn, /stepsDist\(k, q, s, c - 24, c \+ 24\)/);
  assert.match(fn, /best = curveDist\(k, q, s, c - 2, c \+ 3\);/);
  assert.match(fn, /curveDist\(k, q, s, max\(c - 24, int\(floor\(\(x - best\) \/ s\)\)\), min\(c \+ 24, int\(ceil\(\(x \+ best\) \/ s\)\)\)\)/);
});

test('shaders: the thin line measures only the segments that can be nearest, and empty pixels exit early (GPU load, ADR 0059)', () => {
  // No loop that measures all 48 segments around every pixel any more.
  assert.doesNotMatch(WAVEFORM_FRAGMENT_SHADER, /for \(int i = 0; i < 48; i\+\+\)/);
  assert.doesNotMatch(WAVEFORM_FRAGMENT_SHADER, /curveY\(k, nx\)/);
  // The curve's polyline reads the band values once per span (they slide along the axis), not 4 per vertex.
  const curve = shaderFunction('float curveDist(');
  assert.match(curve, /for \(int m = 0; m < 48 && i < ni; m\+\+\) \{ i\+\+; p0 = p1; p1 = p2; p2 = p3; p3 = band\(i \+ 2, row\); \}/);
  assert.equal((curve.match(/band\(/g) ?? []).length, 5, 'four band reads before the loop, one when a span is entered');
  assert.doesNotMatch(curve, /level\(|curveY\(/);
  // Steps keep the look they always had: the grid polyline through the step level, so a riser joins the last vertex of
  // one cell to the first vertex of the next (slanted over one grid step), not a vertical edge at the cell boundary.
  const steps = shaderFunction('float stepsDist(');
  assert.match(steps, /if \(a > n0\) best = min\(best, segDist\(q, prev, vec2\(ax, yi\)\)\);/);
  assert.match(steps, /prev = vec2\(bx, yi\);/);
  assert.match(steps, /float yi = base \+ uSign\[k\] \* band\(i, row\) \* uAmp\[k\] \* res\.y;/);
  assert.equal((steps.match(/band\(/g) ?? []).length, 1, 'one band read per cell');
  assert.doesNotMatch(steps, /float\(i\) \* w|float\(i \+ 1\) \* w/, 'no riser at the exact cell boundary');
  // The cell of a vertex is the function level uses, so a flat run ends exactly where the per-vertex level changes.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /int stepCell\(float x\)\{ return int\(floor\(clamp\(x \/ res\.x, 0\.0, 0\.99999\) \* 48\.0\)\); \}/);
  assert.match(shaderFunction('int nextCellVertex('), /stepCell\(float\(g - 1\) \* s\) > i[\s\S]*stepCell\(float\(g\) \* s\) <= i/);
  // Early exits: a thin line past its reach (the core radius, or where the glow rounds to 0 in 8 bits), and a fill
  // pixel on the peak side beyond the line's largest swing (a Catmull-Rom of values in 0..1 stays below 1.125).
  const main = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));
  assert.match(WAVEFORM_FRAGMENT_SHADER, /vec2 swing\(int k\)\{ float a = uPos\[k\] \* res\.y, b = a \+ uSign\[k\] \* uAmp\[k\] \* res\.y \* 1\.125;/);
  assert.match(main, /float e = 0\.25 \/ 255\.0 \/ max\(1\.0, max\(c\.r, max\(c\.g, c\.b\)\)\);/);
  assert.match(main, /float r = max\(2\.2 \* uDpr, glow > e \? 14\.0 \* uDpr \* log\(glow \/ e\) : 0\.0\);/);
  assert.equal((main.match(/\{ outColor = vec4\(0\.0\); return; \}/g) ?? []).length, 2, 'one early exit for thin lines, one for fills');
  assert.ok(main.indexOf('if (!near0 && !near1) { outColor = vec4(0.0); return; }') < main.indexOf('lineStrength(0, x, y)'), 'thin lines exit before measuring');
  assert.ok(main.indexOf('if (empty) { outColor = vec4(0.0); return; }') < main.indexOf('float y0 = curveY(0, x);'), 'fills exit before evaluating a curve');
  // The bound: the Catmull-Rom weights of p1 and p2 sum to at most 1.125 (at t = 0.5), the two outer weights are never positive.
  let largest = 0;
  for (let n = 0; n <= 1000; n += 1) {
    const t = n / 1000;
    const w0 = 0.5 * (-t + 2 * t * t - t * t * t);
    const w1 = 0.5 * (2 - 5 * t * t + 3 * t * t * t);
    const w2 = 0.5 * (t + 4 * t * t - 3 * t * t * t);
    const w3 = 0.5 * (-t * t + t * t * t);
    assert.ok(w0 <= 1e-12 && w3 <= 1e-12, `outer weights at t ${t}`);
    largest = Math.max(largest, w1 + w2);
  }
  assert.ok(Math.abs(largest - 1.125) < 1e-9, String(largest));
});

test('shaders: every smoothstep has its first edge below its second (GLSL ES leaves edge0 >= edge1 undefined)', () => {
  const calls = [...WAVEFORM_FRAGMENT_SHADER.matchAll(/smoothstep\(([^,()]+),([^,()]+),/g)];
  assert.equal(calls.length, (WAVEFORM_FRAGMENT_SHADER.match(/smoothstep\(/g) ?? []).length, 'every smoothstep has plain edges this test can read');
  assert.ok(calls.length >= 2);
  for (const uDpr of [1, 2]) {
    const env = { uDpr, feather: 26 * uDpr };
    const value = (expr) => {
      const text = expr.trim();
      const match = text.match(/^([0-9.]+|[A-Za-z]\w*)(?: \* ([0-9.]+|[A-Za-z]\w*))?$/);
      assert.ok(match, `smoothstep edge "${text}" must be a number, a known name or their product`);
      const factor = (token) => {
        if (/^[0-9.]+$/.test(token)) return Number(token);
        assert.ok(token in env, `smoothstep edge uses unknown name "${token}"`);
        return env[token];
      };
      return factor(match[1]) * (match[2] ? factor(match[2]) : 1);
    };
    for (const [, edge0, edge1] of calls) {
      assert.ok(value(edge0) < value(edge1), `smoothstep(${edge0.trim()}, ${edge1.trim()}, …) has edge0 >= edge1 at dpr ${uDpr}`);
    }
  }
  // The thin line's core is the original fixed line: its edges are 0.4 dpr and 2.2 dpr.
  assert.ok(calls.some(([, edge0, edge1]) => edge0.trim() === '0.4 * uDpr' && edge1.trim() === '2.2 * uDpr'));
});

test('shaders: GLSL ES 3.00, one program for one and two lines, the approved look, every uniform declared', () => {
  assert.match(WAVEFORM_VERTEX_SHADER, /^#version 300 es\n/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /^#version 300 es\nprecision highp float;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /out vec4 outColor;/);
  for (const name of WAVEFORM_UNIFORMS) assert.match(WAVEFORM_FRAGMENT_SHADER, new RegExp(`\\b${name}\\b`), name);
  // 48 bands in a 48 x 3 texture, fetched exactly and interpolated with a Catmull-Rom cubic across the window.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /texelFetch\(uBands, ivec2\(clamp\(i, 0, 47\), row\), 0\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /clamp\(x \/ res\.x, 0\.0, 1\.0\) \* 47\.0/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /\(2\.0 \* p0 - 5\.0 \* p1 \+ 4\.0 \* p2 - p3\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /return max\(h, 0\.0\);/);
  // The curve: rest line plus a signed level times the line's own amplitude (a share of the window height).
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uniform float uRow\[2\], uPos\[2\], uSign\[2\], uAmp\[2\], uBound\[2\];/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uPos\[k\] \* res\.y \+ uSign\[k\] \* level\(x, int\(uRow\[k\] \+ 0\.5\)\) \* uAmp\[k\] \* res\.y/);
  assert.match(component, /context\.uniform1fv\(uniforms\.uAmp, settingUniforms\.amp\);/);
  // Thin lines: a polyline with vertices on a fixed grid of 2·dpr device pixels (±24 vertices, ±48·dpr), a core and a glow.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float s = 2\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /int c = int\(floor\(x \/ s\)\);/);
  // The fixed core edges 0.4 dpr and 2.2 dpr (the original line); uGlow 1 gives the original glow factor 0.35.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /return 1\.0 - smoothstep\(0\.4 \* uDpr, 2\.2 \* uDpr, best\) \+ exp\(-glowDist \/ \(14\.0 \* uDpr\)\) \* 0\.35 \* uGlow;/);
  assert.ok(!/uThick|core0|core1/.test(WAVEFORM_FRAGMENT_SHADER) && !WAVEFORM_UNIFORMS.includes('uThick') && !/uThick|\.thick\b/.test(component), 'no line-width uniform');
  assert.match(WAVEFORM_FRAGMENT_SHADER, /bool near1 = uTwo > 0\.5 && swingGap\(1, y\) < r;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /if \(near0\) strength = lineStrength\(0, x, y\);\s*if \(near1\) strength \+= lineStrength\(1, x, y\);/);
  // The fills: one formula for every case. Each line fills the side opposite its peaks; with two lines a pixel belongs
  // to the line on its side of the midpoint between the curves. The only shading decays from the fill's far boundary
  // `uBound` (a window edge, or the centre line between two outward lines); the 26-pixel feather is the distance to the
  // curve.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float feather = 26\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /0\.04 \+ 0\.62 \* exp\(-d \/ \(res\.y \* 0\.2\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /int k = uTwo > 0\.5 && y > 0\.5 \* \(y0 \+ y1\) \? 1 : 0;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float depth = uSign\[k\] < 0\.0 \? y - yc : yc - y;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float f = smoothstep\(0\.0, feather, depth\);/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /strength = f \* edgeWeight\(abs\(uBound\[k\] \* res\.y - y\)\);/);
  // The removed shading choice (dense at the line) has no branch and no uniform.
  assert.ok(!/uGrad|0\.22 \+ 0\.5/.test(WAVEFORM_FRAGMENT_SHADER) && !WAVEFORM_UNIFORMS.includes('uGrad') && !/uGrad|\.grad\b/.test(component));
  assert.match(component, /context\.uniform1fv\(uniforms\.uBound, settingUniforms\.bound\);/);
  // The removed fill side and the separate two-line shadings are gone.
  assert.ok(!/uDirUp|halfBand|0\.18 \+/.test(WAVEFORM_FRAGMENT_SHADER) && !WAVEFORM_UNIFORMS.includes('uDirUp') && !/uDirUp|dirUp/.test(component));
  // One flowing colour, premultiplied alpha, no colour-contrast handling.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /sin\(x \/ res\.x \* 9\.4248 \+ uFlow\)/);
  // Always the gradient between the text colour and the accent: there is no colour choice.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /vec3 col = mix\(uA, uB, t\) \* \(1\.0 \+ uBeat \* 0\.6\);/);
  assert.ok(!/uColorMode/.test(WAVEFORM_FRAGMENT_SHADER) && !WAVEFORM_UNIFORMS.includes('uColorMode') && !/uColorMode|colorMode/.test(component));
  // The shape: steps read one band per cell of 48 equal cells; the curve is untouched; no bars.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uniform float uShape, uGlow;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float level\(float x, int row\)\{\s*\/\/[^\n]*\n\s*if \(uShape > 0\.5\) return band\(stepCell\(x\), row\);\s*float p = clamp\(x \/ res\.x, 0\.0, 1\.0\) \* 47\.0;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /int stepCell\(float x\)\{ return int\(floor\(clamp\(x \/ res\.x, 0\.0, 0\.99999\) \* 48\.0\)\); \}/);
  assert.ok(!/0\.14|0\.86|uShape > 1\.5|[Bb]ars/.test(WAVEFORM_FRAGMENT_SHADER), 'no bars branch');
  for (const name of ['uShape', 'uGlow']) assert.ok(WAVEFORM_UNIFORMS.includes(name), name);
  assert.match(component, /function uploadSettings\([\s\S]*?context\.uniform1f\(uniforms\.uShape, settingUniforms\.shape\);\s*context\.uniform1f\(uniforms\.uGlow, settingUniforms\.glow\);\s*\}/);
  assert.match(component, /if \(uniformsDirty\) \{\s*for \(let i = 0; i < passes\.length; i \+= 1\) uploadSettings\(context, passes\[i\]\);\s*uniformsDirty = false;/);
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
  assert.match(component, /visualizerTargetsFromBands\(payload\?\.bands, VISUALIZER_SENSITIVITY_PERCENT, rawTarget\)/);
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
  for (const call of ['stopLoop()', 'unlistenBands?.()', 'deleteBuilt(gl, built)', 'WEBGL_lose_context', 'setVisualizerActive(false)', "removeEventListener('resize', markSize)", 'themeObserver?.disconnect()']) {
    assert.ok(destroy.includes(call), call);
  }
  const deleteBuilt = component.slice(component.indexOf('function deleteBuilt('), component.indexOf('function initGl('));
  for (const call of ['deleteGlow(context, resources.glow)', 'deleteProgram(resources.full.program)', 'deleteTexture(resources.bands)', 'deleteTexture(resources.glowTexture)', 'deleteFramebuffer(resources.framebuffer)', 'deleteVertexArray(resources.vertexArray)']) {
    assert.ok(deleteBuilt.includes(call), call);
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

/** The 特效 tab's source and the waveform block: its four titled groups, right after the style cards. */
function effectsTab() {
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  const tab = app.slice(start, end);
  const open = "{#if visualizerSettings.style === 'waveform'}";
  const first = tab.indexOf(open);
  const block = tab.slice(first, tab.indexOf("{#if visualizerSettings.style === 'particles'}", first));
  /** The source of one titled group (from its heading to the next group or the end of the block). */
  const group = (title) => {
    const from = block.indexOf(`<div class="settings-panel-header"><div><h3>${title}</h3></div></div>`);
    assert.ok(from >= 0, title);
    const next = block.indexOf('<div class="settings-subsection">', from);
    return block.slice(from, next < 0 ? block.length : next);
  };
  return { tab, block, first, open, group };
}

test('the 特效 tab: the waveform settings are four titled groups right after the style cards; the other styles keep the shared slider loop', () => {
  const { tab, block, first, open } = effectsTab();
  assert.ok(block.length > 2000);
  assert.equal(tab.split(open).length - 1, 1, 'one waveform block');
  const styleCards = tab.indexOf('aria-label="特效樣式"');
  assert.ok(styleCards >= 0 && styleCards < first, 'after the style cards');
  assert.ok(first < tab.indexOf('{#each VISUALIZER_SLIDERS.filter('), 'before the other styles\' sliders');
  // Four groups, in this order, each the shared titled block (no spacing of its own).
  const titles = [...block.matchAll(/<div class="settings-subsection">\s*<div class="settings-panel-header"><div><h3>([^<]+)<\/h3><\/div><\/div>/g)].map((match) => match[1]);
  assert.deepEqual(titles, ['版面', '外形', '顏色', '聲音反應']);
  assert.equal((block.match(/class="settings-subsection"/g) ?? []).length, 4);
  // The shared sliders are not repeated below for the waveform.
  assert.match(tab, /\{#if visualizerSettings\.style !== 'waveform'\}\s*\{#each VISUALIZER_SLIDERS\.filter\(\(slider\) => visualizerShownSliderKeys\(visualizerSettings, VISUALIZER_SLIDERS\.map\(\(entry\) => entry\.key\)\)\.includes\(slider\.key\)\) as slider \(slider\.key\)\}\s*\{@render visualizerSlider\(slider\)\}\s*\{\/each\}\s*\{\/if\}/);
  // The big choice cards, the old 填滿 switch and the 填色方式 cards of the waveform are gone (填色 is now the one
  // shared checkbox card over `fill`, checked in the 外形 test); the other styles' cards stay.
  assert.ok(!block.includes('layout-choice-row') && !block.includes('cover-corner-setting'), 'no big cards in the waveform block');
  assert.ok(!/填滿|填色方式|WAVE_FILL_STYLE_CHOICES/.test(app), 'no 填滿 switch and no 填色方式 cards');
  assert.equal(block.split('checked={wave.fill}').length - 1, 1, 'one 填色 checkbox');
  assert.match(tab, /\{#each VISUALIZER_STYLE_CHOICES as \[style, label, hint\] \(style\)\}/);
  assert.match(tab, /\{#each VISUALIZER_SPREAD_CHOICES as \[spreadMode, label, hint\] \(spreadMode\)\}/);
  assert.match(tab, /\{#each MILKDROP_MODE_CHOICES as \[presetMode, label, hint\] \(presetMode\)\}/);
  // Only shared classes, no literal pixel sizes, no inline style.
  for (const match of block.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['settings-subsection', 'settings-panel-header', 'settings-check', 'settings-check-copy', 'lyrics-preference-range', 'source-muted-note'].includes(name), name);
    }
  }
  assert.ok(!/\d\s*px|style=/.test(block), 'no literal px and no inline style');
  assert.ok(!/updateWaveLane|WAVE_LANE_LABELS|VisualizerWaveLaneSettings|wave\.lanes/.test(app), 'no per-lane position any more');
});

test('the 特效 tab: a choice is one card with the name on the left and the shared single-line buttons on the right', () => {
  const { tab } = effectsTab();
  const from = tab.indexOf('{#snippet visualizerChoiceRow(');
  const snippet = tab.slice(from, tab.indexOf('{/snippet}', from));
  assert.match(snippet, /^\{#snippet visualizerChoiceRow\(label: string, choices: readonly \(readonly \[string \| number, string\]\)\[\], current: string \| number, patchOf: \(value: string \| number\) => Record<string, unknown>\)\}/);
  // The shared slider card, whose title row holds the name and (right) the shared choice-button row.
  assert.match(snippet, /<div class="lyrics-preference-range" role="group" aria-label=\{label\}>\s*<span>\s*<strong>\{label\}<\/strong>\s*<span class="choice-button-row">\s*\{#each choices as \[value, text\] \(value\)\}\s*<button class="soft-button"\s+type="button"\s+aria-pressed=\{current === value\}\s+class:is-active=\{current === value\}\s+onclick=\{\(\) => updateVisualizerStyleValues\(patchOf\(value\), true\)\}\s*>\{text\}<\/button>\s*\{\/each\}\s*<\/span>\s*<\/span>\s*<\/div>/);
  for (const match of snippet.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) assert.ok(['lyrics-preference-range', 'choice-button-row', 'soft-button'].includes(name), name);
  }
  assert.ok(!/\d\s*px|style=/.test(snippet), 'no literal px and no inline style');
  // No rule of its own: the classes are the shared ones of app.css, and nothing there is named after the waveform.
  const css = read('../src/app.css');
  assert.match(css, /\.choice-button-row \{\s*display: flex;\s*min-width: 0;\s*flex-wrap: wrap;\s*gap: var\(--space-8\);\s*\}/);
  assert.match(css, /\.lyrics-preference-range > span > span:last-child \{\s*align-items: center;\s*justify-content: flex-end;\s*\}/);
  assert.ok(!/\.wave(form)?-/.test(css), 'app.css has no waveform-only rule');
});

test('the 特效 tab, 版面: 條數, 波形方向 (水平／垂直), 波峰方向, the position, 間距 (two lines), 翻轉 and 頻率刻度', () => {
  const { group } = effectsTab();
  const layout = group('版面');
  const order = ["visualizerChoiceRow('條數'", "visualizerChoiceRow('波形方向'", "visualizerChoiceRow('波峰方向'", "{vertical ? '水平位置' : '垂直位置'}</strong>", '{wave.gapPercent}%', 'checked={wave.flip}', 'checked={wave.frequencyScale}'];
  const places = order.map((part) => layout.indexOf(part));
  assert.ok(places.every((place) => place >= 0), JSON.stringify(places));
  assert.deepEqual([...places].sort((a, b) => a - b), places, 'in this order');
  assert.ok(layout.includes("{@render visualizerChoiceRow('波形方向', WAVE_ORIENTATION_CHOICES, wave.orientation, (orientation) => ({ orientation }))}"));
  assert.ok(!layout.includes("visualizerChoiceRow('方向'"), 'the orientation row is named 波形方向');
  assert.ok(layout.includes("{@render visualizerChoiceRow('條數', WAVE_LANE_COUNT_CHOICES, wave.laneCount, (laneCount) => ({ laneCount }))}"));
  assert.match(app, /const WAVE_ORIENTATION_CHOICES = \[\['horizontal', '水平'\], \['vertical', '垂直'\]\] as const;/);
  assert.match(app, /const WAVE_LANE_COUNT_CHOICES = \[\[1, '1 條'\], \[2, '2 條（左右聲道）'\]\] as const;/);
  // 條數 first, then 波形方向 (水平／垂直), then 波峰方向 right under it, with or without a fill: two lines store
  // pairDirection (向外 / 向內), one line singleDirection (向上 / 向下; vertical 向右 / 向左).
  assert.equal(layout.indexOf('visualizerChoiceRow('), layout.indexOf("visualizerChoiceRow('條數'"), '條數 is the first row');
  assert.match(layout, /\{@render visualizerChoiceRow\('條數'[^\n]*\n\s*\{@render visualizerChoiceRow\('波形方向'[^\n]*\n\s*\{#if wave\.laneCount === 2\}\s*\{@render visualizerChoiceRow\('波峰方向', WAVE_PAIR_DIRECTION_CHOICES, wave\.pairDirection, \(pairDirection\) => \(\{ pairDirection \}\)\)\}\s*\{:else\}\s*\{@render visualizerChoiceRow\('波峰方向', WAVE_SINGLE_DIRECTION_CHOICES\[wave\.orientation\], wave\.singleDirection, \(singleDirection\) => \(\{ singleDirection \}\)\)\}\s*\{\/if\}/);
  assert.match(app, /const WAVE_SINGLE_DIRECTION_CHOICES = \{\s*horizontal: \[\['up', '向上'\], \['down', '向下'\]\],\s*vertical: \[\['up', '向右'\], \['down', '向左'\]\],\s*\} as const;/);
  assert.match(app, /const WAVE_PAIR_DIRECTION_CHOICES = \[\['outward', '向外'\], \['inward', '向內'\]\] as const;/);
  // The position: one slider whatever the lane count, renamed when vertical, with its hint; not shown for two inward
  // lines (their position is fixed at 50, the same shared visualizerWaveLayoutIsFixed as 間距).
  assert.equal((layout.match(/<strong>\{vertical \? '水平位置' : '垂直位置'\}<\/strong>/g) ?? []).length, 1);
  // Its hint names the two ends for the shown direction and line count: 0 % is the waveform's base (one line up, two
  // outward lines: the bottom / vertical the left; one line down: the top / vertical the right), decided by the same
  // visualizerWavePositionFromBottom the drawing uses.
  assert.match(layout, /\{#if !visualizerWaveLayoutIsFixed\(wave\)\}\s*<div class="lyrics-preference-range">\s*<span><strong>\{vertical \? '水平位置' : '垂直位置'\}<\/strong>[\s\S]*?<p class="source-muted-note">\s*\{#if wave\.laneCount === 2\}\s*\{vertical \? '兩條線的中心：0% 在視窗最左側，100% 在最右側' : '兩條線的中心：0% 在視窗最下方，100% 在最上方'\}\s*\{:else if visualizerWavePositionFromBottom\(wave\)\}\s*\{vertical \? '0% 在視窗最左側，100% 在最右側' : '0% 在視窗最下方，100% 在最上方'\}\s*\{:else\}\s*\{vertical \? '0% 在視窗最右側，100% 在最左側' : '0% 在視窗最上方，100% 在最下方'\}\s*\{\/if\}\s*<\/p>\s*<\/div>\s*\{\/if\}\s*\{#if wave\.laneCount === 2 && !visualizerWaveLayoutIsFixed\(wave\)\}/);
  // The slider shows and writes the centre of the current line count (one line positionPercent, two lines
  // pairPositionPercent), chosen by the same visualizerWavePositionKey the drawing uses.
  assert.match(app, /\{@const positionKey = visualizerWavePositionKey\(wave\)\}/);
  assert.match(layout, /<strong>\{vertical \? '水平位置' : '垂直位置'\}<\/strong><output>\{wave\[positionKey\]\}%<\/output>[\s\S]*?min=\{VISUALIZER_POSITION_PERCENT_MIN\}\s+max=\{VISUALIZER_POSITION_PERCENT_MAX\}\s+step="1"\s+value=\{wave\[positionKey\]\}[\s\S]*?aria-label=\{vertical \? '水平位置' : '垂直位置'\}[\s\S]*?updateVisualizerStyleValues\(\{ \[positionKey\]: Number\(event\.currentTarget\.value\) \}\)/);
  assert.ok(!/wave\.positionPercent|wave\.pairPositionPercent/.test(layout), 'the slider does not name one of the two keys itself');
  // 間距 only with two outward lines (inward the gap is fixed at 100, the shared visualizerWaveLayoutIsFixed); its hint
  // does not change with the orientation.
  assert.match(layout, /\{#if wave\.laneCount === 2 && !visualizerWaveLayoutIsFixed\(wave\)\}\s*<div class="lyrics-preference-range">\s*<span><strong>間距<\/strong><output>\{wave\.gapPercent\}%<\/output><\/span>[\s\S]*?min=\{VISUALIZER_GAP_PERCENT_MIN\}\s+max=\{VISUALIZER_GAP_PERCENT_MAX\}[\s\S]*?updateVisualizerStyleValues\(\{ gapPercent: Number\(event\.currentTarget\.value\) \}\)[\s\S]*?<p class="source-muted-note">兩條線之間的距離，占視窗高度的百分比<\/p>\s*<\/div>\s*\{\/if\}/);
  // 翻轉 and 頻率刻度: the shared checkbox card, the name only (no small hint); 翻轉 says where the low bands go.
  assert.match(layout, /<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{wave\.flip\}\s+onchange=\{\(event\) => updateVisualizerStyleValues\(\{ flip: event\.currentTarget\.checked \}, true\)\}\s*\/>\s*<span class="settings-check-copy">\s*<strong>\{vertical \? '翻轉（低頻改在下方）' : '翻轉（低頻改在右側）'\}<\/strong>\s*<\/span>\s*<\/label>/);
  assert.match(layout, /<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{wave\.frequencyScale\}\s+onchange=\{\(event\) => updateVisualizerStyleValues\(\{ frequencyScale: event\.currentTarget\.checked \}, true\)\}\s*\/>\s*<span class="settings-check-copy">\s*<strong>頻率刻度<\/strong>\s*<\/span>\s*<\/label>/);
  assert.ok(!layout.includes('<small>'), 'no small hints under the checkboxes');
});

test('the 特效 tab, 外形: 形狀 (曲線｜階梯), 填色 (the shared checkbox card over fill), 波形高度, and 光暈 only without a fill', () => {
  const { tab, block, group } = effectsTab();
  const look = group('外形');
  assert.match(look, /^[^\n]*\n\s*\{@render visualizerChoiceRow\('形狀', WAVE_SHAPE_CHOICES, wave\.shape, \(shape\) => \(\{ shape \}\)\)\}\s*<!--[^\n]*-->\s*<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{wave\.fill\}\s+onchange=\{\(event\) => updateVisualizerStyleValues\(\{ fill: event\.currentTarget\.checked \}, true\)\}\s*\/>\s*<span class="settings-check-copy">\s*<strong>填色<\/strong>\s*<\/span>\s*<\/label>\s*\{@render visualizerSlider\(wave\.laneCount === 2 \? WAVE_PAIR_HEIGHT_SLIDER : WAVE_HEIGHT_SLIDER\)\}\s*\{#if !wave\.fill\}\s*\{@render visualizerSlider\(WAVE_GLOW_SLIDER\)\}\s*\{\/if\}\s*<\/div>\s*$/);
  assert.match(app, /const WAVE_SHAPE_CHOICES = \[\['curve', '曲線'\], \['steps', '階梯'\]\] as const;/);
  assert.ok(!/'bars'|柱狀|WAVE_LINE_WIDTH_SLIDER|lineWidthPercent|VISUALIZER_LINE_WIDTH/.test(app), 'no bars shape and no line-width slider');
  // 填色 is one checkbox over `fill` (owner's decision): one fill look, dense at its far boundary; no shading choice.
  assert.ok(!/WAVE_FILL_CHOICES|WAVE_FILL_PATCHES|fillStyle|靠線濃|靠邊濃|不填/.test(app), 'the shading choice is gone');
  // The fill side follows 波形方向: there is no 填色位置 row any more.
  assert.ok(!/填色位置|WAVE_FILL_DIRECTION_CHOICES|fillDirection/.test(app), 'the fill side is gone');
  // The sliders: 波形高度 keeps its hint; 光暈 has none; neither is in the generic table.
  const table = app.slice(app.indexOf('const VISUALIZER_SLIDERS'), app.indexOf('] as const;', app.indexOf('const VISUALIZER_SLIDERS')));
  assert.ok(!/key: '(heightPercent|lineWidthPercent|glowPercent)'/.test(table));
  assert.match(app, /const WAVE_HEIGHT_SLIDER = \{ key: 'heightPercent', label: '波形高度', hint: '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣（2 條向內時是兩條線的中心）之間空間的百分比', min: VISUALIZER_HEIGHT_PERCENT_MIN, max: VISUALIZER_HEIGHT_PERCENT_MAX \} as const;/);
  // Two lines: the same slider and key with the hint of the shared two-line height.
  assert.match(app, /const WAVE_PAIR_HEIGHT_SLIDER = \{ \.\.\.WAVE_HEIGHT_SLIDER, hint: '兩條時：頻帶滿刻度時的高度是視窗高度的一半乘以這個百分比，兩條高度相同；空間不夠時以空間較小的那條為準' \} as const;/);
  assert.match(app, /const WAVE_GLOW_SLIDER = \{ key: 'glowPercent', label: '光暈', min: VISUALIZER_GLOW_PERCENT_MIN, max: VISUALIZER_GLOW_PERCENT_MAX \} as const;/);
  assert.equal(tab.split('visualizerSlider(wave.laneCount === 2 ? WAVE_PAIR_HEIGHT_SLIDER : WAVE_HEIGHT_SLIDER)').length - 1, 1, 'the height slider');
  assert.equal(tab.split('visualizerSlider(WAVE_GLOW_SLIDER)').length - 1, 1, 'the glow slider');
  assert.ok(block.length > 0);
});

test('the 特效 tab, 顏色 and 聲音反應: 不透明度 and 流動速度 (always shown, no colour choice); 回落柔和度 only (no sensitivity)', () => {
  const { tab, group } = effectsTab();
  // 顏色: two sliders. The speed slider is the shared table entry with only its name replaced (the stored key stays speedPercent).
  assert.match(group('顏色'), /^[^\n]*\n\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.opacityPercent\)\}\s*<!--[^\n]*-->\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.speedPercent, '流動速度'\)\}\s*<\/div>\s*$/);
  assert.ok(!/#if|visualizerChoiceRow/.test(group('顏色')), 'no condition and no choice row in 顏色');
  assert.ok(!/WAVE_COLOR_CHOICES|colorMode|文字色/.test(tab) && !app.includes('WAVE_COLOR_CHOICES'), 'the colour choice is gone');
  assert.match(group('聲音反應'), /^[^\n]*\n\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.smoothingPercent\)\}\s*<\/div>\s*\{\/if\}\s*$/);
  // The group sliders are the entries of the shared table (same range and markup); the table still says 動畫速度, which
  // the other styles show, and the one snippet takes an optional name that defaults to the table's.
  assert.match(app, /const VISUALIZER_SLIDER_BY_KEY = Object\.fromEntries\(VISUALIZER_SLIDERS\.map\(\(slider\) => \[slider\.key, slider\]\)\)/);
  assert.match(app, /\{ key: 'speedPercent', label: '動畫速度', min: VISUALIZER_SPEED_PERCENT_MIN, max: VISUALIZER_SPEED_PERCENT_MAX \}/);
  assert.match(tab, /\{#snippet visualizerSlider\(slider: [^)]*, label: string = slider\.label\)\}/);
  assert.match(tab, /<span><strong>\{label\}<\/strong><output>/);
  assert.match(tab, /aria-label=\{label\}\s+oninput=\{\(event\) => updateVisualizerStyleValues\(\{ \[slider\.key\]: Number\(event\.currentTarget\.value\) \}\)\}/);
  assert.equal(tab.split('{#snippet visualizerSlider(').length - 1, 1, 'one slider snippet');
  assert.equal(app.split("'流動速度'").length - 1, 1, 'only the waveform renames the speed slider');
  // Every key the style stores has a control in the block.
  const { block } = effectsTab();
  const sliderKeys = { WAVE_HEIGHT_SLIDER: 'heightPercent', WAVE_PAIR_HEIGHT_SLIDER: 'heightPercent', WAVE_GLOW_SLIDER: 'glowPercent' };
  const shown = new Set();
  for (const [, key] of block.matchAll(/VISUALIZER_SLIDER_BY_KEY\.(\w+)/g)) shown.add(key);
  for (const [, name] of block.matchAll(/\b(WAVE_\w+_SLIDER)\b/g)) shown.add(sliderKeys[name]);
  for (const [, key] of block.matchAll(/=> \(\{ (\w+) \}\)/g)) shown.add(key);
  for (const [, key] of block.matchAll(/updateVisualizerStyleValues\(\{ (\w+): /g)) shown.add(key);
  // The position slider writes the key visualizerWavePositionKey picks: both centres.
  if (/updateVisualizerStyleValues\(\{ \[positionKey\]: /.test(block)) for (const key of ['positionPercent', 'pairPositionPercent']) shown.add(key);
  assert.deepEqual([...shown].sort(), [...VISUALIZER_STYLE_KEYS.waveform].sort());
});

test('every new string is in the English, Japanese and Simplified catalogs and no removed string is left in them', () => {
  const strings = [
    '波形', '一到兩條波形，跟著音樂擺動', '版面', '外形', '顏色', '聲音反應', '水平', '垂直', '條數', '1 條', '2 條（左右聲道）',
    '垂直位置', '水平位置', '0% 在視窗最上方，100% 在最下方', '0% 在視窗最下方，100% 在最上方', '0% 在視窗最右側，100% 在最左側', '0% 在視窗最左側，100% 在最右側',
    '兩條線的中心：0% 在視窗最下方，100% 在最上方', '兩條線的中心：0% 在視窗最左側，100% 在最右側',
    '間距', '兩條線之間的距離，占視窗高度的百分比', '翻轉（低頻改在右側）', '翻轉（低頻改在下方）', '頻率刻度',
    '波形方向', '波峰方向', '向上', '向下', '向右', '向左', '向外', '向內',
    '形狀', '曲線', '階梯', '填色',
    '波形高度', '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣（2 條向內時是兩條線的中心）之間空間的百分比', '光暈',
    '兩條時：頻帶滿刻度時的高度是視窗高度的一半乘以這個百分比，兩條高度相同；空間不夠時以空間較小的那條為準',
    '不透明度', '流動速度', '動畫速度', '回落柔和度',
  ];
  const removed = ['兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。', '關閉時只畫一條細線', '填滿方向', '中心填色', '邊緣到中間', '波形 1', '波形 2', '波形上下擺動的幅度，占視窗高度的百分比',
    '填色方向', '水平波形', '橫向的一到兩條波形，跟著音樂擺動', '從視窗上下邊緣填到兩條線，中間留空', '波形線以上，填到視窗最上緣', '波形線以下，填到視窗最下緣', '波形 1（左聲道）', '波形 2（右聲道）', '頻帶滿刻度時，波形離基準線的高度，占視窗高度的百分比',
    '兩條線之間的距離，占視窗寬度的百分比',
    // The orientation row's old name (now 波形方向; the peak row is 波峰方向).
    '方向',
    // The position hints from when 0 % was always the top (vertical: the right) edge.
    '0% 在視窗最上方，100% 在最下方；2 條時是兩條線的中心', '0% 在視窗最右側，100% 在最左側；2 條時是兩條線的中心',
    // The big cards' hints, the 填滿 switch and the hints of the two checkboxes and of the sliders only this tab used
    // (回落柔和度 keeps its hint string: the RGB tab still shows it; the RGB tab's own 聲音靈敏度 was removed later).
    '聲音靈敏度', '越高，小聲也有明顯的變化',
    '頻率由左到右排列，波峰朝上', '頻率由上到下排列，波峰朝右', '翻轉', '關閉時低頻在左（水平）或上（垂直）；打開後低頻改在右或下', '2 條', '畫左右混合的一條波形', '第 1 條畫左聲道、第 2 條畫右聲道',
    '填滿', '關閉時只畫細線', '填色方式', '邊緣到中心', '中心', '靠視窗邊緣最濃，往波形線漸淡', '靠波形線最濃，往視窗邊緣漸淡', '從視窗兩側邊緣填到兩條線，中間留空', '兩條線之間填色',
    '波形線上方填色，填到視窗最上緣', '波形線下方填色，填到視窗最下緣', '波形線右側填色，填到視窗最右緣', '波形線左側填色，填到視窗最左緣',
    '在視窗最左側顯示頻率（Hz）的對數刻度', '在視窗最底部顯示頻率（Hz）的對數刻度',
    '粒子飄動、光環旋轉、波形顏色流動的快慢', '越高越清楚，越低越淡',
    // The removed colour choice, the removed bars shape and the removed line-width slider.
    '文字色', '柱狀', '線條粗細',
    // The removed fill side (填色位置) and the old height hint.
    '填色位置', '上方', '下方', '右側', '左側', '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣之間空間的百分比',
    // The removed shading choice of 填色 (now one checkbox).
    '不填', '靠線濃', '靠邊濃'];
  for (const language of ['en', 'ja', 'zh-CN']) {
    const catalog = JSON.parse(readFileSync(new URL(`../src/lib/i18n/${language}.json`, import.meta.url), 'utf8'));
    for (const text of strings) assert.ok(typeof catalog[text] === 'string' && catalog[text].length > 0, `${language}: ${text}`);
    for (const text of removed) assert.ok(!(text in catalog), `${language}: ${text} should be gone`);
  }
});

test('frequency scale: the labels sit at the centre of their band on the drawing\'s x scale (shared vectors with Rust)', async () => {
  const { WAVEFORM_SCALE_FREQUENCIES, WAVEFORM_SCALE_HIGH_HZ, WAVEFORM_SCALE_LOW_HZ, frequencyScaleLabels } = await import('../src/lib/waveform-visualizer.js');
  const vectors = JSON.parse(readFileSync(new URL('./fixtures/visualizer-vectors.json', import.meta.url), 'utf8'));
  assert.equal(WAVEFORM_SCALE_LOW_HZ, vectors.lowHz, 'Rust LOW_HZ');
  assert.equal(WAVEFORM_SCALE_HIGH_HZ, vectors.highHz, 'Rust HIGH_HZ');
  assert.equal(vectors.bands, 48);
  assert.deepEqual([...WAVEFORM_SCALE_FREQUENCIES], vectors.frequencyScaleLabels);
  const text = ['100', '250', '500', '1k', '2k', '4k', '8k', '16k'];
  for (const { sampleRate, high, leftPercent } of vectors.frequencyScale) {
    assert.equal(high, Math.min(vectors.highHz, sampleRate / 2), `${sampleRate}`);
    const labels = frequencyScaleLabels(high);
    const expected = leftPercent.flatMap((left, index) => (left === null ? [] : [{ label: text[index], left }]));
    assert.deepEqual(labels.map((entry) => entry.label), expected.map((entry) => entry.label), `${sampleRate}`);
    labels.forEach((entry, index) => assert.ok(Math.abs(entry.leftPercent - expected[index].left) < 1e-4, `${sampleRate} ${entry.label} ${entry.leftPercent}`));
  }
  // 1 kHz at 44.1 kHz: band index 48 ln(1000/60) / ln(20000/60) - 0.5 = 22.747, x = 22.747 / 47.
  assert.ok(Math.abs(frequencyScaleLabels(20000)[3].leftPercent - 48.3973) < 1e-4);
  // An unusable high edge is HIGH_HZ; a tiny one is twice LOW (Rust band_high_hz).
  for (const bad of [undefined, null, Number.NaN, 0, -1, 'x']) assert.deepEqual(frequencyScaleLabels(/** @type {any} */ (bad)), frequencyScaleLabels(20000), String(bad));
  assert.deepEqual(frequencyScaleLabels(50), frequencyScaleLabels(120));
});

test('frequency scale: rendered by the waveform component next to its canvas, only while it draws, with the shared tokens', () => {
  assert.match(component, /const scaleLabels = \$derived\(frequencyScaleLabels\(highHz, values\.orientation, values\.flip\)\);/);
  assert.match(component, /const shownScaleLabels = \$derived\(frequencyScaleLabelsInside\(scaleLabels, scaleBox\)\);/);
  assert.match(component, /\{#snippet scaleLabelSpans\(\)\}\s*\{#each shownScaleLabels as entry \(entry\.label\)\}\s*<span\s+style:left=\{entry\.leftPercent === null \? null : `\$\{entry\.leftPercent\}%`\}\s+style:top=\{entry\.topPercent === null \? null : `\$\{entry\.topPercent\}%`\}\s*>\{entry\.label\}<\/span>\s*\{\/each\}\s*\{\/snippet\}/);
  // Horizontal: one row at the bottom; vertical: the same labels in a left column and a right column (one snippet,
  // rendered twice; only the first, always-present element is measured).
  const scaleMarkup = component.slice(component.indexOf('{#if active && values.frequencyScale}'), component.indexOf('<style>'));
  assert.match(scaleMarkup, /^\{#if active && values\.frequencyScale\}\s*<div bind:this=\{scaleElement\} class="waveform-frequency-scale" class:is-vertical=\{values\.orientation === 'vertical'\} aria-hidden="true">\s*\{@render scaleLabelSpans\(\)\}\s*<\/div>\s*\{#if values\.orientation === 'vertical'\}\s*(<!--[^>]*-->\s*)?<div class="waveform-frequency-scale is-vertical is-right" aria-hidden="true">\s*\{@render scaleLabelSpans\(\)\}\s*<\/div>\s*\{\/if\}\s*\{\/if\}\s*$/);
  assert.equal(scaleMarkup.match(/\{@render scaleLabelSpans\(\)\}/g)?.length, 2, 'the label list is rendered exactly twice');
  assert.equal(component.match(/bind:this=\{scaleElement\}/g)?.length, 1, 'only one column is measured');
  assert.equal(component.match(/new ResizeObserver/g)?.length, 1, 'one ResizeObserver');
  // The visible band is measured from the element's own CSS (padding, line height), on appearance and resize.
  for (const part of ['height: element.clientHeight', 'parseFloat(style.paddingTop)', 'parseFloat(style.paddingBottom)', 'parseFloat(style.lineHeight)', 'new ResizeObserver(measure)', 'observer.disconnect()']) {
    assert.ok(component.includes(part), part);
  }
  const style = component.slice(component.indexOf('.waveform-frequency-scale {'));
  assert.match(style, /bottom: calc\(var\(--android-safe-bottom\) \+ var\(--space-4\)\);/);
  assert.match(style, /font-size: var\(--font-caption\);/);
  assert.match(style, /color: var\(--muted\);/);
  assert.match(style, /font-variant-numeric: tabular-nums;/);
  assert.match(style, /pointer-events: none;/);
  assert.match(style, /transform: translateX\(-50%\);/);
  assert.match(component, /highHz = next;/, 'the high edge comes from the visualizer-bands event');
  assert.match(app, /checked=\{wave\.frequencyScale\}[\s\S]*?updateVisualizerStyleValues\(\{ frequencyScale: event\.currentTarget\.checked \}, true\)[\s\S]*?<strong>頻率刻度<\/strong>/);
  // Vertical: a column at the left edge over the whole height; its padding (the shared variables, no pixel literal) is
  // the visible band below the title bar / status bar and above the bottom system bar.
  const vertical = style.slice(style.indexOf('.waveform-frequency-scale.is-vertical {'));
  assert.match(vertical, /\.waveform-frequency-scale\.is-vertical \{\s*top: 0;\s*right: auto;\s*bottom: 0;\s*left: calc\(var\(--android-safe-left\) \+ var\(--space-4\)\);\s*height: auto;\s*padding-top: calc\(var\(--window-titlebar-height\) \+ var\(--android-safe-top\) \+ var\(--space-4\)\);\s*padding-bottom: calc\(var\(--android-safe-bottom\) \+ var\(--space-4\)\);\s*\}/);
  assert.match(vertical, /\.waveform-frequency-scale\.is-vertical span \{\s*bottom: auto;\s*left: 0;\s*transform: translateY\(-50%\);\s*\}/);
  // The right column only overrides the side and the alignment; every other property comes from the shared rules.
  assert.match(vertical, /\.waveform-frequency-scale\.is-vertical\.is-right \{\s*right: calc\(var\(--android-safe-right\) \+ var\(--space-4\)\);\s*left: auto;\s*\}/);
  assert.match(vertical, /\.waveform-frequency-scale\.is-vertical\.is-right span \{\s*right: 0;\s*left: auto;\s*\}/);
  assert.equal(style.match(/\.waveform-frequency-scale[^{]*\{/g)?.length, 6, 'no duplicated rule block for the right column');
  assert.ok(!/\d\s*px/.test(style), 'no pixel literal in the scale rules');
});

test('frequency scale: one function for both orientations; the flip mirrors the place like the shader', async () => {
  const { frequencyScaleLabels } = await import('../src/lib/waveform-visualizer.js');
  const base = frequencyScaleLabels(20000);
  assert.deepEqual(base, frequencyScaleLabels(20000, 'horizontal', false), 'the defaults are horizontal, not flipped');
  for (const entry of base) assert.equal(entry.topPercent, null, entry.label);
  const flipped = frequencyScaleLabels(20000, 'horizontal', true);
  const vertical = frequencyScaleLabels(20000, 'vertical', false);
  const verticalFlipped = frequencyScaleLabels(20000, 'vertical', true);
  base.forEach((entry, index) => {
    assert.ok(Math.abs(flipped[index].leftPercent - (100 - entry.leftPercent)) < 1e-9, entry.label);
    assert.equal(flipped[index].topPercent, null);
    assert.equal(vertical[index].leftPercent, null);
    assert.ok(Math.abs(vertical[index].topPercent - entry.leftPercent) < 1e-9, 'vertical: low bands at the top');
    assert.ok(Math.abs(verticalFlipped[index].topPercent - (100 - entry.leftPercent)) < 1e-9, 'vertical flipped: low bands at the bottom');
  });
  // 1 kHz: 48.3973 % from the left / the top, 51.6027 % when flipped.
  assert.ok(Math.abs(verticalFlipped[3].topPercent - (100 - 48.3973)) < 1e-4);
  // Inside the visible band: a vertical label is shown only when it lies wholly inside; it is never moved.
  const { frequencyScaleLabelsInside } = await import('../src/lib/waveform-visualizer.js');
  const box = { height: 300, top: 48, bottom: 16, label: 18 };
  // 300 px high: 100 Hz centred at 23.8 px reaches above 48 + 9; 16k at 291.4 px reaches below 284 - 9.
  assert.deepEqual(frequencyScaleLabelsInside(vertical, box).map((entry) => entry.label), ['250', '500', '1k', '2k', '4k', '8k']);
  assert.deepEqual(frequencyScaleLabelsInside(verticalFlipped, box).map((entry) => entry.label), ['250', '500', '1k', '2k', '4k'], 'flipped: 8k and 16k under the title bar, 100 Hz at 276.2 px reaches below');
  for (const entry of frequencyScaleLabelsInside(vertical, box)) assert.equal(entry, vertical.find((other) => other.label === entry.label), 'the same object, not moved');
  assert.deepEqual(frequencyScaleLabelsInside(vertical, { height: 1000, top: 48, bottom: 16, label: 18 }), vertical, 'a tall window shows them all');
  assert.deepEqual(frequencyScaleLabelsInside(base, box), base, 'horizontal labels pass through');
  assert.deepEqual(frequencyScaleLabelsInside(vertical, { height: 0, top: 0, bottom: 0, label: 0 }), vertical, 'not measured yet');
  // At 32 kHz the 16k label is left out in every orientation.
  for (const [orientation, flip] of [['horizontal', false], ['horizontal', true], ['vertical', false], ['vertical', true]]) {
    assert.ok(!frequencyScaleLabels(16000, /** @type {any} */ (orientation), flip).some((entry) => entry.label === '16k'), `${orientation} ${flip}`);
  }
});

// ---- Thin lines: the low-resolution glow (ADR 0059, "Thin lines: a low-resolution glow") ----
const FORMATS = [WAVEFORM_GLOW_FIELD_SIGNED, WAVEFORM_GLOW_FIELD_EXP];
const SHIPPED_LIB = WAVEFORM_FRAGMENT_SHADER.slice(0, WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));
const SHIPPED_MAIN = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf('void main(){'));
/** A function of a derived shader, from its signature to the closing brace at the start of a line. */
const functionOf = (source, signature) => {
  assert.equal(source.split(signature).length - 1, 1, signature);
  const body = source.slice(source.indexOf(signature));
  return body.slice(0, body.indexOf('\n}') + 2);
};
const mainOf = (source) => source.slice(source.lastIndexOf('void main(){'));

test('glow helpers: replaceOnce replaces exactly one hit and throws on none or several', () => {
  assert.equal(replaceOnce('a b c', 'b', 'x'), 'a x c');
  assert.equal(replaceOnce('a $& c', '$&', 'y'), 'a y c', 'no replacement patterns');
  assert.equal(replaceOnce('a b', 'b', '$&$&'), 'a $&$&', 'the replacement is literal');
  assert.throws(() => replaceOnce('a b c', 'z', 'x'), /expected one 'z', found 0/);
  assert.throws(() => replaceOnce('b b', 'b', 'x'), /expected one 'b', found 2/);
  assert.throws(() => replaceOnce('abc', '', 'x'), /found 0/);
  assert.equal(shippedShaderFunction('float segDist('), shaderFunction('float segDist('));
  assert.throws(() => shippedShaderFunction('float noSuchFunction('), /no single/);
  assert.throws(() => shippedShaderFunction('band('), /no single/, 'a name used more than once is not a signature');
});

test('glow helpers: the field is 1/4 of the canvas per axis (8-bit fallback 1/2), rounded up, at least 2 x 2; one strip column per grid step', () => {
  assert.deepEqual({ ...WAVEFORM_GLOW_FACTORS }, { signed: 4, exp: 2 });
  assert.deepEqual(waveformGlowFieldSize(748, 1654, WAVEFORM_GLOW_FIELD_SIGNED), { width: 187, height: 414 });
  assert.deepEqual(waveformGlowFieldSize(1654, 748, WAVEFORM_GLOW_FIELD_SIGNED), { width: 414, height: 187 });
  assert.deepEqual(waveformGlowFieldSize(748, 1654, WAVEFORM_GLOW_FIELD_EXP), { width: 374, height: 827 });
  assert.deepEqual(waveformGlowFieldSize(1, 3, WAVEFORM_GLOW_FIELD_SIGNED), { width: 2, height: 2 });
  // Grid steps of 2·dpr along the frequency axis (the width; vertical: the height), rounded up so the last pixel is covered.
  assert.equal(waveformStripColumns(748, 1654, 2, 0), 187);
  assert.equal(waveformStripColumns(748, 1654, 2, 1), 414);
  assert.equal(waveformStripColumns(1654, 748, 2, false), 414);
  assert.equal(waveformStripColumns(1001, 10, 1.5, 0), 334);
  assert.equal(waveformStripColumns(0, 0, 1, 0), 1);
});

test('glow shaders: built from the shipped text, so the polyline, the distances and every constant are the shipped ones', () => {
  for (const format of FORMATS) {
    const shaders = WAVEFORM_GLOW_SHADERS[format];
    assert.deepEqual(Object.keys(shaders), ['field', 'composite', 'stripVertex', 'stripFragment'], format);
    for (const key of ['field', 'composite', 'stripFragment']) {
      assert.ok(shaders[key].startsWith(SHIPPED_LIB), `${format} ${key} starts with the shipped declarations and functions`);
      assert.equal(shaders[key].split('void main(){').length - 1, 1, `${format} ${key}: one main`);
    }
    assert.ok(shaders.stripVertex.startsWith(SHIPPED_LIB.replace('out vec4 outColor;', '')), `${format} strip vertex: the shipped text without the fragment output`);
    assert.doesNotMatch(shaders.stripVertex, /\bout vec4 outColor;/);
    const shippedLines = SHIPPED_MAIN.split('\n').filter((line) => /vec3 c = max\(uA, uB\)|float e = 0\.25|float glow = 0\.35|float r = max\(2\.2|res = uVertical|float x = uVertical|float y = uVertical|if \(uFlip > 0\.5\) x = res\.x - x;/.test(line));
    assert.equal(shippedLines.length, 8);
    for (const [key, source] of Object.entries(shaders)) {
      // The reach and the frame mapping are the shipped lines of main.
      for (const line of shippedLines) assert.ok(source.includes(line), `${format} ${key}: ${line.trim()}`);
      assert.match(source, new RegExp(`const float GLOW_FACTOR = ${WAVEFORM_GLOW_FACTORS[format]}\\.0;`), `${format} ${key}: its factor`);
      // Every uniform it uses is declared and looked up by the component.
      for (const [, name] of source.matchAll(/\b(u[A-Z]\w*)\b/g)) {
        assert.ok(WAVEFORM_GLOW_UNIFORMS.includes(name), `${format} ${key}: ${name} is in WAVEFORM_GLOW_UNIFORMS`);
        assert.match(source, new RegExp(`uniform [^;]*\\b${name}\\b`), `${format} ${key}: ${name} declared`);
      }
      // Every smoothstep after the shipped functions is the shipped core with its defined edge order.
      for (const [call] of source.slice(SHIPPED_LIB.length - 1).matchAll(/smoothstep\([^;]*?\)/g)) assert.equal(call, 'smoothstep(0.4 * uDpr, 2.2 * uDpr, d)');
    }
    for (const key of ['composite', 'stripFragment']) {
      // The shipped colour, core and glow terms and early-exit test.
      assert.match(functionOf(shaders[key], 'vec4 shade(float strength, float x){'), /float t = 0\.5 \+ 0\.5 \* sin\(x \/ res\.x \* 9\.4248 \+ uFlow\);\s*vec3 col = mix\(uA, uB, t\) \* \(1\.0 \+ uBeat \* 0\.6\);\s*float a = clamp\(strength, 0\.0, 1\.0\) \* uOpacity;\s*return vec4\(col \* a, a\);/);
      assert.match(shaders[key], /float coreOf\(float d\)\{ return 1\.0 - smoothstep\(0\.4 \* uDpr, 2\.2 \* uDpr, d\); \}/);
      assert.match(shaders[key], /float glowOf\(float d\)\{ return exp\(-d \/ \(14\.0 \* uDpr\)\); \}/);
      assert.match(mainOf(shaders[key]), /bool n0 = swingGap\(0, f\.y\) < r;\s*bool n1 = uTwo > 0\.5 && swingGap\(1, f\.y\) < r;/);
      assert.match(shaders[key], /uniform sampler2D uGlowTex;/);
    }
    // The field pass never samples the texture it renders to (no feedback loop).
    assert.doesNotMatch(shaders.field, /uGlowTex/);
    assert.match(mainOf(shaders.field), /frameOf\(gl_FragCoord\.xy \* GLOW_FACTOR\)/);
    assert.match(mainOf(shaders.field), /float r = reach\(\) \+ 1\.5 \* GLOW_FACTOR;/);
    // The composite: transparent past the reach, the glow of both lines with the shipped 0.35 * uGlow.
    assert.match(mainOf(shaders.composite), /if \(!n0 && !n1\) \{ outColor = vec4\(0\.0\); return; \}\s*vec2 E = glowE\(f, n0, n1\);\s*outColor = shade\(\(E\.x \+ E\.y\) \* 0\.35 \* uGlow, f\.x\);/);
    // The strip box: instance = line * uCols + column, neighbour vertices n - K .. n + 1 + K, the reach plus 1 pixel.
    const strip = mainOf(shaders.stripVertex);
    assert.match(strip, /int k = gl_InstanceID >= cols \? 1 : 0;\s*int n = gl_InstanceID - k \* cols;/);
    assert.match(strip, /int K = int\(ceil\(R \/ s\)\);/);
    assert.match(strip, /for \(int m = -K; m <= K \+ 1; m\+\+\) \{ float y = curveY\(k, float\(n \+ m\) \* s\);/);
    assert.match(strip, /lo -= R \+ 1\.0;\s*hi \+= R \+ 1\.0;/);
    assert.match(strip, /if \(uFlip > 0\.5\) fx = res\.x - fx;\s*vec2 top = uVertical > 0\.5 \? vec2\(uRes\.x - fy, fx\) : vec2\(fx, fy\);/);
  }
  // signed: the strip covers only the core; the glow comes from the field everywhere (also on the strip).
  const signed = WAVEFORM_GLOW_SHADERS.signed;
  assert.match(mainOf(signed.stripVertex), /float R = 2\.2 \* uDpr;/);
  assert.match(mainOf(signed.stripFragment), /vec2 E = uGlow > 0\.0 \? glowE\(f, n0, n1\) : vec2\(0\.0\);\s*if \(n0\) strength = coreOf\(coreDist\(0, f\)\) \+ E\.x \* 0\.35 \* uGlow;\s*if \(n1\) strength \+= coreOf\(coreDist\(1, f\)\) \+ E\.y \* 0\.35 \* uGlow;/);
  assert.equal(WAVEFORM_GLOW_KINK, 0.15);
  assert.match(signed.composite, /const float GLOW_KINK = 0\.15;/);
  const glowE = functionOf(signed.composite, 'vec2 glowE(vec2 f, bool n0, bool n1){');
  assert.match(glowE, /ivec2 a = clamp\(ivec2\(floor\(u\)\), ivec2\(0\), textureSize\(uGlowTex, 0\) - 2\), b = a \+ 1;/);
  assert.match(glowE, /bool edge = t\.x < 0\.0 \|\| t\.y < 0\.0 \|\| t\.x > 1\.0 \|\| t\.y > 1\.0;/);
  assert.match(glowE, /if \(n0\) E\.x = edge \|\| hi\.y - lo\.y > GLOW_KINK \? glowOf\(lineDists\(0, f\.x, f\.y\)\.y\) : glowOf\(abs\(v\.x\)\);/);
  assert.match(glowE, /if \(n1\) E\.y = edge \|\| hi\.w - lo\.w > GLOW_KINK \? glowOf\(lineDists\(1, f\.x, f\.y\)\.y\) : glowOf\(abs\(v\.z\)\);/);
  assert.match(mainOf(signed.field), /vec4 w = vec4\(1e4, 0\.0, 1e4, 0\.0\);/, 'a line out of reach is far, not 0');
  // exp: the strip computes the whole line exactly, a margin of field texels past the core.
  const exp = WAVEFORM_GLOW_SHADERS.exp;
  assert.equal(WAVEFORM_EXP_STRIP_MARGIN, 4);
  assert.match(mainOf(exp.stripVertex), /float R = 2\.2 \* uDpr \+ \(uGlow > 0\.0 \? 4\.0 \* GLOW_FACTOR : 0\.0\);/);
  assert.match(mainOf(exp.stripFragment), /if \(n0\) \{ vec2 d = lineDists\(0, f\.x, f\.y\); strength = coreOf\(d\.x\) \+ glowOf\(d\.y\) \* 0\.35 \* uGlow; \}/);
  assert.doesNotMatch(mainOf(exp.stripFragment), /glowE\(/);
  assert.deepEqual(WAVEFORM_GLOW_UNIFORMS.slice(0, WAVEFORM_UNIFORMS.length), [...WAVEFORM_UNIFORMS]);
  assert.deepEqual(WAVEFORM_GLOW_UNIFORMS.slice(WAVEFORM_UNIFORMS.length), ['uGlowTex', 'uCols']);
});

test('glow shaders: the nearest-point loops are the shipped curveDist / stepsDist with checked one-hit changes', () => {
  const near = WAVEFORM_GLOW_SHADERS.signed.field;
  const undo = (source, pairs) => pairs.reduce((text, [from, to]) => replaceOnce(text, from, to), source);
  assert.equal(undo(functionOf(near, 'vec2 curveNear('), [
    ['vec2 curveNear(', 'float curveDist('],
    ['vec2 best = vec2(1e9, 0.0);', 'float best = 1e9;'],
    ['if (n > n0) best = nearer(best, q, prev, v);', 'if (n > n0) best = min(best, segDist(q, prev, v));'],
  ]), shaderFunction('float curveDist('));
  assert.equal(undo(functionOf(near, 'vec2 stepsNear('), [
    ['vec2 stepsNear(', 'float stepsDist('],
    ['vec2 best = vec2(1e9, 0.0);', 'float best = 1e9;'],
    ['{ float d = length(vec2(max(max(ax - q.x, q.x - bx), 0.0), q.y - yi)); if (d < best.x) best = vec2(d, clamp(q.x, ax, bx)); }', 'best = min(best, length(vec2(max(max(ax - q.x, q.x - bx), 0.0), q.y - yi)));'],
    ['if (a > n0) best = nearer(best, q, prev, vec2(ax, yi));', 'if (a > n0) best = min(best, segDist(q, prev, vec2(ax, yi)));'],
  ]), shaderFunction('float stepsDist('));
  // nearer is segDist plus the x of the nearest point.
  assert.match(near, /vec2 nearer\(vec2 best, vec2 p, vec2 a, vec2 b\)\{ vec2 pa = p - a, ba = b - a; float h = clamp\(dot\(pa, ba\) \/ dot\(ba, ba\), 0\.0, 1\.0\); float d = length\(pa - ba \* h\);/);
  // The distances: the shipped windows (core c - 2 .. c + 3, the glow narrowed inside ±24).
  for (const format of FORMATS) {
    const source = WAVEFORM_GLOW_SHADERS[format].composite;
    assert.match(functionOf(source, 'vec2 lineDists('), /int a = max\(c - 24, int\(floor\(\(x - best\) \/ s\)\)\), b = min\(c \+ 24, int\(ceil\(\(x \+ best\) \/ s\)\)\);/);
    assert.match(functionOf(source, 'float coreDist('), /stepsDist\(k, q, s, c - 2, c \+ 3\) : curveDist\(k, q, s, c - 2, c \+ 3\)/);
  }
});

test('the component: thin lines in three passes over a glow field, fills on the one full-window program, nothing allocated per frame', () => {
  // Capability detection, not a platform branch: half floats when an extension allows rendering to them.
  assert.match(component, /context\.getExtension\('EXT_color_buffer_float'\) \|\| context\.getExtension\('EXT_color_buffer_half_float'\)/);
  assert.match(component, /halfFloat \? \[WAVEFORM_GLOW_FIELD_SIGNED, WAVEFORM_GLOW_FIELD_EXP\] : \[WAVEFORM_GLOW_FIELD_EXP\]/);
  assert.ok(!/isAndroidPlatform|isWindowsPlatform|runtimePlatform|navigator\./.test(component), 'no platform branch');
  // The field texture: RGBA16F half floats or the RG8 fallback; an incomplete framebuffer steps down.
  const allocate = component.slice(component.indexOf('function allocateGlowField('), component.indexOf('function applySize('));
  assert.match(allocate, /context\.RGBA16F, fieldWidth, fieldHeight, 0, context\.RGBA, context\.HALF_FLOAT, null/);
  assert.match(allocate, /context\.RG8, fieldWidth, fieldHeight, 0, context\.RG, context\.UNSIGNED_BYTE, null/);
  assert.match(allocate, /checkFramebufferStatus\(context\.FRAMEBUFFER\) === context\.FRAMEBUFFER_COMPLETE/);
  assert.match(allocate, /if \(signed\) \{\s*try \{ next = linkGlow\(context, WAVEFORM_GLOW_FIELD_EXP\); \}/);
  assert.match(allocate, /const size = waveformGlowFieldSize\(canvasWidth, canvasHeight, resources\.glow\.format\);/);
  // Rebuilt only on a size change (or for a new context).
  const applySize = component.slice(component.indexOf('function applySize('), component.indexOf('// ---- Bands and the frame loop'));
  assert.match(applySize, /if \(resized \|\| fieldAllocatedFor !== resources\) \{\s*allocateGlowField\(context, resources\);/);
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop'));
  assert.ok(!/texImage2D|allocateGlowField|createTexture|createFramebuffer|createProgram|linkGlow/.test(frame), 'no GL resource is made per frame');
  assert.equal((frame.match(/texSubImage2D/g) ?? []).length, 1, 'one band upload per frame');
  // Fills (or no glow programs): the full program; thin lines: field + composite when there is a glow, then the strips.
  assert.match(frame, /if \(settingUniforms\.fill \|\| !glow\) \{\s*\/\/[^\n]*\n\s*usePass\(context, resources\.full, beat\);\s*context\.drawArrays\(context\.TRIANGLES, 0, 3\);\s*return;/);
  assert.match(frame, /if \(settingUniforms\.glow > 0\) \{[\s\S]*?bindFramebuffer\(context\.FRAMEBUFFER, resources\.framebuffer\);\s*context\.viewport\(0, 0, fieldWidth, fieldHeight\);\s*usePass\(context, glow\.field, beat\);\s*context\.drawArrays\(context\.TRIANGLES, 0, 3\);\s*context\.bindFramebuffer\(context\.FRAMEBUFFER, null\);\s*context\.viewport\(0, 0, canvasWidth, canvasHeight\);\s*usePass\(context, glow\.composite, beat\);\s*context\.drawArrays\(context\.TRIANGLES, 0, 3\);/);
  assert.match(frame, /usePass\(context, glow\.strip, beat\);\s*context\.drawArraysInstanced\(context\.TRIANGLES, 0, 6, stripInstances\);/);
  assert.match(frame, /const columns = waveformStripColumns\(canvasWidth, canvasHeight, canvasRatio, settingUniforms\.vertical\);\s*stripInstances = columns \* \(settingUniforms\.two \? 2 : 1\);/);
  assert.match(frame, /context\.uniform1f\(glow\.strip\.uniforms\.uCols, columns\);/);
  // No vertex buffers: one empty vertex array; no blending (the strips overwrite the composite).
  assert.match(component, /vertexArray = context\.createVertexArray\(\);/);
  assert.match(component, /context\.bindVertexArray\(vertexArray\);/);
  assert.ok(!/createBuffer|vertexAttribPointer/.test(component), 'no vertex buffer');
  assert.match(component, /context\.disable\(context\.BLEND\);/);
  assert.ok(!/enable\(context\.BLEND\)|blendFunc/.test(component));
  // Fixed texture units: bands 0, the field 1.
  assert.match(component, /context\.uniform1i\(uniforms\.uBands, 0\);\s*if \(uniforms\.uGlowTex\) context\.uniform1i\(uniforms\.uGlowTex, 1\);/);
  // Context loss forgets every resource; the restored context builds them all again (initGl).
  for (const handler of ['function handleContextLost(', 'function handleContextRestored(']) {
    const body = component.slice(component.indexOf(handler), component.indexOf('\n  }', component.indexOf(handler)));
    assert.match(body, /gl = null;\s*built = null;/, handler);
  }
  assert.match(component, /if \(gl && built && !gl\.isContextLost\(\)\) return true;/);
  // A failed setup deletes what it made.
  const setupCatch = component.slice(component.indexOf("console.warn('[waveform] WebGL 2 setup failed'"), component.indexOf('function handleContextLost('));
  for (const call of ['deleteGlow(context, glow)', 'deleteProgram(full.program)', 'deleteTexture(bands)', 'deleteTexture(glowTexture)', 'deleteFramebuffer(framebuffer)', 'deleteVertexArray(vertexArray)']) assert.ok(setupCatch.includes(call), call);
  // No new settings or storage.
  assert.ok(!/localStorage|sessionStorage|indexedDB|setVisualizerSettings/.test(component));
});
