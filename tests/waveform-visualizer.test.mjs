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
  VISUALIZER_LINE_WIDTH_PERCENT_MAX,
  VISUALIZER_LINE_WIDTH_PERCENT_MIN,
  VISUALIZER_STYLE_KEYS,
  VISUALIZER_WAVE_SHAPES,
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
  WAVEFORM_SHAPE_BARS,
  WAVEFORM_SHAPE_CURVE,
  WAVEFORM_SHAPE_STEPS,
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

test('waveform defaults: the shared fixture, one filled lane at the centre 50 %, two lanes 50 % apart (rest lines 25 and 75)', () => {
  assert.deepEqual(defaults, fixture.defaults.waveform);
  assert.deepEqual(defaults, {
    heightPercent: 18, speedPercent: 100, sensitivityPercent: 100, opacityPercent: 85, smoothingPercent: 60,
    laneCount: 1, fill: true, fillStyle: 'center', fillDirection: 'down', positionPercent: 50, gapPercent: 50,
    frequencyScale: false, orientation: 'horizontal', flip: false,
    shape: 'curve', lineWidthPercent: 100, glowPercent: 100,
  });
  assert.deepEqual(fixture.styleKeys.waveform, ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'laneCount', 'fill', 'fillStyle', 'fillDirection', 'positionPercent', 'gapPercent', 'frequencyScale', 'orientation', 'flip', 'shape', 'lineWidthPercent', 'glowPercent']);
  assert.deepEqual(fixture.orientations, ['horizontal', 'vertical']);
  assert.deepEqual(fixture.shapes, ['curve', 'bars', 'steps']);
  assert.deepEqual([...VISUALIZER_WAVE_SHAPES], fixture.shapes);
  // The colour is always the gradient: there is no colour choice.
  assert.equal(fixture.colorModes, undefined);
  assert.ok(!('colorMode' in defaults) && !VISUALIZER_STYLE_KEYS.waveform.includes('colorMode'));
  assert.deepEqual(fixture.ranges.lineWidthPercent, [25, 400]);
  assert.deepEqual([VISUALIZER_LINE_WIDTH_PERCENT_MIN, VISUALIZER_LINE_WIDTH_PERCENT_MAX], fixture.ranges.lineWidthPercent);
  assert.deepEqual(fixture.ranges.glowPercent, [0, 200]);
  assert.deepEqual([VISUALIZER_GLOW_PERCENT_MIN, VISUALIZER_GLOW_PERCENT_MAX], fixture.ranges.glowPercent);
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS.waveform)), fixture.styleKeys.waveform);
  assert.equal(fixture.laneKeys, undefined, 'no per-lane settings any more');
  assert.deepEqual(fixture.fillStyles, ['center', 'edge']);
  assert.deepEqual(fixture.fillDirections, ['up', 'down']);
  assert.deepEqual(fixture.ranges.heightPercent, [1, 100]);
  assert.deepEqual(fixture.ranges.positionPercent, [0, 100]);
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
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up', positionPercent: 40, gapPercent: 30,
    frequencyScale: true, orientation: 'vertical', flip: true,
    shape: 'bars', lineWidthPercent: 250, glowPercent: 150, colorMode: 'accent',
  });
  assert.ok(!('colorMode' in stored), 'a stored colorMode (the removed colour choice) is ignored');
  assert.deepEqual(stored, {
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up', positionPercent: 40, gapPercent: 30,
    frequencyScale: true, orientation: 'vertical', flip: true,
    shape: 'bars', lineWidthPercent: 250, glowPercent: 150,
  });
  // The shape is one of its names; anything else is the default (like Rust).
  for (const shape of VISUALIZER_WAVE_SHAPES) assert.equal(wave({ shape }).shape, shape);
  for (const shape of ['dots', 'Bars', 1, null, {}, ['bars']]) assert.equal(wave({ shape }).shape, 'curve', JSON.stringify(shape));
  // The line thickness (25..400) and the glow (0..200) are rounded and clamped; a value that is no number is the default 100.
  const look = (lineWidthPercent, glowPercent) => { const w = wave({ lineWidthPercent, glowPercent }); return [w.lineWidthPercent, w.glowPercent]; };
  assert.deepEqual(look(0, -5), [25, 0]);
  assert.deepEqual(look(24.4, 0), [25, 0]);
  assert.deepEqual(look(400.4, 200.4), [400, 200]);
  assert.deepEqual(look(100000, 900), [400, 200]);
  assert.deepEqual(look(33.6, 12.6), [34, 13]);
  assert.deepEqual(look('thick', null), [100, 100]);
  assert.deepEqual(look(Number.NaN, {}), [100, 100]);
  // The frequency scale is a boolean; anything else is the default (like Rust).
  for (const frequencyScale of ['yes', 1, null, {}]) assert.equal(wave({ frequencyScale }).frequencyScale, false, JSON.stringify(frequencyScale));
  // The orientation is one of its two names and the flip a boolean; anything else is the default (like Rust).
  for (const orientation of ['diagonal', 'Vertical', 1, null, {}]) assert.equal(wave({ orientation }).orientation, 'horizontal', JSON.stringify(orientation));
  for (const flip of ['yes', 1, null, {}]) assert.equal(wave({ flip }).flip, false, JSON.stringify(flip));
  const clamped = wave({
    heightPercent: 500, speedPercent: 1, sensitivityPercent: 0, opacityPercent: 900, smoothingPercent: -4, laneCount: 9,
    positionPercent: 400, gapPercent: 101,
  });
  assert.deepEqual([clamped.heightPercent, clamped.speedPercent, clamped.sensitivityPercent, clamped.opacityPercent, clamped.smoothingPercent], [100, 10, 1, 100, 0]);
  assert.deepEqual([clamped.positionPercent, clamped.gapPercent], [100, 100]);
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
  assert.deepEqual(legacy, { ...defaults, positionPercent: 10, gapPercent: 15 }, 'one lane: lane 1\'s line; gap |10 - 25|');
  assert.ok(!('lanes' in legacy), 'the old lanes are not kept');
  // Old lanes that hold no usable line give the old defaults 75 and 25 (two lanes: centre 50, gap 50).
  for (const lanes of ['x', {}, [], [1, null], [{ positionPercent: 'top' }, 'x']]) {
    const bad = wave({ heightPercent: 'tall', laneCount: 2, fill: 1, fillStyle: 'x', fillDirection: 3, lanes });
    assert.deepEqual(bad, { ...defaults, laneCount: 2 }, JSON.stringify(lanes));
  }
});

