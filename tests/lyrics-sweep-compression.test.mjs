import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  LYRIC_CUE_LEAD_MS,
  MIN_SWEEP_MS,
  cueLeadMs,
  sweepWordsBeforeNextLine,
} from '../src/lib/lyrics-cue-timing.ts';
import { karaokeLineAnimation } from '../src/lib/lyrics-word-highlight.js';

const words = [
  { s: 1000, e: 1400, t: 'a' },
  { s: 1400, e: 1400, t: '' },
  { s: 1600, e: 2000, t: 'b' },
];

test('a gap at least as long as the animation leaves the very same words', () => {
  assert.equal(sweepWordsBeforeNextLine(words, 1000, 2000 + LYRIC_CUE_LEAD_MS), words);
  assert.equal(sweepWordsBeforeNextLine(words, 1000, 5000), words);
});

test('a shorter gap compresses every word proportionally, first start fixed, last end = next start - animation', () => {
  const next = 2100; // gap to end 100 < 200 -> allowed end 1900
  const out = sweepWordsBeforeNextLine(words, 1000, next);
  assert.equal(out[0].s, 1000);
  assert.ok(Math.abs(out[2].e - (next - LYRIC_CUE_LEAD_MS)) < 1e-9);
  const factor = 900 / 1000;
  out.forEach((w, i) => {
    assert.ok(Math.abs(w.s - (1000 + (words[i].s - 1000) * factor)) < 1e-9);
    assert.ok(Math.abs(w.e - (1000 + (words[i].e - 1000) * factor)) < 1e-9);
    assert.equal(w.t, words[i].t);
  });
  assert.equal(out[1].s, out[1].e, 'zero-length word stays zero length');
});

test('when the start-to-start gap is smaller than the lead, that smaller value is the animation length', () => {
  assert.equal(cueLeadMs(80), 80);
  assert.equal(cueLeadMs(-5), 0);
  const out = sweepWordsBeforeNextLine(words, 2000 - 80 - 0, 2000 + 0); // gap 80: allowed end 1920
  assert.ok(Math.abs(out[2].e - 1920) < 1e-9);
});

test('a whole-line word (SRT/ASS cue) is compressed too', () => {
  const out = sweepWordsBeforeNextLine([{ s: 1000, e: 3000, t: 'x' }], 1000, 3050);
  assert.equal(out[0].s, 1000);
  assert.ok(Math.abs(out[0].e - 2850) < 1e-9);
});

test('no words, no next line, non-finite values: untouched', () => {
  assert.equal(sweepWordsBeforeNextLine([], 0, 100).length, 0);
  assert.equal(sweepWordsBeforeNextLine(words, 1000, null), words);
  assert.equal(sweepWordsBeforeNextLine(words, 1000, undefined), words);
  assert.equal(sweepWordsBeforeNextLine(words, 1000, Number.NaN), words);
  const zero = [{ s: 1000, e: 1000, t: 'z' }];
  assert.equal(sweepWordsBeforeNextLine(zero, 1000, 1000), zero);
});

test('degenerate: next start at or before the previous start keeps a minimum sweep, never lengthens, no NaN', () => {
  const out = sweepWordsBeforeNextLine(words, 1000, 900);
  assert.ok(Math.abs(out[2].e - (1000 + MIN_SWEEP_MS)) < 1e-9);
  for (const w of out) { assert.ok(Number.isFinite(w.s) && Number.isFinite(w.e) && w.e >= w.s); }
  const short = [{ s: 1000, e: 1020, t: 'q' }];
  assert.equal(sweepWordsBeforeNextLine(short, 1000, 1010), short, 'a line already shorter than the floor is not lengthened');
});

test('the display offset does not change the shape: shifting both lines and the position gives the same compression', () => {
  const a = sweepWordsBeforeNextLine(words, 1000, 2100);
  const shifted = words.map((w) => ({ ...w, s: w.s + 7000, e: w.e + 7000 }));
  const b = sweepWordsBeforeNextLine(shifted, 8000, 9100);
  a.forEach((w, i) => {
    assert.ok(Math.abs(b[i].s - 7000 - w.s) < 1e-9);
    assert.ok(Math.abs(b[i].e - 7000 - w.e) < 1e-9);
  });
});

test('karaokeLineAnimation on compressed words spans the compressed time, also when resuming mid-line', () => {
  const out = sweepWordsBeforeNextLine(words, 1000, 2100);
  const widths = [40, 0, 60];
  const fresh = karaokeLineAnimation(out, widths, 1000, 0);
  assert.equal(fresh.delayMs, 0);
  assert.ok(Math.abs(fresh.durationMs - 900) <= 1);
  const resumed = karaokeLineAnimation(out, widths, 1500, 0);
  assert.equal(resumed.delayMs, -500);
  assert.equal(resumed.durationMs, fresh.durationMs);
  const reduced = karaokeLineAnimation(out, widths, 1000, 0, true);
  assert.ok(Math.abs(reduced.durationMs - 900) <= 1);
  const shifted = karaokeLineAnimation(out, widths, 1000 - 300, 300);
  assert.equal(shifted.delayMs, fresh.delayMs);
});

test('LyricsView feeds the next line start to the sweep helper', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.match(view, /timedLines\[index \+ 1\]\?\.startMs/);
  assert.match(view, /sweepWordsBeforeNextLine\(karaokeWordsOf\(line\), prevStartMs, nextStartMs\)/);
});
