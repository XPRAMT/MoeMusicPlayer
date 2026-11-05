import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { isHorizontallyScrolled, navSwipeDecision, navSwipeOpen } from '../src/lib/nav-swipe-open.js';

const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');

test('state machine: opens at 56 px, not at 55', () => {
  assert.equal(navSwipeDecision(56, 0), 'open');
  assert.equal(navSwipeDecision(55, 0), 'pending');
  assert.equal(navSwipeDecision(0, 0), 'pending');
});

test('state machine: diagonal needs dx > 1.5 * |dy|', () => {
  assert.equal(navSwipeDecision(60, 20), 'open');
  assert.equal(navSwipeDecision(60, 40), 'pending');
  assert.equal(navSwipeDecision(60, 41), 'pending');
});

test('state machine: leftward move over 10 px cancels, up to 10 px does not', () => {
  assert.equal(navSwipeDecision(-10, 0), 'pending');
  assert.equal(navSwipeDecision(-11, 0), 'cancel');
});

test('state machine: vertical move over 24 px that beats dx cancels', () => {
  assert.equal(navSwipeDecision(5, 25), 'cancel');
  assert.equal(navSwipeDecision(5, -25), 'cancel');
  assert.equal(navSwipeDecision(5, 24), 'pending');
  assert.equal(navSwipeDecision(30, 25), 'pending');
});

/** @param {any} props @param {any} [parent] */
const fake = (props, parent = null) => ({ scrollWidth: 100, clientWidth: 100, scrollLeft: 0, parentElement: parent, ...props });
const styleOf = (/** @type {any} */ n) => ({ overflowX: n.overflowX ?? 'visible' });

test('isHorizontallyScrolled: only scrolled auto/scroll scrollers count', () => {
  const scrolled = fake({ scrollWidth: 300, scrollLeft: 40, overflowX: 'auto' });
  assert.equal(isHorizontallyScrolled(/** @type {any} */ (fake({}, scrolled)), styleOf), true);
  assert.equal(isHorizontallyScrolled(/** @type {any} */ (fake({ scrollWidth: 300, scrollLeft: 1, overflowX: 'auto' })), styleOf), false);
  assert.equal(isHorizontallyScrolled(/** @type {any} */ (fake({ scrollWidth: 300, scrollLeft: 40, overflowX: 'hidden' })), styleOf), false);
  assert.equal(isHorizontallyScrolled(/** @type {any} */ (fake({ scrollWidth: 100, scrollLeft: 40, overflowX: 'auto' })), styleOf), false);
  assert.equal(isHorizontallyScrolled(null, styleOf), false);
});

test('action: touch events open once, honour enabled, ignore multi-touch', () => {
  /** @type {Record<string, Function>} */
  const handlers = {};
  const target = { closest: () => null, scrollWidth: 1, clientWidth: 1, scrollLeft: 0, parentElement: null };
  const node = {
    contains: () => true,
    addEventListener(/** @type {string} */ type, /** @type {Function} */ fn, /** @type {any} */ opts) { if (opts?.capture) handlers[type] = fn; },
    removeEventListener() {},
  };
  globalThis.Element = globalThis.Element ?? class {};
  Object.setPrototypeOf(target, globalThis.Element.prototype);
  let opened = 0;
  const action = navSwipeOpen(/** @type {any} */ (node), { enabled: true, onOpen: () => { opened += 1; } });
  const touch = (/** @type {number} */ x, /** @type {number} */ y) => ({ target, touches: [{ clientX: x, clientY: y }] });
  handlers.touchstart(touch(10, 100));
  handlers.touchmove(touch(40, 100));
  assert.equal(opened, 0);
  handlers.touchmove(touch(70, 104));
  handlers.touchmove(touch(90, 104));
  assert.equal(opened, 1);
  action.update({ enabled: false, onOpen: () => { opened += 1; } });
  handlers.touchstart(touch(10, 100));
  handlers.touchmove(touch(90, 100));
  assert.equal(opened, 1);
  action.update({ enabled: true, onOpen: () => { opened += 1; } });
  handlers.touchstart({ target, touches: [{ clientX: 0, clientY: 0 }, { clientX: 5, clientY: 5 }] });
  handlers.touchmove(touch(90, 0));
  assert.equal(opened, 1);
  action.destroy();
});

test('App.svelte wires the action on .workspace with the narrow / panel closed / now-playing closed condition', () => {
  assert.match(app, /<main class="workspace"[^>]*use:navSwipeOpen=\{\{ enabled: isNarrowNav && !isNavPanelOpen && !isNowPlayingOpen, onOpen: openNavPanel \}\}/);
  assert.match(app, /function openNavPanel\(\): void \{\s*isNavPanelOpen = reduceNavPanelOpen\(isNavPanelOpen, 'open', isNarrowNav\);/);
});