test('a file with a rest line per lane is read as centre and gap so the picture does not jump (like Rust)', () => {
  const read = (laneCount, lanes) => { const w = wave({ laneCount, lanes }); return [w.positionPercent, w.gapPercent]; };
  const both = [{ positionPercent: 20 }, { positionPercent: 85 }];
  assert.deepEqual(read(1, both), [20, 65], 'one lane: the shown line stays where it was');
  assert.deepEqual(read(2, both), [53, 65], 'two lanes: the midpoint (52.5 rounds up) and the distance');
  assert.deepEqual(read(2, [{ positionPercent: 75 }, { positionPercent: 25 }]), [50, 50], 'the old default picture');
  assert.deepEqual(read(2, [{}, {}]), [50, 50]);
  assert.deepEqual(read(2, [7, { positionPercent: 33 }]), [54, 42], 'a malformed old lane is its old default');
  assert.deepEqual(read(2, [{ positionPercent: 400 }, { positionPercent: -7 }]), [50, 100], 'each old lane clamped first');
  // Present new keys win over the old lanes; a malformed one is the default.
  assert.deepEqual([wave({ laneCount: 2, positionPercent: 30, gapPercent: 0, lanes: [{ positionPercent: 0 }, { positionPercent: 100 }] })].map((w) => [w.positionPercent, w.gapPercent])[0], [30, 0]);
  assert.deepEqual([wave({ positionPercent: null, gapPercent: null, lanes: [{ positionPercent: 0 }] })].map((w) => [w.positionPercent, w.gapPercent])[0], [50, 50]);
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

test('uniforms: one lane draws the mix at the centre; two lanes draw the left channel above and the right channel below, gap apart', () => {
  const one = uniformsOf({ laneCount: 1, positionPercent: 60, gapPercent: 40 });
  assert.equal(one.two, 0);
  assert.equal(one.row[0], WAVEFORM_ROW_MIXED);
  assert.ok(Math.abs(one.pos[0] - 0.6) < 1e-6, 'the gap means nothing with one lane');
  assert.ok(Math.abs(one.opacity - 0.85) < 1e-6);
  const two = uniformsOf({ laneCount: 2, positionPercent: 50, gapPercent: 40 });
  assert.equal(two.two, 1);
  assert.deepEqual([...two.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
  assert.deepEqual([...two.pos].map((value) => Math.round(value * 100)), [30, 70]);
  const touching = uniformsOf({ laneCount: 2, positionPercent: 40, gapPercent: 0 });
  assert.deepEqual([...touching.pos].map((value) => Math.round(value * 100)), [40, 40], 'gap 0: both on the centre');
  assert.deepEqual([...touching.row], [WAVEFORM_ROW_LEFT, WAVEFORM_ROW_RIGHT]);
  // Past a window edge the line is drawn there (off screen), not moved.
  const past = uniformsOf({ laneCount: 2, positionPercent: 90, gapPercent: 40 });
  assert.deepEqual([...past.pos].map((value) => Math.round(value * 100)), [70, 110]);
});

test('uniforms: every line peaks away from the centre; one line always peaks up', () => {
  const signs = (patch) => [...uniformsOf(patch).sign];
  const away = [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_DOWN];
  // Two lines, every style: the upper line peaks up, the lower line peaks down.
  assert.deepEqual(signs({ fill: false, laneCount: 2, fillStyle: 'edge' }), away);
  assert.deepEqual(signs({ fill: false, laneCount: 2, fillStyle: 'center' }), away);
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'center' }), away);
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'edge' }), away, 'edge no longer points the peaks towards each other');
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'edge', gapPercent: 0 }), away);
  // One line: thin, filled down and filled up all peak up.
  assert.deepEqual(signs({ fill: false, laneCount: 1, fillDirection: 'up' }), [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP]);
  assert.equal(signs({ laneCount: 1, fillDirection: 'down' })[0], WAVEFORM_PEAK_UP);
  assert.equal(signs({ laneCount: 1, fillDirection: 'up' })[0], WAVEFORM_PEAK_UP);
  assert.equal(signs({ laneCount: 1, fillDirection: 'up', fillStyle: 'edge' })[0], WAVEFORM_PEAK_UP);
  // The fill direction means nothing with two lines.
  assert.deepEqual(signs({ laneCount: 2, fillStyle: 'edge', fillDirection: 'up' }), signs({ laneCount: 2, fillStyle: 'edge', fillDirection: 'down' }));
  assert.equal(uniformsOf({ laneCount: 2, fillDirection: 'up' }).dirUp, 0);
});

