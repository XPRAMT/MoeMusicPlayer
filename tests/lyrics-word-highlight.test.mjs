import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  KARAOKE_WINDOW_PAD_EM, currentWordIndex, karaokeEdgeCentre, karaokeEdgePx, karaokeLineAnimation, karaokeLineCentres,
  karaokeRowFrames, karaokeWindowAlpha,
  karaokeWindowBoxes, karaokeWindowKeyframes, karaokeWindowShift, karaokeWordsOf,
} from '../src/lib/lyrics-word-highlight.js';
import { lyricsForDisplay } from '../src/lib/lyrics-traditional.js';

const words = [
  { s: 1000, e: 1300, t: '早' },
  { s: 1300, e: 1300, t: '' },
  { s: 1500, e: 2000, t: '安 ' },
];

const widths = [30, 0, 50];

/** The edge share (0..1) the curve gives at progress `p` (piecewise linear between its points). */
function easingAt(/** @type {[number, number][]} */ points, /** @type {number} */ p) {
  let value = points[0][0];
  for (let i = 0; i + 1 < points.length; i += 1) {
    const [v0, p0] = points[i];
    const [v1, p1] = points[i + 1];
    if (p >= p0 && p <= p1) return p1 > p0 ? v0 + ((v1 - v0) * (p - p0)) / (p1 - p0) : v1;
    value = v1;
  }
  return value;
}

test('a line with its own end but no word times sweeps as one word from its start to its end', () => {
  const line = { startMs: 2000, endMs: 4000, text: 'Hello world', words: undefined };
  const sweep = karaokeWordsOf(line);
  assert.deepEqual(sweep, [{ s: 2000, e: 4000, t: 'Hello world' }]);
  const a = karaokeLineAnimation(sweep, [110], 2500, 0);
  assert.ok(a);
  assert.equal(a.delayMs, -500);
  assert.equal(a.durationMs, 2000);
  assert.equal(easingAt(a.points, 0), 0);
  assert.equal(easingAt(a.points, 1), 1);
  assert.ok(Math.abs(easingAt(a.points, 0.5) - 0.5) < 1e-3);
  // The offset moves the start and the end alike.
  const shifted = karaokeLineAnimation(sweep, [110], 2500, 300);
  assert.equal(shifted.delayMs, -800);
  assert.equal(shifted.durationMs, 2000);
  // Reduced motion: the whole line lights at its start, like a one-word line.
  const reduced = karaokeLineAnimation(sweep, [110], 2500, 0, true);
  assert.equal(easingAt(reduced.points, 0.001), 1);
});

test('a line without word times and without an end is not swept; word-timed lines keep their words', () => {
  assert.deepEqual(karaokeWordsOf({ startMs: 2000, text: 'plain' }), []);
  assert.deepEqual(karaokeWordsOf({ startMs: 2000, endMs: 2000, text: 'plain' }), []);
  assert.deepEqual(karaokeWordsOf({ startMs: 2000, endMs: 3000, text: '' }), []);
  assert.deepEqual(karaokeWordsOf({ startMs: null, endMs: 3000, text: 'x' }), []);
  assert.deepEqual(karaokeWordsOf(null), []);
  assert.equal(karaokeWordsOf({ startMs: 1000, endMs: 9000, text: '早安', words }), words);
});

test('one edge per line: from the first word start to the last word end, along the karaoke glide', () => {
  const a = karaokeLineAnimation(words, widths, 1100, 0);
  assert.ok(a);
  assert.equal(a.delayMs, -100);
  assert.equal(a.durationMs, 1000);
  assert.deepEqual(a.points[0], [0, 0]);
  assert.deepEqual(a.points.at(-1), [1, 1]);
  a.points.forEach(([, at], i) => assert.ok(at >= 0 && at <= 1 && (i === 0 || at >= a.points[i - 1][1]), 'progress never decreases'));
  // Monotone, never leaves 0..1, and the whole line is lit at the end.
  let last = -1;
  for (let p = 0; p <= 1; p += 0.01) {
    const v = easingAt(a.points, p);
    assert.ok(v >= last - 1e-9 && v >= 0 && v <= 1, `${p}`);
    last = v;
  }
  assert.equal(easingAt(a.points, 1), 1);
  assert.equal(karaokeLineAnimation([], [], 0, 0), null);
  assert.equal(karaokeLineAnimation(words, [0, 0, 0], 0, 0), null);
});

