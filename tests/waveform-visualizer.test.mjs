import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_GAP_PERCENT_MAX,
  VISUALIZER_GAP_PERCENT_MIN,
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

test('waveform defaults: the shared fixture, one filled lane at the centre 50 %, two lanes 50 % apart (rest lines 25 and 75)', () => {
  assert.deepEqual(defaults, fixture.defaults.waveform);
  assert.deepEqual(defaults, {
    heightPercent: 18, speedPercent: 100, sensitivityPercent: 100, opacityPercent: 85, smoothingPercent: 60,
    laneCount: 1, fill: true, fillStyle: 'center', fillDirection: 'down', positionPercent: 50, gapPercent: 50,
    frequencyScale: false,
  });
  assert.deepEqual(fixture.styleKeys.waveform, ['heightPercent', 'speedPercent', 'sensitivityPercent', 'opacityPercent', 'smoothingPercent', 'laneCount', 'fill', 'fillStyle', 'fillDirection', 'positionPercent', 'gapPercent', 'frequencyScale']);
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
    frequencyScale: true,
  });
  assert.deepEqual(stored, {
    heightPercent: 12, speedPercent: 50, sensitivityPercent: 70, opacityPercent: 40, smoothingPercent: 10,
    laneCount: 2, fill: false, fillStyle: 'edge', fillDirection: 'up', positionPercent: 40, gapPercent: 30,
    frequencyScale: true,
  });
  // The frequency scale is a boolean; anything else is the default (like Rust).
  for (const frequencyScale of ['yes', 1, null, {}]) assert.equal(wave({ frequencyScale }).frequencyScale, false, JSON.stringify(frequencyScale));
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
  const env = { uDpr: 2, feather: 52 };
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
  const calls = [...WAVEFORM_FRAGMENT_SHADER.matchAll(/smoothstep\(([^,()]+),([^,()]+),/g)];
  assert.ok(calls.length >= 5);
  for (const [, edge0, edge1] of calls) {
    assert.ok(value(edge0) < value(edge1), `smoothstep(${edge0.trim()}, ${edge1.trim()}, …) has edge0 >= edge1`);
  }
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
  // The curve: rest line plus a signed level times the line's own amplitude (a share of the window height).
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uniform float uRow\[2\], uPos\[2\], uSign\[2\], uAmp\[2\];/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /uPos\[k\] \* uRes\.y \+ uSign\[k\] \* level\(x, int\(uRow\[k\] \+ 0\.5\)\) \* uAmp\[k\] \* uRes\.y/);
  assert.match(component, /context\.uniform1fv\(uniforms\.uAmp, settingUniforms\.amp\);/);
  // Thin lines: 48 segments of 2·dpr device pixels (±48·dpr), vertices on a fixed grid, a core and a glow.
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float s = 2\.0 \* uDpr;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /float px = floor\(x \/ s\) \* s - 24\.0 \* s;/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /for \(int i = 0; i < 48; i\+\+\)/);
  assert.match(WAVEFORM_FRAGMENT_SHADER, /1\.0 - smoothstep\(0\.4 \* uDpr, 2\.2 \* uDpr, best\) \+ exp\(-best \/ \(14\.0 \* uDpr\)\) \* 0\.35/);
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