test('uniforms: each line\'s height is the setting times its space to the window edge its peaks point to', () => {
  const amps = (patch) => [...uniformsOf(patch).amp].map((value) => Math.round(value * 1000) / 1000);
  // One line at 30 % from the top always peaks up into 0.30: thin, filled down or filled up.
  assert.deepEqual(amps({ fill: false, positionPercent: 30, heightPercent: 90 })[0], 0.27);
  assert.deepEqual(amps({ fillDirection: 'down', positionPercent: 30, heightPercent: 90 })[0], 0.27);
  assert.deepEqual(amps({ fillDirection: 'up', positionPercent: 30, heightPercent: 90 })[0], 0.27);
  // Two lines at 30 % and 70 %: each to its own edge, the same in every style (no halving for two lanes).
  for (const patch of [{ fill: false }, { fillStyle: 'center' }, { fillStyle: 'edge' }]) {
    assert.deepEqual(amps({ ...patch, laneCount: 2, positionPercent: 50, gapPercent: 40, heightPercent: 50 }), [0.15, 0.15], JSON.stringify(patch));
  }
  assert.deepEqual(amps({ fill: false, laneCount: 2, positionPercent: 40, gapPercent: 20, heightPercent: 100 }), [0.3, 0.5]);
  assert.deepEqual(amps({ laneCount: 2, positionPercent: 50, gapPercent: 0, heightPercent: 100 }), [0.5, 0.5]);
  // A line at the edge it peaks towards (or past it) has no space and stays flat.
  assert.deepEqual(amps({ fill: false, positionPercent: 0, heightPercent: 100 })[0], 0);
  assert.deepEqual(amps({ fillDirection: 'up', positionPercent: 0, heightPercent: 100 })[0], 0);
  assert.deepEqual(amps({ fillDirection: 'up', positionPercent: 100, heightPercent: 100 })[0], 1);
  assert.deepEqual(amps({ laneCount: 2, positionPercent: 90, gapPercent: 40, heightPercent: 100 }), [0.7, 0]);
  // The stored value and the slider keep the setting.
  const settings = normalizeVisualizerSettings({ style: 'waveform', waveform: { laneCount: 2, heightPercent: 40 } });
  waveformUniforms(settings.waveform, createWaveformUniforms());
  assert.equal(settings.waveform.heightPercent, 40);
});

test('uniforms: with one line the fill direction never changes the peak direction or the height', () => {
  for (const fillStyle of ['center', 'edge']) {
    for (const positionPercent of [0, 10, 30, 50, 85, 100]) {
      for (const heightPercent of [10, 60, 100]) {
        const base = { laneCount: 1, fill: true, fillStyle, positionPercent, heightPercent };
        const up = uniformsOf({ ...base, fillDirection: 'up' });
        const down = uniformsOf({ ...base, fillDirection: 'down' });
        const thin = uniformsOf({ ...base, fill: false, fillDirection: 'up' });
        const label = JSON.stringify(base);
        assert.deepEqual([...up.sign], [WAVEFORM_PEAK_UP, WAVEFORM_PEAK_UP], label);
        assert.deepEqual([...up.sign], [...down.sign], label);
        assert.deepEqual([...up.amp], [...down.amp], label);
        assert.deepEqual([...up.amp], [...thin.amp], label);
        // Only the filled side changes.
        assert.equal(up.dirUp, 1, label);
        assert.equal(down.dirUp, 0, label);
      }
    }
  }
});