test('the lyric offset moves the edge like it moves the lines', () => {
  // A line shows at `start - offset`; a +200 ms offset starts the edge 200 ms earlier.
  assert.equal(karaokeLineAnimation(words, widths, 1000, 200)?.delayMs, -200);
  assert.equal(currentWordIndex(words, 900, 200), 0);
});

test('reduced motion: no sweep, each word lights wholly at its start', () => {
  const a = karaokeLineAnimation(words, widths, 0, 0, true);
  assert.ok(a);
  // Word 0 (30 of 80) lights at once at its start; word 2 at 1500 ms (input 50%).
  assert.equal(easingAt(a.points, 0.001), 0.375);
  assert.equal(easingAt(a.points, 0.49), 0.375);
  assert.equal(easingAt(a.points, 0.5001), 1);
});

test('only the word being sung is current; gaps, zero-length words and the line ends have none', () => {
  assert.equal(currentWordIndex(words, 999, 0), -1);
  assert.equal(currentWordIndex(words, 1000, 0), 0);
  assert.equal(currentWordIndex(words, 1300, 0), -1, 'the zero-length word and the gap are not lit');
  assert.equal(currentWordIndex(words, 1499, 0), -1);
  assert.equal(currentWordIndex(words, 1500, 0), 2);
  assert.equal(currentWordIndex(words, 2000, 0), -1, 'a word ends at its end');
});

test('the Traditional choice swaps the word texts and keeps their timing', () => {
  const lyrics = {
    lines: [{ startMs: 1000, text: '头发', textTraditional: '頭髮', translation: null, romanization: null,
      words: [{ s: 1000, e: 1200, t: '头' }, { s: 1200, e: 1400, t: '发' }], wordsTraditional: ['頭', '髮'] }],
  };
  const shown = lyricsForDisplay(lyrics, true).lines[0];
  assert.equal(shown.text, '頭髮');
  assert.deepEqual(shown.words.map((w) => [w.s, w.t]), [[1000, '頭'], [1200, '髮']]);
  assert.equal(lyricsForDisplay(lyrics, false).lines[0].words[0].t, '头');
});

/** Linear interpolation of a row's keyframes at `offset` (what the compositor does between them). */
function qAt(/** @type {{ q: number, offset: number }[]} */ frames, /** @type {number} */ offset) {
  for (let i = 0; i + 1 < frames.length; i += 1) {
    const a = frames[i];
    const b = frames[i + 1];
    if (offset >= a.offset && offset <= b.offset && b.offset > a.offset) return a.q + ((b.q - a.q) * (offset - a.offset)) / (b.offset - a.offset);
  }
  return frames[frames.length - 1].q;
}

/** Checks a line's rows: every row's keyframes follow `clamp(x - rowStart, -e, w + e)` exactly, also between the curve's
 *  points, `x` being the band's centre (`F * total` stretched half the band past both ends of the curve's run). */
