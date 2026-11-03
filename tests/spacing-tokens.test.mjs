// Guard: spacing (gap / row-gap / column-gap / margin* / padding*) uses the shared scale tokens, never a px literal
// (the scale is --space-2 / --space-4 / --space-8 / --space-16 in src/app.css; see src/lib/AGENTS.md).
// Scans src/app.css, the <style> blocks of every src/**/*.svelte and the inline style="..." attributes of those files.
// Rules: (a) a literal 2px / 4px / 8px / 16px fails, and so does a snapped value (5px -> --space-4, 7px / 9px / 10px -> --space-8, 14px / 15px / 18px -> --space-16); (b) any other px literal fails unless tests/fixtures/spacing-literals.json
// lists it for that file with the exact current count (c) in both directions. 0px is zero and always allowed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, extname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const SCALE = new Set([2, 4, 8, 16]);
// Off-scale values the user decided to snap to a scale step; they must never come back.
const SNAPPED = new Map([[5, 4], [7, 8], [9, 8], [10, 8], [14, 16], [15, 16], [18, 16]]);
const tokenFor = (value) => SCALE.has(value) ? value : SNAPPED.get(value);
const PROPERTY = /(?<![\w-])((?:row-|column-)?gap|margin(?:-[a-z]+)*|padding(?:-[a-z]+)*)(\s*:\s*)([^;}"'`\n]*\d[^;}"'`\n]*)/g;
const PX = /(?<![\w.])-?(\d+(?:\.\d+)?)px(?![\w])/g;

const rel = (file) => relative(root, file).split('\\').join('/');
const stripCss = (text) => text.replace(/\/\*[\s\S]*?\*\//g, (match) => match.replace(/[^\n]/g, ' '));
const stripHtml = (text) => text.replace(/<!--[\s\S]*?-->/g, (match) => match.replace(/[^\n]/g, ' '));

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) walk(full, out);
    else if (extname(name) === '.svelte') out.push(full);
  }
  return out;
}

// The text regions of one file that hold style declarations: [{ text, kind }], comments blanked out.
function regions(file) {
  const text = readFileSync(join(root, file), 'utf8');
  if (file.endsWith('.css')) return [{ text: stripCss(text), kind: 'css' }];
  const out = [];
  const styleStart = text.search(/<style[\s>]/);
  const markup = styleStart >= 0 ? text.slice(0, styleStart) : text;
  if (styleStart >= 0) {
    const end = text.indexOf('</style>', styleStart);
    out.push({ text: stripCss(text.slice(text.indexOf('>', styleStart) + 1, end < 0 ? undefined : end)), kind: 'style' });
  }
  for (const match of stripHtml(markup).matchAll(/\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)'|\{`([^`]*)`\})/g)) {
    out.push({ text: match[1] ?? match[2] ?? match[3] ?? '', kind: 'inline' });
  }
  return out;
}

function selectorAt(text, index) {
  const open = text.lastIndexOf('{', index);
  if (open < 0) return '(inline)';
  const before = text.slice(0, open);
  const cut = Math.max(before.lastIndexOf('}'), before.lastIndexOf(';'), before.lastIndexOf('{'));
  return before.slice(cut + 1).replace(/\s+/g, ' ').trim().slice(0, 80);
}

const files = ['src/app.css', ...walk(join(root, 'src')).map(rel)];
/** @type {{ file: string, property: string, value: number, selector: string }[]} */
const found = [];
for (const file of files) {
  for (const region of regions(file)) {
    for (const match of region.text.matchAll(PROPERTY)) {
      for (const px of match[3].matchAll(PX)) {
        const value = Number(px[1]);
        if (value === 0) continue;
        found.push({ file, property: match[1], value, selector: region.kind === 'inline' ? '(inline style)' : selectorAt(region.text, match.index) });
      }
    }
  }
}

const fixture = JSON.parse(readFileSync(join(root, 'tests/fixtures/spacing-literals.json'), 'utf8'));
const HOW_TO_FIX =
  'HOW TO FIX: spacing (gap, margin, padding) uses the shared scale tokens var(--space-2) / var(--space-4) / var(--space-8) / var(--space-16) ' +
  '(src/app.css :root); a negative value is calc(-1 * var(--space-N)). A value off the scale is not allowed in new code: pick the nearest scale ' +
  'step. tests/fixtures/spacing-literals.json only lists the already existing off-scale literals (category pending-migration) with their exact ' +
  'count per file; when you remove one, lower or delete its entry, and never raise a count or add an entry for new code.';

