import assert from 'node:assert/strict';
import test from 'node:test';
import {
  DEFAULT_THEME_PREFERENCES as SHIPPED_DEFAULTS,
  compositeBackgroundHex,
  contrastRatio,
  contrastingTextColor,
  createThemeCssVariables,
  normalizeThemePreferences,
  relativeLuminance,
  applyTheme,
  selectAccentHex,
} from '../src/lib/theme.js';

/** A plain black, white-text baseline for the colour tests; the shipped defaults are checked separately. */
const DEFAULT_THEME_PREFERENCES = Object.freeze({
    backgroundHex: '#000000',
    accentHex: '#55D9FF',
    borderOpacityPercent: 100,
    dividerOpacityPercent: 100,
    colorMode: 'autoTextColor',
    backgroundOpacityTextColor: 'white',
    mainBackgroundClarityPercent: 0,
    coverBackgroundClarityPercent: 0,
    quickSettingsOpacityPercent: 70,
    quickSettingsBlurPx: 12,
    mainBackgroundBlurPx: 20,
    mainBackgroundOpacityPercent: 40,
    mainBackgroundMode: 'solid',
    slideshowFolder: null,
    slideshowIntervalMinutes: 10,
    slideshowOrder: 'sequential',
    autoTextColorThresholdPercent: 50,
  });

test('default appearance is the maintainer chosen look: black page, pale-blue accent, automatic background opacity', () => {
  assert.deepEqual(SHIPPED_DEFAULTS, {
    backgroundHex: '#000000',
    accentHex: '#A9C3FE',
    accentMode: 'auto',
    borderOpacityPercent: 10,
    dividerOpacityPercent: 10,
    colorMode: 'autoBackgroundOpacity',
    backgroundOpacityTextColor: 'white',
    mainBackgroundClarityPercent: 65,
    coverBackgroundClarityPercent: 50,
    quickSettingsOpacityPercent: 20,
    quickSettingsBlurPx: 5,
    mainBackgroundBlurPx: 5,
    mainBackgroundOpacityPercent: 60,
    mainBackgroundMode: 'solid',
    slideshowFolder: null,
    slideshowIntervalMinutes: 2,
    slideshowOrder: 'sequential',
    autoTextColorThresholdPercent: 50,
  });
});

test('text color follows relative-luminance Y against the threshold', () => {
  assert.equal(contrastingTextColor('#000000', 50), '#FFFFFF');
  assert.equal(contrastingTextColor('#FFFFFF', 50), '#000000');
  assert.ok(relativeLuminance('#808080') < 0.5);
  assert.equal(contrastingTextColor('#808080', 50), '#FFFFFF');
  assert.equal(contrastingTextColor('#808080', 10), '#000000');
  // Threshold 100%: only Y >= 1 (pure white) uses black text.
  assert.equal(contrastingTextColor('#FFFFFF', 100), '#000000');
  assert.equal(contrastingTextColor('#FEFEFE', 100), '#FFFFFF');
  // Threshold 0%: every color uses black text.
  assert.equal(contrastingTextColor('#000000', 0), '#000000');
  assert.equal(contrastingTextColor('#FFFFFF', 0), '#000000');
});

test('theme variables follow both selected colors and derive coordinated surfaces', () => {
  const variables = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#18283A', accentHex: '#D84A9A' });
  assert.equal(variables['--page'], '#18283A');
  assert.equal(variables['--accent'], '#D84A9A');
  assert.equal(variables['--text'], '#FFFFFF');
  assert.equal(variables['--line'], 'rgba(255, 255, 255, 1)');
  assert.equal(variables['--divider-color'], 'rgba(255, 255, 255, 1)');
  assert.notEqual(variables['--panel'], variables['--page']);
  assert.equal(
    variables['--accent-foreground'],
    contrastingTextColor('#D84A9A', DEFAULT_THEME_PREFERENCES.autoTextColorThresholdPercent),
  );
});

