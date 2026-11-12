// Shuffle preference and randomness (ADR 0005). Stored in settings.json (`shuffleMode`, Rust `player_core::ShuffleMode`);
// the defaults here must equal `ShuffleMode::default()` (tests/shuffle-mode.test.mjs checks both sides).
/** @typedef {'less' | 'more' | 'newest' | 'oldest' | 'latest_added' | 'earliest_added' | 'random'} ShufflePreference */
/** @typedef {{ preference: ShufflePreference, randomnessPercent: number }} ShuffleMode */

export const SHUFFLE_PREFERENCES = Object.freeze(/** @type {const} */ (['less', 'more', 'newest', 'oldest', 'latest_added', 'earliest_added', 'random']));
export const SHUFFLE_RANDOMNESS_MIN_PERCENT = 1;
export const SHUFFLE_RANDOMNESS_MAX_PERCENT = 100;
export const SHUFFLE_RANDOMNESS_DEFAULT_PERCENT = 20;

/** @type {Readonly<ShuffleMode>} */
export const DEFAULT_SHUFFLE_MODE = Object.freeze({ preference: 'less', randomnessPercent: SHUFFLE_RANDOMNESS_DEFAULT_PERCENT });

/** The card above all the labelled groups: no group of its own. */
export const SHUFFLE_FIRST_PREFERENCE = /** @type {ShufflePreference} */ ('random');

/**
 * The preferences in the order and grouping of the 隨機模式 tab (group label and one card per preference).
 * @type {ReadonlyArray<{ id: 'listening' | 'release' | 'added', preferences: ReadonlyArray<ShufflePreference> }>}
 */
export const SHUFFLE_PREFERENCE_GROUPS = Object.freeze([
  { id: 'listening', preferences: Object.freeze(/** @type {ShufflePreference[]} */ (['less', 'more'])) },
  { id: 'release', preferences: Object.freeze(/** @type {ShufflePreference[]} */ (['newest', 'oldest'])) },
  { id: 'added', preferences: Object.freeze(/** @type {ShufflePreference[]} */ (['latest_added', 'earliest_added'])) },
]);

/** @param {unknown} value @returns {ShufflePreference} an unknown value is `less` */
export function normalizeShufflePreference(value) {
  return SHUFFLE_PREFERENCES.find((preference) => preference === value) ?? 'less';
}

/** @param {unknown} value @returns {number} whole percent, 1 to 100 */
export function normalizeShuffleRandomnessPercent(value) {
  const percent = Number(value);
  if (!Number.isFinite(percent)) return SHUFFLE_RANDOMNESS_DEFAULT_PERCENT;
  return Math.min(SHUFFLE_RANDOMNESS_MAX_PERCENT, Math.max(SHUFFLE_RANDOMNESS_MIN_PERCENT, Math.round(percent)));
}

/** @param {Partial<ShuffleMode> | null | undefined} [value] @returns {ShuffleMode} */
export function normalizeShuffleMode(value) {
  return {
    preference: normalizeShufflePreference(value?.preference),
    randomnessPercent: value?.randomnessPercent === undefined ? SHUFFLE_RANDOMNESS_DEFAULT_PERCENT : normalizeShuffleRandomnessPercent(value.randomnessPercent),
  };
}

/** The sub-tabs of Settings -> 播放 (remembered in settings.json `uiPreferences.nowPlayingSettingsTab`). */
export const NOW_PLAYING_SETTINGS_TABS = Object.freeze(['appearance', 'shuffle', 'effects', 'rgb']);

/** @param {unknown} value @returns {'appearance' | 'shuffle' | 'effects' | 'rgb'} */
export function normalizeNowPlayingSettingsTab(value) {
  return value === 'shuffle' || value === 'effects' || value === 'rgb' ? value : 'appearance';
}