function checkRows(/** @type {[number, number][]} */ points, /** @type {number[]} */ rowWidths, /** @type {number} */ edge) {
  const total = rowWidths.reduce((sum, w) => sum + w, 0);
  const left = points[0][0] * total;
  const run = points[points.length - 1][0] * total - left;
  const centre = (/** @type {number} */ f) => karaokeEdgeCentre(f * total, left, run, edge);
  const xs = karaokeLineCentres(points, total, edge);
  let rowStart = 0;
  rowWidths.forEach((w, row) => {
    const frames = karaokeRowFrames(points, total, rowStart, w, edge);
    frames.forEach((frame, i) => {
      assert.ok(frame.q >= -edge - 1e-9 && frame.q <= w + edge + 1e-9, `row ${row}: q stays in [-e, w + e]`);
      assert.ok(frame.offset >= 0 && frame.offset <= 1 && (i === 0 || frame.offset >= frames[i - 1].offset), `row ${row}: offsets never decrease`);
    });
    // Every curve point is a keyframe, and a keyframe sits where the centre crosses each clamp bound.
    points.forEach(([, at], k) => {
      assert.ok(frames.some((frame) => frame.offset === at && Math.abs(frame.q - Math.min(w + edge, Math.max(-edge, xs[k] - rowStart))) < 1e-9));
    });
    for (const bound of [rowStart - edge, rowStart + w + edge]) {
      for (let k = 1; k < points.length; k += 1) {
        const [x0, x1] = [xs[k - 1], xs[k]];
        const [at0, at1] = [points[k - 1][1], points[k][1]];
        if (!(x0 < bound && bound < x1)) continue;
        const at = at0 + ((at1 - at0) * (bound - x0)) / (x1 - x0);
        const expected = bound === rowStart - edge ? -edge : w + edge;
        assert.ok(frames.some((frame) => Math.abs(frame.offset - at) < 1e-12 && Math.abs(frame.q - expected) < 1e-9), `row ${row}: keyframe at the clamp bound ${bound}`);
      }
    }
    // Between the keyframes the interpolated q is the clamped centre of the interpolated curve: no rounded corner.
    for (let p = 0; p <= 1.0000001; p += 0.001) {
      // At a step (reduced motion: two points at one progress) both values are right.
      if (points.filter(([, at]) => Math.abs(at - p) < 1e-9).length > 1) continue;
      const f = easingAt(points, Math.min(1, p));
      const expected = Math.min(w + edge, Math.max(-edge, centre(f) - rowStart));
      assert.ok(Math.abs(qAt(frames, Math.min(1, p)) - expected) < 1e-6, `row ${row} at ${p}`);
    }
    // The two ends: not reached yet -> -e (all text colour), passed -> w + e (all accent).
    if (rowStart - edge > xs[0]) assert.equal(frames[0].q, -edge, `row ${row} starts at -e`);
    if (rowStart + w + edge < xs[xs.length - 1]) assert.equal(frames[frames.length - 1].q, w + edge, `row ${row} ends at w + e`);
    rowStart += w;
  });
}

/** The accent share of a row at `x` (px from the row's left) when the band's centre is at `q`: the shared rule. */
const shareAt = (/** @type {number} */ x, /** @type {number} */ q, /** @type {number} */ edge) =>
  edge > 0 ? Math.min(1, Math.max(0, (q + edge - x) / (2 * edge))) : x < q ? 1 : 0;

test('the band comes in and goes out completely: no accent at the first word start, all accent at the end, on every row', () => {
  const sweep = karaokeLineAnimation(words, widths, 1000, 0);
  assert.ok(sweep);
  const straight = /** @type {[number, number][]} */ ([[0, 0], [1, 1]]);
  for (const points of [sweep.points, straight]) {
    for (const rowWidths of [[80], [50, 30], [40, 25, 15]]) {
      const total = rowWidths.reduce((sum, w) => sum + w, 0);
      let rowStart = 0;
      rowWidths.forEach((w, row) => {
        const frames = karaokeRowFrames(points, total, rowStart, w, 3);
        const first = frames[0].q;
        const last = frames[frames.length - 1].q;
        for (let x = 0; x <= w; x += 0.25) {
          // The first word starts at the line's left here (no leading space), so the start has no accent anywhere.
          assert.equal(shareAt(x, first, 3), 0, `row ${row} of ${rowWidths} at the start, x ${x}`);
          assert.equal(shareAt(x, last, 3), 1, `row ${row} of ${rowWidths} at the end, x ${x}`);
        }
        rowStart += w;
      });
    }
  }
  // Reduced motion (no band): the curve as it is.
  assert.deepEqual(karaokeLineCentres([[0.25, 0], [1, 1]], 80, 0), [20, 80]);
});

test('the band centre follows the shared rule', () => {
  assert.equal(karaokeEdgeCentre(10, 10, 50, 3), 7);
  assert.equal(karaokeEdgeCentre(60, 10, 50, 3), 63);
  assert.equal(karaokeEdgeCentre(35, 10, 50, 3), 35);
  assert.equal(karaokeEdgeCentre(20, 10, 50, 0), 20);
  assert.equal(karaokeEdgeCentre(10, 10, 0, 3), 10);
  assert.deepEqual(karaokeLineCentres([[0, 0], [0.5, 0.5], [1, 1]], 80, 3), [-3, 40, 83]);
});