test('border and divider opacity are separate while both follow selected text color', () => {
  const full = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, borderOpacityPercent: 100 });
  const half = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, borderOpacityPercent: 50 });
  const hidden = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, borderOpacityPercent: 0 });
  assert.equal(full['--line'], 'rgba(255, 255, 255, 1)');
  assert.equal(half['--line'], 'rgba(255, 255, 255, 0.5)');
  assert.equal(hidden['--line'], 'rgba(255, 255, 255, 0)');
  assert.equal('--line-strong' in full, false);
  assert.equal(full['--divider-color'], 'rgba(255, 255, 255, 1)');

  const independent = createThemeCssVariables({
    ...DEFAULT_THEME_PREFERENCES,
    backgroundHex: '#FFFFFF',
    borderOpacityPercent: 25,
    dividerOpacityPercent: 75,
  });
  assert.equal(independent['--line'], 'rgba(0, 0, 0, 0.25)');
  assert.equal(independent['--divider-color'], 'rgba(0, 0, 0, 0.75)');
});

test('automatic background opacity fixes page and text colors without overwriting the saved custom background', () => {
  const preferences = {
    ...DEFAULT_THEME_PREFERENCES,
    backgroundHex: '#203040',
    colorMode: 'autoBackgroundOpacity',
    backgroundOpacityTextColor: 'black',
  };
  const variables = createThemeCssVariables(preferences, { pageBackgroundHex: '#FFFFFF' });
  assert.equal(variables['--page'], '#FFFFFF');
  assert.equal(variables['--text'], '#000000');
  assert.equal(normalizeThemePreferences(preferences).backgroundHex, '#203040');

  const whiteTextVariables = createThemeCssVariables(
    { ...preferences, backgroundOpacityTextColor: 'white' },
    { pageBackgroundHex: '#000000' },
  );
  assert.equal(whiteTextVariables['--page'], '#000000');
  assert.equal(whiteTextVariables['--text'], '#FFFFFF');
  assert.equal(whiteTextVariables['--line'], 'rgba(255, 255, 255, 1)');
  assert.equal(whiteTextVariables['--divider-color'], 'rgba(255, 255, 255, 1)');
});

test('composite background mixes page color with image average by opacity', () => {
  assert.equal(compositeBackgroundHex('#000000', '#FFFFFF', 0), '#000000');
  assert.equal(compositeBackgroundHex('#000000', '#FFFFFF', 100), '#FFFFFF');
  assert.equal(compositeBackgroundHex('#000000', '#FFFFFF', 40), '#666666');
  assert.equal(compositeBackgroundHex('#102030', null, 80), '#102030');
});

test('contrast background can flip text while keeping the solid page color', () => {
  const variables = createThemeCssVariables(
    { ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#000000', accentHex: '#55D9FF' },
    { contrastBackgroundHex: '#E8E8E8' },
  );
  assert.equal(variables['--page'], '#000000');
  assert.equal(variables['--text'], '#000000');
  assert.equal(variables['--text-inverse'], '#FFFFFF');
  assert.equal(variables['--text-inverse-rgb'], '255, 255, 255');
  assert.equal(variables['--color-scheme'], 'light');
  assert.ok(contrastRatio(variables['--panel'], variables['--text']) >= 4.5);
});

test('text inverse is always the opposite of the chosen text color', () => {
  const dark = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#000000', accentHex: '#55D9FF' });
  assert.equal(dark['--text'], '#FFFFFF');
  assert.equal(dark['--text-inverse'], '#000000');
  const light = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#FFFFFF', accentHex: '#55D9FF' });
  assert.equal(light['--text'], '#000000');
  assert.equal(light['--text-inverse'], '#FFFFFF');
});

test('threshold preference switches text without using contrast comparison', () => {
  const low = createThemeCssVariables({
    ...DEFAULT_THEME_PREFERENCES,
    backgroundHex: '#808080',
    accentHex: '#55D9FF',
    autoTextColorThresholdPercent: 10,
  });
  assert.equal(low['--text'], '#000000');
  assert.equal(low['--color-scheme'], 'light');
  const high = createThemeCssVariables({
    ...DEFAULT_THEME_PREFERENCES,
    backgroundHex: '#808080',
    accentHex: '#55D9FF',
    autoTextColorThresholdPercent: 50,
  });
  assert.equal(high['--text'], '#FFFFFF');
  assert.equal(high['--color-scheme'], 'dark');
});

test('color scheme follows the Y threshold for every gray background', () => {
  for (let channel = 0; channel <= 255; channel += 1) {
    const value = channel.toString(16).padStart(2, '0');
    const backgroundHex = `#${value}${value}${value}`;
    const variables = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, backgroundHex, accentHex: '#55D9FF' });
    const expectedText = relativeLuminance(backgroundHex)
      >= DEFAULT_THEME_PREFERENCES.autoTextColorThresholdPercent / 100
      ? '#000000'
      : '#FFFFFF';
    assert.equal(variables['--text'], expectedText, backgroundHex);
    assert.equal(variables['--color-scheme'], expectedText === '#000000' ? 'light' : 'dark');
    assert.equal(variables['--text-inverse'], expectedText === '#000000' ? '#FFFFFF' : '#000000');
  }
});

