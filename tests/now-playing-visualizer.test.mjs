import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import './helpers/untr-fs.mjs';
import {
  DEFAULT_VISUALIZER_SETTINGS,
  VISUALIZER_BAND_COUNT,
  VISUALIZER_SENSITIVITY_PERCENT,
  VISUALIZER_DEFAULT_EFFECT,
  VISUALIZER_EFFECTS,
  VISUALIZER_PARTICLE_COUNT,
  VISUALIZER_PARTICLES_FRAGMENT_SHADER,
  VISUALIZER_PARTICLES_VERTEX_SHADER,
  VISUALIZER_RIBBONS_FRAGMENT_SHADER,
  VISUALIZER_RING_FRAGMENT_SHADER,
  VISUALIZER_RING_MEAN_START,
  VISUALIZER_SHADER_PRELUDE,
  VISUALIZER_STYLE_KEYS,
  VISUALIZER_UNIFORMS,
  isVisualizerActive,
  normalizeVisualizerSettings,
  parseRgbToken,
  stepVisualizerBands,
  stepVisualizerBass,
  stepVisualizerEnergy,
  visualizerCoverCenter,
  visualizerEffect,
  visualizerFlowStep,
  visualizerLowMean,
  visualizerParticleSeeds,
  visualizerParticleUniforms,
  visualizerQuadVertices,
  visualizerRingGeometry,
  visualizerRingHue,
  visualizerRingLevels,
  visualizerRingRotationStep,
  visualizerSpeedFactor,
  visualizerStyleSettings,
  visualizerTargetsFromBands,
  visualizerMixTargets,
  VISUALIZER_STEREO_BAND_COUNT,
  visualizerTimeConstants,
  visualizerVertexCount,
  withVisualizerStyleValues,
} from '../src/lib/now-playing-visualizer.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.svelte');
const css = read('../src/app.css');
const ipc = read('../src/lib/ipc.ts');
const component = read('../src/lib/NowPlayingVisualizer.svelte');
const settingsRs = read('../src-tauri/src/settings.rs');
const fixtureUrl = new URL('./fixtures/visualizer-settings-defaults.json', import.meta.url);
/** The waveform style's defaults (ADR 0059): one filled lane near the bottom; the second rest line is near the top. */
const WAVEFORM_DEFAULTS = {
  heightPercent: 18, speedPercent: 100, opacityPercent: 85, smoothingPercent: 60,
  laneCount: 1, fill: true, fillStyle: 'center', singleDirection: 'up', pairDirection: 'outward',
  positionPercent: 0, pairPositionPercent: 50, gapPercent: 50, frequencyScale: false, orientation: 'horizontal', flip: false,
  shape: 'curve', glowPercent: 100,
};

test('front-end defaults equal the shared fixture and the Rust Default', () => {
  const snapshot = JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS));
  assert.deepEqual(snapshot, {
    enabled: true,
    style: 'ring',
    ribbons: { speedPercent: 100, opacityPercent: 85, smoothingPercent: 60 },
    particles: { speedPercent: 100, opacityPercent: 85, smoothingPercent: 60, spreadMode: 'outward', angleDeg: 90 },
    ring: { speedPercent: 100, opacityPercent: 85, smoothingPercent: 60 },
    milkdrop: { opacityPercent: 100, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 30, blendSeconds: 3 },
    waveform: WAVEFORM_DEFAULTS,
  });
  const fixture = JSON.parse(readFileSync(fixtureUrl, 'utf8'));
  assert.deepEqual(snapshot, fixture.defaults);
  for (const [key, range] of Object.entries({
    angleDeg: [0, 360], speedPercent: [10, 200], opacityPercent: [1, 100], smoothingPercent: [0, 100],
    heightPercent: [1, 100], positionPercent: [0, 100], pairPositionPercent: [0, 100], gapPercent: [0, 100], laneCount: [1, 2],
  })) assert.deepEqual(fixture.ranges[key], range, key);
  assert.deepEqual(fixture.styles, ['ribbons', 'particles', 'ring', 'milkdrop', 'waveform']);
  assert.deepEqual(fixture.spreadModes, ['outward', 'inward', 'linear']);
  // The WebGL styles are the entries of VISUALIZER_EFFECTS; MilkDrop is drawn by Butterchurn and the waveform by its own WebGL 2 program, each on its own canvas.
  assert.deepEqual(Object.keys(VISUALIZER_EFFECTS), fixture.styles.filter((style) => style !== 'milkdrop' && style !== 'waveform'));
  // A style stores (and the tab shows) only the settings it uses.
  assert.deepEqual(JSON.parse(JSON.stringify(VISUALIZER_STYLE_KEYS)), fixture.styleKeys);
  for (const style of fixture.styles) assert.deepEqual(Object.keys(snapshot[style]), fixture.styleKeys[style], style);
  // The sound sensitivity was removed (the owner's decision): no style stores it, every effect reacts at 100 %.
  assert.ok(!('sensitivityPercent' in fixture.ranges), 'the fixture has no sensitivity range');
  for (const style of fixture.styles) assert.ok(!('sensitivityPercent' in snapshot[style]), `${style} has no sensitivity`);
  assert.equal(VISUALIZER_SENSITIVITY_PERCENT, 100);
  assert.ok(!/\bVisualizerSettings::SENSITIVITY_PERCENT_RANGE\b/.test(settingsRs), 'Rust has no visualizer sensitivity range');
  for (const name of ['VisualizerRibbons', 'VisualizerParticles', 'VisualizerWaveform']) {
    const struct = settingsRs.match(new RegExp(`pub struct ${name} \\{[\\s\\S]*?\\n\\}`))?.[0];
    assert.ok(struct && !/sensitivity_percent/.test(struct), `Rust ${name} has no sensitivity`);
  }
  for (const [name, struct, expected] of [
    ['VisualizerRibbons', 'ribbons', { speed_percent: 100, opacity_percent: 85, smoothing_percent: 60 }],
    ['VisualizerParticles', 'particles', { speed_percent: 100, opacity_percent: 85, smoothing_percent: 60, angle_deg: 90 }],
    ['VisualizerRing', 'ring', { speed_percent: 100, opacity_percent: 85, smoothing_percent: 60 }],
  ]) {
    const rust = settingsRs.match(new RegExp(`impl Default for ${name} \\{[\\s\\S]*?\\n\\}`))?.[0];
    assert.ok(rust, `Rust has impl Default for ${name}`);
    for (const [field, value] of Object.entries(expected)) assert.match(rust, new RegExp(`${field}: ${value},`), `${struct} ${field}`);
  }
  assert.match(settingsRs.match(/impl Default for VisualizerParticles \{[\s\S]*?\n\}/)[0], /spread_mode: VisualizerSpreadMode::Outward,/);
  const block = settingsRs.match(/impl Default for VisualizerSettings \{[\s\S]*?\n\}/)?.[0];
  assert.ok(block, 'Rust has impl Default for VisualizerSettings');
  assert.match(block, /enabled: true,/);
  assert.match(block, /style: VisualizerStyle::Ring,/);
  // The ribbons are hidden: Rust reads a stored `ribbons` as `ring` in `normalized`, like the page.
  assert.match(settingsRs, /Self::Ribbons => Self::Ring,/);
  assert.match(settingsRs, /style: self\.style\.shown\(\),/);
  assert.ok(!/\bwidth_mode\b|\bwidth_percent\b|VisualizerWidthMode/.test(settingsRs), 'the side-zone width settings are gone');
});

