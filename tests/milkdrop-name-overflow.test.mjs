import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// The checkout may use CRLF line endings: drop every carriage return before matching.
const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replaceAll(String.fromCharCode(13), '');
const library = read('../src/lib/MilkdropLibrary.svelte');
const app = read('../src/App.svelte');

const mode = (store) => `mode={${store} === 'middle' ? 'middle' : 'end'}`;

test('the MilkDrop library names follow the track list text setting like the album cards', () => {
  assert.ok(library.includes("import { loopMarquee } from './loop-marquee.js';"));
  assert.ok(library.includes("import MiddleEllipsis from './MiddleEllipsis.svelte';"));
  assert.ok(library.includes('getContext<TrackTextOverflowStore | undefined>(TRACK_TEXT_OVERFLOW_CONTEXT)'));
  const title = `{#if $textOverflowStore === 'marquee'}\n      <strong class="loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{parsed.title}</span></span></strong>\n    {:else}\n      <strong><MiddleEllipsis text={parsed.title} ${mode('$textOverflowStore')} /></strong>\n    {/if}`;
  assert.ok(library.includes(title), 'title line');
  // The text column takes the room the row has left, so the fit measures the room really available (a content-sized
  // host would be clipped by its parent instead of shortened).
  assert.ok(library.includes('<div class="configured-source-copy is-fluid">'));
  assert.ok(!library.includes('contentSized'));
  const author = `{#if $textOverflowStore === 'marquee'}\n        <small class="configured-source-location loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{parsed.author}</span></span></small>\n      {:else}\n        <small class="configured-source-location"><MiddleEllipsis text={parsed.author} ${mode('$textOverflowStore')} /></small>\n      {/if}`;
  assert.ok(library.includes(author), 'author line');
  // One shared snippet draws both the installed rows and the online rows.
  assert.equal(library.split('{@render nameCopy(').length - 1, 2);
  assert.equal(library.split('use:loopMarquee').length - 1, 2);
  assert.doesNotMatch(library, /text-overflow:/);
});

test('the current / preview / fixed preset lines of the effects tab use the same markup', () => {
  const snippet = `{#snippet milkdropNameNote(text: string)}\n  {#if $trackTextOverflowStore === 'marquee'}\n    <p class="source-muted-note loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{text}</span></span></p>\n  {:else}\n    <p class="source-muted-note"><MiddleEllipsis text={text} ${mode('$trackTextOverflowStore')} /></p>\n  {/if}\n{/snippet}`;
  assert.ok(app.includes(snippet));
  assert.ok(app.includes("import MiddleEllipsis from './lib/MiddleEllipsis.svelte';"));
  assert.equal(app.split('{@render milkdropNameNote(').length - 1, 2);
  assert.match(app, /milkdropNameNote\(currentLine\.kind === 'preview' \? [^\n]*預覽中：[^\n]*currentLine\.name[^\n]*目前顯示：[^\n]*currentLine\.name/);
  assert.match(app, /milkdropNameNote\([^\n]*目前固定：[^\n]*visualizerSettings\.milkdrop\.fixedPreset/);
  // The names no longer go through a plain paragraph.
  assert.ok(!app.split('\n').some((line) => line.includes('<p class="source-muted-note">') && /預覽中：|目前顯示：|目前固定：/.test(line)));
});

test('the author line of a preset row may use the whole text column (the preset library keeps its buttons at a fixed width)', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replaceAll(String.fromCharCode(13), '');
  assert.match(css, /\.configured-source-copy\.is-fluid \{\n  flex: 1 1 0;\n\}/);
  assert.match(css, /\.configured-source-copy\.is-fluid \.configured-source-location \{\n  max-width: none;\n\}/);
});
