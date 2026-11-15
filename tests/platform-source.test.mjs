// Guard: the front end learns its platform only from the backend's `capabilities.platform`, through `src/lib/platform.js`
// (see `src/lib/AGENTS.md`). No other file in `src/` may guess it from the browser (user agent, `navigator.platform`).
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, extname, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isAndroidPlatform, isWindowsPlatform, runtimePlatform, setRuntimePlatform } from '../src/lib/platform.js';
import { defaultTrackColumnPreferences, normalizeTrackColumnPreferences } from '../src/lib/track-columns.js';

const root = fileURLToPath(new URL('..', import.meta.url));
const SHARED_MODULE = 'src/lib/platform.js';
const SOURCE_EXTENSIONS = new Set(['.js', '.ts', '.mjs', '.svelte']);
const FORBIDDEN = [
  { pattern: /navigator\s*\.\s*(userAgent|userAgentData|platform)\b/, what: 'navigator.userAgent / userAgentData / platform' },
  { pattern: /\/(Android|Windows|iPhone|Linux|Mac)[^/\n]*\/i?\.test\(/, what: 'a user-agent regex test' },
  { pattern: /\bisAndroidWebView\b/, what: 'isAndroidWebView (removed; use isAndroidPlatform from platform.js)' },
];

/** @param {string} dir @returns {string[]} */
function sourceFiles(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...sourceFiles(path));
    else if (SOURCE_EXTENSIONS.has(extname(name))) out.push(path);
  }
  return out;
}

test('only src/lib/platform.js knows the platform; nothing in src/ reads it from the browser', () => {
  const violations = [];
  for (const file of sourceFiles(join(root, 'src'))) {
    const rel = relative(root, file).split(sep).join('/');
    if (rel === SHARED_MODULE) continue;
    const lines = readFileSync(file, 'utf8').split('\n');
    lines.forEach((line, index) => {
      for (const { pattern, what } of FORBIDDEN) {
        if (pattern.test(line)) violations.push(`${rel}:${index + 1} uses ${what}`);
      }
    });
  }
  assert.deepEqual(
    violations,
    [],
    'Decide the platform with runtimePlatform() / isAndroidPlatform() / isWindowsPlatform() from src/lib/platform.js '
      + '(App sets it from capabilities.platform), or with App\'s capabilities?.platform.',
  );
});

test('the platform is unknown until App reports the capabilities, then follows them', () => {
  setRuntimePlatform(null);
  assert.equal(runtimePlatform(), null);
  assert.equal(isAndroidPlatform(), false);
  assert.equal(isWindowsPlatform(), false);
  setRuntimePlatform('android');
  assert.equal(runtimePlatform(), 'android');
  assert.equal(isAndroidPlatform(), true);
  assert.equal(isWindowsPlatform(), false);
  setRuntimePlatform('windows');
  assert.equal(isWindowsPlatform(), true);
  assert.equal(isAndroidPlatform(), false);
  setRuntimePlatform(null);
});

test('default list columns follow the reported platform at call time', () => {
  const visibility = (columns) => columns.filter(({ id }) => id === 'createdAt' || id === 'modifiedAt').map(({ id, visible }) => [id, visible]);
  setRuntimePlatform(null);
  assert.deepEqual(visibility(defaultTrackColumnPreferences()), [['createdAt', true], ['modifiedAt', false]]);
  setRuntimePlatform('android');
  assert.deepEqual(visibility(defaultTrackColumnPreferences()), [['createdAt', false], ['modifiedAt', true]]);
  assert.deepEqual(visibility(normalizeTrackColumnPreferences(null)), [['createdAt', false], ['modifiedAt', true]]);
  setRuntimePlatform('windows');
  assert.deepEqual(visibility(defaultTrackColumnPreferences()), [['createdAt', true], ['modifiedAt', false]]);
  setRuntimePlatform(null);
});
