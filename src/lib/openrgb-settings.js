// OpenRGB music lighting settings (settings.json `openrgb`, ADR 0061): the front-end copy of the Rust defaults
// (`OpenRgbSettings` in src-tauri/src/settings.rs); both match tests/fixtures/openrgb-settings-defaults.json.

export const OPENRGB_COLOR_MODES = Object.freeze(/** @type {const} */ (['accent', 'gradient', 'rainbow']));
export const OPENRGB_PORT_RANGE = Object.freeze([1, 65535]);
export const OPENRGB_BRIGHTNESS_PERCENT_RANGE = Object.freeze([1, 100]);
export const OPENRGB_SENSITIVITY_PERCENT_RANGE = Object.freeze([1, 100]);
export const OPENRGB_SMOOTHING_PERCENT_RANGE = Object.freeze([0, 100]);
export const OPENRGB_FLOOR_PERCENT_RANGE = Object.freeze([0, 100]);

export const DEFAULT_OPENRGB_SETTINGS = Object.freeze({
  enabled: false,
  host: '127.0.0.1',
  port: 6742,
  /** `{ name, location, enabled }` per device; a device that is not listed is checked. */
  devices: Object.freeze([]),
  effect: Object.freeze({
    colorMode: /** @type {'accent' | 'gradient' | 'rainbow'} */ ('accent'),
    brightnessPercent: 100,
    sensitivityPercent: 100,
    smoothingPercent: 60,
    floorPercent: 10,
  }),
});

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
 * The device list with one device's check box set (its entry replaced or added, the others kept).
 * @param {readonly { name: string, location: string, enabled: boolean }[]} choices
 * @param {{ name: string, location: string }} device
 * @param {boolean} enabled
 */
export function withOpenRgbDeviceChoice(choices, device, enabled) {
  const rest = choices.filter((entry) => !(entry.name === device.name && entry.location === device.location));
  return [...rest, { name: device.name, location: device.location, enabled }];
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
