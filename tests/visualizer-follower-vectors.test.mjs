// The page's band follower and its Rust port (crates/player-visualizer follower.rs, used by the OpenRGB lighting,
// ADR 0061) are both checked against tests/fixtures/visualizer-follower-vectors.json.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  stepVisualizerBands,
  stepVisualizerBass,
  visualizerLowMean,
  visualizerMixTargets,
  visualizerTargetsFromBands,
  visualizerTimeConstants,
} from '../src/lib/now-playing-visualizer.js';

const vectors = JSON.parse(readFileSync(new URL('./fixtures/visualizer-follower-vectors.json', import.meta.url), 'utf8'));
const close = (actual, expected, what) => assert.ok(Math.abs(actual - expected) <= 1e-5, `${what}: ${actual} != ${expected}`);

test('the time constants match the shared vectors', () => {
  for (const c of vectors.timeConstants) {
    const { attackSec, releaseSec } = visualizerTimeConstants(c.smoothingPercent);
    close(attackSec, c.attackSec, 'attack');
    close(releaseSec, c.releaseSec, 'release');
  }
});

test('the band steps match the shared vectors', () => {
  for (const run of vectors.bandSteps) {
    const shown = new Float64Array(run.start);
    for (const step of run.steps) {
      const mean = stepVisualizerBands(shown, step.target, step.dt, run.smoothingPercent);
      step.shown.forEach((expected, i) => close(shown[i], expected, 'shown'));
      close(mean, step.mean, 'mean');
    }
  }
});

test('the bass kick and the low mean match the shared vectors', () => {
  let bass = 0;
  for (const step of vectors.bass) {
    bass = stepVisualizerBass(bass, step.lowMean, step.dt);
    close(bass, step.bass, 'bass');
  }
  for (const c of vectors.lowMeans) close(visualizerLowMean(c.shown), c.lowMean, 'low mean');
});

test('the mixed targets match the shared vectors', () => {
  const bands = Array.from({ length: 96 }, (_, i) => (i * 37) % 256);
  for (const c of vectors.targetCases) {
    const raw = visualizerTargetsFromBands(bands, c.sensitivityPercent, new Float32Array(96));
    const mixed = visualizerMixTargets(raw, new Float32Array(48), false);
    c.mixed.forEach((expected, i) => close(mixed[i], expected, 'mixed'));
  }
});