test('settings normalize: per style, defaults for missing or malformed values, clamped and rounded ranges, old fields dropped', () => {
  assert.deepEqual(normalizeVisualizerSettings(), JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS)));
  assert.deepEqual(normalizeVisualizerSettings(null), JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS)));
  assert.deepEqual(normalizeVisualizerSettings({
    enabled: false,
    style: 'particles',
    ribbons: { speedPercent: 5, sensitivityPercent: 0, opacityPercent: 140, smoothingPercent: -5 },
    particles: { spreadMode: 'linear', angleDeg: 400, speedPercent: 150, sensitivityPercent: 40, opacityPercent: 30, smoothingPercent: 10 },
    ring: { speedPercent: 999, opacityPercent: 0, smoothingPercent: 101 },
  }), {
    enabled: false,
    style: 'particles',
    ribbons: { speedPercent: 10, opacityPercent: 100, smoothingPercent: 0 },
    particles: { speedPercent: 150, opacityPercent: 30, smoothingPercent: 10, spreadMode: 'linear', angleDeg: 360 },
    ring: { speedPercent: 200, opacityPercent: 1, smoothingPercent: 100 },
    milkdrop: { opacityPercent: 100, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 30, blendSeconds: 3 },
    waveform: WAVEFORM_DEFAULTS,
  });
  const partial = normalizeVisualizerSettings(/** @type {any} */ ({
    enabled: 'yes', style: 'stars',
    ribbons: { sensitivityPercent: Number.NaN, opacityPercent: '42.6', smoothingPercent: null },
    particles: { spreadMode: 'up', angleDeg: -3, speedPercent: 999 },
  }));
  assert.equal(partial.enabled, true);
  assert.equal(partial.style, 'ring', 'an unknown style is the ring');
  // 流動光帶 has no entry while it is redesigned: a stored `ribbons` reads as the ring (like the Rust
  // `VisualizerStyle::shown`), and the ribbons' own values are kept.
  const hidden = normalizeVisualizerSettings(/** @type {any} */ ({ style: 'ribbons', ribbons: { opacityPercent: 30 } }));
  assert.equal(hidden.style, 'ring');
  assert.equal(hidden.ribbons.opacityPercent, 30);
  assert.equal(normalizeVisualizerSettings(/** @type {any} */ ({})).style, 'ring', 'a missing style is the ring');
  assert.deepEqual(partial.ribbons, { speedPercent: 100, opacityPercent: 43, smoothingPercent: 60 });
  assert.equal(partial.particles.spreadMode, 'outward');
  assert.equal(partial.particles.angleDeg, 0);
  assert.equal(partial.particles.speedPercent, 200);
  assert.equal(normalizeVisualizerSettings({ style: 'ring' }).style, 'ring');
  assert.equal(normalizeVisualizerSettings({ particles: { spreadMode: 'inward' } }).particles.spreadMode, 'inward');
  // A value saved before the side zones were removed.
  assert.deepEqual(normalizeVisualizerSettings(/** @type {any} */ ({ enabled: false, widthMode: 'manual', widthPercent: 30 })),
    { ...JSON.parse(JSON.stringify(DEFAULT_VISUALIZER_SETTINGS)), enabled: false });
});