test('low-luminance accents keep filled-control text on the threshold rule', () => {
  for (const accentHex of ['#000000', '#03060B', '#171717', '#FFFFFF', '#55D9FF', '#D84A9A']) {
    const variables = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#000000', accentHex });
    assert.equal(
      variables['--accent-foreground'],
      contrastingTextColor(accentHex, DEFAULT_THEME_PREFERENCES.autoTextColorThresholdPercent),
    );
  }
});

test('applyTheme writes every computed preference to the document root', () => {
  const written = new Map();
  const root = { style: { setProperty: (name, value) => written.set(name, value) } };
  const variables = applyTheme(root, { ...DEFAULT_THEME_PREFERENCES, backgroundHex: '#FFFFFF', accentHex: '#03060B' });
  assert.equal(written.get('--page'), '#FFFFFF');
  assert.equal(written.get('--color-scheme'), 'light');
  assert.equal(written.get('--accent'), '#03060B');
  assert.deepEqual(Object.fromEntries(written), variables);
});

test('invalid persisted values fall back to safe defaults', () => {
  assert.deepEqual(normalizeThemePreferences({ backgroundHex: 'red', accentHex: '#fff' }), {
    backgroundHex: '#000000',
    accentHex: '#A9C3FE',
    accentMode: 'auto',
    borderOpacityPercent: 10,
    dividerOpacityPercent: 10,
    colorMode: 'autoBackgroundOpacity',
    backgroundOpacityTextColor: 'white',
    mainBackgroundClarityPercent: 65,
    coverBackgroundClarityPercent: 50,
    quickSettingsOpacityPercent: 20,
    quickSettingsBlurPx: 5,
    mainBackgroundBlurPx: 5,
    mainBackgroundOpacityPercent: 60,
    mainBackgroundMode: 'solid',
    slideshowFolder: null,
    slideshowIntervalMinutes: 2,
    slideshowOrder: 'sequential',
    autoTextColorThresholdPercent: 50,
  });
  assert.equal(normalizeThemePreferences({ borderOpacityPercent: 140 }).borderOpacityPercent, 100);
  assert.equal(normalizeThemePreferences({ borderOpacityPercent: -4 }).borderOpacityPercent, 0);
  assert.equal(normalizeThemePreferences({ borderOpacityPercent: 40 }).borderOpacityPercent, 40);
  assert.equal(normalizeThemePreferences({ dividerOpacityPercent: 140 }).dividerOpacityPercent, 100);
  assert.equal(normalizeThemePreferences({ dividerOpacityPercent: -4 }).dividerOpacityPercent, 0);
  assert.equal(normalizeThemePreferences({ dividerOpacityPercent: 40 }).dividerOpacityPercent, 40);
  assert.equal(normalizeThemePreferences({ quickSettingsOpacityPercent: 140 }).quickSettingsOpacityPercent, 100);
  assert.equal(normalizeThemePreferences({ quickSettingsOpacityPercent: -4 }).quickSettingsOpacityPercent, 0);
  assert.equal(normalizeThemePreferences({ quickSettingsBlurPx: 80 }).quickSettingsBlurPx, 50);
  assert.equal(normalizeThemePreferences({ mainBackgroundBlurPx: 80 }).mainBackgroundBlurPx, 50);
  assert.equal(normalizeThemePreferences({ mainBackgroundOpacityPercent: -2 }).mainBackgroundOpacityPercent, 0);
  assert.equal('mainBackgroundZoomPercent' in normalizeThemePreferences({ mainBackgroundZoomPercent: 7 }), false);
  assert.equal(normalizeThemePreferences({ mainBackgroundBrightnessPercent: 55 }).mainBackgroundOpacityPercent, 55);
  assert.equal(normalizeThemePreferences({ mainBackgroundMode: 'unknown' }).mainBackgroundMode, 'solid');
  assert.equal(normalizeThemePreferences({ mainBackgroundMode: 'albumCover' }).mainBackgroundMode, 'albumCover');
  assert.equal(normalizeThemePreferences({ slideshowIntervalMinutes: 0 }).slideshowIntervalMinutes, 1);
  assert.equal(normalizeThemePreferences({ slideshowIntervalMinutes: 180 }).slideshowIntervalMinutes, 120);
  assert.equal(normalizeThemePreferences({ slideshowOrder: 'random' }).slideshowOrder, 'random');
  assert.equal(normalizeThemePreferences({ autoTextColorThresholdPercent: 140 }).autoTextColorThresholdPercent, 100);
  assert.equal(normalizeThemePreferences({ autoTextColorThresholdPercent: -3 }).autoTextColorThresholdPercent, 0);
  assert.equal(normalizeThemePreferences({ mainBackgroundClarityPercent: 145 }).mainBackgroundClarityPercent, 100);
  assert.equal(normalizeThemePreferences({ mainBackgroundClarityPercent: -2 }).mainBackgroundClarityPercent, 0);
  assert.equal(normalizeThemePreferences({ coverBackgroundClarityPercent: 145 }).coverBackgroundClarityPercent, 100);
  assert.equal(normalizeThemePreferences({ coverBackgroundClarityPercent: -2 }).coverBackgroundClarityPercent, 0);
  assert.deepEqual(normalizeThemePreferences({ backgroundClarityPercent: 64 }), {
    ...SHIPPED_DEFAULTS,
    mainBackgroundClarityPercent: 64,
    coverBackgroundClarityPercent: 64,
  });
  assert.deepEqual(normalizeThemePreferences({ mainBackgroundClarityPercent: 22, coverBackgroundClarityPercent: 78 }), {
    ...SHIPPED_DEFAULTS,
    mainBackgroundClarityPercent: 22,
    coverBackgroundClarityPercent: 78,
  });
});

