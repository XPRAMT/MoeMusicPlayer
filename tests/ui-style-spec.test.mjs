import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import test from 'node:test';

// The settings style spec (docs/status/ui.md, src/lib/AGENTS.md): cards use the --settings-card-* tokens, font
// weights are 400 / 500 / 600 only.
const root = new URL('../', import.meta.url);
const sources = [
  ['src/app.css', readFileSync(new URL('src/app.css', root), 'utf8')],
  ...readdirSync(new URL('src/lib/', root)).filter((name) => name.endsWith('.svelte')).map((name) => [`src/lib/${name}`, readFileSync(new URL(`src/lib/${name}`, root), 'utf8')]),
];

function rules(text) {
  const out = [];
  const pattern = /([^{}]+)\{([^{}]*)\}/g;
  for (const match of text.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(pattern)) out.push({ selector: match[1].trim(), body: match[2] });
  return out;
}

// A weight that must stay (rendered text, not interface): list the file here with the reason.
const FONT_WEIGHT_EXEMPT = new Set(['src/lib/LyricsView.svelte']); // the lyric weights are the user's setting (var(--lyric-*-weight))

test('font weights are only 400, 500 and 600', () => {
  for (const [file, text] of sources) {
    if (FONT_WEIGHT_EXEMPT.has(file)) continue;
    for (const match of text.matchAll(/font-weight:\s*([^;}]+)/g)) {
      const value = match[1].trim();
      assert.ok(['400', '500', '600', 'inherit', 'normal'].includes(value) || value.startsWith('var('), `${file}: font-weight ${value}. Use 400 (text), 600 (card and control titles, headings, buttons) or 500 (small secondary labels only); a rendered-text exception goes into FONT_WEIGHT_EXEMPT with its reason.`);
    }
  }
});

const CARD_NAMES = 'settings-card|settings-check|lyrics-preference-range|layout-choice-button|theme-color-control|color-mode-settings|track-column-setting-row|configured-sources|sync-progress-banner|output-device|source-action-card|all-files-access-card|resampling-status|source-error-message|source-result-message';
// A rule that styles the card box itself: every selector of the list is a card class (plus state classes), nothing nested.
const CARD_BOX = new RegExp(`^\.(${CARD_NAMES})(\.[\w-]+)*$`);