test('an old flat settings shape seeds every style once, with the renamed keys; the removed sensitivity is dropped', () => {
  const migrated = normalizeVisualizerSettings(/** @type {any} */ ({
    enabled: true, style: 'ring', particleDirection: 'linear', particleAngleDeg: 45, speedPercent: 130,
    intensityPercent: 70, opacityPercent: 55, smoothingPercent: 20,
  }));
  assert.deepEqual(migrated, {
    enabled: true,
    style: 'ring',
    ribbons: { speedPercent: 130, opacityPercent: 55, smoothingPercent: 20 },
    particles: { speedPercent: 130, opacityPercent: 55, smoothingPercent: 20, spreadMode: 'linear', angleDeg: 45 },
    ring: { speedPercent: 130, opacityPercent: 55, smoothingPercent: 20 },
    milkdrop: { opacityPercent: 100, presetMode: 'cycle', fixedPreset: null, cycleSeconds: 30, blendSeconds: 3 }, // an old flat key never seeds it
    waveform: WAVEFORM_DEFAULTS, // nor this one
  });
  // The new shape wins over a leftover old key; the old keys never come back out.
  const mixed = normalizeVisualizerSettings(/** @type {any} */ ({ opacityPercent: 55, ring: { opacityPercent: 20 } }));
  assert.equal(mixed.ring.opacityPercent, 20);
  assert.equal(mixed.ribbons.opacityPercent, 55);
  for (const old of ['particleDirection', 'particleAngleDeg', 'speedPercent', 'intensityPercent', 'opacityPercent', 'smoothingPercent']) {
    assert.ok(!(old in migrated), old);
  }
});

