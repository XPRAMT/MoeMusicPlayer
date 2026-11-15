import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { DROP_SHADOW_BLUR_TO_SIGMA, LYRIC_GLOW_BLUR_PX, LYRIC_SHADOW_BLUR_PX, LYRICS_ROW_VERTICAL_PADDING_PX, buildLyricsLayout, computeLyricsInkLineHeight } from '../src/lib/lyrics-window.js';
import { DEFAULT_LYRICS_PREFERENCES } from '../src/lib/lyrics-preferences.js';

const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');

test('row vertical padding equals the first shadow blur radius (tight shadows touch at spacing 0)', () => {
  assert.equal(LYRICS_ROW_VERTICAL_PADDING_PX, LYRIC_SHADOW_BLUR_PX * 2);
  // One source for the two blur radii: the CSS variables are written from the constants, never as literals.
  assert.match(view, /--lyric-shadow-blur:\$\{LYRIC_SHADOW_BLUR_PX\}px;--lyric-glow-blur:\$\{LYRIC_GLOW_BLUR_PX\}px/);
  assert.doesNotMatch(view, /--lyric-(shadow|glow)-blur:\s*\d/, 'no literal blur radius in LyricsView.svelte');
  assert.match(view, /\.lyric-line \{[^}]*overflow: visible;[^}]*padding: var\(--lyric-shadow-blur\) var\(--space-8\);/);
  assert.match(view, /0 0 var\(--lyric-glow-blur\) rgba\(var\(--text-inverse-rgb\), 0\.38\)/);
  assert.match(view, /0 0 var\(--lyric-shadow-blur\) rgba\(var\(--text-inverse-rgb\), 0\.6\)/);
  assert.doesNotMatch(view, /0 1px 3px|0\.82\)/);
});

test('primary line draws its shadow as a filter so the clip does not cut the glow', () => {
  assert.match(view, /data-text-effect='shadow'\] \.lyric-primary \{\s*text-shadow: none;\s*filter:\s*drop-shadow/);
  assert.match(view, /line-height: var\(--lyric-primary-line-height, 1\.35\);/);
  // The primary line has no line limit (user decision): no max-height, no line-clamp, no ellipsis.
  const primary = view.match(/^ {2}\.lyric-primary \{[^}]*\}/m)?.[0] ?? '';
  assert.ok(primary.includes('display: block;'));
  assert.doesNotMatch(primary, /max-height|line-clamp|text-overflow|-webkit-box/);
  assert.doesNotMatch(view, /lyric-primary-line-height, 1\.35\) \* 2/);
});

test('karaoke line in shadow mode: the shadow is a still copy under the line, the animated line has no filter', () => {
  // The stack replaces the line in the row; the copy comes first (painted under), is hidden from assistive
  // technology, holds the same text and is filtered by this instance's SVG filter.
  const stack = view.match(/<div class="lyric-primary-stack">[\s\S]*?<\/div>/)?.[0] ?? '';
  const copy = stack.match(/\{#if preferences\.textEffect === 'shadow'\}<p class="lyric-primary lyric-primary-shadow"[^>]*>.*?<\/p>\{\/if\}/)?.[0] ?? '';
  assert.ok(copy, 'shadow copy only in shadow mode');
  assert.match(copy, /aria-hidden="true"/);
  assert.match(copy, /style:filter=\{`url\(#\$\{shadowFilterId\}\)`\}/);
  // The same word spans as the line (same glyph positions), painted like the line's copies (clipped background): same glyph edges.
  assert.match(copy, /<span class="lyric-karaoke-copy">\{@render karaokeWordSpans\(currentLineWords\.words\)\}<\/span><\/p>/, 'same word spans as the line');
  assert.doesNotMatch(copy, /has-words|class="lyric-karaoke"|use:/);
  assert.ok(stack.indexOf('lyric-primary-shadow') < stack.indexOf('<p class="lyric-primary has-words"'), 'copy under the animated line');
  assert.match(view, /const instanceId = \$props\.id\(\);\s*const shadowFilterId = `lyric-shadow-\$\{instanceId\}`;/, 'one filter id per mounted view');

  // The animated line: no filter. A filtered element paints with the stacking contexts, above plain content, so the
  // line must be a stacking context itself and come after the copy to cover it.
  const animated = view.match(/\.lyrics-view\[data-text-effect='shadow'\] \.lyric-primary\.has-words \{[^}]*\}/)?.[0] ?? '';
  assert.match(animated, /filter: none;/);
  const holder = view.match(/^ {2}\.has-words \{[^}]*\}/m)?.[0] ?? '';
  assert.match(holder, /isolation: isolate;/, 'the line is a stacking context: it paints above the filtered copy before it');
  assert.match(holder, /position: relative;/, 'the line holds the karaoke layers');
  // Layer promotion only for the moving windows and their copies.
  assert.equal(view.match(/will-change/g)?.length, 2);

  // Both share one grid cell (no script positioning); the line's opacity and its transition live on the stack.
  const stackRule = view.match(/^ {2}\.lyric-primary-stack \{[^}]*\}/m)?.[0] ?? '';
  assert.match(stackRule, /display: grid;/);
  assert.match(stackRule, /flex: 0 1 auto;/);
  assert.match(stackRule, /opacity: var\(--lyric-text-opacity, 1\);\s*transition: opacity var\(--lyric-cue-ms\) ease;/);
  assert.doesNotMatch(stackRule, /padding|margin|gap|position/);
  const cell = view.match(/\.lyric-primary-stack > \.lyric-primary \{[^}]*\}/)?.[0] ?? '';
  assert.match(cell, /grid-area: 1 \/ 1;/);
  assert.match(cell, /opacity: 1;/);
  assert.match(cell, /transition: none;/);
});

