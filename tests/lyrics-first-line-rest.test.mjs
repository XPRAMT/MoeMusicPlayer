import assert from 'node:assert/strict';
import test from 'node:test';
import { buildLyricsLayout, buildTimedLyricTimeline, getLyricsOffset, timedCueScrollTop } from '../src/lib/lyrics-window.js';

const preferences = { primaryFontSizePx: 20, auxiliaryScalePercent: 90, showTranslation: false, showRomanization: false, primaryLineHeight: 1, auxiliaryLineHeight: 1 };

function layoutOf(texts, prefs = preferences) {
  const timeline = buildTimedLyricTimeline(texts.map((text, index) => ({ text, startMs: index * 1000 })));
  return buildLyricsLayout(timeline, prefs, 0);
}

test('before the first line the view rests exactly where the first line will be: index -1 and 0 share one target', () => {
  const layout = layoutOf(['a', 'b', 'c']);
  const viewport = 600;
  const first = timedCueScrollTop(layout, 0, viewport, viewport);
  assert.equal(timedCueScrollTop(layout, -1, viewport, viewport), first);
  // The first row's centre is on the viewport centre: scrollTop = head spacer + half the row - half the scrollport.
  assert.equal(first, viewport / 2 + layout.heights[0] / 2 - viewport / 2);
  assert.ok(timedCueScrollTop(layout, 1, viewport, viewport) > first, 'later lines still scroll further');
});

test('a first line with translation and romanization is centred as one block', () => {
  const rich = { ...preferences, showTranslation: true, showRomanization: true };
  const timeline = buildTimedLyricTimeline([
    { text: 'a', translation: 'x', romanization: 'y', startMs: 0 },
    { text: 'b', startMs: 1000 },
  ]);
  const layout = buildLyricsLayout(timeline, rich, 0);
  const plain = layoutOf(['a', 'b']);
  assert.ok(layout.heights[0] > plain.heights[0], 'the multi-line row is taller');
  const target = timedCueScrollTop(layout, -1, 400, 400);
  assert.equal(target, timedCueScrollTop(layout, 0, 400, 400));
  assert.equal(target, 200 + getLyricsOffset(layout, 0) + layout.heights[0] / 2 - 200);
});

test('a zero-height first row falls back to the first visible row, for index -1 and 0 alike', () => {
  const layout = layoutOf(['', 'b', 'c']);
  assert.equal(layout.heights[0], 0);
  const viewport = 500;
  const expected = viewport / 2 + getLyricsOffset(layout, 1) + layout.heights[1] / 2 - viewport / 2;
  assert.equal(timedCueScrollTop(layout, 0, viewport), expected);
  assert.equal(timedCueScrollTop(layout, -1, viewport), expected);
});

test('no visible row or no row at all gives 0', () => {
  assert.equal(timedCueScrollTop(layoutOf([]), -1, 500), 0);
  assert.equal(timedCueScrollTop(layoutOf([]), 0, 500), 0);
  assert.equal(timedCueScrollTop(layoutOf(['', '']), -1, 500), 0);
});

test('a scrollport shorter than the viewport moves the target by half the difference', () => {
  const layout = layoutOf(['a', 'b']);
  assert.equal(timedCueScrollTop(layout, 0, 600, 560), timedCueScrollTop(layout, 0, 600, 600) + 20);
});

test('starting the first line adds no movement: the plan for a zero distance is none', async () => {
  const { planTimedScroll } = await import('../src/lib/lyrics-scroll-glide.ts').catch(() => import('../src/lib/lyrics-scroll-glide.js'));
  for (const kind of ['advance', 'glide']) {
    assert.equal(planTimedScroll({ kind, glideRunning: false, animationMs: 300, reducedMotion: false, distancePx: 0 }), 'none');
  }
});
