import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { appTooltip } from '../src/lib/app-tooltip.js';

const source = readFileSync(new URL('../src/lib/app-tooltip.js', import.meta.url), 'utf8');
const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');

class FakeElement extends EventTarget {
  attributes = new Map();
  classes = new Set();
  style = { setProperty() {} };
  isConnected = true;
  popoverOpen = false;
  shownFor = [];
  textContent = '';
  classList = {
    add: (name) => this.classes.add(name),
    remove: (name) => this.classes.delete(name),
    contains: (name) => this.classes.has(name),
  };

  setAttribute(name, value) { this.attributes.set(name, value); }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  removeAttribute(name) { this.attributes.delete(name); }
  contains(node) { return node === this; }
  matches(selector) { return selector === ':popover-open' && this.popoverOpen; }
  showPopover(options) { this.popoverOpen = true; this.shownFor.push(options?.source); }
  hidePopover() { this.popoverOpen = false; }
  emit(type, properties = {}) {
    const event = new Event(type);
    for (const [name, value] of Object.entries(properties)) {
      Object.defineProperty(event, name, { configurable: true, value });
    }
    this.dispatchEvent(event);
  }
}

function installTooltipDom() {
  const timers = new Map();
  let nextTimerId = 0;
  let tooltip = null;
  const body = { append(element) { element.isConnected = true; tooltip = element; } };
  const original = {
    window: globalThis.window,
    document: globalThis.document,
    Node: globalThis.Node,
  };
  globalThis.Node = FakeElement;
  globalThis.document = {
    body,
    createElement: () => new FakeElement(),
    querySelector: (selector) => selector === '#moe-app-tooltip' ? tooltip : null,
  };
  globalThis.window = {
    innerWidth: 800,
    innerHeight: 600,
    setTimeout(callback) { const id = ++nextTimerId; timers.set(id, callback); return id; },
    clearTimeout(id) { timers.delete(id); },
    addEventListener() {},
    removeEventListener() {},
    getComputedStyle() { return { getPropertyValue: () => '' }; },
  };
  return {
    restore() {
      if (tooltip) tooltip.isConnected = false;
      globalThis.window = original.window;
      globalThis.document = original.document;
      globalThis.Node = original.Node;
    },
    runTimers() {
      const pending = [...timers.values()];
      timers.clear();
      for (const callback of pending) callback();
    },
  };
}

function rule(selector) {
  const start = css.indexOf(`\n${selector} {`);
  assert.notEqual(start, -1, selector);
  return css.slice(start, css.indexOf('\n}', start));
}

test('tooltip placement is CSS anchor positioning, not JS measuring', () => {
  assert.doesNotMatch(source, /getBoundingClientRect|offsetWidth|offsetHeight|style\.left|style\.top|'resize'|readSafeInsets|getAppTooltipPosition/);
  assert.match(source, /showPopover\(\{ source: target \}\)/);
  assert.match(source, /setAttribute\('popover', 'manual'\)/);
  assert.match(source, /APP_TOOLTIP_DELAY_MS = 500/);
  assert.match(source, /interestfor/);
});

test('tooltip CSS: above, centered on the anchor, flips below, kept inside the safe window', () => {
  const tooltipRule = rule('.app-tooltip');
  assert.match(tooltipRule, /position-area: top;/);
  assert.match(tooltipRule, /justify-self: anchor-center;/);
  assert.doesNotMatch(tooltipRule, /safe anchor-center/);
  assert.match(tooltipRule, /position-try-fallbacks: --app-tooltip-below;/);
  assert.match(tooltipRule, /inset-block: calc\(var\(--space-8\) \+ var\(--android-safe-top, 0px\)\) var\(--space-8\);/);
  assert.match(tooltipRule, /inset-inline: calc\(var\(--space-8\) \+ var\(--android-safe-left, 0px\)\) calc\(var\(--space-8\) \+ var\(--android-safe-right, 0px\)\);/);
  assert.match(tooltipRule, /margin: 0;/);
  const below = css.slice(css.indexOf('@position-try --app-tooltip-below'));
  assert.match(below.slice(0, below.indexOf('\n}')), /position-area: bottom;[^]*inset-block: var\(--space-8\) calc\(var\(--space-8\) \+ var\(--android-safe-bottom, 0px\)\);/);
  assert.match(css, /\.app-tooltip:popover-open \{[^]*@starting-style/);
  assert.match(css, /prefers-reduced-motion: reduce\) \{\s*\.app-tooltip \{ transition: none; \}/);
});

test('tooltip is shown as a popover anchored to its target and hidden again', () => {
  const dom = installTooltipDom();
  let action;
  try {
    const target = new FakeElement();
    action = appTooltip(target, 'Anchored');
    target.emit('pointerenter', { pointerType: 'mouse' });
    dom.runTimers();
    const tip = document.querySelector('#moe-app-tooltip');
    assert.equal(tip.popoverOpen, true);
    assert.deepEqual(tip.shownFor, [target]);
    assert.equal(tip.textContent, 'Anchored');
    assert.equal(target.getAttribute('aria-describedby'), 'moe-app-tooltip');
    target.emit('pointerleave');
    assert.equal(tip.popoverOpen, false);
    assert.equal(target.getAttribute('aria-describedby'), null);
  } finally {
    action?.destroy();
    dom.restore();
  }
});

test('pointer-clicked tooltip hides on pointer leave even while its button keeps focus', () => {
  const dom = installTooltipDom();
  let action;
  try {
    const target = new FakeElement();
    action = appTooltip(target, 'Click action');
    target.emit('pointerenter', { pointerType: 'mouse' });
    dom.runTimers();
    assert.equal(document.querySelector?.('#moe-app-tooltip')?.getAttribute('aria-hidden'), 'false');

    target.emit('focusin');
    target.emit('click', { detail: 1 });
    target.emit('pointerleave');
    dom.runTimers();

    assert.equal(document.querySelector?.('#moe-app-tooltip')?.getAttribute('aria-hidden'), 'true');
  } finally {
    action?.destroy();
    dom.restore();
  }
});

test('keyboard focus keeps its tooltip visible until focus leaves', () => {
  const dom = installTooltipDom();
  let action;
  try {
    const target = new FakeElement();
    action = appTooltip(target, 'Keyboard action');
    target.emit('focusin');
    dom.runTimers();
    assert.equal(document.querySelector('#moe-app-tooltip').getAttribute('aria-hidden'), 'false');

    target.emit('focusout', { relatedTarget: null });
    assert.equal(document.querySelector('#moe-app-tooltip').getAttribute('aria-hidden'), 'true');
  } finally {
    action?.destroy();
    dom.restore();
  }
});