test('uniforms: the flags the shader branches on', () => {
  const flags = (patch) => { const u = uniformsOf(patch); return [u.two, u.fill, u.grad, u.dirUp]; };
  assert.deepEqual(flags({}), [0, 1, 0, 0], 'the defaults: one filled lane, centre shading, fill down');
  assert.deepEqual(flags({ fillStyle: 'edge', fillDirection: 'up' }), [0, 1, 1, 1]);
  assert.deepEqual(flags({ fill: false, fillDirection: 'up' }), [0, 0, 0, 0], 'thin lines have no fill direction');
  assert.deepEqual(flags({ laneCount: 2, fillStyle: 'edge' }), [1, 1, 1, 0]);
  assert.deepEqual(flags({ laneCount: 2, fill: false }), [1, 0, 0, 0]);
});

test('uniforms: the shape, the line thickness and the glow; the defaults are the original picture', () => {
  const look = (patch) => { const u = uniformsOf(patch); return [u.shape, u.thick, u.glow]; };
  assert.deepEqual(look({}), [WAVEFORM_SHAPE_CURVE, 1, 1]);
  assert.deepEqual([WAVEFORM_SHAPE_CURVE, WAVEFORM_SHAPE_BARS, WAVEFORM_SHAPE_STEPS], [0, 1, 2]);
  assert.deepEqual(look({ shape: 'bars' }), [WAVEFORM_SHAPE_BARS, 1, 1]);
  assert.deepEqual(look({ shape: 'steps' }), [WAVEFORM_SHAPE_STEPS, 1, 1]);
  // thick = lineWidthPercent / 100, glow = glowPercent / 100, over the whole ranges (0 glow stays 0).
  assert.deepEqual(look({ lineWidthPercent: 25, glowPercent: 0 }).slice(1), [0.25, 0]);
  assert.deepEqual(look({ lineWidthPercent: 400, glowPercent: 200 }).slice(1), [4, 2]);
  assert.deepEqual(look({ lineWidthPercent: 250, glowPercent: 150 }).slice(1), [2.5, 1.5]);
  // A value without the new keys (not normalized) still draws the original picture.
  const bare = waveformUniforms(/** @type {any} */ ({ laneCount: 1, fill: false, positionPercent: 50, heightPercent: 18, opacityPercent: 85 }), createWaveformUniforms());
  assert.deepEqual([bare.shape, bare.thick, bare.glow], [0, 1, 1]);
  // No colour choice: the uniforms carry none, whatever a value holds.
  assert.ok(!('colorMode' in createWaveformUniforms()));
  assert.ok(!('colorMode' in waveformUniforms(/** @type {any} */ ({ colorMode: 'accent' }), createWaveformUniforms())));
  // They never change the geometry.
  const geometry = (u) => JSON.stringify({ row: [...u.row], pos: [...u.pos], sign: [...u.sign], amp: [...u.amp], two: u.two, fill: u.fill, grad: u.grad, dirUp: u.dirUp, vertical: u.vertical, flip: u.flip, opacity: u.opacity });
  assert.equal(geometry(uniformsOf({ shape: 'bars', lineWidthPercent: 400, glowPercent: 0 })), geometry(uniformsOf({})));
});