test('row keyframes: one, two and three rows follow the clamped edge, with keyframes at the clamp bounds', () => {
  const sweep = karaokeLineAnimation(words, widths, 1100, 0);
  assert.ok(sweep);
  const straight = /** @type {[number, number][]} */ ([[0, 0], [1, 1]]);
  for (const points of [sweep.points, straight]) {
    checkRows(points, [80], 3);
    checkRows(points, [50, 30], 3);
    checkRows(points, [40, 25, 15], 3);
    checkRows(points, [40, 25, 15], 0);
  }
  // One row: the band's centre runs from half the band left of the line to half the band right of it (the curve's run
  // 0..80 stretched to -3..83).
  assert.deepEqual(karaokeRowFrames(straight, 80, 0, 80, 3), [{ q: -3, offset: 0 }, { q: 83, offset: 1 }]);
  // Two rows of a straight curve (centre x = -3 + 86 p): the first stops at w + e when x passes 53, the second waits at
  // -e until x passes 47.
  assert.deepEqual(karaokeRowFrames(straight, 80, 0, 50, 3), [{ q: -3, offset: 0 }, { q: 53, offset: 56 / 86 }, { q: 53, offset: 1 }]);
  assert.deepEqual(karaokeRowFrames(straight, 80, 50, 30, 3), [{ q: -3, offset: 0 }, { q: -3, offset: 50 / 86 }, { q: 33, offset: 1 }]);
  // Three rows: the middle one has both bounds.
  const middle = karaokeRowFrames(straight, 80, 40, 25, 3);
  assert.deepEqual(middle.map((frame) => frame.q), [-3, -3, 28, 28]);
  assert.ok(Math.abs(middle[1].offset - 40 / 86) < 1e-12 && Math.abs(middle[2].offset - 71 / 86) < 1e-12);
  assert.deepEqual(karaokeRowFrames(straight, 0, 0, 0, 3), []);
});

test('row keyframes under reduced motion keep the steps (two keyframes at one offset)', () => {
  const stepped = karaokeLineAnimation(words, widths, 0, 0, true);
  assert.ok(stepped);
  const frames = karaokeRowFrames(stepped.points, 80, 0, 80, 0);
  const jump = frames.findIndex((frame, i) => i > 0 && frame.offset === frames[i - 1].offset && frame.q > frames[i - 1].q);
  assert.ok(jump > 0, 'a word lights at once');
  checkRows(stepped.points, [30, 50], 0);
});

test('windows: the text-colour window starts at the edge, the accent window ends at it, and each copy moves the opposite way', () => {
  assert.equal(karaokeWindowShift('base', 12, 80), 12);
  assert.equal(karaokeWindowShift('accent', 12, 80), 12 - 80);
  const frames = karaokeRowFrames([[0, 0], [1, 1]], 80, 50, 30, 3);
  for (const layer of /** @type {const} */ (['base', 'accent'])) {
    const keyframes = karaokeWindowKeyframes(layer, frames, 30);
    assert.equal(keyframes.window.length, frames.length);
    keyframes.window.forEach((frame, i) => {
      const x = Number(/^translateX\((-?[\d.]+)px\)$/.exec(frame.transform)?.[1]);
      const opposite = Number(/^translateX\((-?[\d.]+)px\)$/.exec(keyframes.copy[i].transform)?.[1]);
      assert.ok(Math.abs(x - karaokeWindowShift(layer, frames[i].q, 30)) < 1e-3);
      assert.equal(x + opposite, 0, 'the copy cancels the window exactly');
      assert.equal(frame.offset, keyframes.copy[i].offset, 'same keyframe times');
      assert.equal(frame.offset, frames[i].offset);
    });
  }
});