test('every style keeps its own values: a change touches only the shown style, switching shows the style\'s own', () => {
  const start = normalizeVisualizerSettings({
    style: 'ribbons',
    ribbons: { opacityPercent: 90, speedPercent: 120 },
    particles: { opacityPercent: 40, spreadMode: 'linear', angleDeg: 200 },
    ring: { opacityPercent: 25, smoothingPercent: 5 },
  });
  const changed = withVisualizerStyleValues(start, 'ribbons', { opacityPercent: 10 });
  assert.equal(changed.ribbons.opacityPercent, 10);
  assert.deepEqual(changed.particles, start.particles);
  assert.deepEqual(changed.ring, start.ring);
  const onRing = { ...changed, style: /** @type {const} */ ('ring') };
  assert.deepEqual(visualizerStyleSettings(onRing), {
    speedPercent: 100, opacityPercent: 25, smoothingPercent: 5, spreadMode: 'outward', angleDeg: 90,
  });
  const onParticles = visualizerStyleSettings({ ...changed, style: 'particles' });
  assert.equal(onParticles.opacityPercent, 40);
  assert.equal(onParticles.spreadMode, 'linear');
  assert.equal(onParticles.angleDeg, 200);
  // A stored `ribbons` reads as the ring, but the ribbons' own values stay and their drawing still finds them.
  assert.equal(changed.style, 'ring');
  const onRibbons = { ...changed, style: /** @type {const} */ ('ribbons') };
  assert.equal(visualizerStyleSettings(onRibbons).opacityPercent, 10);
  assert.equal(visualizerStyleSettings(onRibbons).speedPercent, 120);
  // No style has a sensitivity: a stored one is dropped and the drawing values carry none.
  assert.ok(!('sensitivityPercent' in withVisualizerStyleValues(start, 'ribbons', { sensitivityPercent: 5 }).ribbons));
  assert.ok(!('sensitivityPercent' in visualizerStyleSettings(onRibbons)));
  // A patch is clamped like a loaded value, and a key the style does not use is not stored for it.
  assert.equal(withVisualizerStyleValues(start, 'ring', { opacityPercent: 500 }).ring.opacityPercent, 100);
  assert.ok(!('sensitivityPercent' in withVisualizerStyleValues(start, 'ring', { sensitivityPercent: 5 }).ring));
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

test('band bytes, sensitivity scaling and mean level', () => {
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

test('activation needs every condition; playback is none (paused playback keeps the effect on silence)', () => {
  const on = { enabled: true, overlayOpen: true, documentVisible: true, drawable: true };
  assert.equal(isVisualizerActive(on), true);
  for (const key of ['enabled', 'overlayOpen', 'documentVisible', 'drawable']) {
    assert.equal(isVisualizerActive({ ...on, [key]: false }), false, key);
  }
  assert.equal(isVisualizerActive({ ...on, playing: false }), true, 'paused still runs');
});

test('one full-window quad and theme colors', () => {
  const vertices = visualizerQuadVertices();
  assert.equal(vertices.length, 24);
  assert.deepEqual([...vertices.slice(0, 4)], [-1, -1, 0, 0]);
  assert.deepEqual([...vertices.slice(20, 24)], [1, 1, 1, 1]);
  assert.deepEqual(parseRgbToken('255, 0, 51'), [1, 0, 0.2]);
  assert.deepEqual(parseRgbToken(''), [1, 1, 1]);
});

test('ribbons: the approved background preview on the shared prelude (uniforms and the 5-tap band blur)', () => {
  // The ribbons drawing stays reachable by its id while its entry is hidden; an unknown id draws the default ring.
  assert.equal(VISUALIZER_DEFAULT_EFFECT, 'ring');
  assert.equal(visualizerEffect('unknown'), VISUALIZER_EFFECTS.ring);
  assert.equal(visualizerEffect('ribbons'), VISUALIZER_EFFECTS.ribbons);
  assert.equal(visualizerEffect('particles'), VISUALIZER_EFFECTS.particles);
  assert.match(VISUALIZER_SHADER_PRELUDE,
    /float band\(float x\)\{ return \(tap\(x - 0\.04\) \+ tap\(x - 0\.02\) \* 2\. \+ tap\(x\) \* 3\. \+ tap\(x \+ 0\.02\) \* 2\. \+ tap\(x \+ 0\.04\)\) \/ 9\.; \}/);
  const ribbons = VISUALIZER_EFFECTS.ribbons;
  assert.ok(ribbons.fragmentShader.startsWith(VISUALIZER_SHADER_PRELUDE));
  assert.equal(ribbons.fragmentShader.split('float band(').length, 2, 'band() only in the prelude');
  assert.equal(ribbons.primitive, 'triangles');
  assert.equal(ribbons.blend, 'over');
  assert.equal(visualizerVertexCount(ribbons, ribbons.vertices()), 6);
  // Every uniform a shader declares is one the component knows.
  for (const effect of Object.values(VISUALIZER_EFFECTS)) {
    for (const [, name] of `${effect.vertexShader}\n${effect.fragmentShader}`.matchAll(/uniform (?:float|vec2|vec3) (\w+);/g)) {
      assert.ok(VISUALIZER_UNIFORMS.includes(name), name);
    }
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

test('particles: the approved preview (700 seeded points, additive, flow and bass on the CPU)', () => {
  const particles = VISUALIZER_EFFECTS.particles;
  assert.equal(VISUALIZER_PARTICLE_COUNT, 700);
  assert.equal(particles.primitive, 'points');
  assert.equal(particles.blend, 'add');
  assert.deepEqual(particles.attributes, [{ name: 'seed', size: 3 }]);
  assert.equal(visualizerVertexCount(particles, particles.vertices()), 700);
  let n = 0;
  const seeds = visualizerParticleSeeds(4, () => (n += 1) / 10);
  assert.deepEqual([...seeds].map((v) => Math.round(v * 10)), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
  const vs = VISUALIZER_PARTICLES_VERTEX_SHADER;
  assert.match(vs, /float life = fract\(seed\.z \+ flow \* speed\);/);
  assert.match(vs, /float travel = mix\(life, 1\. - life, inward\);/);
  // Radial travel reaches the farthest window corner in pixels, so portrait phones are filled too.
  assert.match(vs, /float farthest = length\(max\(centerPx, size - centerPx\)\);/);
  assert.match(vs, /vec2 p = center \+ dir \* r \* farthest \/ \(size \* \.5\);/);
  assert.match(vs, /float D = length\(size\) \* 0\.5;/);
  assert.match(vs, /p = mix\(p, lin, linear\);/);
  // Size and speed come from their own hashes, not from seed.y (the direction of the radial modes).
  assert.match(vs, /float s = \(3\. \+ 9\. \* a \+ 6\. \* bass \* \(1\. - b\)\) \* \(0\.6 \+ 0\.8 \* sizeRand\);/);
  // The radial modes turn slowly: the angle gets the accumulated `spin`.
  assert.match(vs, /float ang = heading \+ \(seed\.y - 0\.5\) \* spread \+ spin \+ sin\(/);
  assert.match(vs, /float speed = 0\.04 \+ 0\.10 \* speedRand;/);
  assert.doesNotMatch(vs, /\(0\.6 \+ 0\.8 \* seed\.y\)/);
  assert.match(vs, /gl_PointSize = s \* dpr;/);
  assert.match(vs, /vHue = fract\(sin\(dot\(seed, vec3\(12\.9898, 78\.233, 37\.719\)\)\) \* 43758\.5453\);/);
  assert.match(VISUALIZER_PARTICLES_FRAGMENT_SHADER, /vec3 tint = mix\(cText, cAccent, vHue\);/);
  assert.match(VISUALIZER_PARTICLES_FRAGMENT_SHADER, /if \(r2 > 1\.\) discard;/);
});

test('particle settings map to the shader uniforms', () => {
  const full = 2 * Math.PI;
  assert.deepEqual(visualizerParticleUniforms({ spreadMode: 'outward', angleDeg: 45 }), { inward: 0, linear: 0, heading: 0, spread: full });
  assert.deepEqual(visualizerParticleUniforms({ spreadMode: 'inward', angleDeg: 45 }), { inward: 1, linear: 0, heading: 0, spread: full });
  const linear = visualizerParticleUniforms({ spreadMode: 'linear', angleDeg: 90 });
  assert.equal(linear.linear, 1);
  assert.equal(linear.inward, 0);
  assert.ok(Math.abs(linear.heading - Math.PI / 2) < 1e-12);
  // The cover centre in clip space; the window centre without a cover.
  assert.deepEqual(visualizerCoverCenter({ left: 100, top: 100, width: 200, height: 200 }, 1000, 800), [-0.6, 0.5]);
  assert.deepEqual(visualizerCoverCenter(null, 1000, 800), [0, 0]);
  assert.deepEqual(visualizerCoverCenter({ left: 0, top: 0, width: 0, height: 0 }, 1000, 800), [0, 0]);
});

test('speed, flow and bass: the style\'s speed factor, frame-rate independent bass follower', () => {
  assert.equal(visualizerSpeedFactor({ speedPercent: 100 }), 1);
  assert.equal(visualizerSpeedFactor({ speedPercent: 50 }), 0.5);
  assert.ok(Math.abs(visualizerFlowStep(0.5, 2, 0.4, 0.2) - 0.5 * 2 * (0.15 + 0.4 * 1.25 + 0.2 * 1.5)) < 1e-12);
  assert.equal(visualizerFlowStep(0.016, 1, 0, 0), 0.016 * 0.15);
  assert.equal(visualizerLowMean([0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 1, 1]), 0.6);
  // At 60 Hz one step equals the preview's per-frame factor; the same time at 120 Hz gives the same result.
  assert.ok(Math.abs(stepVisualizerBass(0, 0.7, 1 / 60) - 0.25) < 1e-12);
  let a = 0; let b = 0;
  for (let i = 0; i < 6; i += 1) a = stepVisualizerBass(a, 0.7, 1 / 60);
  for (let i = 0; i < 12; i += 1) b = stepVisualizerBass(b, 0.7, 1 / 120);
  assert.ok(Math.abs(a - b) < 1e-9);
  assert.equal(stepVisualizerBass(0, 0.4, 1 / 60), 0);
});

test('ring: per-band normalization against each band own ~3 s mean (its prepareBands hook)', () => {
  const ring = VISUALIZER_EFFECTS.ring;
  assert.equal(visualizerEffect('ring'), ring);
  assert.equal(ring.prepareBands, visualizerRingLevels);
  assert.equal(ring.bandFilter, 'nearest');
  assert.equal(VISUALIZER_EFFECTS.ribbons.bandFilter, 'linear');
  assert.equal(VISUALIZER_EFFECTS.particles.bandFilter, 'linear');
  assert.equal(VISUALIZER_EFFECTS.ribbons.prepareBands, undefined);
  assert.equal(VISUALIZER_EFFECTS.particles.prepareBands, undefined);
  assert.ok(ring.bandState().every((value) => Math.abs(value - VISUALIZER_RING_MEAN_START) < 1e-6));
  assert.equal(visualizerVertexCount(ring, ring.vertices()), 6);
  // dt 0: the mean stays; level = shown / (mean * 1.8 + 0.04), clamped.
  const mean = new Float32Array([0.3, 0.3, 0.3]);
  const bytes = new Uint8Array(3);
  visualizerRingLevels([0.29, 0, 1], mean, 0, bytes);
  assert.ok(Math.abs(bytes[0] - 127.5) <= 1 && bytes[1] === 0 && bytes[2] === 255, String([...bytes]));
  // The mean follows with 1 - exp(-dt / 3).
  const m = new Float32Array([0]);
  visualizerRingLevels([1], m, 3, new Uint8Array(1));
  assert.ok(Math.abs(m[0] - (1 - Math.exp(-1))) < 1e-6);
  // A band that stays loud is no longer the tallest after its mean caught up.
  const loud = new Float32Array([0.3, 0.3]);
  const out = new Uint8Array(2);
  for (let i = 0; i < 600; i += 1) visualizerRingLevels([0.9, 0.2], loud, 1 / 60, out);
  assert.ok(out[0] < 255 && Math.abs(out[0] - out[1]) < 30, `${out[0]} ${out[1]}`);
});

test('ring: geometry from the lyrics centre, rotation and the counter-rotating colour', () => {
  // Lyrics centre (600, 400) in a 1000 x 800 window: m = 2 * min(600, 400, 400, 400) = 800.
  const g = visualizerRingGeometry({ left: 400, top: 200, width: 400, height: 400 }, 1000, 800, 2);
  assert.deepEqual(g.center, [1200, 800]);
  assert.ok(Math.abs(g.radius - 800 * 0.31 * 2) < 1e-9 && Math.abs(g.reach - 800 * 0.15 * 2) < 1e-9);
  // The outer edge (radius with the full bass pulse + the longest bar) stays inside the window.
  assert.ok(g.radius * 1.12 + g.reach <= 800 * 2 / 2 + 1e-9);
  const none = visualizerRingGeometry(null, 1000, 800, 1);
  assert.deepEqual(none.center, [500, 400]);
  assert.equal(visualizerRingGeometry({ left: 0, top: 0, width: 0, height: 0 }, 1000, 800, 1).center[0], 500);
  assert.ok(Math.abs(visualizerRingRotationStep(0.5, 2, 0.5, 0.25) - 0.5 * 2 * (0.02 + 0.5 * 0.04 + 0.25 * 0.6)) < 1e-12);
  // The hue turns the opposite way: rotating the point by -rot under a rotation of rot leaves the same hue.
  assert.equal(visualizerRingHue(0, 1, 0), 0.5 + 0.5 * Math.sin(Math.atan2(0, -1)));
  const rot = 0.7;
  const angle = 1.2;
  const point = (a) => [Math.sin(a), -Math.cos(a)]; // atan2(x, -y) === a
  assert.ok(Math.abs(visualizerRingHue(...point(angle - rot), rot) - visualizerRingHue(...point(angle), 0)) < 1e-12);
  const fs = VISUALIZER_RING_FRAGMENT_SHADER;
  assert.match(fs, /float ang = mod\(atan\(d\.x, -d\.y\) - rot \+ 3\.14159265, 6\.2831853\) - 3\.14159265;/);
  assert.match(fs, /float u = abs\(ang\) \/ 3\.14159265;/);
  assert.match(fs, /float ch = ang > 0\. \? segs : 0\.;[\s\S]*?float a0 = tap\(\(ch \+ idx \+ \.5\) \/ \(2\. \* segs\)\); float a = a0 \* a0;/);
  assert.match(fs, /float r0 = radius \* \(1\. \+ 0\.12 \* bass\);/);
  assert.match(fs, /float len = reach \* \(0\.04 \+ 0\.96 \* a\);/);
  assert.match(fs, /float halfW = 0\.26;/);
  assert.match(fs, /smoothstep\(wPx, wPx - 1\.5, side\)/);
  assert.match(fs, /smoothstep\(len, len \* 0\.55, along\) \* smoothstep\(0\., len \* 0\.45, along\)/);
  assert.match(fs, /float col = bar \* \(0\.7 \+ 0\.6 \* a\);/);
  assert.match(fs, /float hue = 0\.5 \+ 0\.5 \* sin\(atan\(d\.x, -d\.y\) \+ rot\);/);
  assert.ok(!/glow|ringLine/.test(fs), 'no glow and no inner ring line');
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
  // Exactly one effect component is mounted, chosen by the style, and it is the first child of the overlay.
  assert.match(app, /class="now-playing-overlay"[^>]*?inert=\{!isNowPlayingOpen\}\s*>\s*\{#if visualizerSettings\.style === 'milkdrop'\}\s*<MilkdropVisualizer\s+open=\{isNowPlayingOpen\}[\s\S]*?\{:else\}\s*<NowPlayingVisualizer\s+cover=\{coverStageElement\}\s+open=\{isNowPlayingOpen\}/,
    'the canvas is the first child of the overlay');
  // The overlay is the stacking context above the cover backdrop and below the dock and the title bar.
  // A z-index may name a :root custom property (the dock's shared stacking level); resolve it to its number.
  const zIndexValue = (value) => {
    const name = value?.match(/^var\((--[\w-]+)\)$/)?.[1];
    return Number(name ? css.match(new RegExp(`\\n  ${name}: (\\d+);`))?.[1] : value);
  };
  const zIndex = (selector) => zIndexValue(css.match(new RegExp(`\\n${selector.replace(/[.-]/g, (c) => `\\${c}`)} \\{[^}]*?z-index: ([^;]+);`))?.[1]);
  const overlay = zIndex('.now-playing-overlay');
  assert.ok(overlay > 0);
  assert.ok(zIndex('.now-playing-backdrop') < overlay, 'cover backdrop under the overlay');
  assert.ok(overlay < zIndex('.player-dock'), 'dock above the overlay');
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
  assert.match(component, /buildProgram\(context, visualizerEffect\(id\)\)/);
  assert.match(component, /selectEffect\(context, styleId\)/);
  assert.match(component, /context\.blendFunc\(context\.ONE, context\.ONE\)/);
  // Speed scales the shared motion time and the flow; no wall-clock time reaches the shaders.
  assert.match(component, /time \+= dt \* speed;/);
  assert.match(component, /flow \+= visualizerFlowStep\(dt, speed, energy, bass\);/);
  assert.match(component, /setFloat\(uniforms, 't', time\);/);
  // The cover centre is measured on cover / window resize only.
  assert.match(component, /observer\.observe\(stage\)/);
  assert.match(component, /observer\.observe\(lyrics\)/);
  // A style's own band step runs after the shared smoothing; the ring rotation advances with the shared speed.
  assert.match(component, /stepVisualizerBands\(shown, target, dt, values\.smoothingPercent, bytes\);\s*if \(entry\.effect\.prepareBands && bandState\) entry\.effect\.prepareBands\(shown, bandState, dt, bytes\);/);
  assert.match(component, /rot \+= visualizerRingRotationStep\(dt, speed, energy, bass\);/);
  assert.ok(!/querySelector/.test(component.slice(component.indexOf('function frame('), component.indexOf('function startLoop('))));
  // Colors and layout are not read inside the frame.
  const frame = component.slice(component.indexOf('function frame('), component.indexOf('function startLoop('));
  assert.ok(!/getComputedStyle|getBoundingClientRect|innerWidth|innerHeight/.test(frame));
  assert.ok(!/localStorage|sessionStorage|indexedDB/.test(component));
});

test('App places the effect in the now-playing overlay and the 特效 sub-tab shows only the controls of the selected style', () => {
  const start = app.indexOf("{#if visibleNowPlayingSettingsTab === 'effects'}");
  const end = app.indexOf("{:else if settingsSection === 'lyrics'}", start);
  assert.ok(start > 0 && end > start);
  const tab = app.slice(start, end);
  assert.match(tab, /<label class="settings-check">[\s\S]*checked=\{visualizerSettings\.enabled\}/);
  assert.ok(!/widthMode|widthPercent/.test(tab), 'no width controls');
  for (const label of ['啟用特效', '樣式', '擴散方式', '飄動角度']) assert.match(tab, new RegExp(`<strong>${label}</strong>`), label);
  // The sliders come from one table filtered by the shown style's keys; each writes into that style's object only.
  const sliders = app.slice(app.indexOf('const VISUALIZER_SLIDERS'), app.indexOf('const NOW_PLAYING_SETTINGS_TAB_LABELS'));
  // The three shared sliders have no hint line (for every style); the MilkDrop sliders and 波形高度 keep theirs.
  // The sound sensitivity slider was removed (the owner's decision); only the OpenRGB lighting keeps its own.
  assert.ok(!sliders.includes('sensitivityPercent') && !app.includes('聲音靈敏度'), 'no sensitivity slider');
  for (const [key, label] of [['speedPercent', '動畫速度'], ['opacityPercent', '不透明度'], ['smoothingPercent', '回落柔和度']]) {
    assert.match(sliders, new RegExp(`\\{ key: '${key}', label: '${label}', min: `), key);
  }
  for (const [key, label, hint] of [
    ['heightPercent', '波形高度', '頻帶滿刻度時波形的高度，占波形線到它擺動那一側視窗邊緣（2 條向內時是兩條線的中心）之間空間的百分比'],
    ['cycleSeconds', '切換間隔', '每個預設顯示幾秒後換下一個'],
    ['blendSeconds', '轉場時間', '兩個預設之間漸變的秒數，0 秒為直接切換'],
  ]) {
    assert.match(sliders, new RegExp(`key: '${key}', label: '${label}', hint: '${hint}'`), key);
  }
  for (const gone of ['粒子飄動、光環旋轉、波形顏色流動的快慢', '越高，小聲也有明顯的變化', '越高越清楚，越低越淡', '0% 立刻跟著聲音，越高回落越慢、越柔和']) {
    assert.ok(!app.includes(gone), gone);
  }
  // Every style but the waveform shows the table's sliders here, in the table's order (the waveform places them in its groups).
  assert.match(tab, /\{#if visualizerSettings\.style !== 'waveform'\}\s*\{#each VISUALIZER_SLIDERS\.filter\(/);
  assert.match(tab, /\{#each VISUALIZER_SLIDERS\.filter\(\(slider\) => visualizerShownSliderKeys\(visualizerSettings, VISUALIZER_SLIDERS\.map\(\(entry\) => entry\.key\)\)\.includes\(slider\.key\)\) as slider \(slider\.key\)\}/);
  assert.match(tab, /<strong>\{label\}<\/strong><output>\{shownValues\[slider\.key\]\}\{'unit' in slider \? slider\.unit : '%'\}<\/output>/);
  assert.match(tab, /\{#if 'hint' in slider\}<p class="source-muted-note">\{slider\.hint\}<\/p>\{\/if\}/);
  assert.match(tab, /updateVisualizerStyleValues\(\{ \[slider\.key\]: Number\(event\.currentTarget\.value\) \}\)/);
  assert.match(app, /function updateVisualizerStyleValues\([^)]*\): void \{\s*updateVisualizerSettings\(withVisualizerStyleValues\(visualizerSettings, visualizerSettings\.style, patch\), immediate\);/);
  // The spread mode row only for particles; the angle slider only for 單一方向.
  assert.match(tab, /\{#each VISUALIZER_STYLE_CHOICES as \[style, label, hint\] \(style\)\}[\s\S]*?updateVisualizerSettings\(\{ style \}, true\)/);
  const particles = tab.slice(tab.indexOf("{#if visualizerSettings.style === 'particles'}"));
  assert.match(particles, /^\{#if visualizerSettings\.style === 'particles'\}\s*<div class="cover-corner-setting" role="group" aria-label="擴散方式">[\s\S]*?\{#each VISUALIZER_SPREAD_CHOICES as \[spreadMode, label, hint\] \(spreadMode\)\}[\s\S]*?\{#if visualizerSettings\.particles\.spreadMode === 'linear'\}\s*<div class="lyrics-preference-range">[\s\S]*?min=\{VISUALIZER_ANGLE_MIN\}\s+max=\{VISUALIZER_ANGLE_MAX\}[\s\S]*?\{\/if\}\s*\{\/if\}\s*<!--[\s\S]*?-->\s*\{#if visualizerSettings\.style !== 'waveform'\}\s*\{#each VISUALIZER_SLIDERS/);
  assert.equal((tab.match(/angleDeg: Number/g) ?? []).length, 1);
  // Nothing of the old names is left.
  for (const old of ['intensityPercent', 'particleDirection', 'particleAngleDeg', 'VISUALIZER_DIRECTION_CHOICES', '特效強度', '特效透明度', '特效平滑', '粒子方向', '粒子角度']) {
    assert.ok(!app.includes(old), old);
  }
  const choices = app.slice(app.indexOf('const VISUALIZER_STYLE_CHOICES'), app.indexOf('const VISUALIZER_SLIDERS'));
  for (const [id, label] of [['particles', '粒子'], ['ring', '環形頻譜'], ['outward', '由內向外'], ['inward', '由外向內'], ['linear', '單一方向']]) {
    assert.match(choices, new RegExp(`\\['${id}', '${label}',`), id);
  }
  // The shown styles and their order: 水平波形, 粒子, 環形頻譜, MilkDrop 預設; 流動光帶 has no entry while it is redesigned.
  const styleList = choices.slice(0, choices.indexOf('] as const;'));
  assert.deepEqual([...styleList.matchAll(/\['(\w+)', '/g)].map((match) => match[1]), ['waveform', 'particles', 'ring', 'milkdrop']);
  assert.ok(!choices.includes("'ribbons'") && !choices.includes('流動光帶'));
  // Only shared classes.
  for (const match of tab.matchAll(/class="([^"]+)"/g)) {
    for (const name of match[1].split(/\s+/)) {
      assert.ok(['settings-panel-header', 'settings-check', 'settings-check-copy', 'cover-corner-setting', 'cover-corner-setting-label',
        'layout-choice-row', 'lyrics-preference-range', 'source-muted-note', 'source-error-message', 'text-field',
        'settings-subsection', 'choice-button-row', 'soft-button'].includes(name), name);
    }
  }
  // Saved through the shared debounced writer.
  assert.match(app, /createNowPlayingAppearanceWriter<VisualizerSettings>\(\{\s*write: setVisualizerSettings,\s*normalize: normalizeVisualizerSettings,/);
  assert.match(app, /loadVisualizerSettings\(\),/);
  assert.ok(!/localStorage[^\n]*visualizer/i.test(app));
});

test('the tab\'s controls per style: ribbons 3 sliders, particles 3 + spread mode (+ angle only for linear), ring 3 (no sensitivity anywhere)', () => {
  const sliderKeys = ['speedPercent', 'opacityPercent', 'smoothingPercent'];
  const shown = (style) => sliderKeys.filter((key) => VISUALIZER_STYLE_KEYS[style].includes(key));
  assert.deepEqual(shown('ribbons'), ['speedPercent', 'opacityPercent', 'smoothingPercent']);
  assert.deepEqual(shown('particles'), ['speedPercent', 'opacityPercent', 'smoothingPercent']);
  assert.deepEqual(shown('ring'), ['speedPercent', 'opacityPercent', 'smoothingPercent']);
  for (const style of Object.keys(VISUALIZER_STYLE_KEYS)) assert.ok(!VISUALIZER_STYLE_KEYS[style].includes('sensitivityPercent'), style);
  assert.deepEqual(VISUALIZER_STYLE_KEYS.particles.slice(3), ['spreadMode', 'angleDeg']);
  assert.ok(!VISUALIZER_STYLE_KEYS.ribbons.includes('spreadMode') && !VISUALIZER_STYLE_KEYS.ring.includes('angleDeg'));
});

test('every fragment shader uses highp where the GPU has it, so device-pixel values do not overflow or step in a 16-bit mediump float', async () => {
  const visualizer = await import('../src/lib/now-playing-visualizer.js');
  for (const name of ['VISUALIZER_RIBBONS_FRAGMENT_SHADER', 'VISUALIZER_PARTICLES_FRAGMENT_SHADER', 'VISUALIZER_RING_FRAGMENT_SHADER']) {
    assert.ok(visualizer[name].startsWith('#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;'), name);
  }
});

test('the radial particle modes turn slowly: about 100 s per revolution, scaled by the speed, not by the loudness', async () => {
  const { visualizerParticleSpinStep, VISUALIZER_PARTICLE_SPIN_RATE } = await import('../src/lib/now-playing-visualizer.js');
  assert.ok(Math.abs((2 * Math.PI) / VISUALIZER_PARTICLE_SPIN_RATE - 105) < 5);
  assert.equal(visualizerParticleSpinStep(1, 1), VISUALIZER_PARTICLE_SPIN_RATE);
  assert.equal(visualizerParticleSpinStep(1, 2), VISUALIZER_PARTICLE_SPIN_RATE * 2);
  assert.equal(visualizerParticleSpinStep(0.5, 1) * 2, visualizerParticleSpinStep(1, 1));
});

test('96 bands: left 48 then right 48; the single-spectrum styles average them, the ring keeps the channels apart', () => {
  assert.equal(VISUALIZER_STEREO_BAND_COUNT, 2 * VISUALIZER_BAND_COUNT);
  const left = Array.from({ length: 48 }, (_, i) => (i === 3 ? 200 : 0));
  const right = Array.from({ length: 48 }, (_, i) => (i === 5 ? 100 : 0));
  const raw = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  visualizerTargetsFromBands([...left, ...right], 100, raw);
  assert.ok(Math.abs(raw[3] - 200 / 255) < 1e-6 && raw[48 + 5] > 0 && raw[5] === 0 && raw[48 + 3] === 0);
  // Averaged for ribbons / particles / MilkDrop-less styles.
  const mixed = visualizerMixTargets(raw, new Float32Array(VISUALIZER_BAND_COUNT), false);
  assert.ok(Math.abs(mixed[3] - 100 / 255) < 1e-6 && Math.abs(mixed[5] - 50 / 255) < 1e-6);
  // The ring gets all 96 untouched.
  const stereo = visualizerMixTargets(raw, new Float32Array(VISUALIZER_STEREO_BAND_COUNT), true);
  assert.deepEqual([...stereo], [...raw]);
  assert.ok(VISUALIZER_EFFECTS.ring.stereo === true);
  assert.ok(!('stereo' in VISUALIZER_EFFECTS.ribbons) && !('stereo' in VISUALIZER_EFFECTS.particles));
  assert.equal(VISUALIZER_EFFECTS.ring.bandState().length, VISUALIZER_STEREO_BAND_COUNT);
  // A 48-value (mono) list feeds both channels.
  const mono = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  visualizerTargetsFromBands(left, 100, mono);
  assert.equal(mono[3], mono[48 + 3]);
  // The ring's left half reads the left channel, its right half the right one.
  assert.match(VISUALIZER_RING_FRAGMENT_SHADER, /ch = ang > 0\. \? segs : 0\./);
  assert.equal(visualizerLowMean(Float32Array.from({ length: 96 }, (_, i) => (i < 6 ? 1 : i >= 48 && i < 54 ? 0.5 : 0)), true), 0.75);
});
