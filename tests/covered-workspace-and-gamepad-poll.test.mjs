import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createGamepadPoller, hasExposedGamepad } from '../src/lib/gamepad-poll.js';

const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');

test('the workspace covered by the open Now Playing page skips rendering its contents', () => {
  assert.match(css, /\.app-shell\.has-now-playing-backdrop > \.workspace \{\s*content-visibility: hidden;\s*\}/);
  // The class follows the open state, and the workspace is a direct child of the shell.
  assert.match(app, /class="app-shell"\s*\n\s*class:has-now-playing-backdrop=\{isNowPlayingOpen\}/);
  assert.match(app, /\n  <main class="workspace" inert=\{isNowPlayingOpen\}/);
  // Hidden only while covered: no other rule hides or pauses the workspace.
  assert.equal((css.match(/content-visibility/g) ?? []).length, 1);
});

test('album detail keeps its artist cut when it reads no width', () => {
  const detail = readFileSync(new URL('../src/lib/AlbumDetail.svelte', import.meta.url), 'utf8');
  assert.match(detail, /const width = box\.clientWidth;\s*\n(?:\s*\/\/.*\n)?\s*if \(!\(width > 0\)\) return;/);
});

function fakeFrames() {
  let next = 1;
  const pending = new Map();
  return {
    requestFrame: (callback) => { const handle = next++; pending.set(handle, callback); return handle; },
    cancelFrame: (handle) => { pending.delete(handle); },
    get count() { return pending.size; },
    run() {
      const callbacks = [...pending.values()];
      pending.clear();
      for (const callback of callbacks) callback();
    },
  };
}

test('only non-null slots count as an exposed pad', () => {
  assert.equal(hasExposedGamepad(null), false);
  assert.equal(hasExposedGamepad([]), false);
  assert.equal(hasExposedGamepad([null, null, null, null]), false);
  assert.equal(hasExposedGamepad([null, { index: 1 }]), true);
});

test('no pad: start polls once and schedules no frame loop', () => {
  const frames = fakeFrames();
  let reads = 0;
  const seen = [];
  const poller = createGamepadPoller({
    getGamepads: () => { reads += 1; return [null, null]; },
    ...frames,
    onFrame: (pads) => seen.push(pads),
  });
  poller.start();
  assert.equal(reads, 1);
  assert.equal(frames.count, 0);
  assert.equal(poller.running, false);
  assert.deepEqual(seen, []);
});

test('a connected pad is polled at once, every frame while exposed, and the loop ends when it disappears', () => {
  const frames = fakeFrames();
  const pad = { index: 0 };
  let pads = [null];
  let idle = 0;
  const seen = [];
  const poller = createGamepadPoller({
    getGamepads: () => pads,
    ...frames,
    onFrame: (current) => seen.push(current[0]),
    onIdle: () => { idle += 1; },
  });
  poller.start();
  assert.equal(poller.running, false);
  // gamepadconnected: the press that exposed the pad is read in the same task, not a frame later.
  pads = [pad];
  poller.start();
  assert.deepEqual(seen, [pad]);
  assert.equal(poller.running, true);
  assert.equal(frames.count, 1);
  // A second connect event while running does not start a second loop.
  poller.start();
  assert.equal(frames.count, 1);
  assert.deepEqual(seen, [pad]);
  frames.run();
  assert.deepEqual(seen, [pad, pad]);
  assert.equal(frames.count, 1);
  // Disconnected: the next frame finds no pad and the loop stops.
  const idleBefore = idle;
  pads = [null];
  frames.run();
  assert.equal(poller.running, false);
  assert.equal(frames.count, 0);
  assert.equal(idle, idleBefore + 1);
  assert.equal(seen.length, 2);
});

test('a throwing frame handler does not end the loop; stop cancels it', () => {
  const frames = fakeFrames();
  const poller = createGamepadPoller({
    getGamepads: () => [{ index: 0 }],
    ...frames,
    onFrame: () => { throw new Error('handler'); },
  });
  assert.throws(() => poller.start(), /handler/);
  assert.equal(frames.count, 1);
  poller.stop();
  assert.equal(frames.count, 0);
  assert.equal(poller.running, false);
});

test('App gates the gamepad poll on an exposed pad', () => {
  assert.match(app, /window\.addEventListener\('gamepadconnected', startGamepadPolling\);\s*\n\s*gamepadPoller\.start\(\);/);
  assert.match(app, /window\.removeEventListener\('gamepadconnected', startGamepadPolling\);\s*\n\s*gamepadPoller\.stop\(\);/);
  assert.doesNotMatch(app, /requestAnimationFrame\(pollGamepads\)/);
  // The update dialog guard and shortcut capture stay in the per-frame handler.
  const handler = app.slice(app.indexOf('function pollGamepads('), app.indexOf('function handleShortcutWheel('));
  assert.match(handler, /document\.querySelector\('\.update-dialog\[open\]'\)/);
  assert.match(handler, /recordShortcutBinding\(\{ device: 'gamepad', code \}\)/);
});
