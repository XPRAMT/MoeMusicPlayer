import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  DEFAULT_OPENRGB_SETTINGS,
  OPENRGB_BRIGHTNESS_PERCENT_RANGE,
  OPENRGB_COLOR_MODES,
  OPENRGB_FLOOR_PERCENT_RANGE,
  OPENRGB_PORT_RANGE,
  OPENRGB_SENSITIVITY_PERCENT_RANGE,
  OPENRGB_SMOOTHING_PERCENT_RANGE,
} from '../src/lib/openrgb-settings.js';
import { DEFAULT_VISUALIZER_SETTINGS } from '../src/lib/now-playing-visualizer.js';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/openrgb-settings-defaults.json', import.meta.url), 'utf8'));

test('the page defaults of the OpenRGB lighting match the shared fixture', () => {
  assert.deepEqual(JSON.parse(JSON.stringify(DEFAULT_OPENRGB_SETTINGS)), fixture.defaults);
  assert.deepEqual([...OPENRGB_COLOR_MODES], fixture.colorModes);
  assert.deepEqual([...OPENRGB_PORT_RANGE], fixture.ranges.port);
  assert.deepEqual([...OPENRGB_BRIGHTNESS_PERCENT_RANGE], fixture.ranges.brightnessPercent);
  assert.deepEqual([...OPENRGB_SENSITIVITY_PERCENT_RANGE], fixture.ranges.sensitivityPercent);
  assert.deepEqual([...OPENRGB_SMOOTHING_PERCENT_RANGE], fixture.ranges.smoothingPercent);
  assert.deepEqual([...OPENRGB_FLOOR_PERCENT_RANGE], fixture.ranges.floorPercent);
});

test('the lighting starts at the visual effect sensitivity and smoothing', () => {
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.sensitivityPercent, DEFAULT_VISUALIZER_SETTINGS.particles.sensitivityPercent);
  assert.equal(DEFAULT_OPENRGB_SETTINGS.effect.smoothingPercent, DEFAULT_VISUALIZER_SETTINGS.particles.smoothingPercent);
});
