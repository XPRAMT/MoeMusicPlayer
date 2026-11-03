import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const card = readFileSync(new URL('../src/lib/AlbumCard.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

test('an album card title that is too long scrolls with the shared looping marquee; the info line keeps its ellipsis', () => {
  assert.match(card, /import \{ loopMarquee \} from '\.\/loop-marquee\.js';/);
  assert.match(card, /<span class="album-card-name loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">\{displayUnknown\(album\.displayName\)\}<\/span><\/span><\/span>/);
  assert.match(card, /<span class="album-card-summary"><MiddleEllipsis text=\{summary\} mode="end" \/><\/span>/);
  assert.doesNotMatch(card, /album-card-name"><MiddleEllipsis/);
});
