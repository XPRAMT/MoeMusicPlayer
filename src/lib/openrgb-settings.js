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
