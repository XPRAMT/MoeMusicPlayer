import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// The checkout may use CRLF line endings: drop every carriage return before matching.
const card = readFileSync(new URL('../src/lib/AlbumCard.svelte', import.meta.url), 'utf8').replaceAll(String.fromCharCode(13), '');

test('the album card title and info line follow the track list text setting: marquee, hide middle or hide end', () => {
  assert.ok(card.includes("import { loopMarquee } from './loop-marquee.js';"));
  assert.ok(card.includes('getContext<TrackTextOverflowStore | undefined>(TRACK_TEXT_OVERFLOW_CONTEXT)'));
  for (const [name, text] of [['album-card-name', 'displayUnknown(album.displayName)'], ['album-card-summary', 'summary']]) {
    const marquee = `<span class="${name} loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{${text}}</span></span></span>`;
    const ellipsis = `<span class="${name}"><MiddleEllipsis text={${text}} mode={$textOverflowStore === 'middle' ? 'middle' : 'end'} /></span>`;
    const block = `{#if $textOverflowStore === 'marquee'}\n    ${marquee}\n  {:else}\n    ${ellipsis}\n  {/if}`;
    assert.ok(card.includes(block), `${name} follows the setting`);
  }
  assert.equal(card.split('use:loopMarquee').length - 1, 2);
});