test('uniforms: the orientation and the flip are two flags; every other uniform is the same in all four pictures', () => {
  const base = { laneCount: 2, positionPercent: 40, gapPercent: 30, heightPercent: 70, fillStyle: 'edge' };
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
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float px = floor\(x \/ s\) \* s - 24\.0 \* s;/);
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

test('shaders: the thin-line polyline is aligned to a fixed grid, not to each pixel', () => {
  const body = WAVEFORM_FRAGMENT_SHADER.slice(WAVEFORM_FRAGMENT_SHADER.indexOf('float lineStrength('));
  const fn = body.slice(0, body.indexOf('\n}') + 2);
  // The first vertex is a grid point (a multiple of s) minus whole segments, so neighbouring columns share every vertex.
  assert.match(fn, /float px = floor\(x \/ s\) \* s - [0-9]+\.0 \* s;/);
  assert.doesNotMatch(fn, /float px = x -/);
  // Each step adds exactly one segment, so all vertices stay on the grid.
  assert.match(fn, /float nx = px \+ s;/);
});

test('shaders: every smoothstep has its first edge below its second (GLSL ES leaves edge0 >= edge1 undefined)', () => {
  // The thin line's core edges are the two locals core0 / core1; they are checked over the whole 線條粗細 range.
  const core = WAVEFORM_FRAGMENT_SHADER.match(/float core0 = max\(([0-9.]+) \+ ([0-9.]+) \* \(uThick - 1\.0\), 0\.0\) \* uDpr;\s*float core1 = \(([0-9.]+) \+ ([0-9.]+) \* \(uThick - 1\.0\)\) \* uDpr;/);
  assert.ok(core, 'the core edges are core0 and core1');
  const [base0, slope0, base1, slope1] = core.slice(1).map(Number);
  const calls = [...WAVEFORM_FRAGMENT_SHADER.matchAll(/smoothstep\(([^,()]+),([^,()]+),/g)];
  assert.equal(calls.length, (WAVEFORM_FRAGMENT_SHADER.match(/smoothstep\(/g) ?? []).length, 'every smoothstep has plain edges this test can read');
  assert.ok(calls.length >= 5);
  assert.ok(calls.some(([, edge0, edge1]) => edge0.trim() === 'core0' && edge1.trim() === 'core1'));
  for (const thickPercent of [VISUALIZER_LINE_WIDTH_PERCENT_MIN, 50, 69, 70, 100, VISUALIZER_LINE_WIDTH_PERCENT_MAX]) {
    const uDpr = 2;
    const uThick = thickPercent / 100;
    const env = { uDpr, feather: 52, core0: Math.max(base0 + slope0 * (uThick - 1), 0) * uDpr, core1: (base1 + slope1 * (uThick - 1)) * uDpr };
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
      assert.ok(value(edge0) < value(edge1), `smoothstep(${edge0.trim()}, ${edge1.trim()}, …) has edge0 >= edge1 at 線條粗細 ${thickPercent} %`);
    }
  }
  // 線條粗細 100 % is exactly the original line (the edges 0.4 dpr and 2.2 dpr); both edges move by 1.3 dpr per 100 %.
  assert.deepEqual([base0, slope0, base1, slope1], [0.4, 1.3, 2.2, 1.3]);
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
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uniform float uRow\[2\], uPos\[2\], uSign\[2\], uAmp\[2\];/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uPos\[k\] \* res\.y \+ uSign\[k\] \* level\(x, int\(uRow\[k\] \+ 0\.5\)\) \* uAmp\[k\] \* res\.y/);
  assert.match(component, /context\.uniform1fv\(uniforms\.uAmp, settingUniforms\.amp\);/);
  // Thin lines: 48 segments of 2·dpr device pixels (±48·dpr), vertices on a fixed grid, a core and a glow.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float s = 2\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float px = floor\(x \/ s\) \* s - 24\.0 \* s;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /for \(int i = 0; i < 48; i\+\+\)/);
  // uThick 1 gives the original edges 0.4 dpr and 2.2 dpr, uGlow 1 the original glow factor 0.35.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float core0 = max\(0\.4 \+ 1\.3 \* \(uThick - 1\.0\), 0\.0\) \* uDpr;\s*float core1 = \(2\.2 \+ 1\.3 \* \(uThick - 1\.0\)\) \* uDpr;\s*return 1\.0 - smoothstep\(core0, core1, best\) \+ exp\(-best \/ \(14\.0 \* uDpr\)\) \* 0\.35 \* uGlow;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /strength = lineStrength\(0, x, y\);\s*if \(uTwo > 0\.5\) strength \+= lineStrength\(1, x, y\);/);
  // The edge shading, the 26-pixel feather and the centre shadings.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float feather = 26\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /0\.04 \+ 0\.62 \* exp\(-d \/ \(res\.y \* 0\.2\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(0\.0, feather, y0 - y\) \* edgeWeight\(y\) \+ smoothstep\(0\.0, feather, y - y1\) \* edgeWeight\(res\.y - y\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /smoothstep\(0\.0, feather, min\(y - y0, y1 - y\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /inside \* \(0\.18 \+ 0\.5 \* \(1\.0 - clamp\(abs\(y - 0\.5 \* \(y0 \+ y1\)\) \/ halfBand, 0\.0, 1\.0\)\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /f \* \(0\.22 \+ 0\.5 \* exp\(-depth \/ \(res\.y \* 0\.22\)\)\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uDirUp > 0\.5 \? yc - y : y - yc/);
  // One flowing colour, premultiplied alpha, no colour-contrast handling.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /sin\(x \/ res\.x \* 9\.4248 \+ uFlow\)/);
  // Always the gradient between the text colour and the accent: there is no colour choice.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /vec3 col = mix\(uA, uB, t\) \* \(1\.0 \+ uBeat \* 0\.6\);/);
  assert.ok(!/uColorMode/.test(WAVEFORM_FRAGMENT_SHADER) && !WAVEFORM_UNIFORMS.includes('uColorMode') && !/uColorMode|colorMode/.test(component));
  // The shape: bars and steps read one band per cell of 48 equal cells; bars keep the middle 14 %..86 % of a cell; the curve is untouched.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uniform float uShape, uThick, uGlow;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float level\(float x, int row\)\{\s*if \(uShape > 0\.5\) \{[^}]*float c = clamp\(x \/ res\.x, 0\.0, 0\.99999\) \* 48\.0;\s*float v = band\(int\(floor\(c\)\), row\);\s*if \(uShape > 1\.5\) return v;\s*float f = fract\(c\);\s*return \(f > 0\.14 && f < 0\.86\) \? v : 0\.0;\s*\}\s*float p = clamp\(x \/ res\.x, 0\.0, 1\.0\) \* 47\.0;/);
  for (const name of ['uShape', 'uThick', 'uGlow']) assert.ok(WAVEFORM_UNIFORMS.includes(name), name);
  assert.match(component, /if \(uniformsDirty\) \{[\s\S]*?context\.uniform1f\(uniforms\.uShape, settingUniforms\.shape\);\s*context\.uniform1f\(uniforms\.uThick, settingUniforms\.thick\);\s*context\.uniform1f\(uniforms\.uGlow, settingUniforms\.glow\);\s*uniformsDirty = false;/);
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
  // The big choice cards and the 填滿 switch of the waveform are gone; the other styles' cards stay.
  assert.ok(!block.includes('layout-choice-row') && !block.includes('cover-corner-setting'), 'no big cards in the waveform block');
  assert.ok(!/checked=\{wave\.fill\}|填滿|填色方式|WAVE_FILL_STYLE_CHOICES/.test(app), 'no 填滿 switch and no 填色方式 cards');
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

test('the 特效 tab, 版面: 方向, 條數, the position, 間距 (two lines), 翻轉 and 頻率刻度', () => {
  const { group } = effectsTab();
  const layout = group('版面');
  const order = ["visualizerChoiceRow('方向'", "visualizerChoiceRow('條數'", "{vertical ? '水平位置' : '垂直位置'}</strong>", '{#if wave.laneCount === 2}', 'checked={wave.flip}', 'checked={wave.frequencyScale}'];
  const places = order.map((part) => layout.indexOf(part));
  assert.ok(places.every((place) => place >= 0), JSON.stringify(places));
  assert.deepEqual([...places].sort((a, b) => a - b), places, 'in this order');
  assert.ok(layout.includes("{@render visualizerChoiceRow('方向', WAVE_ORIENTATION_CHOICES, wave.orientation, (orientation) => ({ orientation }))}"));
  assert.ok(layout.includes("{@render visualizerChoiceRow('條數', WAVE_LANE_COUNT_CHOICES, wave.laneCount, (laneCount) => ({ laneCount }))}"));
  assert.match(app, /const WAVE_ORIENTATION_CHOICES = \[\['horizontal', '水平'\], \['vertical', '垂直'\]\] as const;/);
  assert.match(app, /const WAVE_LANE_COUNT_CHOICES = \[\[1, '1 條'\], \[2, '2 條（左右聲道）'\]\] as const;/);
  // The position: one slider whatever the lane count, renamed when vertical, with its hint.
  assert.equal((layout.match(/<strong>\{vertical \? '水平位置' : '垂直位置'\}<\/strong>/g) ?? []).length, 1);
  assert.match(layout, /<strong>\{vertical \? '水平位置' : '垂直位置'\}<\/strong><output>\{wave\.positionPercent\}%<\/output>[\s\S]*?min=\{VISUALIZER_POSITION_PERCENT_MIN\}\s+max=\{VISUALIZER_POSITION_PERCENT_MAX\}[\s\S]*?aria-label=\{vertical \? '水平位置' : '垂直位置'\}[\s\S]*?updateVisualizerStyleValues\(\{ positionPercent: Number\(event\.currentTarget\.value\) \}\)/);
  assert.ok(layout.includes("{vertical ? '0% 在視窗最右側，100% 在最左側；2 條時是兩條線的中心' : '0% 在視窗最上方，100% 在最下方；2 條時是兩條線的中心'}"));
  // 間距 only with two lines; its hint does not change with the orientation.
  assert.match(layout, /\{#if wave\.laneCount === 2\}\s*<div class="lyrics-preference-range">\s*<span><strong>間距<\/strong><output>\{wave\.gapPercent\}%<\/output><\/span>[\s\S]*?min=\{VISUALIZER_GAP_PERCENT_MIN\}\s+max=\{VISUALIZER_GAP_PERCENT_MAX\}[\s\S]*?updateVisualizerStyleValues\(\{ gapPercent: Number\(event\.currentTarget\.value\) \}\)[\s\S]*?<p class="source-muted-note">兩條線之間的距離，占視窗高度的百分比<\/p>\s*<\/div>\s*\{\/if\}/);
  // 翻轉 and 頻率刻度: the shared checkbox card, the name only (no small hint); 翻轉 says where the low bands go.
  assert.match(layout, /<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{wave\.flip\}\s+onchange=\{\(event\) => updateVisualizerStyleValues\(\{ flip: event\.currentTarget\.checked \}, true\)\}\s*\/>\s*<span class="settings-check-copy">\s*<strong>\{vertical \? '翻轉（低頻改在下方）' : '翻轉（低頻改在右側）'\}<\/strong>\s*<\/span>\s*<\/label>/);
  assert.match(layout, /<label class="settings-check">\s*<input\s+type="checkbox"\s+checked=\{wave\.frequencyScale\}\s+onchange=\{\(event\) => updateVisualizerStyleValues\(\{ frequencyScale: event\.currentTarget\.checked \}, true\)\}\s*\/>\s*<span class="settings-check-copy">\s*<strong>頻率刻度<\/strong>\s*<\/span>\s*<\/label>/);
  assert.ok(!layout.includes('<small>'), 'no small hints under the checkboxes');
});

test('the 特效 tab, 外形: 形狀, 填色 (one row over fill and fillStyle), 填色位置, 波形高度, and 線條粗細 / 光暈 only without a fill', () => {
  const { tab, block, group } = effectsTab();
  const look = group('外形');
  assert.match(look, /^[^\n]*\n\s*\{@render visualizerChoiceRow\('形狀', WAVE_SHAPE_CHOICES, wave\.shape, \(shape\) => \(\{ shape \}\)\)\}\s*\{@render visualizerChoiceRow\('填色', WAVE_FILL_CHOICES, wave\.fill \? wave\.fillStyle : 'none', \(fill\) => WAVE_FILL_PATCHES\[fill as keyof typeof WAVE_FILL_PATCHES\]\)\}\s*\{#if wave\.laneCount === 1 && wave\.fill\}\s*\{@render visualizerChoiceRow\('填色位置', WAVE_FILL_DIRECTION_CHOICES\[wave\.orientation\], wave\.fillDirection, \(fillDirection\) => \(\{ fillDirection \}\)\)\}\s*\{\/if\}\s*\{@render visualizerSlider\(WAVE_HEIGHT_SLIDER\)\}\s*\{#if !wave\.fill\}\s*\{@render visualizerSlider\(WAVE_LINE_WIDTH_SLIDER\)\}\s*\{@render visualizerSlider\(WAVE_GLOW_SLIDER\)\}\s*\{\/if\}\s*<\/div>\s*$/);
  assert.match(app, /const WAVE_SHAPE_CHOICES = \[\['curve', '曲線'\], \['bars', '柱狀'\], \['steps', '階梯'\]\] as const;/);
  // 填色 writes the two existing fields; there is no new stored field for it.
  assert.match(app, /const WAVE_FILL_CHOICES = \[\['none', '不填'\], \['center', '靠線濃'\], \['edge', '靠邊濃'\]\] as const;/);
  assert.match(app, /const WAVE_FILL_PATCHES = \{\s*none: \{ fill: false \},\s*center: \{ fill: true, fillStyle: 'center' \},\s*edge: \{ fill: true, fillStyle: 'edge' \},\s*\} as const;/);
  // 填色位置: the same stored up / down, shown as 右側 / 左側 when vertical.
  assert.match(app, /const WAVE_FILL_DIRECTION_CHOICES = \{\s*horizontal: \[\['up', '上方'\], \['down', '下方'\]\],\s*vertical: \[\['up', '右側'\], \['down', '左側'\]\],\s*\} as const;/);
  // The sliders: 波形高度 keeps its hint; the two new ones have none; none of them is in the generic table.
  const table = app.slice(app.indexOf('const VISUALIZER_SLIDERS'), app.indexOf('] as const;', app.indexOf('const VISUALIZER_SLIDERS')));
  assert.ok(!/key: '(heightPercent|lineWidthPercent|glowPercent)'/.test(table));
  assert.match(app, /const WAVE_HEIGHT_SLIDER = \{ key: 'heightPercent', label: '波形高度', hint: '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣之間空間的百分比', min: VISUALIZER_HEIGHT_PERCENT_MIN, max: VISUALIZER_HEIGHT_PERCENT_MAX \} as const;/);
  assert.match(app, /const WAVE_LINE_WIDTH_SLIDER = \{ key: 'lineWidthPercent', label: '線條粗細', min: VISUALIZER_LINE_WIDTH_PERCENT_MIN, max: VISUALIZER_LINE_WIDTH_PERCENT_MAX \} as const;/);
  assert.match(app, /const WAVE_GLOW_SLIDER = \{ key: 'glowPercent', label: '光暈', min: VISUALIZER_GLOW_PERCENT_MIN, max: VISUALIZER_GLOW_PERCENT_MAX \} as const;/);
  for (const name of ['WAVE_HEIGHT_SLIDER', 'WAVE_LINE_WIDTH_SLIDER', 'WAVE_GLOW_SLIDER']) {
    assert.equal(tab.split(`visualizerSlider(${name})`).length - 1, 1, name);
  }
  assert.ok(block.length > 0);
});

test('the 特效 tab, 顏色 and 聲音反應: 不透明度 and 流動速度 (always shown, no colour choice); 聲音靈敏度 and 回落柔和度', () => {
  const { tab, group } = effectsTab();
  // 顏色: two sliders. The speed slider is the shared table entry with only its name replaced (the stored key stays speedPercent).
  assert.match(group('顏色'), /^[^\n]*\n\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.opacityPercent\)\}\s*<!--[^\n]*-->\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.speedPercent, '流動速度'\)\}\s*<\/div>\s*$/);
  assert.ok(!/#if|visualizerChoiceRow/.test(group('顏色')), 'no condition and no choice row in 顏色');
  assert.ok(!/WAVE_COLOR_CHOICES|colorMode|文字色/.test(tab) && !app.includes('WAVE_COLOR_CHOICES'), 'the colour choice is gone');
  assert.match(group('聲音反應'), /^[^\n]*\n\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.sensitivityPercent\)\}\s*\{@render visualizerSlider\(VISUALIZER_SLIDER_BY_KEY\.smoothingPercent\)\}\s*<\/div>\s*\{\/if\}\s*$/);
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
  const sliderKeys = { WAVE_HEIGHT_SLIDER: 'heightPercent', WAVE_LINE_WIDTH_SLIDER: 'lineWidthPercent', WAVE_GLOW_SLIDER: 'glowPercent' };
  const shown = new Set(['fill', 'fillStyle']);
  for (const [, key] of block.matchAll(/VISUALIZER_SLIDER_BY_KEY\.(\w+)/g)) shown.add(key);
  for (const [, name] of block.matchAll(/visualizerSlider\((WAVE_\w+)\)/g)) shown.add(sliderKeys[name]);
  for (const [, key] of block.matchAll(/=> \(\{ (\w+) \}\)/g)) shown.add(key);
  for (const [, key] of block.matchAll(/updateVisualizerStyleValues\(\{ (\w+): /g)) shown.add(key);
  assert.deepEqual([...shown].sort(), [...VISUALIZER_STYLE_KEYS.waveform].sort());
});

test('every new string is in the English, Japanese and Simplified catalogs and no removed string is left in them', () => {
  const strings = [
    '波形', '一到兩條波形，跟著音樂擺動', '版面', '外形', '顏色', '聲音反應', '方向', '水平', '垂直', '條數', '1 條', '2 條（左右聲道）',
    '垂直位置', '水平位置', '0% 在視窗最上方，100% 在最下方；2 條時是兩條線的中心', '0% 在視窗最右側，100% 在最左側；2 條時是兩條線的中心',
    '間距', '兩條線之間的距離，占視窗高度的百分比', '翻轉（低頻改在右側）', '翻轉（低頻改在下方）', '頻率刻度',
    '形狀', '曲線', '柱狀', '階梯', '填色', '不填', '靠線濃', '靠邊濃', '填色位置', '上方', '下方', '右側', '左側',
    '波形高度', '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣之間空間的百分比', '線條粗細', '光暈',
    '不透明度', '流動速度', '動畫速度', '聲音靈敏度', '回落柔和度',
  ];
  const removed = ['兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。', '關閉時只畫一條細線', '填滿方向', '中心填色', '邊緣到中間', '波形 1', '波形 2', '波形上下擺動的幅度，占視窗高度的百分比',
    '填色方向', '向上', '向下', '水平波形', '橫向的一到兩條波形，跟著音樂擺動', '從視窗上下邊緣填到兩條線，中間留空', '波形線以上，填到視窗最上緣', '波形線以下，填到視窗最下緣', '波形 1（左聲道）', '波形 2（右聲道）', '0% 在視窗最上方，100% 在最下方', '頻帶滿刻度時，波形離基準線的高度，占視窗高度的百分比',
    '兩條線之間的距離，占視窗寬度的百分比',
    // The big cards' hints, the 填滿 switch and the hints of the two checkboxes and of the sliders only this tab used
    // (聲音靈敏度 and 回落柔和度 keep their hint strings: the RGB tab still shows them).
    '頻率由左到右排列，波峰朝上', '頻率由上到下排列，波峰朝右', '翻轉', '關閉時低頻在左（水平）或上（垂直）；打開後低頻改在右或下', '2 條', '畫左右混合的一條波形', '第 1 條畫左聲道、第 2 條畫右聲道',
    '填滿', '關閉時只畫細線', '填色方式', '邊緣到中心', '中心', '靠視窗邊緣最濃，往波形線漸淡', '靠波形線最濃，往視窗邊緣漸淡', '從視窗兩側邊緣填到兩條線，中間留空', '兩條線之間填色',
    '波形線上方填色，填到視窗最上緣', '波形線下方填色，填到視窗最下緣', '波形線右側填色，填到視窗最右緣', '波形線左側填色，填到視窗最左緣',
    '在視窗最左側顯示頻率（Hz）的對數刻度', '在視窗最底部顯示頻率（Hz）的對數刻度',
    '粒子飄動、光環旋轉、波形顏色流動的快慢', '越高越清楚，越低越淡',
    // The removed colour choice.
    '文字色'];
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
  assert.match(component, /\{#if active && values\.frequencyScale\}\s*<div bind:this=\{scaleElement\} class="waveform-frequency-scale" class:is-vertical=\{values\.orientation === 'vertical'\} aria-hidden="true">\s*\{#each shownScaleLabels as entry \(entry\.label\)\}\s*<span\s+style:left=\{entry\.leftPercent === null \? null : `\$\{entry\.leftPercent\}%`\}\s+style:top=\{entry\.topPercent === null \? null : `\$\{entry\.topPercent\}%`\}\s*>\{entry\.label\}<\/span>/);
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