test('card selectors take padding, radius and background from the --settings-card-* tokens', () => {
  const css = sources[0][1];
  for (const { selector, body } of rules(css)) {
    if (!selector.split(',').every((part) => CARD_BOX.test(part.trim()))) continue;
    for (const match of body.matchAll(/(?:^|;|\s)(padding|border-radius)\s*:\s*([^;]+)/g)) {
      assert.match(match[2], /var\(--settings-/, `${selector} { ${match[1]}: ${match[2].trim()} }: use var(--settings-card-padding) / var(--settings-card-radius) (or another --settings-* token), no px.`);
    }
    assert.doesNotMatch(body, /background:\s*rgba\(var\(--text-rgb\),\s*0\.0(2|24|25)\)/, `${selector}: use var(--settings-card-background) instead of a written-out white tint.`);
  }
});

test('the card base lists the card kinds once and the tokens exist', () => {
  const css = sources[0][1];
  for (const token of ['--settings-card-padding', '--settings-card-radius', '--settings-card-background', '--settings-title-gap', '--settings-item-gap', '--settings-section-gap', '--selected-border']) {
    assert.match(css, new RegExp(`${token}:`), token);
  }
  const base = /\.settings-card,[^{]*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.match(base, /padding:\s*var\(--settings-card-padding\)/);
  assert.match(base, /border-radius:\s*var\(--settings-card-radius\)/);
  assert.match(base, /background:\s*var\(--settings-card-background\)/);
  for (const name of ['theme-color-control', 'color-mode-settings', 'track-column-setting-row', 'output-device']) {
    assert.match(css, new RegExp(String.raw`\.settings-card,[^{]*\.${name}[,\s{]`), `${name} is part of the card base`);
  }
});

test('headings and strong have no browser bold', () => {
  const css = sources[0][1];
  assert.match(css, /h1,\s*h2,\s*h3,\s*h4,\s*h5,\s*h6\s*\{\s*font-weight:\s*600;/);
  assert.match(css, /strong,\s*b\s*\{\s*font-weight:\s*600;/);
  assert.match(css, /\.settings-panel-header h3,\s*\.quick-settings-group h3\s*\{[^}]*font-size:\s*var\(--font-title\);/);
  assert.doesNotMatch(css, /\.settings-panel-header h3,\s*\.quick-settings-group h3\s*\{[^}]*font-weight/, 'headings take the global 600');
});

test('boxed buttons are 600 and the link-like text button is 400', () => {
  const css = sources[0][1];
  const weightOf = (selectorStart) => {
    const hit = rules(css).find(({ selector, body }) => /font-weight/.test(body) && selector.split(',').some((part) => part.trim() === selectorStart));
    return /font-weight:\s*(\d+)/.exec(hit?.body ?? '')?.[1];
  };
  assert.equal(weightOf('.soft-button'), '600');
  assert.equal(weightOf('.primary-button'), '600', '.outline-button, .filter-button and .primary-button share one rule');
  assert.equal(weightOf('.text-button'), '400', 'a link-like button (accent colour, no box) keeps the text weight; give a boxed button 600');
});

test('card and section titles of the sources page, the output cards and the dialogs use the font tokens', () => {
  const css = sources[0][1];
  assert.match(css, /\.configured-sources-title strong\s*\{\s*font-size:\s*var\(--font-body\);/);
  assert.match(css, /\.configured-source-copy strong,[^{]*\{\s*font-size:\s*var\(--font-body\);\s*line-height:\s*normal;/);
  const output = sources.find(([file]) => file === 'src/lib/OutputDevicesSettings.svelte')[1];
  assert.match(output, /\.output-device-controls\s*\{[^}]*font-size:\s*var\(--font-body\);/);
  for (const [file, text] of sources) {
    if (!/TrackDetailsDialog|AboutPage|RemoteSourcesSettings/.test(file)) continue;
    assert.doesNotMatch(text, /font-size:\s*[\d.]+r?em\b/, `${file}: use var(--font-caption) / var(--font-body) / var(--font-title) instead of em or rem font sizes.`);
  }
});

test('the sidebar and navigation components share the card radius', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  for (const selector of ['.nav-link', '.sidebar-search-field', '.nav-panel-toggle', '.sidebar-source']) {
    const body = rules(css).find((rule) => rule.selector === selector)?.body ?? '';
    assert.match(body, /border-radius:\s*var\(--settings-card-radius\)/, `${selector}: use var(--settings-card-radius) (no px) for the navigation corner radius.`);
  }
  assert.match(css, /\.quick-settings-nav button\s*\{[^}]*border-radius:\s*var\(--settings-card-radius\)/);
  const tree = sources.find(([file]) => file === 'src/lib/PlaylistTree.svelte')[1];
  for (const selector of ['.playlist-tree-heading', '.playlist-tree-open', '.playlist-tree-item']) {
    const body = rules(tree.slice(tree.indexOf('<style>') + 7)).find((rule) => rule.selector === selector)?.body ?? '';
    assert.match(body, /border-radius:\s*var\(--settings-card-radius\)/, `${selector} in PlaylistTree.svelte: use var(--settings-card-radius).`);
  }
});

test('the sidebar spacing uses the sidebar tokens and the playlist heading is a navigation row', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const tree = sources.find(([file]) => file === 'src/lib/PlaylistTree.svelte')[1];
  const style = tree.slice(tree.indexOf('<style>') + 7);
  const body = (text, selector) => rules(text).find((rule) => rule.selector === selector)?.body ?? '';
  for (const token of ['--sidebar-item-gap', '--sidebar-nav-height', '--sidebar-nav-padding-x', '--sidebar-nav-icon', '--sidebar-nav-gap']) assert.match(css, new RegExp(`${token}:`), token);
  assert.match(body(css, '.primary-nav'), /gap:\s*var\(--sidebar-item-gap\)/);
  assert.match(body(css, '.sidebar-scroll'), /gap:\s*var\(--sidebar-item-gap\)/);
  assert.match(body(css, '.sidebar-search-field'), /margin:\s*0;/);
  assert.match(body(css, '.sidebar-playlist-tree-host'), /margin:\s*0;/);
  const link = body(css, '.nav-link');
  const open = rules(style.replace(/\/\*[\s\S]*?\*\//g, '')).filter((rule) => rule.selector === '.playlist-tree-open').map((rule) => rule.body).join('');
  for (const part of ['min-height: var(--sidebar-nav-height)']) { assert.ok(link.includes(part), `.nav-link ${part}`); assert.ok(open.includes(part), `.playlist-tree-open ${part}`); }
  assert.ok(link.includes('gap: var(--sidebar-nav-gap)') && open.includes('gap: var(--sidebar-nav-gap)'));
  assert.ok(link.includes('padding: 0 var(--sidebar-nav-padding-x)') && open.includes('padding: 0 var(--sidebar-nav-padding-x)'));
  const treeBody = body(style, '.playlist-tree');
  assert.doesNotMatch(treeBody, /border|padding/, 'the playlist tree has no frame or padding');
  assert.doesNotMatch(body(style, '.playlist-tree-items'), /border|padding:\s*[1-9]/, 'the item list has no divider or fixed padding');
  assert.match(body(style, '.playlist-tree-item'), /padding:[^;]*calc\(var\(--sidebar-nav-padding-x\) \+ var\(--sidebar-nav-icon\) \+ var\(--sidebar-nav-gap\)\)/);
});

test('a playlist item has no icon and its text starts where the navigation text starts', () => {
  const tree = sources.find(([file]) => file === 'src/lib/PlaylistTree.svelte')[1];
  const markup = tree.slice(tree.indexOf('<nav'), tree.indexOf('<style>'));
  const item = markup.slice(markup.indexOf('class="playlist-tree-item"'), markup.indexOf('</button>', markup.indexOf('class="playlist-tree-item"')));
  assert.doesNotMatch(item, /<Icon|<svg/, 'playlist items have no icon');
  assert.equal((markup.match(/<IconPlaylist/g) ?? []).length, 1, 'only the heading button keeps the icon');
  const style = tree.slice(tree.indexOf('<style>'));
  assert.match(style, /\.playlist-tree-item\s*\{[^}]*grid-template-columns:\s*minmax\(0, 1fr\);/);
  assert.doesNotMatch(style, /--sidebar-item-icon|playlist-tree-item > :global\(svg\)/);
});

test('the vertical gap inside a card is --settings-title-gap', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const inner = ['.output-device', '.output-device-name', '.settings-check-copy', '.lyrics-preference-range', '.layout-choice-button', '.theme-color-copy', '.sync-progress-banner', '.sync-progress-sources', '.resampling-status', '.configured-source-copy'];
  for (const selector of inner) {
    const hit = rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector || part.trim() === `${selector}.sync-progress-finished`));
    const gaps = hit.flatMap((rule) => [...rule.body.matchAll(/(?:^|;|\s)gap\s*:\s*([^;]+)/g)].map((match) => match[1].trim()));
    assert.ok(gaps.length > 0 && gaps.every((gap) => /--settings-title-gap/.test(gap) || /^var\(--settings-card-padding\)$/.test(gap)), `${selector}: gap ${gaps.join(' / ')}. The vertical gap inside a card is var(--settings-title-gap) (a horizontal gap may use var(--settings-card-padding)).`);
  }
});

test('card titles are 600 and 500 is kept for secondary labels only', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  for (const selector of ['.settings-check-copy strong', '.lyrics-preference-range strong', '.layout-choice-button strong', '.output-device-name strong', '.configured-source-copy strong', '.configured-sources-title strong', '.sync-progress-heading strong', '.theme-color-copy strong', '.dsd-setting-label']) {
    const hit = rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector));
    assert.ok(hit.length > 0 && hit.every((rule) => !/font-weight:\s*(?!600\b)\S/.test(rule.body)), `${selector}: a card title takes the global 600 (strong) or sets 600 itself, never another weight.`);
  }
  const picker = sources.find(([file]) => file === 'src/lib/FontPicker.svelte')[1];
  assert.doesNotMatch(picker, /\.font-picker-current strong \{[^}]*font-weight/);
  const tree = sources.find(([file]) => file === 'src/lib/PlaylistTree.svelte')[1];
  assert.doesNotMatch(tree, /\.playlist-tree-copy strong \{[^}]*font-weight/);
  // 500 is left for: the title bar label, the breadcrumb, the count beside a source title, the playlist count.
  const uses = [];
  for (const [file, text] of sources) {
    for (const rule of rules(text.replace(/\/\*[\s\S]*?\*\//g, ''))) {
      if (/font-weight:\s*500/.test(rule.body)) uses.push(`${file} ${rule.selector.split(/\n/).pop().trim()}`);
    }
  }
  assert.deepEqual(uses.sort(), [
    'src/app.css .breadcrumbs strong',
    'src/app.css .configured-sources-heading span',
    'src/app.css .lyrics-preference-range > span small', // the muted detail beside a slider card title (the cache's used size)
    'src/app.css .window-titlebar-label',
    'src/lib/PlaylistTree.svelte .playlist-tree-count',
  ].sort(), 'a new font-weight: 500 must be a secondary label, not a title; add it here with the reason.');
});

test('buttons and clickable cards share the soft-button hover and selected tokens', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--hover-border:\s*color-mix\(in srgb, var\(--accent\) 35%, transparent\);/);
  assert.match(css, /--hover-shadow:\s*0 0 0 1px color-mix\(in srgb, var\(--accent\) 8%, transparent\),\s*0 6px 16px color-mix\(in srgb, var\(--accent\) 7%, transparent\);/);
  assert.match(css, /--hover-background:\s*linear-gradient\(\s*145deg,\s*color-mix\(in srgb, var\(--accent\) 14%, transparent\) 0%,\s*color-mix\(in srgb, var\(--accent\) 6%, transparent\) 48%/);
  assert.match(css, /\.soft-button:not\(:disabled\):hover\s*\{\s*border-color:\s*var\(--hover-border\);[^}]*background:\s*var\(--hover-background\);\s*box-shadow:\s*var\(--hover-shadow\);/);
  assert.match(css, /\.soft-button\.is-active,[^{]*\{\s*border-color:\s*var\(--selected-border\);/);
  assert.match(css, /\.outline-button:not\(:disabled\):hover,\s*\.filter-button:not\(:disabled\):hover\s*\{\s*border-color:\s*var\(--hover-border\);/);
  assert.doesNotMatch(css, /\.soft-button\.is-active[^{]*\{[^}]*\d+%/, 'the chosen border of a button is --selected-border, no percentage of its own');
  const card = /\.settings-check:not\(:has\(> input:disabled\)\):hover,([^{]*)\{([^}]*)\}/.exec(css);
  assert.ok(card, 'the clickable card hover rule exists');
  assert.match(card[2], /border-color:\s*var\(--hover-border\);\s*background:\s*var\(--hover-background\);\s*box-shadow:\s*var\(--hover-shadow\);/);
  for (const selector of ['.layout-choice-row button:not(.soft-button):not(:disabled):hover', '.layout-choice-button:not(:disabled):hover', '.output-device:not(.is-locked, .is-missing):hover', '.theme-color-control:hover', '.font-picker-current:hover', '.quick-settings-nav button:hover']) {
    assert.ok(card[1].includes(selector), `${selector} takes the shared hover`);
  }
  assert.doesNotMatch(card[1], /lyrics-preference-range|nav-link|playlist-tree|track-row/, 'slider cards, navigation and track rows have no card hover');
  assert.match(css, /\.output-device\.is-playing:not\(\.is-locked, \.is-missing\):hover\s*\{\s*border-color:\s*var\(--selected-border\);/);
});

test('every selected-state border takes --selected-border', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /\.sleep-timer-toggle\.is-active\s*\{[^}]*border-color:\s*var\(--selected-border\)/);
  const output = sources.find(([file]) => file === 'src/lib/OutputDevicesSettings.svelte')[1];
  assert.match(output, /\.output-preset\.is-selected\s*\{\s*border-color:\s*var\(--selected-border\)/);
  assert.match(output, /\.channel-cell\.is-on\s*\{\s*border-color:\s*var\(--selected-border\)/);
  assert.match(output, /\.channel-cell:hover\s*\{\s*border-color:\s*var\(--hover-border\)/);
  const spectrogram = sources.find(([file]) => file === 'src/lib/SpectrogramView.svelte')[1];
  assert.match(spectrogram, /\.sg-button\.is-active\s*\{\s*border-color:\s*var\(--selected-border,/);
  for (const [file, text] of sources) assert.doesNotMatch(text, /(?:is-active|is-selected|is-on|\.chosen)[^{}]*\{[^}]*border-color:\s*rgba\(var\(--accent-rgb\)/, `${file}: a selected-state border is var(--selected-border), not a written-out accent colour.`);
});

test('the Settings page radii, inputs and spacing use the shared tokens', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const body = (text, selector) => rules(text).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector)).map((rule) => rule.body).join('');
  const radius = 'border-radius: var(--settings-card-radius)';
  for (const selector of ['.soft-button', '.track-column-order-actions button', ".theme-color-control input[type='color']", '.text-field']) {
    assert.ok(body(css, selector).includes(radius), `${selector}: border-radius is var(--settings-card-radius).`);
  }
  assert.match(css, /\.outline-button,\s*\.filter-button,\s*\.primary-button\s*\{[^}]*border-radius:\s*var\(--settings-card-radius\)/);
  const field = body(css, '.text-field');
  assert.match(field, /padding:\s*var\(--settings-item-gap\) var\(--settings-card-padding\)/);
  assert.match(field, /border:\s*1px solid var\(--line\)/);
  assert.match(field, /background:\s*var\(--settings-card-background\)/);
  for (const file of ['src/lib/RemoteSourcesSettings.svelte', 'src/lib/AboutPage.svelte', 'src/lib/OutputDevicesSettings.svelte', 'src/lib/FontPicker.svelte', 'src/lib/SyncErrorDetails.svelte', 'src/lib/AndroidOutputDevicesSettings.svelte']) {
    const text = sources.find(([name]) => name === file)[1];
    const style = text.slice(text.indexOf('<style'));
    assert.doesNotMatch(style, /rgb\(127 127 127/, `${file}: text fields use the shared .text-field.`);
    assert.doesNotMatch(style, /border-radius:\s*(6|7|8|10)px/, `${file}: use var(--settings-card-radius).`);
    assert.doesNotMatch(style, /#[0-9a-f]{6}\b|font-size:\s*[\d.]+em/i, `${file}: no written-out colour or em font size.`);
  }
  assert.doesNotMatch(sources.find(([name]) => name === 'src/lib/OutputDevicesSettings.svelte')[1], /\.channel-cell\.is-on\s*\{[^}]*background/, 'a selected cell changes only its border');
  const remote = sources.find(([name]) => name === 'src/lib/RemoteSourcesSettings.svelte')[1];
  assert.match(remote, /\.remote-sources \{[^}]*gap: var\(--settings-item-gap\); margin-top: var\(--settings-section-gap\)/);
  assert.match(remote, /\.source-pane \{ margin-top: var\(--settings-item-gap\)/);
  // h3 -> description, rows of buttons and the tab row: 8 px (the item gap).
  assert.match(css, /\.settings-panel-header p\s*\{[^}]*margin:\s*var\(--settings-item-gap\) 0 0/);
  assert.match(css, /\.settings-tabs\s*\{[^}]*margin:\s*0 0 var\(--settings-item-gap\)/);
  assert.match(css, /\.floating-lyrics-centre-stack\s*\{[^}]*gap:\s*var\(--settings-item-gap\)/);
  assert.match(css, /\.floating-lyrics-move-row\s*\{[^}]*gap:\s*var\(--settings-item-gap\)/);
  // The folder picker sits in a flex column that already has the item gap, so it adds no margin of its own.
  assert.match(css, /\.source-folder-picker\s*\{\s*margin-top:\s*0;/);
});

test('Settings text uses the two line-height tokens, colour inputs share one rule, the sync banner is a card', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--line-height-caption:\s*1\.5;/);
  assert.match(css, /--line-height-body:\s*1\.5;/);
  assert.doesNotMatch(css, /settings-check-line/, 'the checkbox card title has line height normal, like every other title');
  for (const selector of ['.settings-panel-header p', '.source-muted-note', '.opacity-equation', '.opacity-calculation-details', '.source-action-card > p', '.source-result-message', '.dsd-setting-hint', '.sync-progress-source-detail']) {
    const hit = rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector)).map((rule) => rule.body).join('');
    assert.match(hit, /line-height:\s*var\(--line-height-caption\)/, `${selector}: a 12px description uses var(--line-height-caption).`);
  }
  assert.match(css, /\.about-page p\s*\{[^}]*line-height:\s*var\(--line-height-body\)/);
  assert.match(css, /\.about-page \.settings-panel-header p\s*\{[^}]*line-height:\s*var\(--line-height-caption\)/);
  const color = rules(css).find((rule) => rule.selector.includes(".theme-color-control input[type='color']"));
  assert.ok(color && color.selector.includes('.taskbar-lyrics-color'), 'both colour inputs are one rule');
  assert.match(color.body, /width:\s*var\(--settings-color-swatch-size\);\s*height:\s*var\(--settings-color-swatch-size\)/);
  assert.match(color.body, /padding:\s*0;\s*border:\s*0;/);
  assert.match(color.body, /border-radius:\s*var\(--settings-card-radius\)/);
  assert.match(css, /--settings-color-swatch-size:\s*50px;/);
  assert.match(css, /::-webkit-color-swatch-wrapper\s*\{\s*padding:\s*0;/);
  assert.equal(rules(css).filter((rule) => /taskbar-lyrics-color/.test(rule.selector) && /height:/.test(rule.body)).length, 1, 'no second colour-input size rule');
  assert.doesNotMatch(css, /sync-progress-finished|sync-progress-error/, 'the sync banner has no tinted states');
  const banner = rules(css).find((rule) => rule.selector === '.sync-progress-banner').body;
  assert.match(banner, /border:\s*1px solid var\(--line\)/);
  assert.match(banner, /background:\s*var\(--settings-card-background\)/);
  assert.doesNotMatch(css.slice(css.indexOf('.sync-progress-banner {'), css.indexOf('.sync-progress-heading {')), /rgba?\(\s*\d+,\s*\d+/, 'banner tints come from the --status-* tokens');
});

test('standard buttons, single-choice option buttons and the d-pad follow the button spec', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const soft = rules(css).find((rule) => rule.selector === '.soft-button').body;
  assert.match(soft, /(?<![-\w])height:\s*var\(--settings-button-height\);/, 'every soft button has ONE height, whatever its content (text, icon, icon and text)');
  assert.match(soft, /min-height:\s*var\(--settings-button-height\)/);
  assert.match(soft, /min-width:\s*var\(--settings-button-height\)/);
  assert.match(css, /--settings-button-padding:\s*calc\(var\(--font-body\) \* 0\.7\);/);
  assert.match(css, /--settings-button-height:\s*calc\(var\(--font-body\) \+ 2 \* var\(--settings-button-padding\) \+ 2px\);/);
  assert.doesNotMatch(css, /settings-button-padding-x/, 'one padding token');
  assert.doesNotMatch(css, /compact-button-height/, 'one button height: the 40 px token');
  assert.match(css, /--settings-button-icon:\s*calc\(var\(--font-body\) \* 19 \/ 14\);/);
  assert.match(css, /\.soft-button svg\s*\{[^}]*stroke-width:\s*1\.8;/);
  assert.match(soft, /gap:\s*var\(--settings-title-gap\);/, 'icon and text are one title gap (4 px) apart (a text-only button has no second item)');
  assert.doesNotMatch(rules(css).find((rule) => rule.selector === '.soft-button.topbar-refresh-button').body, /gap/, 'the refresh button uses the shared gap');
  assert.match(rules(css).find((rule) => rule.selector === '.settings-tab').body, /padding:\s*0 var\(--settings-button-padding\)/);
  assert.match(soft, /font-size:\s*var\(--font-body\)/);
  assert.doesNotMatch(soft.replace('1px solid', ''), /\d+px/, 'button size, padding and icon derive from the font tokens');
  // the font size of a standard button is --font-body (see below)
  assert.match(soft, /padding:\s*0 var\(--settings-button-padding\);/, 'padding-inline = font x 0.7, no block padding: the height token decides');
  assert.match(soft, /border-radius:\s*var\(--settings-card-radius\)/);
  assert.doesNotMatch(css, /lyrics-text-effect-row|language-choice-row/, 'no private effect or language row: one .choice-button-row');
  const dpad = rules(css).find((rule) => rule.selector === '.floating-lyrics-dpad').body;
  assert.match(dpad, /repeat\(3, var\(--settings-dpad-button-size\)\)/);
  assert.match(css, /--settings-dpad-button-size:\s*calc\(var\(--font-body\) \* 40 \/ 14\);/);
  for (const file of ['src/lib/SourceSections.svelte', 'src/lib/RemoteSourcesSettings.svelte']) {
    assert.doesNotMatch(sources.find(([name]) => name === file)[1], /class="text-button"/, `${file}: Settings row actions are .soft-button.`);
  }
});

test('Settings rules carry no literal spacing, radius, opacity or overlay values equal to a token', () => {
  const allowed = new Map([
    ['src/lib/OutputDevicesSettings.svelte', ['gap: var(--settings-title-gap) 18px', 'padding: 2px 4px']], // 18px: column gap of a wrapped controls row; 2px 4px: the matrix device head
  ]);
  for (const file of ['src/lib/OutputDevicesSettings.svelte', 'src/lib/RemoteSourcesSettings.svelte', 'src/lib/AboutPage.svelte', 'src/lib/AndroidOutputDevicesSettings.svelte', 'src/lib/SyncErrorDetails.svelte', 'src/lib/FontPicker.svelte']) {
    const text = sources.find(([name]) => name === file)[1];
    const style = text.slice(text.indexOf('<style'));
    const found = [...style.matchAll(/(?:gap|margin(?:-[a-z]+)?|padding(?:-[a-z]+)?)\s*:\s*[^;}]*\d+px[^;}]*/g)].map((match) => match[0].replace(/\s+/g, ' ').trim());
    const rest = found.filter((entry) => !(allowed.get(file) ?? []).includes(entry));
    assert.deepEqual(rest, [], `${file}: use --settings-item-gap (8), --settings-title-gap (4), --settings-card-padding (10) or --settings-section-gap (24) instead of ${rest.join(' | ')}.`);
  }
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const named = ['.cover-corner-setting', '.settings-tabs', '.output-device-list', '.about-details', '.about-credits ul', '.about-association-actions', '.update-dialog-actions', '.track-column-settings', '.appearance-color-grid', '.configured-sources-title', '.dsd-choice-row', '.settings-source-heading', '.opacity-calculation-details', '.settings-panel-header', '.configured-source', '.update-dialog-content', '.output-device-head', '.shortcut-row', '.configured-source-actions', '.shortcut-bindings', '.shortcut-chip', '.track-column-order-actions', '.opacity-equation', '.settings-tab', '.folder-browser-empty', '.folder-browser-path', '.folder-browser-list', '.about-link', '.soft-button.topbar-refresh-button'];
  for (const selector of named) {
    const body = rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector)).map((rule) => rule.body).join('');
    const literals = [...body.matchAll(/(?:gap|margin(?:-[a-z]+)?|padding(?:-[a-z]+)?|border-radius)\s*:\s*[^;]*\b\d+px/g)].map((match) => match[0]);
    assert.deepEqual(literals.filter((entry) => !/999px/.test(entry)), [], `${selector}: spacing and radius come from the --settings-* tokens, not ${literals.join(' | ')}.`);
  }
  assert.match(css, /--overlay-backdrop:\s*rgba\(0, 0, 0, 0\.4\);/);
  assert.match(css, /\.update-dialog::backdrop\s*\{\s*background:\s*var\(--overlay-backdrop\)/);
  assert.match(css, /\.output-device\.is-missing \.output-device-name,\s*\.resampling-section\.is-inactive,/, 'the offline name and the inactive section use the shared 50% disabled look');
  assert.match(css, /\.track-column-setting-row\.column-order-dragging\s*\{[^}]*box-shadow:\s*var\(--floating-surface-shadow\);[^}]*opacity:\s*0\.5;/);
  assert.match(css, /\.folder-browser-path\s*\{[^}]*color:\s*var\(--muted\);[^}]*line-height:\s*var\(--line-height-caption\)/);
  assert.match(css, /\.folder-browser-empty\s*\{[^}]*color:\s*var\(--quiet\)/);
  assert.match(css, /\.update-dialog p\s*\{[^}]*line-height:\s*var\(--line-height-caption\)/);
  const picker = sources.find(([name]) => name === 'src/lib/FontPicker.svelte')[1];
  assert.match(picker, /class="text-field font-picker-search"/);
  assert.doesNotMatch(css, /\.source-action-row input/, 'no private text input rule');
});

test('the shortcut chip is a standard soft button with an X icon', () => {
  const css = readFileSync('src/app.css', 'utf8');
  const app = readFileSync('src/App.svelte', 'utf8');
  assert.match(app, /<button class="shortcut-chip soft-button" type="button"/);
  const chipMarkup = app.slice(app.indexOf('<button class="shortcut-chip soft-button"'), app.indexOf('{:else}', app.indexOf('<button class="shortcut-chip soft-button"')));
  assert.match(chipMarkup, /<IconX size=\{12\} aria-hidden="true" \/>/);
  assert.doesNotMatch(chipMarkup, /×/, 'the remove glyph is the X icon, not a text character');
  assert.doesNotMatch(css, /\.shortcut-chip\s*\{/, 'no private chip box: it takes the shared button style');
  assert.doesNotMatch(css, /999px/, 'no pill shape');
  assert.match(css, /\.shortcut-chip svg\s*\{\s*width:\s*calc\(var\(--font-body\) \* 12 \/ 14\);\s*height:\s*calc\(var\(--font-body\) \* 12 \/ 14\);/);
});

test('titled blocks start a section below the block above; the main-interface colour card; option buttons follow their text', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const body = (selector) => rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector)).map((rule) => rule.body).join('');
  assert.match(body('.settings-panel > .settings-panel-header:not(:first-child)'), /margin-top:\s*calc\(var\(--settings-section-gap\) - var\(--settings-item-gap\)\)/);
  assert.match(body('.settings-panel > .settings-tabs'), /margin-bottom:\s*0/);
  assert.doesNotMatch(css, /taskbar-lyrics-heading/, 'no per-heading margin');
  for (const selector of ['.choice-button-row > .soft-button']) {
    const text = body(selector);
    assert.match(text, /width:\s*auto/, `${selector}: the option button is as wide as its text.`);
    assert.match(text, /flex:\s*0 0 auto/);
  }
  assert.match(body('.choice-button-row'), /display:\s*flex/);
  const app = readFileSync(new URL('src/App.svelte', root), 'utf8');
  const cardStart = app.indexOf('<div class="color-mode-settings">');
  const card = app.slice(cardStart);
  assert.ok(card.slice(0, card.indexOf('<div class="choice-button-row"')).includes('aria-label={tr("主色")}'), 'the accent colour is the first thing inside .color-mode-settings');
  assert.ok(app.lastIndexOf('<h3>{tr("顏色")}</h3>', cardStart) > 0 && cardStart < app.indexOf('<strong>{tr("框線透明度")}'), 'the colour card follows the 顏色 header, above the opacity sliders');
});

test('no .chosen state exists: the selected state is .is-active (buttons) and the same border on cards', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.doesNotMatch(css, /\.chosen\b/);
  for (const [file, text] of sources) {
    const style = text.includes('<style') ? text.slice(text.indexOf('<style')) : text;
    assert.doesNotMatch(text, /class:chosen/, `${file}: use class:is-active.`);
    assert.doesNotMatch(style, /\.chosen/, `${file}: no .chosen selector.`);
  }
  assert.doesNotMatch(readFileSync(new URL('src/App.svelte', root), 'utf8'), /class:chosen/);
  // The selected border is one rule for buttons and cards.
  assert.match(css, /\.soft-button\.is-active,\s*\.soft-button\[aria-pressed='true'\],\s*\.soft-button\[aria-selected='true'\],\s*\.layout-choice-row button\.is-active:not\(\.soft-button\),\s*\.layout-choice-button\.is-active,\s*\.now-playing-layout-switch button\.is-active\s*\{\s*border-color:\s*var\(--selected-border\);\s*\}/);
  // Single-line choice rows are real soft buttons.
  const app = readFileSync(new URL('src/App.svelte', root), 'utf8');
  assert.match(app, /class="soft-button"\s+type="button"\s+aria-pressed=\{languageChoice === choice\}/);
  assert.match(app, /class:is-active=\{floatingLyricsLocked\}/);
  const look = sources.find(([name]) => name === 'src/lib/LyricsLookSettings.svelte')[1];
  assert.equal((look.match(/class:is-active=/g) ?? []).length, 3);
  // Cards: is-active
  for (const file of ['src/lib/OutputDevicesSettings.svelte', 'src/lib/AndroidOutputDevicesSettings.svelte', 'src/lib/NowPlayingLayoutSwitch.svelte', 'src/lib/NowPlayingQuickSettingsControls.svelte']) {
    assert.match(sources.find(([name]) => name === file)[1], /class:is-active=/, file);
  }
});

// Specificity of one selector: [ids, classes + attributes + pseudo-classes (a :not() counts its argument), elements].
function specificity(selector) {
  let text = selector.trim();
  const score = [0, 0, 0];
  text = text.replace(/:not\(([^)]*)\)/g, (_, inner) => { const [a, b, c] = specificity(inner); score[0] += a; score[1] += b; score[2] += c; return ''; });
  text = text.replace(/:(?:has|is|where)\(([^)]*)\)/g, (_, inner) => { const [a, b, c] = specificity(inner); score[0] += a; score[1] += b; score[2] += c; return ''; });
  score[0] += (text.match(/#[\w-]+/g) ?? []).length;
  score[1] += (text.match(/\.[\w-]+|\[[^\]]+\]|:(?!:)[\w-]+/g) ?? []).length;
  score[2] += (text.replace(/\[[^\]]*\]/g, '').match(/(?:^|[\s>+~])[a-z][\w-]*/gi) ?? []).length;
  return score;
}
const beats = (a, b) => { const x = specificity(a); const y = specificity(b); for (let i = 0; i < 3; i += 1) { if (x[i] !== y[i]) return x[i] > y[i]; } return false; };

