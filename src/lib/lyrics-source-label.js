/**
 * The one label function for every lyric provider (ADR 0041 D11). A provider that publishes its own display name
 * (`providerName`: for hanser-lyrics the manifest `name`, else the repository name, always attached by the backend)
 * is shown verbatim, never through `tr()`; the other providers use their built-in label.
 *
 * @param {import('./ipc').LyricsProvider} provider
 * @param {string | null | undefined} providerName
 * @param {(key: string) => string} translate
 * @returns {string}
 */
export function lyricsProviderLabel(provider, providerName, translate) {
  const name = typeof providerName === 'string' ? providerName.trim() : '';
  if (name) return name;
  if (provider === 'qqmusic') return translate('QQ 音樂');
  if (provider === 'hanserlyrics') return provider;
  if (provider === 'local') return translate('本機 LRC');
  if (provider === 'embedded') return translate('內嵌歌詞');
  return translate('網易雲');
}
