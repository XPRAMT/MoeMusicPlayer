import assert from 'node:assert/strict';
import test from 'node:test';
import {
  DSD_GAIN_MAX_DB,
  DSD_GAIN_MIN_DB,
  DSD_GAIN_STEP_DB,
  DSD_DEFAULT_NATIVE_BYTE_ORDER,
  DSD_DEFAULT_NATIVE_PASSTHROUGH,
  DSD_DEFAULT_NO_NATIVE_DSD256,
  DSD_OUTPUT_RATES_HZ,
  formatDsdGain,
  formatDsdOutputRate,
  formatDsdName,
  normalizeDsdSettings,
} from '../src/lib/dsd-settings.js';

test('DSD settings are repaired to the supported ranges', () => {
  const rest = { dop: false, nativePassthrough: false, noNativeDsd256: false, nativeByteOrder: 'a' };
  assert.deepEqual(normalizeDsdSettings({ gainDb: 4, outputRateHz: 352_800 }), { gainDb: 4, outputRateHz: 352_800, ...rest });
  assert.deepEqual(normalizeDsdSettings({ gainDb: 40, outputRateHz: 192_000 }), { gainDb: 6, outputRateHz: 176_400, ...rest });
  assert.deepEqual(normalizeDsdSettings({ gainDb: -3, outputRateHz: 44_100 }), { gainDb: 0, outputRateHz: 176_400, ...rest });
  assert.deepEqual(normalizeDsdSettings({ gainDb: 'loud' }), { gainDb: 3, outputRateHz: 176_400, ...rest });
  assert.equal(normalizeDsdSettings({ dop: true }).dop, true);
  assert.equal(normalizeDsdSettings({ dop: 'yes' }).dop, false, 'only a real boolean turns DoP on');
  assert.deepEqual(normalizeDsdSettings(null), { gainDb: 3, outputRateHz: 176_400, ...rest });
});

test('native passthrough is off and byte order a by default; only a real true and b change them (ADR 0049)', () => {
  assert.equal(DSD_DEFAULT_NATIVE_PASSTHROUGH, false);
  assert.equal(DSD_DEFAULT_NATIVE_BYTE_ORDER, 'a');
  assert.equal(normalizeDsdSettings({}).nativePassthrough, false, 'an old file has no key');
  assert.equal(normalizeDsdSettings({ nativePassthrough: true }).nativePassthrough, true);
  assert.equal(normalizeDsdSettings({ nativePassthrough: 'yes' }).nativePassthrough, false);
  assert.equal(normalizeDsdSettings({ nativePassthrough: 1 }).nativePassthrough, false);
  assert.equal(normalizeDsdSettings({ nativeByteOrder: 'b' }).nativeByteOrder, 'b');
  assert.equal(normalizeDsdSettings({ nativeByteOrder: ' B ' }).nativeByteOrder, 'b');
  assert.equal(normalizeDsdSettings({ nativeByteOrder: 'x' }).nativeByteOrder, 'a');
  assert.equal(normalizeDsdSettings({ nativeByteOrder: 3 }).nativeByteOrder, 'a');
  // The three settings are independent.
  assert.deepEqual(normalizeDsdSettings({ dop: true, nativePassthrough: true, nativeByteOrder: 'b' }), {
    gainDb: 3,
    outputRateHz: 176_400,
    dop: true,
    nativePassthrough: true,
    noNativeDsd256: false,
    nativeByteOrder: 'b',
  });
});

test('noNativeDsd256 is off by default and only a real true turns it on', () => {
  assert.equal(DSD_DEFAULT_NO_NATIVE_DSD256, false);
  assert.equal(normalizeDsdSettings({}).noNativeDsd256, false, 'an old file has no key');
  assert.equal(normalizeDsdSettings({ noNativeDsd256: true }).noNativeDsd256, true);
  assert.equal(normalizeDsdSettings({ noNativeDsd256: 'yes' }).noNativeDsd256, false);
  assert.equal(normalizeDsdSettings({ noNativeDsd256: 1 }).noNativeDsd256, false);
});

