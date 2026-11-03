import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const card = readFileSync(new URL('../src/lib/AlbumCard.svelte', import.meta.url), 'utf8').replace(/
/g, '
');

test('the album card title and info line follow the track list text setting: marquee, hide middle or hide end', () => {
  assert.ok(card.includes("import { loopMarquee } from './loop-marquee.js';"));
  assert.ok(card.includes('getContext<TrackTextOverflowStore | undefined>(TRACK_TEXT_OVERFLOW_CONTEXT)'));
  for (const [name, text] of [['album-card-name', 'displayUnknown(album.displayName)'], ['album-card-summary', 'summary']]) {
    const marquee = `<span class="${name} loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{${text}}</span></span></span>`;
    const ellipsis = `<span class="${name}"><MiddleEllipsis text={${text}} mode={$textOverflowStore === 'middle' ? 'middle' : 'end'} /></span>`;
    const block = `{#if $textOverflowStore === 'marquee'}
    ${marquee}
  {:else}
    ${ellipsis}
  {/if}`;
    assert.ok(card.includes(block), `${name} follows the setting`);
  }
  assert.equal((card.match(/use:loopMarquee/g) ?? []).length, 2);
});
