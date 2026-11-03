import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const cells = read('../src/lib/TrackColumnCells.svelte');
const app = read('../src/App.svelte');
const css = read('../src/app.css');
const rust = read('../src-tauri/src/settings.rs');
const context = read('../src/lib/track-text-overflow-context.ts');
const ipc = read('../src/lib/ipc.ts');

test('the overflow mode type accepts marquee and unknown values fall back to marquee (the default)', async () => {
  assert.match(context, /TrackTextOverflowMode = 'middle' \| 'end' \| 'marquee';/);
  assert.match(ipc, /textOverflowMode: 'middle' \| 'end' \| 'marquee';/);
  assert.match(context, /value === 'middle' \|\| value === 'end' \? value : 'marquee'/);
  assert.doesNotMatch(app, /textOverflowMode === 'middle' \? 'middle' : 'end'/);
  assert.equal((app.match(/normalizeTrackTextOverflowMode\(/g) ?? []).length, 2);
  assert.match(app, /trackTextOverflowMode = \$state<TrackTextOverflowMode>\('marquee'\)/);
  assert.match(app, /writable<TrackTextOverflowMode>\('marquee'\)/);
});

test('Rust has marquee as the default variant, listed first', () => {
  assert.match(rust, /pub enum TrackTextOverflowMode \{\s*#\[default\]\s*Marquee,\s*Middle,\s*End,\s*\}/);
  assert.match(rust, /fn default_track_text_overflow_mode\(\) -> TrackTextOverflowMode \{\s*TrackTextOverflowMode::Marquee\s*\}/);
});

test('the settings row has three buttons with the shared button pattern, marquee leftmost', () => {
  const group = app.slice(app.indexOf('class="track-text-overflow-setting"'));
  const block = group.slice(0, group.indexOf('</div>'));
  assert.equal((block.match(/class="soft-button"/g) ?? []).length, 3);
  assert.match(block, /textOverflowMode: 'marquee' \}\)\}>跑馬燈<\/button>/);
  assert.ok(block.indexOf("'marquee'") < block.indexOf("'middle'") && block.indexOf("'middle'") < block.indexOf("'end'"), 'order: marquee, middle, end');
  assert.match(css, /\.track-text-overflow-setting \{[^}]*repeat\(3, minmax\(0, 1fr\)\)/);
});

test('title, artist and album cells use the shared looping marquee only in marquee mode', () => {
  assert.match(cells, /import \{ loopMarquee \} from '\.\/loop-marquee\.js';/);
  assert.match(cells, /\{#if \$textOverflowStore === 'marquee'\}\s*<span class="loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">\{cell\.text\}<\/span><\/span><\/span>\s*\{:else\}\s*<MiddleEllipsis text=\{cell\.text\} mode=\{ellipsisMode\} \/>/);
  assert.match(cells, /cell\.id === 'title' \|\| cell\.id === 'artist' \|\| cell\.id === 'album'/);
  assert.match(cells, /\$textOverflowStore === 'middle' \? 'middle' : 'end'/);
  assert.equal((cells.match(/use:loopMarquee/g) ?? []).length, 1);
});
