import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const card = readFileSync(new URL('../src/lib/AlbumCard.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

test('the album card title follows the track list text setting: marquee, hide middle or hide end; the info line keeps its ellipsis', () => {
  assert.match(card, /import \{ loopMarquee \} from '\.\/loop-marquee\.js';/);
  assert.match(card, /getContext<TrackTextOverflowStore \| undefined>\(TRACK_TEXT_OVERFLOW_CONTEXT\)/);
  assert.match(card, /\{#if \$textOverflowStore === 'marquee'\}\s*<span class="album-card-name loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">\{displayUnknown\(album\.displayName\)\}<\/span><\/span><\/span>\s*\{:else\}\s*<span class="album-card-name"><MiddleEllipsis text=\{displayUnknown\(album\.displayName\)\} mode=\{\$textOverflowStore === 'middle' \? 'middle' : 'end'\} \/><\/span>\s*\{\/if\}/);
  assert.match(card, /<span class="album-card-summary"><MiddleEllipsis text=\{summary\} mode="end" \/><\/span>/);
});
