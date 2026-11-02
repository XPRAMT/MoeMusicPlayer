import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { chooseCardOnClick, chooseCardOnEnter } from '../src/lib/output-device-card.js';

/** A card whose hidden input counts its clicks; `inside` is the selector the clicked element is inside of. */
function card(inside) {
  const input = { clicks: 0, click() { this.clicks += 1; } };
  const target = { closest: (/** @type {string} */ selector) => (inside && selector.split(', ').includes(inside) ? {} : null) };
  return { input, event: { currentTarget: { querySelector: () => input }, target } };
}

test('a click on the card free space chooses it through its input', () => {
  const free = card(null);
  chooseCardOnClick(free.event);
  assert.equal(free.input.clicks, 1);
});

test('the card controls keep their own clicks (volume, delay, remove, 前往授權, the label that toggles natively)', () => {
  for (const control of ['input', 'button', 'label', '[role="slider"]', 'select', 'a']) {
    const inside = card(control);
    chooseCardOnClick(inside.event);
    assert.equal(inside.input.clicks, 0, control);
  }
});

test('Enter switches the card like Space; a held key does not repeat it', () => {
  let clicks = 0;
  let prevented = false;
  const input = { click: () => { clicks += 1; } };
  chooseCardOnEnter({ key: 'Enter', preventDefault: () => { prevented = true; }, currentTarget: input });
  assert.equal(clicks, 1);
  assert.ok(prevented);
  chooseCardOnEnter({ key: 'Enter', repeat: true, preventDefault() {}, currentTarget: input });
  chooseCardOnEnter({ key: ' ', preventDefault() {}, currentTarget: input });
  assert.equal(clicks, 1);
});

test('both device lists draw cards without a visible checkbox or radio; the input stays for the keyboard', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  const hidden = /\.output-device-input \{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.match(hidden, /clip-path: inset\(50%\)/);
  assert.match(hidden, /opacity: 0/);
  assert.match(css, /\.output-device:has\(\.output-device-input:focus-visible\) \{\s*outline: var\(--focus-ring\);/);
  assert.match(css, /\.output-device\.is-playing \{\s*border-color: var\(--selected-border\);\s*\}/);
  for (const [file, type] of [['OutputDevicesSettings.svelte', 'checkbox'], ['AndroidOutputDevicesSettings.svelte', 'radio']]) {
    const component = readFileSync(new URL(`../src/lib/${file}`, import.meta.url), 'utf8');
    assert.match(component, new RegExp(String.raw`class="output-device-input"\s+type="${type}"`), file);
    assert.match(component, /onclick=\{chooseCardOnClick\}/, file);
    assert.match(component, /onkeydown=\{chooseCardOnEnter\}/, file);
    assert.match(component, /class:is-locked=/, file);
  }
});

test('the output device card has no indent and its descriptions share one rule', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  const component = readFileSync(new URL('../src/lib/OutputDevicesSettings.svelte', import.meta.url), 'utf8');
  assert.match(css, /\.output-device-path\s*\{[^}]*padding-left:\s*var\(--output-device-text-indent\);/);
  assert.match(component, /\.output-device-controls\s*\{[^}]*padding-left:\s*var\(--output-device-text-indent\);/);
  assert.match(css, /--output-device-text-indent:\s*calc\(var\(--output-device-dot-size\) \+ var\(--settings-card-padding\)\)/);
  assert.match(css, /\.output-device-toggle\s*\{[^}]*gap:\s*var\(--settings-card-padding\)/, 'the dot gap is the same value the indent uses');
  assert.match(css, /\.output-device-dot\s*\{[^}]*width:\s*var\(--output-device-dot-size\)/);
  const controls = /\.output-device-controls\s*\{([^}]*)\}/.exec(component)?.[1] ?? '';
  assert.doesNotMatch(controls + css.slice(css.indexOf('.output-device {'), css.indexOf('.output-device-note')), /(?:padding|margin)-left:\s*\d+px/, 'no fixed pixel indent inside the output device card');
  assert.match(css, /\.output-device-name\s*\{[^}]*gap:\s*var\(--settings-title-gap\)/);
  const shared = /\.settings-check-copy small,[^{]*\.output-device-path,[^{]*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.match(shared, /font-size:\s*var\(--font-caption\)/);
  assert.match(shared, /line-height:\s*1\.5/);
  assert.doesNotMatch(shared, /color/, 'the shared description rule sets size and line height only; each description keeps its own colour');
  assert.match(css, /\.configured-source-copy,\s*\.configured-source-state\s*\{[^}]*gap:\s*var\(--settings-title-gap\)/);
});

test('every line under a device name starts at the name: one indent variable, no other left offsets', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
  // Every rule that styles a line of the card (path text, its warning and error variants) leaves the left edge alone, except the one indent.
  for (const match of css.matchAll(/([^{}]*\.output-device-path[^{}]*)\{([^}]*)\}/g)) {
    for (const offset of match[2].matchAll(/(padding-left|margin-left|padding-inline-start|margin-inline-start|padding|margin)\s*:\s*([^;]+)/g)) {
      assert.ok(
        (offset[1] === 'padding-left' && /--output-device-text-indent/.test(offset[2])) || (offset[1] === 'margin' && /^0/.test(offset[2].trim())),
        `${match[1].trim()}: ${offset[1]}: ${offset[2].trim()} would move the line away from the name; only var(--output-device-text-indent) is allowed.`,
      );
    }
  }
  // The lines under the name are path/description paragraphs or the controls row, in both the Windows and the Android list.
  for (const file of ['OutputDevicesSettings.svelte', 'AndroidOutputDevicesSettings.svelte']) {
    const source = readFileSync(new URL(`../src/lib/${file}`, import.meta.url), 'utf8');
    const lines = source.slice(source.indexOf('class="output-device-head"')).match(/<(?:p|div) class="output-device-(?:path|controls)[^"]*"/g) ?? [];
    assert.ok(lines.length > 0, file);
  }
});

test('everything inside a device card is one title gap apart; cards are one item gap apart', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.doesNotMatch(css, /\.output-device-path \+ \.output-device-path|\.output-device-head \+ \.output-device-path/, 'no per-line offsets: the card gap does it');
  assert.match(css, /\.output-device-name\s*\{[^}]*gap:\s*var\(--settings-title-gap\)/);
  assert.match(css, /\.output-device\s*\{[^}]*gap:\s*var\(--settings-title-gap\)/);
  assert.match(css, /\.output-device-list\s*\{[^}]*gap:\s*8px|\.output-device-list\s*\{[^}]*gap:\s*var\(--settings-item-gap\)/);
});

test('a button beside the device name does not make the name row taller', () => {
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /\.output-device-head > \.soft-button\s*\{\s*margin-block:\s*calc\(-1 \* var\(--settings-card-padding\)\);/);
  const head = /\.output-device-head\s*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.doesNotMatch(head, /height/, 'the name row has no fixed height');
  const toggle = /\.output-device-toggle\s*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.doesNotMatch(toggle, /min-height|height/);
});
