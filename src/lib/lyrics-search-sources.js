/** The online lyrics sources a search can query (settings.json `lyricsSearch`); the one list the settings tab renders. */
import { tr } from './i18n.js';

/** Fallback before the saved value is loaded (or when loading fails); equals the backend defaults. */
export const DEFAULT_LYRICS_SEARCH_SOURCES = Object.freeze({
  enabled: true,
  netease: true,
  qqmusic: true,
  hanserLyrics: true,
  amllQrc: true,
});

/** `requires`: another source that must be on for this one to work (its own saved value is never changed). */
export const LYRICS_SEARCH_SOURCES = Object.freeze([
  { key: 'netease', name: tr('網易雲音樂'), description: tr('逐字與逐行歌詞，含譯文與羅馬拼音'), requires: null },
  { key: 'qqmusic', name: tr('QQ 音樂'), description: tr('逐行歌詞'), requires: null },
  { key: 'amllQrc', name: tr('AMLL TTML DB'), description: tr('GitHub：QQ 音樂歌曲的逐字歌詞，由 QQ 音樂的搜尋結果帶出，需要同時啟用 QQ 音樂'), requires: 'qqmusic' },
  { key: 'hanserLyrics', name: tr('hanser歌詞庫'), description: tr('GitHub：XPRAMT/hanser-lyrics，人工校正的逐字歌詞'), requires: null },
]);

/** Fallback for the local lyrics switch (settings.json `lyricsLocalSearch`); equals the backend default. */
export const DEFAULT_LYRICS_LOCAL_SEARCH = Object.freeze({
  sidecar: true,
});

/** A source can be used only while the master switch is on and the source it requires (if any) is on. @param {{ key: string, requires: string | null }} source @param {Record<string, boolean>} settings */
export function lyricsSearchSourceAvailable(source, settings) {
  return settings.enabled === true && (source.requires === null || settings[source.requires] === true);
}

/** Automatic online search can run only while the master switch is on and at least one source is usable. @param {Record<string, boolean>} settings */
export function lyricsOnlineSearchAvailable(settings) {
  return LYRICS_SEARCH_SOURCES.some((source) => settings[source.key] === true && lyricsSearchSourceAvailable(source, settings));
}
