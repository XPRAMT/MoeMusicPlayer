// The online and local lyrics search switches live here once: the settings tab (settings page and quick-settings
// drawer) reads the same value, and a save is seen everywhere at once.
import { getErrorText, invokeCommand, type LyricsLocalSearchSettings, type LyricsSearchSettings } from './ipc';
import {
  DEFAULT_LYRICS_LOCAL_SEARCH,
  DEFAULT_LYRICS_SEARCH_SOURCES,
  lyricsOnlineSearchAvailable,
} from './lyrics-search-sources.js';

export const lyricsSearchState = $state({
  settings: { ...DEFAULT_LYRICS_SEARCH_SOURCES } as LyricsSearchSettings,
  error: null as string | null,
});

export const lyricsLocalSearchState = $state({
  settings: { ...DEFAULT_LYRICS_LOCAL_SEARCH } as LyricsLocalSearchSettings,
  error: null as string | null,
});

let loading: Promise<void> | null = null;

/** Loads both saved values once and resolves when they are loaded (later callers wait for the same load). */
export function ensureLyricsSearchSettingsLoaded(): Promise<void> {
  loading ??= (async () => {
    try {
      lyricsLocalSearchState.settings = await invokeCommand('settings_get_lyrics_local_search', {});
    } catch (cause) {
      lyricsLocalSearchState.error = getErrorText(cause);
    }
    try {
      lyricsSearchState.settings = await invokeCommand('settings_get_lyrics_search', {});
    } catch (cause) {
      lyricsSearchState.error = getErrorText(cause);
    }
  })();
  return loading;
}

/** Whether the automatic online search may run for the next track; waits for the saved switches first so the default is never used by mistake. */
export async function autoOnlineSearchAllowed(): Promise<boolean> {
  await ensureLyricsSearchSettingsLoaded();
  return lyricsOnlineSearchAvailable(lyricsSearchState.settings as unknown as Record<string, boolean>);
}