test('the automatic text colour is only black or white: no variable carries the accent as text', () => {
  for (const accentHex of ['#55D9FF', '#808080', '#FFFFFF', '#000000', '#A9C3FE']) {
    for (const backgroundHex of ['#000000', '#FFFFFF', '#777777']) {
      const variables = createThemeCssVariables({ ...DEFAULT_THEME_PREFERENCES, accentHex, backgroundHex });
      assert.equal('--accent-text' in variables, false, '--accent-text no longer exists');
      assert.match(variables['--text'], /^#(?:000000|FFFFFF|ffffff)$/i, `--text is black or white (${accentHex} on ${backgroundHex})`);
      for (const key of ['--text', '--text-soft', '--muted', '--quiet']) {
        if (accentHex.toLowerCase() !== '#ffffff' && accentHex.toLowerCase() !== '#000000') assert.notEqual(String(variables[key]).toLowerCase(), accentHex.toLowerCase(), `${key} is never the accent`);
      }
    }
  }
});

// Automatic accent (ADR 0057): which image's pick the theme uses.
const COVER = 'blob:cover';
const MAIN = 'blob:main';
const autoTheme = { ...SHIPPED_DEFAULTS, accentHex: '#123456', accentMode: 'auto' };
const picks = [
  { url: COVER, accentHex: '#FFC9A8' },
  { url: MAIN, accentHex: '#B4E8FF' },
];

test('accent mode is fixed or auto and anything else loads as auto', () => {
  assert.equal(normalizeThemePreferences({}).accentMode, 'auto');
  assert.equal(normalizeThemePreferences({ accentMode: 'fixed' }).accentMode, 'fixed');
  assert.equal(normalizeThemePreferences({ accentMode: 'rainbow' }).accentMode, 'auto');
});

test('fixed mode always uses the chosen accent', () => {
  const preferences = { ...autoTheme, accentMode: 'fixed' };
  for (const nowPlayingOpen of [false, true]) {
    assert.equal(selectAccentHex({ preferences, nowPlayingOpen, coverUrl: COVER, mainUrl: MAIN, picks }), '#123456');
  }
});

test('auto mode uses the cover on the Now Playing page and the main background elsewhere', () => {
  assert.equal(selectAccentHex({ preferences: autoTheme, nowPlayingOpen: true, coverUrl: COVER, mainUrl: MAIN, picks }), '#FFC9A8');
  assert.equal(selectAccentHex({ preferences: autoTheme, nowPlayingOpen: false, coverUrl: COVER, mainUrl: MAIN, picks }), '#B4E8FF');
  // A track without a cover: the Now Playing page shows the main background image, so its accent.
  assert.equal(selectAccentHex({ preferences: autoTheme, nowPlayingOpen: true, coverUrl: null, mainUrl: MAIN, picks }), '#B4E8FF');
});

test('opening, closing and reopening the Now Playing page switches between the two kept picks at once', () => {
  let current = null;
  const sequence = [false, true, false, true].map((nowPlayingOpen) => {
    current = selectAccentHex({ preferences: autoTheme, nowPlayingOpen, coverUrl: COVER, mainUrl: MAIN, picks, currentHex: current });
    return current;
  });
  // Each step is the target accent directly, never the fixed one in between.
  assert.deepEqual(sequence, ['#B4E8FF', '#FFC9A8', '#B4E8FF', '#FFC9A8']);
});

test('no visible image or no usable colour falls back to the fixed accent', () => {
  // Solid background on the main interface.
  assert.equal(selectAccentHex({ preferences: autoTheme, nowPlayingOpen: false, coverUrl: COVER, mainUrl: null, picks, currentHex: '#FFC9A8' }), '#123456');
  // Now Playing without a cover and a solid main background.
  assert.equal(selectAccentHex({ preferences: autoTheme, nowPlayingOpen: true, coverUrl: null, mainUrl: null, picks, currentHex: '#FFC9A8' }), '#123456');
  // An all-white cover: Rust found no colour.
  assert.equal(selectAccentHex({
    preferences: autoTheme, nowPlayingOpen: true, coverUrl: COVER, mainUrl: MAIN,
    picks: [{ url: COVER, accentHex: null }, { url: MAIN, accentHex: '#B4E8FF' }],
  }), '#123456');
});

test('an image whose pick is not known yet keeps the current accent', () => {
  assert.equal(selectAccentHex({
    preferences: autoTheme, nowPlayingOpen: false, coverUrl: null, mainUrl: 'blob:loading', picks, currentHex: '#B4E8FF',
  }), '#B4E8FF');
});

test('the theme derives every accent variable from the effective accent', () => {
  const variables = createThemeCssVariables(autoTheme, { accentHex: '#FFC9A8' });
  const fixed = createThemeCssVariables({ ...autoTheme, accentHex: '#FFC9A8' });
  assert.equal(variables['--accent'], '#FFC9A8');
  for (const name of ['--accent-rgb', '--accent-bright', '--accent-foreground']) assert.equal(variables[name], fixed[name]);
  // Re-applying (cover change, opacity recalculation) with the same effective accent writes the same value, never the fixed one.
  assert.equal(createThemeCssVariables(autoTheme, { accentHex: '#FFC9A8', contrastBackgroundHex: '#202020' })['--accent'], '#FFC9A8');
  assert.equal(createThemeCssVariables(autoTheme)['--accent'], '#123456');
});
