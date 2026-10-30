import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const favorite = readFileSync(new URL('../src/lib/FavoritePopover.svelte', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

test('the heart button is disabled while a favorite save runs and uses the shared 50% disabled look', () => {
  assert.match(favorite, /disabled=\{!trackId \|\| platform === 'unsupported' \|\| saving\}/);
  assert.match(favorite, /class="dock-favorite control-button ui-disabled-look"/);
  for (const name of ['changeMembership', 'createMyLove', 'createPlaylist']) {
    const body = favorite.slice(favorite.indexOf(`async function ${name}`));
    const fn = body.slice(0, body.indexOf('\n  }\n'));
    assert.match(fn, /pendingSaves \+= 1/, name);
    assert.match(fn, /finally \{[\s\S]*pendingSaves -= 1/, name);
  }
});

test('the shared disabled look is 50% opacity and the heart has no own opacity', () => {
  assert.match(css, /\.ui-disabled-look:disabled,\s*\.ui-disabled-look\[aria-disabled="true"\] \{\s*opacity: 0\.5;/);
  const rule = css.slice(css.indexOf('.dock-favorite:disabled {'));
  assert.doesNotMatch(rule.slice(0, rule.indexOf('}')), /opacity/);
});