test('the selected border of a card outranks the card base border (and the hover rule keeps it)', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const all = rules(css);
  const parts = (predicate) => all.filter(predicate).flatMap((rule) => rule.selector.split(',').map((part) => part.trim()));
  const selected = parts((rule) => /border-color:\s*var\(--selected-border\)/.test(rule.body) && !/:hover/.test(rule.selector));
  const base = parts((rule) => /^\s*padding:\s*var\(--settings-card-padding\)|\bborder:\s*1px solid var\(--line\)/m.test(rule.body) && rule.selector.includes('.settings-card'));
  const hover = parts((rule) => /border-color:\s*var\(--hover-border\)/.test(rule.body));
  const keep = parts((rule) => /border-color:\s*var\(--selected-border\)/.test(rule.body) && /:hover/.test(rule.selector));
  for (const [selectedSelector, baseSelector] of [
    ['.layout-choice-row button.is-active:not(.soft-button)', '.layout-choice-row button:not(.soft-button)'],
    ['.layout-choice-button.is-active', '.layout-choice-button'],
  ]) {
    assert.ok(selected.includes(selectedSelector), `${selectedSelector} is in the shared selected-border rule`);
    assert.ok(base.includes(baseSelector), `${baseSelector} is in the card base`);
    assert.ok(beats(selectedSelector, baseSelector), `${selectedSelector} must outrank ${baseSelector}, or the card base border wins over the selected border.`);
  }
  assert.ok(selected.includes('.now-playing-layout-switch button.is-active'));
  assert.ok(beats('.now-playing-layout-switch button.is-active', '.now-playing-layout-switch button'));
  // The hover rule keeps the selected border: it is at least as specific as the hover rule and comes after it.
  const keepSelector = keep.find((part) => part.startsWith('.layout-choice-row button.is-active'));
  const hoverSelector = hover.find((part) => part.startsWith('.layout-choice-row button'));
  assert.ok(keepSelector && hoverSelector);
  const [k, h] = [specificity(keepSelector), specificity(hoverSelector)];
  assert.ok(k[0] > h[0] || k[1] > h[1] || (k[1] === h[1] && k[2] >= h[2]), `${keepSelector} must be at least as specific as ${hoverSelector}`);
  assert.ok(css.indexOf(keepSelector) > css.indexOf(hoverSelector), 'the keep-selected rule comes after the hover rule');
});

