import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';

const read = (path) => readFile(new URL(path, import.meta.url), 'utf8');

// The player dock always paints above the narrow navigation panel and its click-outside scrim, so the dock's
// buttons and progress bar work while the panel is open. The three levels are one named set on :root.
test('stacking: scrim < narrow nav panel < player dock, all from the shared :root levels', async () => {
  const css = await read('../src/app.css');
  const root = css.match(/^:root \{([^}]*)\}/)?.[1] ?? '';
  const level = (name) => Number(root.match(new RegExp(`\\n  ${name}: (\\d+);`))?.[1]);
  const scrim = level('--z-nav-panel-scrim');
  const panel = level('--z-nav-panel');
  const dock = level('--z-player-dock');
  assert.ok(Number.isInteger(scrim) && Number.isInteger(panel) && Number.isInteger(dock), 'all three levels are defined on :root');
  assert.ok(scrim < panel, 'the panel is above its scrim');
  assert.ok(panel < dock, 'the dock is above the open panel');

  const rule = (selector) => css.match(new RegExp(`\\n\\s*${selector.replace(/[.-]/g, (c) => `\\${c}`)} \\{([^}]*)\\}`))?.[1] ?? '';
  assert.match(rule('.nav-panel-scrim'), /z-index: var\(--z-nav-panel-scrim\);/);
  assert.match(rule('.app-shell .sidebar.floating-surface'), /z-index: var\(--z-nav-panel\);/);
  assert.match(rule('.player-dock'), /z-index: var\(--z-player-dock\);/);

  // The dock has one level in every state: no other rule overrides its z-index.
  for (const [, selectors, body] of css.matchAll(/\n\s*([^{}\n]*\.player-dock[^{}\n]*)\{([^}]*)\}/g)) {
    if (body.includes('z-index: var(--z-player-dock);')) continue;
    if (!selectors.split(',').some((selector) => /\.player-dock\s*$/.test(selector.trim()))) continue;
    assert.doesNotMatch(body, /z-index/, `${selectors.trim()} must not override the dock level`);
  }
  // Every other use of these levels is the one rule that owns it.
  assert.equal(css.match(/var\(--z-nav-panel-scrim\)/g)?.length, 1);
  assert.equal(css.match(/var\(--z-nav-panel\)/g)?.length, 1);
  assert.equal(css.match(/var\(--z-player-dock\)/g)?.length, 1);
});
