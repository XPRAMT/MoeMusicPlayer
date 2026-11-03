/** @typedef {import('./ipc').NowPlayingAppearancePreferences} NowPlayingAppearancePreferences */
/** @typedef {'loading' | 'saved' | 'saving' | 'error' | 'preview'} SettingsState */

export const DEFAULT_NOW_PLAYING_APPEARANCE_PREFERENCES = Object.freeze({
  backgroundBlurPx: 10,
  backgroundOpacityPercent: 80,
  coverCornerStyle: /** @type {const} */ ('rounded'),
  timelineStyle: /** @type {const} */ ('edge'),
});

/**
 * @param {Partial<NowPlayingAppearancePreferences> & { backgroundBrightnessPercent?: number } | null | undefined} [value]
 * @returns {NowPlayingAppearancePreferences}
 */
export function normalizeNowPlayingAppearancePreferences(value = {}) {
  const blur = Number(value?.backgroundBlurPx);
  const opacity = Number(
    value?.backgroundOpacityPercent ?? value?.backgroundBrightnessPercent,
  );
  /** @type {import('./ipc').CoverCornerStyle} */
  const coverCornerStyle = value?.coverCornerStyle === 'square' ? 'square' : 'rounded';
  /** @type {import('./ipc').TimelineStyle} */
  const timelineStyle = 'edge';
  return {
    backgroundBlurPx: Number.isFinite(blur)
      ? Math.round(Math.max(0, Math.min(50, blur)))
      : DEFAULT_NOW_PLAYING_APPEARANCE_PREFERENCES.backgroundBlurPx,
    backgroundOpacityPercent: Number.isFinite(opacity)
      ? Math.round(Math.max(0, Math.min(100, opacity)))
      : DEFAULT_NOW_PLAYING_APPEARANCE_PREFERENCES.backgroundOpacityPercent,
    coverCornerStyle,
    timelineStyle,
  };
}

/**
 * Keep one settings write in flight and at most one replaceable latest value. Shared by every settings object that is
 * changed by sliders and saved after a short pause (`normalize` defaults to the now-playing appearance normalizer).
 * @template [T=NowPlayingAppearancePreferences]
 * @param {{
 *   write: (preferences: T) => Promise<T>,
 *   onState?: (state: SettingsState) => void,
 *   onSaved?: (preferences: T) => void,
 *   onError?: (error: unknown) => void,
 *   delayMs?: number,
 *   normalize?: (value: T) => T,
 * }} options
 */
export function createNowPlayingAppearanceWriter({
  write,
  normalize = /** @type {(value: T) => T} */ (/** @type {unknown} */ (normalizeNowPlayingAppearancePreferences)),
  onState = () => {},
  onSaved = () => {},
  onError = () => {},
  delayMs = 180,
}) {
  let revision = 0;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let timer;
  let saving = false;
  /** @type {{ revision: number, preferences: T } | null} */
  let pending = null;
  let pendingReady = false;

  async function drain() {
    if (saving || pending === null || !pendingReady) return;
    saving = true;
    while (pending !== null && pendingReady) {
      const request = pending;
      pending = null;
      pendingReady = false;
      try {
        const saved = await write(request.preferences);
        if (request.revision === revision) onSaved(normalize(saved));
      } catch (error) {
        if (request.revision === revision && pending === null) onError(error);
      }
    }
    saving = false;
  }

  /** @param {T} preferences @param {boolean} [immediate] */
  function schedule(preferences, immediate = false) {
    revision += 1;
    pending = { revision, preferences: normalize(preferences) };
    pendingReady = immediate;
    onState('saving');
    if (timer !== undefined) clearTimeout(timer);
    if (immediate) {
      timer = undefined;
      void drain();
    } else {
      timer = setTimeout(() => {
        timer = undefined;
        pendingReady = true;
        void drain();
      }, delayMs);
    }
  }

  return {
    schedule,
    invalidate() {
      revision += 1;
      pending = null;
      pendingReady = false;
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
    },
  };
}