test('a selected soft-button has the accent itself as its text colour, not the contrast fallback', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const selected = rules(css).filter((rule) => rule.selector.split(',').some((part) => part.trim() === '.soft-button.is-active') && /(?<![-\w])color\s*:/.test(rule.body));
  assert.ok(selected.length > 0 && selected.every((rule) => /(?<![-\w])color:\s*var\(--accent\);/.test(rule.body)), 'selected soft-button text is var(--accent) (user decision, a fixed colour)');
  const hover = rules(css).find((rule) => rule.selector.split(',').some((part) => part.trim() === ".soft-button.is-active:not(:disabled):hover") && /(?<![-\w])color:/.test(rule.body));
  assert.match(hover?.body ?? '', /color:\s*var\(--accent\);/, 'the pointer does not change the selected text colour');
  assert.doesNotMatch(css, /\.sleep-timer-toggle\.is-active\s*\{[^}]*(?<![-\w])color/, 'the sleep timer toggle takes the shared selected look');
});

test('there is no --accent-text: the automatic text colour is black or white only', () => {
  for (const [file, text] of sources) assert.doesNotMatch(text, /--accent-text/, `${file}: use var(--text) (black or white by the theme); the accent as text is only the fixed selected state var(--accent).`);
  const theme = readFileSync(new URL('src/lib/theme.js', root), 'utf8');
  assert.doesNotMatch(theme, /accentText|--accent-text/);
});

