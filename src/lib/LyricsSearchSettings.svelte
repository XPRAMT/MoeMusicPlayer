<script lang="ts">
  import type { LyricsSearchSettings } from './ipc';
  import { ensureLyricsSearchSettingsLoaded, lyricsLocalSearchState as local, lyricsSearchState as search } from './lyrics-search-state.svelte';
  import { tr } from './i18n.js';
  import { onMount } from 'svelte';
  import { getErrorText, invokeCommand } from './ipc';
  import { LYRICS_SEARCH_SOURCES, lyricsSearchSourceAvailable } from './lyrics-search-sources.js';

  /** `onLocalChanged`: called after a local switch was saved, so the playing track's lyrics are read again at once. */
  let { onLocalChanged = () => {} }: { onLocalChanged?: () => void } = $props();

  onMount(() => void ensureLyricsSearchSettingsLoaded());

  async function setSidecar(on: boolean) {
    const before = local.settings;
    local.error = null;
    local.settings = { ...before, sidecar: on };
    try {
      local.settings = await invokeCommand('settings_set_lyrics_local_search', { settings: { ...before, sidecar: on } });
      onLocalChanged();
    } catch (cause) {
      local.settings = before;
      local.error = getErrorText(cause);
    }
  }

  async function setSource(key: keyof LyricsSearchSettings, on: boolean) {
    const before = search.settings;
    search.error = null;
    search.settings = { ...before, [key]: on };
    try {
      search.settings = await invokeCommand('settings_set_lyrics_search', { settings: { ...before, [key]: on } });
    } catch (cause) {
      search.settings = before;
      search.error = getErrorText(cause);
    }
  }
</script>

<div class="settings-panel-header">
  <div>
    <h3>{tr("本地歌詞來源")}</h3>
    <p>{tr("內嵌歌詞一律會讀取；旁檔可以選擇要不要讀。這些開關只管自動搜尋，手動搜尋不受影響。")}</p>
  </div>
</div>
<div class="quick-settings-group">
  <label class="settings-check">
    <input
      type="checkbox"
      checked={local.settings.sidecar}
      onchange={(event) => void setSidecar(event.currentTarget.checked)}
    />
    <span class="settings-check-copy">
      <strong>{tr("旁檔")}</strong>
      <small>{tr("同資料夾、同檔名的歌詞檔（.lrc、.qrc、.ass、.srt）")}</small>
    </span>
  </label>
  {#if local.error}<p class="source-error-message" role="alert">{local.error}</p>{/if}
</div>
<div class="settings-panel-header">
  <div>
    <h3>{tr("線上歌詞來源")}</h3>
    <p>{tr("自動搜尋歌詞時會查詢勾選的來源；這些開關只管自動搜尋，手動搜尋不受影響。")}</p>
  </div>
</div>
<div class="quick-settings-group">
  <label class="settings-check">
    <input
      type="checkbox"
      checked={search.settings.enabled}
      onchange={(event) => void setSource('enabled', event.currentTarget.checked)}
    />
    <span class="settings-check-copy">
      <strong>{tr("線上搜尋")}</strong>
      <small>{tr("關閉後不會自動連線搜尋任何線上來源；手動搜尋、已套用的歌詞與本機歌詞不受影響")}</small>
    </span>
  </label>
  {#each LYRICS_SEARCH_SOURCES as source (source.key)}
    {@const available = lyricsSearchSourceAvailable(source, search.settings as unknown as Record<string, boolean>)}
    <label class="settings-check">
      <input
        type="checkbox"
        checked={search.settings[source.key as keyof LyricsSearchSettings]}
        disabled={!available}
        onchange={(event) => void setSource(source.key as keyof LyricsSearchSettings, event.currentTarget.checked)}
      />
      <span class="settings-check-copy">
        <strong>{source.name}</strong>
        <small>{source.description}</small>
      </span>
    </label>
  {/each}
  {#if search.error}<p class="source-error-message" role="alert">{search.error}</p>{/if}
</div>
