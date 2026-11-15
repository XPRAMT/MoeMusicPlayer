// The karaoke edge's soft band has ONE value (ADR 0041 D10): `KARAOKE_EDGE_EM` in player-lyrics-rules, which the
// Windows native lyrics and the Android floating lyrics draw with (shared vectors `karaokeEdgeHalfWidth`,
// `karaokeAccentShare`, `karaokeEdge`). The Now Playing page draws the same band with two masked windows (ADR 0041
// D8), so its `--lyric-line-edge` and the windows' masks must stay the rule's.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { karaokeWindowAlpha } from '../src/lib/lyrics-word-highlight.js';

const v = JSON.parse(readFileSync(new URL('./fixtures/lyrics-rules-vectors.json', import.meta.url), 'utf8'));
const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');

/** The declarations of the first `.lyric-karaoke { … }` rule (the one outside the reduced-motion query). */
const karaokeRule = () => {
  const match = /\n {2}\.lyric-karaoke \{\n([\s\S]*?)\n {2}\}/.exec(view);
  assert.ok(match, 'LyricsView.svelte has the .lyric-karaoke rule');
  return match[1];
};

test('the Now Playing soft band is the shared rule\'s em value', () => {
  const edge = /--lyric-line-edge:\s*([\d.]+)em\s*;/.exec(karaokeRule());
  assert.ok(edge, '.lyric-karaoke sets --lyric-line-edge in em');
  const unit = v.karaokeEdgeHalfWidth.find((/** @type {{ fontPx: number }} */ c) => c.fontPx === 1);
  assert.ok(unit, 'the vectors hold the half width of a 1 px font (the em value)');
  assert.equal(Number(edge[1]), unit.expected, 'change KARAOKE_EDGE_EM (player-lyrics-rules, WordLyricsRules.kt) and --lyric-line-edge together');
  for (const c of v.karaokeEdgeHalfWidth) {
    if (c.fontPx > 0) assert.ok(Math.abs(c.expected - Number(edge[1]) * c.fontPx) < 1e-9, `half width at ${c.fontPx} px`);
  }
});

test('the Now Playing windows paint the shared accent share: 1 up to edge - half width, linear to 0 at edge + half width, 0.5 on the edge', () => {
  // The masks are as wide as the band, 2 x `--lyric-line-edge`: the action writes it from the computed value, the
  // text-colour window fades in over it from its left side and the accent window fades out over it to its right side.
  assert.match(view, /karaokeEdgePx\(textStyle\.getPropertyValue\('--lyric-line-edge'\), fontPx\)/);
  assert.match(view, /root\.style\.setProperty\('--lyric-karaoke-band', `\$\{2 \* edge\}px`\)/);
  assert.match(view, /:global\(\.lyric-karaoke-base > \.lyric-karaoke-window\) \{\s*-webkit-mask-image: linear-gradient\(to right, transparent 0, #000 var\(--lyric-karaoke-band\)\);\s*mask-image: linear-gradient\(to right, transparent 0, #000 var\(--lyric-karaoke-band\)\);\s*\}/);
  assert.match(view, /:global\(\.lyric-karaoke-accent > \.lyric-karaoke-window\) \{\s*-webkit-mask-image: linear-gradient\(to left, transparent 0, #000 var\(--lyric-karaoke-band\)\);\s*mask-image: linear-gradient\(to left, transparent 0, #000 var\(--lyric-karaoke-band\)\);\s*\}/);
  assert.match(view, /:global\(\.lyric-karaoke-accent\) \{\s*mix-blend-mode: plus-lighter;/, 'accent x m + text x (1 - m)');
  // What the accent window lets through at `x` with the edge at `q` (the windows' geometry, `karaokeWindowAlpha`) is
  // the rule's share; the text-colour window lets the rest through. The row is wide enough to hold every vector.
  const rowWidth = 1000;
  const pad = 10;
  let checked = 0;
  for (const c of v.karaokeAccentShare) {
    if (c.edge === null) continue;
    if (c.x < 0 || c.x > rowWidth) continue;
    const accent = karaokeWindowAlpha('accent', c.x, c.edge, rowWidth, c.halfWidth, pad);
    // A hard edge (half width 0) is accent strictly left of the edge, as the rule says.
    assert.ok(Math.abs(accent - c.expected) < 1e-9, JSON.stringify(c));
    if (c.halfWidth > 0 || c.x !== c.edge) {
      assert.ok(Math.abs(karaokeWindowAlpha('base', c.x, c.edge, rowWidth, c.halfWidth, pad) - (1 - c.expected)) < 1e-9, JSON.stringify(c));
    }
    checked += 1;
  }
  assert.ok(checked > 0);
  for (const half of [3, 4.2]) {
    assert.ok(Math.abs(karaokeWindowAlpha('accent', 100, 100, rowWidth, half, pad) - 0.5) < 1e-9, 'half and half on the edge');
    assert.ok(Math.abs(karaokeWindowAlpha('accent', 100 - half, 100, rowWidth, half, pad) - 1) < 1e-9);
    assert.ok(Math.abs(karaokeWindowAlpha('accent', 100 + half, 100, rowWidth, half, pad)) < 1e-9);
    assert.ok(Math.abs(karaokeWindowAlpha('accent', 100 + half / 2, 100, rowWidth, half, pad) - 0.25) < 1e-9, 'linear inside the band');
  }
  // Not started (no edge): no accent at all. On the page the layers are hidden until the first word starts (their
  // opacity animation has no backwards fill) and the line's plain text shows.
  for (const c of v.karaokeAccentShare) if (c.edge === null) assert.equal(c.expected, 0);
  assert.match(view, /root\.animate\(\[\{ opacity: 1 \}, \{ opacity: 1 \}\], \{ \.\.\.timing, fill: 'forwards' \}\)/);
  assert.match(view, /:global\(\.lyric-karaoke-layers\) \{[^}]*opacity: 0;/);
});