test('icon-only soft buttons are exactly as high as text buttons: padding 0 and the minimum-size token', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const icon = rules(css).find((rule) => rule.selector.split(',').some((part) => part.trim() === '.soft-button.icon-button') && /padding/.test(rule.body));
  assert.ok(icon, 'the shared icon button rule exists');
  assert.doesNotMatch(css, /svg:only-child/, 'no :has(> svg:only-child): it also matches a button with an icon and a text node; icon-only buttons carry the .icon-button class');
  for (const property of ['width', 'height', 'min-width', 'min-height']) assert.ok(new RegExp(String.raw`(?<![-\w])${property}:\s*var\(--settings-button-height\)`).test(icon.body), `${property} of an icon button is var(--settings-button-height)`);
  assert.match(icon.body, /padding:\s*0;/);
  assert.doesNotMatch(css, /\.quick-settings-drawer-header \.icon-button\s*\{[^}]*(?:\d+px)/, 'the drawer header icon button takes the token size');
  // Text buttons of the lyrics toolbar set no height of their own.
  for (const selector of ['.soft-button.lyrics-topbar-action', '.soft-button.lyrics-toggle:not([aria-pressed=\'true\']):not(:hover):not(:active)']) {
    const body = rules(css).filter((rule) => rule.selector === selector).map((rule) => rule.body).join('');
    assert.doesNotMatch(body, /(?<![-\w])(?:min-)?height\s*:/, `${selector}: no height of its own`);
  }
});