test('the 特效 tab: the waveform style shows 條數, 填滿, the fill choices only while it applies, 波形高度, 垂直位置 and (two lanes) 間距', () => {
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
  // 填色方式 only while 填滿 is on; 填色位置 only for one filled lane.
  const fillBlock = block.slice(block.indexOf('{#if wave.fill}'), block.indexOf('<strong>{tr("垂直位置")}</strong>'.replace(/\{tr\("(.*)"\)\}/, '$1')));
  assert.ok(fillBlock.includes('WAVE_FILL_STYLE_CHOICES[wave.laneCount]'));
  assert.ok(fillBlock.includes('{#if wave.laneCount === 1}') && fillBlock.includes('WAVE_FILL_DIRECTION_CHOICES'));
  assert.ok(fillBlock.indexOf('{#if wave.laneCount === 1}') > fillBlock.indexOf('WAVE_FILL_STYLE_CHOICES'));
  assert.ok(block.slice(0, block.indexOf('{#if wave.fill}')).indexOf('WAVE_FILL') < 0, 'the fill choices are not shown while 填滿 is off');
  assert.match(block, /updateVisualizerStyleValues\(\{ fillStyle \}, true\)/);
  assert.match(block, /updateVisualizerStyleValues\(\{ fillDirection \}, true\)/);
  // 波形高度 sits right above 垂直位置, after 條數 / 填滿 / the fill choices, rendered with the shared slider snippet
  // (not in the generic table loop, which comes before this block).
  assert.ok(!/key: 'heightPercent'/.test(app.slice(app.indexOf('const VISUALIZER_SLIDERS'), app.indexOf('] as const;', app.indexOf('const VISUALIZER_SLIDERS')))), '波形高度 is not in the generic slider table');
  assert.match(app, /const WAVE_HEIGHT_SLIDER = \{ key: 'heightPercent', label: '波形高度', hint: '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣之間空間的百分比', min: VISUALIZER_HEIGHT_PERCENT_MIN, max: VISUALIZER_HEIGHT_PERCENT_MAX \} as const;/);
  assert.match(block, /\{\/if\}\s*\{\/if\}\s*\{@render visualizerSlider\(WAVE_HEIGHT_SLIDER\)\}\s*<div class="lyrics-preference-range">\s*<span><strong>垂直位置<\/strong>/);
  assert.equal((tab.match(/visualizerSlider\(WAVE_HEIGHT_SLIDER\)/g) ?? []).length, 1);
  // 垂直位置 (the centre) always; 間距 only with two lanes. Both write one value of the style.
  assert.equal((block.match(/<strong>垂直位置<\/strong>/g) ?? []).length, 1, 'one position slider whatever the lane count');
  assert.match(block, /<strong>垂直位置<\/strong><output>\{wave\.positionPercent\}%<\/output>[\s\S]*?min=\{VISUALIZER_POSITION_PERCENT_MIN\}\s+max=\{VISUALIZER_POSITION_PERCENT_MAX\}[\s\S]*?updateVisualizerStyleValues\(\{ positionPercent: Number\(event\.currentTarget\.value\) \}\)/);
  assert.match(block, /<p class="source-muted-note">0% 在視窗最上方，100% 在最下方；2 條時是兩條線的中心<\/p>/);
  assert.match(block, /\{#if wave\.laneCount === 2\}\s*<div class="lyrics-preference-range">\s*<span><strong>間距<\/strong><output>\{wave\.gapPercent\}%<\/output><\/span>[\s\S]*?min=\{VISUALIZER_GAP_PERCENT_MIN\}\s+max=\{VISUALIZER_GAP_PERCENT_MAX\}[\s\S]*?updateVisualizerStyleValues\(\{ gapPercent: Number\(event\.currentTarget\.value\) \}\)[\s\S]*?<p class="source-muted-note">兩條線之間的距離，占視窗高度的百分比<\/p>\s*<\/div>\s*\{\/if\}/);
  assert.ok(!/updateWaveLane|WAVE_LANE_LABELS|VisualizerWaveLaneSettings|wave\.lanes/.test(app), 'no per-lane position any more');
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
  assert.match(choices, /\['up', '上方', '波形線上方填色，填到視窗最上緣'\]/);
  assert.match(choices, /\['down', '下方', '波形線下方填色，填到視窗最下緣'\]/);
  assert.match(block, /role="group" aria-label="填色位置">\s*<span class="cover-corner-setting-label"><strong>填色位置<\/strong>/);
});

test('every new string is in the English, Japanese and Simplified catalogs and no removed string is left in them', () => {
  const strings = [
    '水平波形', '波形高度', '條數', '1 條', '2 條', '畫左右混合的一條波形', '第 1 條畫左聲道、第 2 條畫右聲道', '填滿', '關閉時只畫細線',
    '填色方式', '邊緣到中心', '中心', '靠視窗邊緣最濃，往波形線漸淡', '靠波形線最濃，往視窗邊緣漸淡', '從視窗上下邊緣填到兩條線，中間留空',
    '兩條線之間填色', '填色位置', '上方', '下方', '波形線上方填色，填到視窗最上緣', '波形線下方填色，填到視窗最下緣', '垂直位置', '0% 在視窗最上方，100% 在最下方；2 條時是兩條線的中心',
    '間距', '兩條線之間的距離，占視窗高度的百分比', '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣之間空間的百分比',
  ];
  const removed = ['兩條都開時，第 1 條畫左聲道、第 2 條畫右聲道；只開一條時畫混合聲道。', '關閉時只畫一條細線', '填滿方向', '中心填色', '邊緣到中間', '波形 1', '波形 2', '波形上下擺動的幅度，占視窗高度的百分比',
    '填色方向', '向上', '向下', '波形線以上，填到視窗最上緣', '波形線以下，填到視窗最下緣', '波形 1（左聲道）', '波形 2（右聲道）', '0% 在視窗最上方，100% 在最下方', '頻帶滿刻度時，波形離基準線的高度，占視窗高度的百分比'];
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
  assert.match(component, /const scaleLabels = \$derived\(frequencyScaleLabels\(highHz\)\);/);
  assert.match(component, /\{#if active && values\.frequencyScale\}\s*<div class="waveform-frequency-scale" aria-hidden="true">\s*\{#each scaleLabels as entry \(entry\.label\)\}\s*<span style:left="\{entry\.leftPercent\}%">\{entry\.label\}<\/span>/);
  const style = component.slice(component.indexOf('.waveform-frequency-scale {'));
  assert.match(style, /bottom: calc\(var\(--android-safe-bottom\) \+ var\(--space-4\)\);/);
  assert.match(style, /font-size: var\(--font-caption\);/);
  assert.match(style, /color: var\(--muted\);/);
  assert.match(style, /font-variant-numeric: tabular-nums;/);
  assert.match(style, /pointer-events: none;/);
  assert.match(style, /transform: translateX\(-50%\);/);
  assert.match(component, /highHz = next;/, 'the high edge comes from the visualizer-bands event');
  assert.match(app, /checked=\{wave\.frequencyScale\}[\s\S]*?updateVisualizerStyleValues\(\{ frequencyScale: event\.currentTarget\.checked \}, true\)[\s\S]*?<strong>頻率刻度<\/strong>\s*<small>在視窗最底部顯示頻率（Hz）的對數刻度<\/small>/);
});
