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
  const start = css.indexOf('.ui-disabled-look:disabled,');
  const block = css.slice(start, css.indexOf('}', start));
  assert.ok(block.includes('.ui-disabled-look[aria-disabled="true"]'));
  assert.match(block, /opacity: 0\.5;/);
  assert.match(block, /cursor: not-allowed;/);
  const rule = css.slice(css.indexOf('.dock-favorite:disabled {'));
  assert.doesNotMatch(rule.slice(0, rule.indexOf('}')), /opacity/);
});

test('no control keeps its own 30-60% disabled opacity: they all share the one 50% rule', async () => {
  const { readdirSync } = await import('node:fs');
  const dir = new URL('../src/lib/', import.meta.url);
  const sources = [['app.css', css], ...readdirSync(dir).filter((name) => name.endsWith('.svelte'))
    .map((name) => [name, readFileSync(new URL(name, dir), 'utf8').replace(/\r\n/g, '\n')])];
  const shared = css.slice(css.indexOf('.ui-disabled-look:disabled,'));
  const sharedEnd = shared.indexOf('}');
  for (const [name, text] of sources) {
    const rules = text.match(/[^{}]*(?::disabled|\.unavailable|aria-disabled)[^{}]*\{[^}]*\}/g) ?? [];
    for (const rule of rules) {
      if (rule.includes('.ui-disabled-look:disabled')) continue;
      const value = rule.match(/opacity:\s*(0?\.\d+)/);
      if (value) assert.ok(!(Number(value[1]) >= 0.3 && Number(value[1]) <= 0.6), `${name}: ${rule.trim().split('\n')[0]}`);
    }
  }
  for (const selector of ['.soft-button:disabled', '.locate-fab:disabled', '.volume-toggle:disabled', 'button.sg-button:disabled']) {
    assert.ok(shared.slice(0, sharedEnd).includes(selector), selector);
  }
});

test('control and play buttons share one near-invisible disabled look; favorite and previous/next keep 50%', () => {
  const start = css.indexOf('.ui-disabled-look:disabled,');
  const shared = css.slice(start, css.indexOf('}', start));
  assert.doesNotMatch(shared, /(^|\n)\.control-button:disabled/);
  assert.match(css, /\n\.control-button:not\(\.ui-disabled-look, \.navigation-control\):disabled,\n\.play-button:disabled \{\s*color: var\(--text\);\s*background: transparent;\s*box-shadow: none;\s*cursor: not-allowed;\s*opacity: 1;\s*\}/);
  assert.equal(css.match(/\.play-button:disabled/g).length, 1);
});
