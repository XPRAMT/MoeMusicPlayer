import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import {
  LOOP_MARQUEE_SPEED_PX_PER_S,
  isLoopOverflowing,
  loopDistancePx,
  loopDurationSeconds,
  loopMarqueeLayout,
} from '../src/lib/loop-marquee-geometry.js';
import { spectrogramDuration, spectrogramFormatText, spectrogramInfoText } from '../src/lib/spectrogram-info.js';

test('the loop marquee speed is the decided one and the gap is one full-width character (1em)', () => {
  assert.equal(LOOP_MARQUEE_SPEED_PX_PER_S, 20);
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(css, /\.loop-marquee-copy \{\s*margin-left: 1em;/);
  assert.doesNotMatch(css, /--loop-marquee-gap/);
});

test('content that fits (within 1 px) does not loop', () => {
  assert.equal(isLoopOverflowing(200, 200), false);
  assert.equal(isLoopOverflowing(200, 201), false);
  assert.equal(isLoopOverflowing(200, 201.5), true);
  assert.deepEqual(loopMarqueeLayout(200, 150), { overflowing: false, distancePx: 0, durationS: 0 });
  assert.equal(isLoopOverflowing(Number.NaN, 300), false);
  assert.equal(isLoopOverflowing(200, -1), false);
});

test('one loop moves the content plus the gap (one full-width character = the font size), at constant speed', () => {
  assert.equal(loopDistancePx(280, 14), 294);
  assert.equal(loopDurationSeconds(280, 20), 15);
  assert.deepEqual(loopMarqueeLayout(100, 580, false, 20), { overflowing: true, distancePx: 600, durationS: 30 });
  // A smaller font has a smaller gap.
  assert.equal(loopMarqueeLayout(100, 580, false, 12).distancePx, 592);
  // Longer content: a longer cycle at the same speed.
  const short = loopMarqueeLayout(100, 280, false, 14);
  const long = loopMarqueeLayout(100, 580, false, 14);
  assert.equal(short.distancePx / short.durationS, long.distancePx / long.durationS);
  assert.ok(long.durationS > short.durationS);
});

test('reduced motion never loops', () => {
  assert.deepEqual(loopMarqueeLayout(100, 900, true), { overflowing: false, distancePx: 0, durationS: 0 });
});

test('the spectrogram info text uses the Now Playing format string and shows no analysis rate', () => {
  assert.equal(
    spectrogramInfoText({ codec: 'flac', sourceSampleRateHz: 48000, bitDepth: 24, bitrateBps: 1_600_000, channels: 2, durationMs: 184_000 }),
    'FLAC．48 kHz．24 bit．1.6 Mbps · 2 ch · 3:04',
  );
  // Lossy: no bit depth.
  assert.equal(
    spectrogramInfoText({ codec: 'mp3', sourceSampleRateHz: 44100, bitDepth: null, bitrateBps: 320_000, channels: 2, durationMs: 61_000 }),
    'MP3．44.1 kHz．320 kbps · 2 ch · 1:01',
  );
  // DSD keeps its 1 bit and shows MHz, never the 352800 Hz analysis rate.
  const dsd = spectrogramInfoText({ codec: 'dsd64', sourceSampleRateHz: 2_822_400, bitDepth: 1, bitrateBps: null, channels: 2, durationMs: 250_000 });
  assert.equal(dsd, 'DSD64．2.8 MHz．1 bit · 2 ch · 4:10');
  assert.doesNotMatch(dsd, /Hz\b(?<!MHz)/);
});

test('an unknown format shows nothing instead of a dash', () => {
  assert.equal(spectrogramFormatText({ codec: null, sourceSampleRateHz: null, bitDepth: null, bitrateBps: null }), '');
  assert.equal(
    spectrogramInfoText({ codec: null, sourceSampleRateHz: null, bitDepth: null, bitrateBps: null, channels: 1, durationMs: 5000 }),
    '1 ch · 0:05',
  );
  assert.equal(spectrogramDuration(Number.NaN), '0:00');
});