test('window boxes: a row plus the band and the pad; rows meet halfway; the ends reach the pad past the line', () => {
  const rows = [
    { left: 20, top: 2, bottom: 30, width: 200 },
    { left: 60, top: 34, bottom: 62, width: 120 },
    { left: 90, top: 66, bottom: 94, width: 60 },
  ];
  const boxes = karaokeWindowBoxes(rows, 96, 3, 10);
  assert.deepEqual(boxes.map((box) => [box.rowStart, box.rowWidth]), [[0, 200], [200, 120], [320, 60]]);
  assert.deepEqual(boxes.map((box) => [box.top, box.top + box.height]), [[-10, 32], [32, 64], [64, 106]]);
  boxes.forEach((box, i) => {
    assert.equal(box.width, rows[i].width + 2 * 3 + 10);
    assert.equal(box.baseLeft, rows[i].left - 3);
    assert.equal(box.accentLeft, rows[i].left - 3 - 10);
  });
  // What the two windows let through over the row adds up to 1 everywhere, for every edge position.
  for (const q of [-3, 0, 17.5, 60, 63]) {
    for (let x = 0; x <= 60; x += 0.5) {
      const sum = karaokeWindowAlpha('base', x, q, 60, 3, 10) + karaokeWindowAlpha('accent', x, q, 60, 3, 10);
      assert.ok(Math.abs(sum - 1) < 1e-9, `q ${q}, x ${x}`);
    }
  }
  // The ends: at -e the row is all text colour, at w + e all accent.
  assert.equal(karaokeWindowAlpha('accent', 0, -3, 60, 3, 10), 0);
  assert.equal(karaokeWindowAlpha('base', 0, -3, 60, 3, 10), 1);
  assert.equal(karaokeWindowAlpha('accent', 60, 63, 60, 3, 10), 1);
  assert.equal(karaokeWindowAlpha('base', 60, 63, 60, 3, 10), 0);
  // Hard edge (reduced motion): accent strictly left of the edge.
  assert.equal(karaokeWindowAlpha('accent', 9.9, 10, 60, 0, 10), 1);
  assert.equal(karaokeWindowAlpha('accent', 10.1, 10, 60, 0, 10), 0);
  assert.equal(karaokeEdgePx('0.15em', 20), 3);
  assert.equal(karaokeEdgePx(' 0em ', 20), 0);
  assert.equal(karaokeEdgePx('2px', 20), 2);
  assert.equal(karaokeEdgePx('', 20), 0);
});

/** The declarations of the first rule whose selector is exactly `selector` in LyricsView.svelte's style. */
function rule(/** @type {string} */ source, /** @type {string} */ selector) {
  const at = source.indexOf(`\n  ${selector} {\n`);
  assert.ok(at >= 0, `rule ${selector}`);
  return source.slice(at, source.indexOf('\n  }', at));
}