test('no scale or snapped px literal in gap, margin or padding: use the --space-* tokens', () => {
  const bad = found.filter((entry) => tokenFor(entry.value) !== undefined);
  assert.deepEqual(bad.map((entry) => `${entry.file}: ${entry.property} uses ${entry.value}px in ${entry.selector}; use var(--space-${tokenFor(entry.value)})`), [], HOW_TO_FIX);
});

test('off-scale px literals in gap, margin and padding match the baseline fixture exactly', () => {
  assert.ok(Array.isArray(fixture.entries) && fixture.entries.length > 0);
  const expected = new Map();
  for (const entry of fixture.entries) {
    assert.equal(entry.category, 'pending-migration', `${entry.where} ${entry.value}: category`);
    assert.ok(typeof entry.reason === 'string' && entry.reason.length > 0, `${entry.where} ${entry.value}: a reason is required`);
    assert.ok(Number.isInteger(entry.count) && entry.count > 0, `${entry.where} ${entry.value}: count must be a positive integer`);
    assert.ok(tokenFor(Number.parseFloat(entry.value)) === undefined, `${entry.where} ${entry.value}: a scale or snapped value never belongs in the fixture`);
    const key = `${entry.where}|${entry.value}`;
    assert.ok(!expected.has(key), `duplicate fixture entry ${key}`);
    expected.set(key, entry.count);
  }
  const actual = new Map();
  for (const entry of found) {
    if (tokenFor(entry.value) !== undefined) continue;
    const key = `${entry.file}|${entry.value}px`;
    actual.set(key, (actual.get(key) ?? 0) + 1);
  }
  const problems = [];
  for (const [key, count] of actual) {
    const want = expected.get(key) ?? 0;
    if (count > want) problems.push(`${key.replace('|', ': ')} appears ${count} times, the fixture allows ${want}: a NEW literal. Use a --space-* token (nearest of 2 / 4 / 8 / 16).`);
  }
  for (const [key, want] of expected) {
    const count = actual.get(key) ?? 0;
    if (count < want) problems.push(`${key.replace('|', ': ')} appears ${count} times, the fixture says ${want}: a literal was removed. Lower the count (or delete the entry) in tests/fixtures/spacing-literals.json.`);
  }
  assert.deepEqual(problems, [], HOW_TO_FIX);
});

test('report: remaining off-scale spacing literals (not a failure)', (t) => {
  const byValue = new Map();
  for (const entry of found) {
    if (tokenFor(entry.value) !== undefined) continue;
    const group = byValue.get(entry.value) ?? { total: 0, files: new Map(), examples: [] };
    group.total += 1;
    group.files.set(entry.file, (group.files.get(entry.file) ?? 0) + 1);
    if (group.examples.length < 3 && !group.examples.includes(entry.selector)) group.examples.push(entry.selector);
    byValue.set(entry.value, group);
  }
  const lines = [...byValue.entries()].sort((a, b) => b[1].total - a[1].total).map(([value, group]) => `${value}px x${group.total} in ${[...group.files].map(([file, count]) => `${file.replace('src/', '')}(${count})`).join(', ')}; e.g. ${group.examples.join(' | ')}`);
  const total = [...byValue.values()].reduce((sum, group) => sum + group.total, 0);
  t.diagnostic(`remaining off-scale literals: ${total}\n${lines.join('\n')}`);
  assert.ok(total >= 0);
});

test('font sizes come from the four --font-* tokens: no px literal in any font-size', () => {
  const files = ['src/app.css', 'src/App.svelte', ...readdirSync(new URL('../src/lib/', import.meta.url)).filter((name) => name.endsWith('.svelte')).map((name) => `src/lib/${name}`)];
  const found = [];
  for (const file of files) {
    const text = readFileSync(new URL(`../${file}`, import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
    for (const match of text.matchAll(/font-size\s*:\s*([^;}{"]+)/g)) {
      const value = match[1].trim();
      if (/\d(?:\.\d+)?px/.test(value) && !/var\(--font-/.test(value)) found.push(`${file}: font-size: ${value}`);
    }
  }
  assert.deepEqual(found, [], `use var(--font-caption / --font-body / --font-title / --font-display) instead of ${found.join(' | ')}`);
});