test('a button with an icon and text is never sized as an icon-only button', () => {
  const about = sources.find(([name]) => name === 'src/lib/AboutPage.svelte')[1];
  assert.doesNotMatch(about.slice(about.indexOf('onclick={checkUpdate}') - 120, about.indexOf('onclick={checkUpdate}')), /icon-button/, 'the update button has text');
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const refresh = rules(css).find((rule) => rule.selector === '.soft-button.topbar-refresh-button').body; // the wide layout; the narrow one is icon-only
  assert.match(refresh, /padding:\s*0 var\(--settings-button-padding\)/, 'icon and text: horizontal padding, width follows the content');
  assert.doesNotMatch(refresh, /(?<![-\w])width\s*:/);
});

test('every row of single-line choices is one .choice-button-row', () => {
  const app = readFileSync(new URL('src/App.svelte', root), 'utf8');
  const look = sources.find(([name]) => name === 'src/lib/LyricsLookSettings.svelte')[1];
  for (const [name, text] of [['App.svelte', app], ['LyricsLookSettings.svelte', look], ...sources]) assert.doesNotMatch(text, /lyrics-text-effect-row|language-choice-row|color-mode-picker|text-color-choice-row|main-background-mode-picker|taskbar-lyrics-monitor-row/, `${name}: use class="choice-button-row".`);
  assert.equal((look.match(/class="choice-button-row"/g) ?? []).length, 3, 'animation, text effect and alignment rows');
  assert.ok((app.match(/class="choice-button-row"/g) ?? []).length >= 7, 'language, colour mode, text colour, background mode (two), display mode and screens');
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const row = rules(css).find((rule) => rule.selector === '.choice-button-row').body;
  assert.match(row, /display:\s*flex/);
  assert.match(row, /flex-wrap:\s*wrap/);
  assert.match(row, /gap:\s*var\(--settings-item-gap\)/);
});