test('karaoke: still copies in moving windows, compositor only, no per-frame script', () => {
  const source = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  // The old way is gone: no animated custom property, no gradient repainted every frame, no CSS keyframes for it.
  assert.doesNotMatch(source + css, /lyric-line-fill|lyric-line-wipe|LYRIC_LINE_ANIMATION/);
  assert.doesNotMatch(css, /@property --lyric-line/);

  // The line and its still shadow copy hold the same word spans (same glyph positions), from one snippet.
  assert.match(source, /\{#snippet karaokeWordSpans\(words: \{ t: string \}\[\]\)\}\{#each wordTexts\(words, null\) as text, wordIndex \(wordIndex\)\}<span class="lyric-word">\{text\}<\/span>\{\/each\}\{\/snippet\}/);
  assert.match(source, /<p class="lyric-primary has-words" data-word-count=\{currentLineWords\.words\.length\}><span class="lyric-karaoke" use:karaokeLine=\{\{ words: currentLineWords\.words, position: currentLineWords\.position, offset: currentLineWords\.offset, playing: currentLineWords\.playing, timeline: currentLineWords\.timeline, at: currentLineWords\.at, run: currentLineWords\.run \}\}>\{@render karaokeWordSpans\(currentLineWords\.words\)\}<\/span><\/p>/);
  // The romanization uses the very same action and snippet: one implementation.
  assert.match(source, /<p class="lyric-romanization has-words"><span class="lyric-karaoke" use:karaokeLine=\{\{ words: currentLineWords\.romanizationWords, position: currentLineWords\.position, offset: currentLineWords\.offset, playing: currentLineWords\.playing, timeline: currentLineWords\.timeline, at: currentLineWords\.at, run: currentLineWords\.run \}\}>\{@render karaokeWordSpans\(currentLineWords\.romanizationWords\)\}<\/span><\/p>/);
  assert.equal(source.match(/function karaokeLine\(/g)?.length, 1);
  assert.doesNotMatch(source, /class="lyric-word" style=/, 'words are not animated one by one');

  // The action: copies are clones of the line's span (word spans kept), geometry from the pure functions.
  const action = source.slice(source.indexOf('  function karaokeLine('), source.indexOf('  // Rows are keyed by their line index only'));
  assert.match(action, /node\.cloneNode\(true\)/);
  assert.match(action, /copy\.className = 'lyric-karaoke-copy';/);
  assert.match(action, /karaokeEdgePx\(textStyle\.getPropertyValue\('--lyric-line-edge'\), fontPx\)/, 'the band comes from --lyric-line-edge');
  assert.match(action, /root\.style\.setProperty\('--lyric-karaoke-band', `\$\{2 \* edge\}px`\)/, 'the mask is 2 x the half width');
  assert.match(action, /KARAOKE_WINDOW_PAD_EM \* fontPx/);
  assert.match(action, /karaokeWindowBoxes\(/);
  assert.match(action, /karaokeRowFrames\(animation\.points, measured\.total, target\.rowStart, target\.rowWidth, measured\.edge\)/);
  assert.match(action, /karaokeWindowKeyframes\(target\.layer, frames, target\.rowWidth\)/);
  assert.match(action, /targets\.push\(\{ window: windowElement, copy: copyBox, layer, rowStart: box\.rowStart, rowWidth: box\.rowWidth \}\)/);
  // The curve follows the clock's timeline (ADR 0028); a new correction (`run`) restarts the animations only.
  assert.match(action, /karaokeLineAnimation\(params\.words, measured\.widths, params\.position, params\.offset, measured\.reduced, measured\.spaces, params\.timeline\)/);
  assert.match(action, /const restart = next\.run !== params\.run;\s*params = next;[\s\S]*if \(measured\) animate\(0\);\s*else build\(\);/);
  // Same timing for every animation; sung text stays lit (fill forwards / both); paused when not playing.
  assert.match(action, /const timing: KeyframeAnimationOptions = \{ delay: animation\.delayMs, duration: animation\.durationMs, easing: 'linear' \};/);
  assert.match(action, /root\.animate\(\[\{ opacity: 1 \}, \{ opacity: 1 \}\], \{ \.\.\.timing, fill: 'forwards' \}\)/, 'layers show from the first word start on');
  assert.match(action, /node\.animate\(\[\{ opacity: 0 \}, \{ opacity: 0 \}\], \{ \.\.\.timing, fill: 'forwards' \}\)/, 'before it the plain text shows: no accent');
  assert.match(action, /target\.window\.animate\(keyframes\.window, \{ \.\.\.timing, fill: 'both' \}\), target\.copy\.animate\(keyframes\.copy, \{ \.\.\.timing, fill: 'both' \}\)/);
  // Playing: anchored at the instant the position was taken (not at the first frame); paused: held where it reached.
  assert.match(action, /if \(params\.playing\) \{\s*anchorAnimation\(created, params\.at\);\s*\} else \{\s*created\.currentTime = reached;\s*created\.pause\(\);\s*\}/);
  // Nothing per frame: no frame callbacks, timers or scroll work; rebuilt only by the ResizeObserver, and only when the rows changed.
  assert.doesNotMatch(action, /requestAnimationFrame|setInterval|setTimeout|onfinish|addEventListener/);
  assert.match(action, /if \(layers && next === signature\) return;/);
  assert.match(action, /new ResizeObserver\(build\)/);
  assert.match(action, /observer\?\.disconnect\(\);\s*for \(const animation of animations\) animation\.cancel\(\);/);
  // Only transform and opacity are animated (compositor properties).
  assert.equal(action.match(/\.animate\(/g)?.length, 4);

  // Styles. The copies are painted like the old gradient line: transparent fill, plain background clipped to the glyphs.
  const copy = rule(source, ':global(.lyric-karaoke-copy)');
  assert.match(copy, /color: transparent;/);
  assert.match(copy, /background-image: linear-gradient\(var\(--lyric-karaoke-ink, var\(--text\)\), var\(--lyric-karaoke-ink, var\(--text\)\)\);/);
  assert.match(copy, /background-clip: text;/);
  assert.match(copy, /box-decoration-break: slice;/);
  const accent = rule(source, ':global(.lyric-karaoke-accent)');
  assert.match(accent, /mix-blend-mode: plus-lighter;/);
  assert.match(accent, /--lyric-karaoke-ink: var\(--accent\);/);
  const group = rule(source, ':global(.lyric-karaoke-group)');
  assert.match(group, /isolation: isolate;/, 'plus-lighter adds to the text-colour layer only');
  assert.match(group, /text-shadow: none;/);
  assert.match(group, /overflow: clip;/, 'travelling windows add no scrollable overflow');
  assert.match(group, new RegExp(`overflow-clip-margin: ${KARAOKE_WINDOW_PAD_EM}em;`), 'same margin as the windows pad');
  const windowRule = rule(source, ':global(.lyric-karaoke-window)');
  assert.match(windowRule, /overflow: hidden;/);
  assert.match(windowRule, /will-change: transform;/);
  assert.match(rule(source, ':global(.lyric-karaoke-still)'), /will-change: transform;/);
  assert.match(rule(source, ':global(.lyric-karaoke-base > .lyric-karaoke-window)'), /\n {4}mask-image: linear-gradient\(to right, transparent 0, #000 var\(--lyric-karaoke-band\)\);/);
  assert.match(rule(source, ':global(.lyric-karaoke-accent > .lyric-karaoke-window)'), /\n {4}mask-image: linear-gradient\(to left, transparent 0, #000 var\(--lyric-karaoke-band\)\);/);
  const layers = rule(source, ':global(.lyric-karaoke-layers)');
  assert.match(layers, /position: absolute;\s*inset: 0;/);
  assert.match(layers, /opacity: 0;/);
  const under = rule(source, ':global(.lyric-karaoke-under)');
  assert.match(under, /color: transparent;/);
  assert.match(action, /if \(lineStyle\.textShadow && lineStyle\.textShadow !== 'none'\) \{\s*root\.append\(textCopy\('lyric-karaoke-box lyric-karaoke-under'/, 'a text-shadow moves to a still copy under the windows');
  // The line's own span is plain text now; it only carries the band's value.
  const span = rule(source, '.lyric-karaoke');
  assert.match(span, /--lyric-line-edge: 0\.15em;/);
  assert.doesNotMatch(span, /animation|background|filter|will-change/);
  // The line keeps its clip box and holds the layers; no filter on it (its shadow is the still copy, lyrics-shadow-geometry.test.mjs).
  const holder = rule(source, '.has-words');
  assert.match(holder, /position: relative;/);
  assert.match(holder, /isolation: isolate;/);
  assert.match(rule(source, '.lyric-primary'), /overflow: hidden;/);
  assert.match(source, /\.lyric-primary\.has-words \{\s*filter: none;/);
  const reduced = source.match(/@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.lyric-karaoke\s*\{[^}]*\}/)?.[0] ?? '';
  assert.match(reduced, /--lyric-line-edge:\s*0em/);
});

test('romanization rows get word spans only with romanizationWords; translations never; romanization shows before translation', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.match(view, /line\?\.romanizationWords \?\? \[\]/);
  assert.match(view, /<p class="lyric-romanization has-words"/);
  assert.doesNotMatch(view, /<p class="lyric-translation has-words"/);
  const markup = view.slice(view.indexOf('</script>'));
  for (const block of markup.split('<div class="lyric-line').slice(1)) {
    const roma = block.indexOf('lyric-romanization');
    const trans = block.indexOf('lyric-translation');
    if (roma >= 0 && trans >= 0) assert.ok(roma < trans, 'romanization comes before translation');
  }
});

test('a rebuild after a seek resumes the edge mid-line and waits before the line', () => {
  const late = karaokeLineAnimation(words, widths, 1800, 0);
  assert.ok(late && late.delayMs < 0 && late.delayMs + late.durationMs > 0, 'mid-line: the edge continues from where it is');
  const done = karaokeLineAnimation(words, widths, 2500, 0);
  assert.ok(done && done.delayMs + done.durationMs <= 0, 'after the line the held fill shows it whole');
  const early = karaokeLineAnimation(words, widths, 900, 0);
  assert.ok(early && early.delayMs > 0, 'before the line nothing is lit');
});
