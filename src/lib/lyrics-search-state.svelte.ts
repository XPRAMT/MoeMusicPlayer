// The online and local lyrics search switches live here once: the settings tab (settings page and quick-settings
// drawer) reads the same value, and a save is seen everywhere at once.
import { getErrorText, invokeCommand, type LyricsLocalSearchSettings, type LyricsSearchSettings } from './ipc';
import {
  DEFAULT_LYRICS_LOCAL_SEARCH,
  DEFAULT_LYRICS_SEARCH_SOURCES,
} from './lyrics-search-sources.js';

export const lyricsSearchState = $state({
  settings: { ...DEFAULT_LYRICS_SEARCH_SOURCES } as LyricsSearchSettings,
  error: null as string | null,
  loadStarted: false,
});

export const lyricsLocalSearchState = $state({
  settings: { ...DEFAULT_LYRICS_LOCAL_SEARCH } as LyricsLocalSearchSettings,
  error: null as string | null,
  loadStarted: false,
});

/** Loads both saved values once (by the settings tab). */
export async function ensureLyricsSearchSettingsLoaded(): Promise<void> {
  if (!lyricsLocalSearchState.loadStarted) {
    lyricsLocalSearchState.loadStarted = true;
    try {
      lyricsLocalSearchState.settings = await invokeCommand('settings_get_lyrics_local_search', {});
    } catch (cause) {
      lyricsLocalSearchState.error = getErrorText(cause);
    }
  }
  if (!lyricsSearchState.loadStarted) {
    lyricsSearchState.loadStarted = true;
    try {
      lyricsSearchState.settings = await invokeCommand('settings_get_lyrics_search', {});
    } catch (cause) {
      lyricsSearchState.error = getErrorText(cause);
    }
  }
}
