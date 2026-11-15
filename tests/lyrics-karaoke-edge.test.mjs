// The karaoke edge's soft band has ONE value (ADR 0041 D10): `KARAOKE_EDGE_EM` in player-lyrics-rules, which the
// Windows native lyrics and the Android floating lyrics draw with (shared vectors `karaokeEdgeHalfWidth`,
// `karaokeAccentShare`, `karaokeEdge`). The Now Playing page draws the same band in CSS, so its
// `--lyric-line-edge` and its gradient must stay the rule's.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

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

test('the Now Playing gradient is the shared accent share: accent at fill - edge, text at fill + edge', () => {
  const rule = karaokeRule().replace(/\s+/g, ' ');
  assert.match(
    rule,
    /linear-gradient\( 90deg, var\(--accent\) calc\(var\(--lyric-line-fill\) - var\(--lyric-line-edge\)\), var\(--text\) calc\(var\(--lyric-line-fill\) \+ var\(--lyric-line-edge\)\) \)/,
  );
  // What that two-stop gradient paints at `x`: accent before the first stop, text after the second, linear between.
  const gradientShare = (/** @type {number} */ x, /** @type {number} */ fill, /** @type {number} */ edge) =>
    Math.min(1, Math.max(0, (fill + edge - x) / (2 * edge)));
  let checked = 0;
  for (const c of v.karaokeAccentShare) {
    if (c.edge === null || !(c.halfWidth > 0)) continue;
    assert.ok(Math.abs(gradientShare(c.x, c.edge, c.halfWidth) - c.expected) < 1e-9, JSON.stringify(c));
    checked += 1;
  }
  assert.ok(checked > 0);
  // Not started (no edge): no accent at all, as the page's opaque text fill before its animation starts.
  for (const c of v.karaokeAccentShare) if (c.edge === null) assert.equal(c.expected, 0);
});
