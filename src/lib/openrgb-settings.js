// OpenRGB music lighting settings (settings.json `openrgb`, ADR 0061 and 0066): the front-end copy of the Rust
// defaults (`OpenRgbSettings` in src-tauri/src/settings.rs); both match tests/fixtures/openrgb-settings-defaults.json.

/** Every effect a settings file may hold. */
export const OPENRGB_EFFECT_KINDS = Object.freeze(/** @type {const} */ (['performance', 'flow', 'pulse', 'comet', 'spectrum']));
/**
 * The effects the settings page offers (the owner's decision: flow, pulse and comet are hidden for now). A stored
 * hidden effect stays valid and keeps being drawn; the page then shows no choice as selected.
 */
export const OPENRGB_SHOWN_EFFECT_KINDS = Object.freeze(/** @type {const} */ (['performance', 'spectrum']));
/**
 * The colour modes (all of them on the settings page). The accent-only mode was removed (the owner's decision): a stored
 * `accent`, like the older `gradient`, reads as `palette` in the backend (settings.rs `OpenRgbColorMode`).
 */
export const OPENRGB_COLOR_MODES = Object.freeze(/** @type {const} */ (['palette', 'rainbow']));
export const OPENRGB_PORT_RANGE = Object.freeze([1, 65535]);
export const OPENRGB_BRIGHTNESS_PERCENT_RANGE = Object.freeze([1, 100]);
export const OPENRGB_SMOOTHING_PERCENT_RANGE = Object.freeze([0, 100]);
export const OPENRGB_RHYTHM_PERCENT_RANGE = Object.freeze([0, 100]);
export const OPENRGB_FLOW_SPEED_PERCENT_RANGE = Object.freeze([0, 100]);

// Provisional defaults of the lighting effects (ADR 0066 D5; the owner fixes them after seeing the real lights). The
// same values as `OpenRgbEffect::DEFAULT_*` in settings.rs. There is no sound sensitivity (removed, the owner's
// decision): the backend reacts at a fixed 100 % (`OPENRGB_SENSITIVITY_PERCENT` in src-tauri/src/openrgb.rs). Nor a
// floor glow setting (removed, the owner's decision): every light keeps one fixed dimmest brightness, the same for
// every effect (`EffectTuning::glow_min` in crates/player-openrgb).
export const DEFAULT_OPENRGB_EFFECT_KIND = /** @type {'performance' | 'flow' | 'pulse' | 'comet' | 'spectrum'} */ ('performance');
export const DEFAULT_OPENRGB_COLOR_MODE = /** @type {'palette' | 'rainbow'} */ ('palette');
export const DEFAULT_OPENRGB_RHYTHM_PERCENT = 70;
export const DEFAULT_OPENRGB_FLOW_SPEED_PERCENT = 50;
/** 表演 › 聲部: every part (drums, voice, shimmer) is on by default, as `OpenRgbEffect::DEFAULT_PERFORMANCE_PART`. */
export const DEFAULT_OPENRGB_PERFORMANCE_PART = true;

export const DEFAULT_OPENRGB_SETTINGS = Object.freeze({
  enabled: false,
  host: '127.0.0.1',
  port: 6742,
  /** `{ name, location, enabled, reversed }` per device; a device that is not listed is checked and not reversed. */
  devices: Object.freeze([]),
  effect: Object.freeze({
    kind: DEFAULT_OPENRGB_EFFECT_KIND,
    colorMode: DEFAULT_OPENRGB_COLOR_MODE,
    rhythmPercent: DEFAULT_OPENRGB_RHYTHM_PERCENT,
    flowSpeedPercent: DEFAULT_OPENRGB_FLOW_SPEED_PERCENT,
    brightnessPercent: 100,
    smoothingPercent: 60,
    performanceDrums: DEFAULT_OPENRGB_PERFORMANCE_PART,
    performanceVoice: DEFAULT_OPENRGB_PERFORMANCE_PART,
    performanceShimmer: DEFAULT_OPENRGB_PERFORMANCE_PART,
  }),
});

/**
 * Whether the stored effect is one the settings page does not offer (then no choice is selected and the page says so).
 * @param {unknown} kind
 */
export function isOpenRgbEffectKindHidden(kind) {
  return !OPENRGB_SHOWN_EFFECT_KINDS.some((shown) => shown === kind);
}

const HEX_COLOUR = /^#[0-9a-f]{6}$/i;

/**
 * The two colours the lighting draws with now (main, then secondary), shown next to 色盤; null while not connected or
 * before the backend has them (no swatches then).
 * @param {{ state: string, palette?: { primary: string, secondary: string } | null } | null | undefined} status
 * @returns {[string, string] | null}
 */
export function openRgbPaletteSwatches(status) {
  const palette = status?.state === 'connected' ? status.palette : null;
  if (!palette || !HEX_COLOUR.test(palette.primary) || !HEX_COLOUR.test(palette.secondary)) return null;
  return [palette.primary, palette.secondary];
}