test('shadow filter: the two drop-shadows without the text, sigma = blur / 2 from the shared constants', () => {
  assert.equal(DROP_SHADOW_BLUR_TO_SIGMA, 0.5, 'Chromium: drop-shadow blur B is a Gaussian of sigma B / 2');
  assert.equal(LYRIC_SHADOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA, 1.5);
  assert.equal(LYRIC_GLOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA, 4);
  const svg = view.match(/\{#if preferences\.textEffect === 'shadow'\}\s*<!--[\s\S]*?-->\s*<svg class="lyric-shadow-defs"[\s\S]*?<\/svg>\s*\{\/if\}/)?.[0] ?? '';
  assert.ok(svg, 'the filter exists only in shadow mode');
  assert.match(svg, /<filter id=\{shadowFilterId\} x="-20%" y="-300%" width="140%" height="700%" color-interpolation-filters="sRGB">/);
  const primitives = [...svg.matchAll(/<(fe[A-Za-z]+)\b([^>]*?)\/?>/g)].map(([, name, attributes]) => `${name} ${attributes.trim()}`.trim());
  assert.deepEqual(primitives, [
    'feGaussianBlur in="SourceAlpha" stdDeviation={LYRIC_SHADOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA} result="a1"',
    'feFlood class="lyric-shadow-flood" flood-opacity="0.6"',
    'feComposite in2="a1" operator="in" result="s1"',
    'feMerge result="t1"', 'feMergeNode in="s1"', 'feMergeNode in="SourceGraphic"',
    'feGaussianBlur in="t1" stdDeviation={LYRIC_GLOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA} result="b2"',
    'feFlood class="lyric-shadow-flood" flood-opacity="0.38"',
    'feComposite in2="b2" operator="in" result="s2"',
    'feMerge', 'feMergeNode in="s2"', 'feMergeNode in="s1"',
  ]);
  assert.doesNotMatch(svg, /stdDeviation="|flood-color="/, 'no literal sigma, no hard-coded colour');
  assert.match(view, /\.lyric-shadow-flood \{\s*flood-color: rgb\(var\(--text-inverse-rgb\)\);\s*\}/);
});

test('ink line-height fits ascenders and descenders around the centred content area', () => {
  // Android (Noto CJK): content 1.16/0.29, ink 0.85/0.25 -> descent side limits: 1.45 - 0.08.
  assert.equal(computeLyricsInkLineHeight({ fontAscent: 1.16, fontDescent: 0.29, inkAscent: 0.85, inkDescent: 0.25 }), 1.37);
  // Ink taller than the content area grows the line instead of clipping.
  assert.equal(computeLyricsInkLineHeight({ fontAscent: 0.9, fontDescent: 0.2, inkAscent: 1.0, inkDescent: 0.2 }), 1.3);
  assert.equal(computeLyricsInkLineHeight({ fontAscent: Number.NaN, fontDescent: 0, inkAscent: 0, inkDescent: 0 }, 1.35), 1.35);
});

test('layout estimate uses the measured ink line-height when provided', () => {
  const rows = [{ text: 'Querying destiny', translation: null, romanization: null }, { text: 'x', translation: null, romanization: null }];
  const layout = buildLyricsLayout(rows, { ...DEFAULT_LYRICS_PREFERENCES, primaryLineHeight: 1.37 }, 0);
  assert.ok(Math.abs(layout.heights[0] - (DEFAULT_LYRICS_PREFERENCES.primaryFontSizePx * 1.37 + LYRICS_ROW_VERTICAL_PADDING_PX)) < 1e-9);
});