test('the cache section is one slider card per cache: name, used size, limit and clear in the title row', () => {
  const remote = sources.find(([name]) => name === 'src/lib/RemoteSourcesSettings.svelte')[1];
  const section = remote.slice(remote.indexOf('<section class="remote-sources remote-cache"'), remote.indexOf('</section>', remote.indexOf('<section class="remote-sources remote-cache"')));
  assert.doesNotMatch(section, /source-action-heading|source-action-row|source-folder-picker/, 'no separate heading row or button row');
  assert.equal((section.match(/class="lyrics-preference-range"/g) ?? []).length, 1, 'one shared slider card per cache kind (the each block)');
  assert.match(section, /<small>\{cacheSummary\(view\.usedBytes, cacheLimitsMb\[kind\]\)\}<\/small>/, 'the summary is plain `used / limit (percent)` text, no tr() key');
  assert.match(remote, /return `\$\{usedText\(usedBytes\)\.replace\(' ', ''\)\} \/ \$\{gigabytes\(limitMegabytes\)\.replace\(' ', ''\)\} \(\$\{usedPercent\(usedBytes, limitMegabytes\)\}%\)`;/);
  assert.match(section, /\{#if view\}<small>/, 'nothing is shown for the used size until the view is loaded');
  assert.doesNotMatch(section, /<output>/, 'no limit output on the right: the summary text is on the left');
  assert.match(section, /<button class=\"soft-button\" type=\"button\" disabled=\{cacheBusy \|\| !view \|\| view\.usedBytes === 0\} onclick=\{\(\) => void clearCache\(kind\)\}/);
  assert.match(section, /aria-valuetext=\{tr\('上限 \{0\}', \[gigabytes\(cacheLimitsMb\[kind\]\)\]\)\}/);
  assert.match(remote, /Math\.round\(\(bytes \/ \(limitMegabytes \* 1_000_000\)\) \* 100\)/, 'the percent uses the backend basis: limit MB x 1 000 000 bytes');
  assert.match(section, /aria-label=\{item\.title \+ ' ' \+ tr\("快取容量上限"\)\}/);
  assert.doesNotMatch(section, /<strong>\{tr\("快取容量上限"\)\}/, 'the old visible label is gone');
  assert.ok(section.indexOf('class="source-muted-note"') > section.indexOf('type="range"'), 'only the note is below the slider');
  assert.doesNotMatch(remote.slice(remote.indexOf('<style')), /remote-cache/, 'the cards are spaced by the section gap alone');
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /\.lyrics-preference-range > span > span\s*\{[^}]*flex-wrap:\s*wrap/, 'the name group wraps in a narrow panel');
  assert.doesNotMatch(css, /\.source-action-heading/);
});

test('a sidebar playlist item draws its highlight on its own background, like a nav button', () => {
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  const style = tree.slice(tree.indexOf('<style') + 7).replace(/\/\*[\s\S]*?\*\//g, '');
  assert.doesNotMatch(style, /\.playlist-tree-item::before|inset:\s*0|isolation:\s*isolate|\.playlist-tree-item > \*/, 'no ::before highlight layer (it is clipped to the padding box and shifts the visible gap)');
  const hover = rules(style).filter((rule) => rule.selector.includes('.playlist-tree-item:hover') && /background/.test(rule.body)).map((rule) => rule.body).join('');
  assert.match(hover, /background:\s*var\(--sidebar-row-hover\)/);
  assert.match(rules(style).filter((rule) => rule.selector.includes('.playlist-tree-item.selected') && /background/.test(rule.body)).map((rule) => rule.body).join(''), /background:\s*var\(--sidebar-row-selected\)/);
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--sidebar-row-hover:\s*rgba\(var\(--text-rgb\), 0\.05\);/);
  assert.match(css, /--sidebar-row-selected:\s*rgba\(var\(--text-rgb\), 0\.1\);/);
  assert.match(css, /\.nav-link:hover:not\(:disabled\):not\(\.active\)\s*\{[^}]*background:\s*var\(--sidebar-row-hover\)/);
  assert.match(css, /\.nav-link\.active,\s*\.nav-link\.active:hover:not\(:disabled\)\s*\{[^}]*background:\s*var\(--sidebar-row-selected\)/);
});

test('the two text lines of a playlist item have no gap between them', () => {
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  const style = tree.slice(tree.indexOf('<style') + 7).replace(/\/\*[\s\S]*?\*\//g, '');
  const copy = rules(style).find((rule) => rule.selector === '.playlist-tree-copy').body;
  assert.doesNotMatch(copy, /gap/, 'name and count touch: the item height is the navigation row height (--sidebar-nav-height)');
  assert.match(rules(style).find((rule) => rule.selector === '.playlist-tree-item').body, /min-height:\s*var\(--sidebar-nav-height\)/);
});

test('the spacing scale is exactly 2 / 4 / 8 / 16 px', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--settings-title-gap:\s*2px;/);
  assert.match(css, /--sidebar-item-gap:\s*4px;/, 'the sidebar keeps its own 4 px, decoupled from the title gap');
  assert.match(css, /--settings-item-gap:\s*8px;/);
  assert.match(css, /--settings-section-gap:\s*16px;/);
  assert.doesNotMatch(css, /--sidebar-item-gap:\s*var\(/);
  // Block starts are still the section gap minus the 8 px panel gap.
  assert.match(css, /\.settings-subsection,\s*\.quick-settings-group\s*\{[^}]*margin-top:\s*calc\(var\(--settings-section-gap\) - var\(--settings-item-gap\)\)/);
  for (const [file, text] of sources) {
    const style = text.includes('<style') ? text.slice(text.indexOf('<style')) : text;
    assert.doesNotMatch(style, /--sidebar-item-gap\s*:\s*var\(--settings-title-gap\)/, file);
  }
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  assert.doesNotMatch(tree, /settings-title-gap/, 'the sidebar playlist list uses the sidebar gap (4 px), not the 2 px title gap');
});

test('every two-line block (title and description) shares one title rule and one description rule', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const rule = (selector) => rules(css).find((entry) => entry.selector.split(',').some((part) => part.trim() === selector));
  const titles = ['.settings-check-copy strong', '.layout-choice-row button strong', '.layout-choice-button strong', '.output-device-name strong', '.configured-source-copy strong', '.theme-color-copy strong', '.sync-progress-heading strong', '.playlist-tree-copy strong'];
  const descriptions = ['.settings-check-copy small', '.output-device-name small', '.output-device-path', '.configured-source-copy small', '.configured-source-state small', '.layout-choice-row button span', '.layout-choice-button span', '.playlist-tree-copy small', '.theme-color-copy code'];
  const partsOf = (entry) => entry.selector.split(',').map((part) => part.trim());
  const title = rules(css).find((entry) => partsOf(entry).includes(titles[0]) && /line-height:\s*normal/.test(entry.body));
  assert.ok(title);
  for (const selector of titles) assert.ok(partsOf(title).includes(selector), `${selector} is in the shared title rule`);
  assert.match(title.body, /font-size:\s*var\(--font-body\);\s*line-height:\s*normal;/);
  assert.doesNotMatch(title.body, /line-height-body/, 'a title never takes the body line-height token');
  const description = rules(css).find((entry) => partsOf(entry).includes(descriptions[0]) && /line-height-caption/.test(entry.body));
  assert.ok(description);
  for (const selector of descriptions) assert.ok(partsOf(description).includes(selector), `${selector} is in the shared description rule`);
  assert.match(description.body, /font-size:\s*var\(--font-caption\);\s*line-height:\s*var\(--line-height-caption\);/);
  // No other rule gives these titles or descriptions a size or line height of their own.
  for (const entry of rules(css)) {
    if (entry.selector === title.selector || entry.selector === description.selector) continue;
    const parts = entry.selector.split(',').map((part) => part.trim());
    if (!parts.some((part) => titles.includes(part) || descriptions.includes(part))) continue;
    assert.doesNotMatch(entry.body, /(?<![-\w])(?:font-size|line-height)\s*:/, `${entry.selector.replace(/\s+/g, ' ')}: size and line height come from the shared title or description rule`);
  }
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  assert.doesNotMatch(tree.slice(tree.indexOf('<style')), /\.playlist-tree-copy (?:strong|small)\s*\{[^}]*(?:font-size|line-height)/);
});

test('the cache card title row is pulled up so the space above its button equals the visible space below', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--slider-box-height:\s*16px;/);
  assert.match(css, /--slider-track-height:\s*7px;/);
  assert.match(css, /--slider-track-inset:\s*calc\(\(var\(--slider-box-height\) - var\(--slider-track-height\)\) \/ 2\);/);
  assert.match(css, /\.lyrics-preference-range input\s*\{[^}]*height:\s*var\(--slider-box-height\);/);
  const row = rules(css).find((rule) => rule.selector === '.lyrics-preference-range > span:has(.soft-button)');
  assert.ok(row, 'only a title row that holds a button gets the adjustment');
  assert.match(row.body, /margin-top:\s*calc\(var\(--settings-title-gap\) \+ var\(--slider-track-inset\) - var\(--settings-card-padding\) - 1px\);/);
});

