import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

// Settings → 主介面 → 顏色: the accent source choice (ADR 0057).
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const app = readFileSync(path.join(root, 'src/App.svelte'), 'utf8');

test('the colour card offers 固定主色 and 自動取色 as one shared layout choice row next to the accent picker', () => {
  const card = app.slice(app.indexOf('<div class="color-mode-settings">'), app.indexOf('aria-label="顏色模式"'));
  assert.match(card, /<div class="layout-choice-row" role="group" aria-label="主色來源">/);
  for (const mode of ['fixed', 'auto']) {
    assert.match(card, new RegExp(`aria-pressed=\{themePreferences\.accentMode === '${mode}'\}`));
    assert.match(card, new RegExp(`class:is-active=\{themePreferences\.accentMode === '${mode}'\}`));
    assert.ok(card.includes(`updateMainBackgroundLook({ accentMode: '${mode}' }); saveThemePreferencesNow();`), mode);
  }
  assert.match(card, /<strong>固定主色<\/strong>/);
  assert.match(card, /<strong>自動取色<\/strong>/);
  // The fixed colour picker stays: it is the fallback in automatic mode.
  assert.match(card, /updateThemeColor\('accentHex', event\.currentTarget\.value\)/);
  // Shared classes only: no style attribute or new class on the choice row.
  assert.doesNotMatch(card, /accent-mode|style=/);
});

test('the theme is applied with the effective accent, never the fixed one while a pick is active', () => {
  const apply = app.slice(app.indexOf('function applyActiveTheme()'), app.indexOf('function applyActiveTheme()') + 1400);
  assert.match(apply, /const accentHex = selectAccentHex\(\{/);
  assert.match(apply, /applyTheme\(document\.documentElement, themePreferences, \{ contrastBackgroundHex, pageBackgroundHex, accentHex \}\)/);
  assert.equal((app.match(/applyTheme\(document\.documentElement/g) ?? []).length, 1);
});