/** Same limit as settings.rs `OpenRgbSettings::HOST_MAX_CHARS`. */
export const OPENRGB_HOST_MAX_CHARS = 253;

/** The sub-tabs of Settings -> 輸出 (remembered in settings.json `uiPreferences.outputSettingsTab`). */
export const OUTPUT_SETTINGS_TABS = Object.freeze(['sound', 'rgb']);

/** @param {unknown} value @returns {'sound' | 'rgb'} */
export function normalizeOutputSettingsTab(value) {
  return value === 'rgb' ? 'rgb' : 'sound';
}

/**
 * A typed server address, or null when the backend would not keep it (empty, too long, spaces or control characters).
 * @param {string} text @returns {string | null}
 */
export function parseOpenRgbHost(text) {
  const host = String(text ?? '').trim();
  if (!host || [...host].length > OPENRGB_HOST_MAX_CHARS || /[\s\p{Cc}]/u.test(host)) return null;
  return host;
}

/**
 * A typed port: a whole number 1..65535, otherwise null.
 * @param {string} text @returns {number | null}
 */
export function parseOpenRgbPort(text) {
  const trimmed = String(text ?? '').trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const port = Number(trimmed);
  return port >= OPENRGB_PORT_RANGE[0] && port <= OPENRGB_PORT_RANGE[1] ? port : null;
}

/**
 * Whether a device's check box is on: a device that settings.json does not list is checked.
 * @param {readonly { name: string, location: string, enabled: boolean }[]} choices
 * @param {{ name: string, location: string }} device
 */
export function isOpenRgbDeviceChecked(choices, device) {
  const choice = choices.find((entry) => entry.name === device.name && entry.location === device.location);
  return choice ? choice.enabled : true;
}

/**
 * Whether a device's 反轉方向 box is on: a device that settings.json does not list (or an entry from before the
 * setting existed) is not reversed.
 * @param {readonly { name: string, location: string, reversed?: boolean }[]} choices
 * @param {{ name: string, location: string }} device
 */
export function isOpenRgbDeviceReversed(choices, device) {
  const choice = choices.find((entry) => entry.name === device.name && entry.location === device.location);
  return choice?.reversed === true;
}

/**
 * The device list with one device's choices changed (its entry replaced or added, the others kept; what the patch
 * does not name keeps its value: checked and not reversed for a device that was not listed).
 * @param {readonly { name: string, location: string, enabled: boolean, reversed?: boolean }[]} choices
 * @param {{ name: string, location: string }} device
 * @param {{ enabled?: boolean, reversed?: boolean }} patch
 * @returns {{ name: string, location: string, enabled: boolean, reversed: boolean }[]}
 */
export function withOpenRgbDeviceChoice(choices, device, patch) {
  const same = (/** @type {{ name: string, location: string }} */ entry) => entry.name === device.name && entry.location === device.location;
  const rest = choices.filter((entry) => !same(entry)).map((entry) => ({ ...entry, reversed: entry.reversed === true }));
  return [
    ...rest,
    {
      name: device.name,
      location: device.location,
      enabled: patch.enabled ?? isOpenRgbDeviceChecked(choices, device),
      reversed: patch.reversed ?? isOpenRgbDeviceReversed(choices, device),
    },
  ];
}

/**
 * The detail line under a device: how the lighting draws it (the main zone kind: matrix, then strip, then single
 * light), its LED count and, with several zones, how many.
 * @param {{ ledCount: number, zones: readonly { kind: string, ledCount: number, width: number | null, height: number | null }[] }} device
 * @param {(text: string, values?: unknown[]) => string} tr
 * @returns {string}
 */
export function describeOpenRgbDevice(device, tr) {
  const zones = device.zones ?? [];
  const leds = device.ledCount;
  const several = zones.length > 1;
  const matrix = zones.find((zone) => zone.kind === 'matrix' && zone.width && zone.height);
  if (matrix) {
    return several
      ? tr('矩陣 {0}×{1} · {2} 顆 LED（{3} 個區域）', [matrix.width, matrix.height, leds, zones.length])
      : tr('矩陣 {0}×{1} · {2} 顆 LED', [matrix.width, matrix.height, leds]);
  }
  if (zones.some((zone) => zone.kind === 'linear' || zone.kind === 'matrix')) {
    return several ? tr('燈條 · {0} 顆 LED（{1} 個區域）', [leds, zones.length]) : tr('燈條 · {0} 顆 LED', [leds]);
  }
  if (zones.length > 0) {
    return several ? tr('單顆燈 · {0} 顆 LED（{1} 個區域）', [leds, zones.length]) : tr('單顆燈 · {0} 顆 LED', [leds]);
  }
  return tr('{0} 顆 LED', [leds]);
}