test('the music-source selector keeps content-width boxes at every width; only the category tabs are a 4-column grid', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const start = css.indexOf('.category-tabs .settings-tab { flex');
  assert.ok(start > 0, 'the narrow rule names only .category-tabs');
  const media = css.slice(css.lastIndexOf('@media', start), css.indexOf('@media', start));
  assert.doesNotMatch(media, /(?:^|[\s,{])\.settings-tabs\s*\{/, 'no media rule styles every .settings-tabs');
  assert.match(media, /\.category-tabs\s*\{\s*display:\s*grid;\s*grid-template-columns:\s*repeat\(4, minmax\(0, 1fr\)\);/);
  assert.match(media, /\.category-tabs \.settings-tab\s*\{[^}]*padding:\s*0 4px;/);
  assert.doesNotMatch(media, /(?:^|\n)\s*\.settings-tab\s*\{\s*flex:\s*1 1 auto/, 'the source buttons do not stretch');
  const source = rules(css).find((rule) => rule.selector === '.content-tabs .settings-tab').body;
  assert.match(source, /min-width:\s*0;/);
  assert.match(source, /max-width:\s*100%;/);
  assert.match(source, /white-space:\s*nowrap;/);
});

test('selected sidebar rows use the accent for text and icon through one token', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /--sidebar-row-selected-color:\s*var\(--accent\);/);
  const active = rules(css).find((rule) => rule.selector.split(',').some((part) => part.trim() === '.nav-link.active') && /border-color/.test(rule.body));
  assert.match(active.body, /color:\s*var\(--sidebar-row-selected-color\);/);
  assert.match(active.selector, /\.nav-link\.active:hover:not\(:disabled\)/);
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  const style = tree.slice(tree.indexOf('<style') + 7).replace(/\/\*[\s\S]*?\*\//g, '');
  const body = (selector) => rules(style).filter((rule) => rule.selector.split(',').some((part) => part.trim() === selector)).map((rule) => rule.body).join('');
  assert.match(body('.playlist-tree-open.active'), /color:\s*var\(--sidebar-row-selected-color\)/);
  assert.match(body('.playlist-tree-item.selected:hover'), /color:\s*var\(--sidebar-row-selected-color\)/);
  assert.match(body('.playlist-tree-open > :global(svg)'), /color:\s*inherit/, 'the heading icon follows the button colour (no private colour)');
  assert.doesNotMatch(body('.playlist-tree-open > :global(svg)'), /var\(--text\)/);
  assert.doesNotMatch(css.slice(css.indexOf('.nav-link svg {'), css.indexOf('.nav-label {')), /color/, 'the nav icon inherits the row colour');
});

test('in a selected playlist item the count line takes the selected colour too', () => {
  const tree = sources.find(([name]) => name === 'src/lib/PlaylistTree.svelte')[1];
  const style = tree.slice(tree.indexOf('<style') + 7).replace(/\/\*[\s\S]*?\*\//g, '');
  const body = (selector) => rules(style).filter((rule) => rule.selector === selector).map((rule) => rule.body).join('');
  assert.match(body('.playlist-tree-copy small'), /color:\s*var\(--text-soft\)/, 'not selected: unchanged');
  assert.match(body('.playlist-tree-item.selected .playlist-tree-copy small'), /color:\s*var\(--sidebar-row-selected-color\)/);
});

test('only the settings category tabs are the narrow 4-column grid; the other tab rows are content-width', () => {
  const app = readFileSync(new URL('src/App.svelte', root), 'utf8');
  assert.match(app, /class="settings-tabs category-tabs" role="tablist" aria-label=\{tr\("設定分類"\)\}/);
  assert.match(app, /class="settings-tabs content-tabs" role="tablist"/, 'the lyrics sub-tabs');
  const remote = sources.find(([name]) => name === 'src/lib/RemoteSourcesSettings.svelte')[1];
  assert.match(remote, /class="settings-tabs content-tabs source-tabs"/);
  const css = sources[0][1];
  assert.doesNotMatch(css, /:not\(\.source-tabs\)|lyrics-settings-tabs/, 'no growing :not() list: category tabs have their own class');
});

test('a long music-source name scrolls with the shared looping marquee, not a private animation', () => {
  const remote = sources.find(([name]) => name === 'src/lib/RemoteSourcesSettings.svelte')[1];
  assert.match(remote, /import \{ loopMarquee \} from '\.\/loop-marquee\.js';/);
  assert.match(remote, /<span class="loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">\{account\.name\}<\/span><\/span><\/span><\/button>/);
  assert.doesNotMatch(remote.slice(remote.indexOf('<style')), /@keyframes|animation\s*:/, 'no private marquee animation');
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  assert.equal((css.match(/@keyframes loop-marquee-scroll/g) ?? []).length, 1, 'one marquee animation in the app');
});

test('a marquee inside a soft button keeps the font\'s normal line height so descenders are not clipped', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const rule = rules(css).find((entry) => entry.selector === '.soft-button .loop-marquee');
  assert.ok(rule, 'the scoped rule exists');
  assert.match(rule.body, /line-height:\s*normal;/);
  assert.doesNotMatch(rule.body, /\d+px/, 'no pixel literal');
  const shared = rules(css).find((entry) => entry.selector === '.loop-marquee');
  assert.doesNotMatch(shared.body, /line-height/, 'the other marquee users are untouched');
});

test('the shared empty and loading panels have no border at all', () => {
  const css = sources[0][1].replace(/\/\*[\s\S]*?\*\//g, '');
  const shared = rules(css).find((entry) => entry.selector.split(',').map((part) => part.trim()).join(',') === '.empty-panel,.loading-panel');
  assert.ok(shared, 'the shared panel rule exists');
  assert.doesNotMatch(shared.body, /(?<![-\w])border\s*:|border-style|border-color|border-width|border-radius|(?<![-\w])background\s*:/, 'no box at all: no border, no radius, no background; only the text layout remains');
  assert.match(shared.body, /min-height:\s*210px/);
  const loading = rules(css).filter((entry) => entry.selector === '.loading-panel').map((entry) => entry.body).join('');
  assert.doesNotMatch(loading, /border/);
});