test('DSD options and labels', () => {
  assert.deepEqual([DSD_GAIN_MIN_DB, DSD_GAIN_MAX_DB, DSD_GAIN_STEP_DB], [0, 6, 0.5]);
  assert.equal(formatDsdGain(0), '0 dB');
  assert.deepEqual([...DSD_OUTPUT_RATES_HZ], [176_400, 352_800]);
  assert.equal(formatDsdGain(3), '+3 dB');
  assert.equal(formatDsdGain(2.5), '+2.5 dB');
  assert.equal(formatDsdOutputRate(176_400), '176.4 kHz');
  assert.equal(formatDsdOutputRate(352_800), '352.8 kHz');
  assert.equal(formatDsdName(2_822_400), 'DSD64');
  assert.equal(formatDsdName(11_289_600), 'DSD256');
});

test('the DSD settings blocks use the shared spacing, heading and font rules', async () => {
  const { readFileSync } = await import('node:fs');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(css, /--font-body:\s*14px;/);
  assert.match(css, /--settings-section-gap:\s*24px;/);
  assert.match(css, /\.settings-check-copy strong\s*\{\s*font-size:\s*var\(--font-body\);/);
  assert.match(css, /\.dsd-setting-label\s*\{\s*font-size:\s*var\(--font-body\);\s*font-weight:\s*600;/);
  assert.match(css, /\.settings-subsection,\s*\.quick-settings-group\s*\{[^}]*gap:\s*var\(--settings-item-gap\);[^}]*margin-top:\s*calc\(var\(--settings-section-gap\) - var\(--settings-item-gap\)\)/);
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  const block = app.slice(app.indexOf('aria-label={tr("DSD 轉 PCM")}'), app.indexOf("{:else if settingsSection === 'now-playing'}"));
  assert.match(block, /<h3>\{tr\("DSD 轉 PCM"\)\}<\/h3>/);
  assert.match(block, /<h3>\{tr\("DSD 原生輸出"\)\}<\/h3>/);
  assert.doesNotMatch(block, /style=|改變輸出取樣率/);
  // The new checkbox is disabled (shared 50% look) while loading or while its native option is off, on both platforms.
  assert.match(block, /noNativeDsd256[\s\S]*?disabled=\{dsdSettingsState === 'loading' \|\| !dsdSettings\.dop\}/);
  assert.match(block, /disabled=\{dsdSettingsState === 'loading' \|\| !dsdSettings\.nativePassthrough\}/);
  assert.match(css, /\.settings-check:has\(> input:disabled\)/, 'a card with a disabled checkbox takes the shared disabled look');
});

test('settings spacing uses the shared tokens, no hard-coded px', async () => {
  const { readFileSync } = await import('node:fs');
  const out = readFileSync(new URL('../src/lib/OutputDevicesSettings.svelte', import.meta.url), 'utf8');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(out, /\.output-presets\s*\{[^}]*margin:\s*0 0 var\(--settings-item-gap\);/);
  assert.match(out, /<section class="channel-matrix-panel settings-subsection"/);
  assert.match(out, /\.output-mode\s*\{[^}]*margin:\s*0 0 calc\(var\(--settings-section-gap\) - var\(--settings-item-gap\)\);/);
  assert.doesNotMatch(out, /\.channel-matrix-panel\s*\{/);
  assert.match(css, /taskbar-lyrics-monitor-row\s*\{\s*margin-top:\s*var\(--settings-item-gap\);/);
});

test('every checkbox uses the shared settings-check styles, sized by the body font', async () => {
  const { readFileSync, readdirSync } = await import('node:fs');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  const old = /resampling-option|lyrics-preference-toggle|backup-check|remote-check|track-column-setting-label|bluetooth-rate-follow/;
  assert.doesNotMatch(css, old);
  for (const name of ['App.svelte', ...readdirSync(new URL('../src/lib/', import.meta.url)).filter((f) => f.endsWith('.svelte')).map((f) => `lib/${f}`)]) {
    assert.doesNotMatch(readFileSync(new URL(`../src/${name}`, import.meta.url), 'utf8'), old, name);
  }
  assert.doesNotMatch(css, /min-height:\s*58px/);
  assert.match(css, /--settings-card-padding:\s*10px;/);
  assert.match(css, /\.settings-check > input\[type='checkbox'\],\s*\.settings-check-inline > input\[type='checkbox'\]\s*\{\s*width:\s*var\(--font-body\);\s*height:\s*var\(--font-body\);/);
  const card = /\.settings-card,\s*\.settings-check,\s*\.lyrics-preference-range,\s*\.layout-choice-row button,\s*\.layout-choice-button,[^{]*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.match(card, /padding:\s*var\(--settings-card-padding\)/);
  assert.match(card, /border-radius:\s*var\(--settings-card-radius\)/);
  assert.doesNotMatch(card.replace('1px solid', ''), /\d+px/);
  const copy = /\.settings-check-copy[^{]*\{([^}]*)\}/g;
  assert.doesNotMatch([...css.matchAll(copy)].map((m) => m[1]).join(''), /\d+px/);
  // The checkbox sits on the first line of its name by the shared line height, not by a pixel offset.
  assert.match(css, /\.settings-check:has\(small\) > input\[type='checkbox'\]\s*\{\s*margin-top:\s*calc\(\(var\(--font-body\) \* var\(--settings-check-line\) - var\(--font-body\)\) \/ 2\);/);
  assert.match(css, /\.lyrics-preference-grid\s*\{[^}]*gap:\s*var\(--settings-item-gap\);/);
  // Lyrics-page blocks use the same block spacing as the output page.
  assert.match(css, /\.settings-subsection,\s*\.quick-settings-group\s*\{/);
  assert.match(css, /\.quick-settings-controls\s*\{\s*display:\s*grid;\s*gap:\s*var\(--settings-item-gap\);/);
});

test('the taskbar and floating lyrics blocks start a section below their title like every other block', async () => {
  const { readFileSync } = await import('node:fs');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(css, /\.taskbar-lyrics-settings\s*\{[^}]*margin-top:\s*calc\(var\(--settings-section-gap\) - var\(--settings-item-gap\)\);/);
  assert.match(css, /\.quick-settings-group:first-child,\s*\.taskbar-lyrics-settings:first-child\s*\{\s*margin-top:\s*0;/);
});

test('slider cards, the DSD gain card and the sample-rate row share one title style and the title-gap token', async () => {
  const { readFileSync } = await import('node:fs');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(css, /--settings-title-gap:\s*4px;/);
  assert.match(css, /\.lyrics-preference-range > span\s*\{[^}]*gap:\s*var\(--settings-card-padding\);[^}]*font-size:\s*var\(--font-body\);/);
  assert.doesNotMatch(css, /\.lyrics-preference-range strong\s*\{[^}]*font-weight/, 'a card title takes the global strong weight (600)');
  assert.match(css, /\.lyrics-preference-range\s*\{\s*flex-direction:\s*column;[^}]*gap:\s*var\(--settings-title-gap\);/);
  assert.match(css, /\.dsd-setting-row\s*\{\s*display:\s*grid;\s*gap:\s*var\(--settings-title-gap\);/);
  assert.match(css, /\.settings-check-copy\s*\{[^}]*gap:\s*var\(--settings-title-gap\);/);
  assert.doesNotMatch(css, /dsd-gain-slider/);
  // The gain row is a slider card (the shared card base); the sample-rate row has no value next to its title.
  assert.match(app, /<label class="lyrics-preference-range">\s*<span><strong>\{tr\("增益"\)\}<\/strong><output>/);
  assert.match(app, /<span class="dsd-setting-label">\{tr\("輸出取樣率"\)\}<\/span>/);
  assert.match(app, /aria-pressed=\{dsdEffectiveRateHz === rate\}/);
});

test('the font picker card is the shared settings card with the slider-card title', async () => {
  const { readFileSync } = await import('node:fs');
  const picker = readFileSync(new URL('../src/lib/FontPicker.svelte', import.meta.url), 'utf8');
  const style = picker.slice(picker.indexOf('<style>'));
  assert.match(picker, /class="font-picker-current settings-card"/);
  const current = /\.font-picker-current \{([^}]*)\}/.exec(style)?.[1] ?? '';
  assert.match(current, /font-size:\s*var\(--font-body\)/);
  assert.doesNotMatch(current, /padding|border|background|min-height|\d+px/);
  assert.doesNotMatch(/\.font-picker-current strong \{([^}]*)\}/.exec(style)?.[1] ?? '', /font-weight/);
  assert.match(style, /\.font-picker-panel \{[^}]*gap:\s*var\(--settings-item-gap\)/);
});

test('single-choice buttons use the card base, tokens and the shared selected look', async () => {
  const { readFileSync } = await import('node:fs');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(css, /--selected-border:\s*color-mix\(in srgb, var\(--accent\) 70%, transparent\);/);
  assert.doesNotMatch(css, /--selected-background/);
  assert.match(css, /\.settings-card,\s*\.settings-check,\s*\.lyrics-preference-range,\s*\.layout-choice-row button,\s*\.layout-choice-button,[^{]*\{/);
  assert.match(css, /\.layout-choice-button\.chosen\s*\{\s*border-color:\s*var\(--selected-border\);\s*\}/, 'a chosen button changes only its border, like a checked card');
  assert.match(css, /\.settings-check:has\(input:checked\)\s*\{\s*border-color:\s*var\(--selected-border\);\s*\}/);
  assert.doesNotMatch(css, /\.chosen[^{]*\{[^}]*(?<![-\w])(color|background)\s*:/, 'no text colour or background change on a chosen button');
  assert.match(css, /\.output-device\.is-playing\s*\{\s*border-color:\s*var\(--selected-border\);\s*\}/);
  assert.doesNotMatch(css, /0\.64\)/);
  assert.doesNotMatch(css, /cover-corner-choice-row button/);
  assert.doesNotMatch(css, /\.layout-choice[^{]*\{[^}]*min-height:\s*(76|64)px/);
  assert.match(css, /--settings-card-background:\s*rgba\(var\(--text-rgb\), 0\.02\);/);
  assert.match(css, /\.now-playing-layout-switch button\s*\{[^}]*background:\s*var\(--settings-card-background\)/);
  assert.match(/\.layout-choice-row button,\s*\.layout-choice-button\s*\{([^}]*)\}/.exec(css)?.[1] ?? '', /^(?:(?!background|border)[\s\S])*$/, 'the choice button takes border and background from the card base');
  assert.match(css, /\.layout-choice-row\s*\{[^}]*gap:\s*var\(--settings-item-gap\);/);
  assert.match(css, /\.layout-choice-row button,\s*\.layout-choice-button\s*\{\s*display:\s*grid;[^}]*gap:\s*var\(--settings-title-gap\);/);
  assert.doesNotMatch(css, /\.layout-choice-row button strong,\s*\.layout-choice-button strong\s*\{[^}]*font-weight/);
  const effect = /\.layout-choice-row\.lyrics-text-effect-row button,[^{]*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.match(effect, /min-height:\s*var\(--settings-compact-button-height\)/);
  assert.match(effect, /font-weight:\s*600/);
  assert.doesNotMatch(effect.replace('gap: 0;', ''), /\d+px/);
  assert.match(css, /\.layout-choice-row\.language-choice-row\s*\{[^}]*gap:\s*var\(--settings-item-gap\);/);
});
