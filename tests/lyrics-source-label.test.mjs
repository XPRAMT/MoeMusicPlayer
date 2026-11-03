import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { lyricsProviderLabel } from '../src/lib/lyrics-source-label.js';

const tr = (key) => `tr:${key}`;

test('a provider name from the provider is shown verbatim, without tr()', () => {
  assert.equal(lyricsProviderLabel('hanserlyrics', 'hanser歌詞庫', tr), 'hanser歌詞庫');
  assert.equal(lyricsProviderLabel('hanserlyrics', '  Other Name ', tr), 'Other Name');
});

test('hanser lyrics is never translated: the backend always sends its name', () => {
  assert.equal(lyricsProviderLabel('hanserlyrics', 'hanser-lyrics', tr), 'hanser-lyrics');
  assert.doesNotMatch(lyricsProviderLabel('hanserlyrics', undefined, tr), /^tr:/);
});

test('without a provider name every other provider keeps its built-in label', () => {
  assert.equal(lyricsProviderLabel('netease', undefined, tr), 'tr:網易雲');
  assert.equal(lyricsProviderLabel('qqmusic', undefined, tr), 'tr:QQ 音樂');
  assert.equal(lyricsProviderLabel('local', undefined, tr), 'tr:本機 LRC');
  assert.equal(lyricsProviderLabel('embedded', undefined, tr), 'tr:內嵌歌詞');
});

test('LyricsView takes both labels through the shared function', () => {
  const view = readFileSync(new URL('../src/lib/LyricsView.svelte', import.meta.url), 'utf8');
  assert.match(view, /lyricsProviderLabel\('hanserlyrics', lyrics\.providerName, tr\)/);
  assert.match(view, /lyricsProviderLabel\(candidate\.provider, candidate\.providerName, tr\)/);
  assert.doesNotMatch(view, /hanser歌詞庫/);
});
