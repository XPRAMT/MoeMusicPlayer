<script lang="ts">
  // The 預設庫 of the MilkDrop effect style (ADR 0058), inside the 特效 tab: the installed presets (remove, pick the
  // fixed one) and the online list of community presets (search, preview live on the now-playing background, install).
  // The online list is the shared virtual list over in-memory rows (infinite scroll,
  // only the rows near the viewport in the DOM). Nothing here is a setting except the fixed preset, which App writes through `onpickfixed`.
  import { getContext, onDestroy, untrack } from 'svelte';
  import { readable } from 'svelte/store';
  import {
    fetchMilkdropOnlinePreset,
    getErrorText,
    getMilkdropOnlineList,
    installMilkdropPreset,
    removeMilkdropPreset,
    type MilkdropInstalledPreset,
  } from './ipc';
  import { tr } from './i18n.js';

  import PagedVirtualList from './PagedVirtualList.svelte';
  import MiddleEllipsis from './MiddleEllipsis.svelte';
  import { loopMarquee } from './loop-marquee.js';
  import { TRACK_TEXT_OVERFLOW_CONTEXT, type TrackTextOverflowMode, type TrackTextOverflowStore } from './track-text-overflow-context';
  import {
    MILKDROP_ROW_PX,
    createMilkdropPreviewState,
    filterMilkdropRows,
    milkdropInstalledRowInUse,
    milkdropPreviewReducer,
    milkdropRowState,
    normalizeMilkdropNames,
    parseMilkdropName,
  } from './milkdrop-engine.js';

  let { installed, presetMode, fixedPreset, current, onchanged, onpreview, onpickfixed }: {
    installed: MilkdropInstalledPreset[];
    presetMode: 'cycle' | 'fixed';
    fixedPreset: string | null;
    /** The preset being rendered now (null: none); a temporary preview is flagged. */
    current: { name: string; preview: boolean } | null;
    /** The installed list changed (install / remove): App reloads it. */
    onchanged: () => Promise<void> | void;
    /** The preset to preview on the background (null ends the preview). */
    onpreview: (preview: { name: string; json: string } | null) => void;
    /** "Use" this preset: App sets the fixed preset (fixed mode) or jumps to it once (cycle mode, no setting changes). */
    onpickfixed: (name: string) => void;
  } = $props();

  // The names follow the same setting as the track list columns and the album cards (marquee / hide middle / hide end).
  const textOverflowStore = getContext<TrackTextOverflowStore | undefined>(TRACK_TEXT_OVERFLOW_CONTEXT) ?? readable<TrackTextOverflowMode>('marquee');

  let tab = $state<'installed' | 'online'>('installed');
  let online = $state<{ name: string }[]>([]);
  let onlineState = $state<'idle' | 'loading' | 'ready' | 'error'>('idle');
  let onlineError = $state<string | null>(null);
  let query = $state('');
  let previewState = $state(createMilkdropPreviewState());
  let previewJson = '';
  let actionError = $state<string | null>(null);

  const installedNames = $derived(new Set(installed.map((row) => row.name)));
  const filtered = $derived(filterMilkdropRows(online, query));
  type OnlineRow = { name: string };
  // The virtual list re-reads its rows when this number changes (new list, search, install state, preview state).
  let listRevision = $state(0);
  $effect(() => {
    void filtered;
    void installedNames;
    void previewState;
    untrack(() => { listRevision += 1; });
  });
  const itemAt = (index: number): OnlineRow | null => filtered[index] ?? null;

  function dispatch(action: Parameters<typeof milkdropPreviewReducer>[1]): void {
    previewState = milkdropPreviewReducer(previewState, action);
  }

  async function loadOnline(): Promise<void> {
    if (onlineState === 'loading') return;
    onlineState = 'loading';
    onlineError = null;
    try {
      online = normalizeMilkdropNames(await getMilkdropOnlineList());
      onlineState = 'ready';
    } catch (error) {
      onlineError = getErrorText(error);
      onlineState = 'error';
    }
  }

  function chooseTab(next: 'installed' | 'online'): void {
    tab = next;
    if (next === 'online' && onlineState === 'idle') void loadOnline();
  }

  function startPreview(name: string): void {
    if (installedNames.has(name)) return;
    actionError = null;
    previewJson = '';
    dispatch({ type: 'select', name });
    onpreview(null);
    fetchMilkdropOnlinePreset(name)
      .then((json) => {
        if (previewState.name !== name || previewState.phase !== 'loading') return;
        previewJson = json;
        dispatch({ type: 'loaded', name });
        onpreview({ name, json });
      })
      .catch((error) => {
        if (previewState.name !== name) return;
        actionError = tr('無法下載「{0}」：{1}', [name, getErrorText(error)]);
        dispatch({ type: 'fail', name, error: getErrorText(error) });
      });
  }

  function stopPreview(): void {
    dispatch({ type: 'clear' });
    previewJson = '';
    onpreview(null);
  }

  async function installPreviewed(name: string): Promise<void> {
    if (previewState.name !== name || previewState.phase !== 'ready') return;
    actionError = null;
    dispatch({ type: 'install', name });
    try {
      await installMilkdropPreset(name, previewJson);
      dispatch({ type: 'installed', name });
      previewJson = '';
      onpreview(null);
      await onchanged();
    } catch (error) {
      actionError = tr('無法安裝「{0}」：{1}', [name, getErrorText(error)]);
      dispatch({ type: 'fail', name, error: getErrorText(error) });
    }
  }

  async function remove(name: string): Promise<void> {
    actionError = null;
    try {
      await removeMilkdropPreset(name);
      await onchanged();
    } catch (error) {
      actionError = tr('無法移除「{0}」：{1}', [name, getErrorText(error)]);
    }
  }

  function sizeText(bytes: number): string {
    return tr('{0} KB', [Math.max(1, Math.round(bytes / 1024))]);
  }

  onDestroy(() => onpreview(null));
</script>

{#snippet nameCopy(name: string)}
  {@const parsed = parseMilkdropName(name)}
  <div class="configured-source-copy is-fluid">
    {#if $textOverflowStore === 'marquee'}
      <strong class="loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{parsed.title}</span></span></strong>
    {:else}
      <strong><MiddleEllipsis text={parsed.title} mode={$textOverflowStore === 'middle' ? 'middle' : 'end'} contentSized={true} /></strong>
    {/if}
    {#if parsed.author}
      {#if $textOverflowStore === 'marquee'}
        <small class="configured-source-location loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">{parsed.author}</span></span></small>
      {:else}
        <small class="configured-source-location"><MiddleEllipsis text={parsed.author} mode={$textOverflowStore === 'middle' ? 'middle' : 'end'} contentSized={true} /></small>
      {/if}
    {/if}
  </div>
{/snippet}

<div class="settings-tabs content-tabs" role="tablist" aria-label={tr("預設庫")}>
  <button class="soft-button settings-tab" type="button" role="tab" aria-selected={tab === 'installed'} onclick={() => chooseTab('installed')}>{tr("已安裝")}</button>
  <button class="soft-button settings-tab" type="button" role="tab" aria-selected={tab === 'online'} onclick={() => chooseTab('online')}>{tr("線上瀏覽")}</button>
</div>

<div class="configured-sources" aria-live="polite">
  {#if tab === 'installed'}
    <div class="configured-sources-heading">
      <div class="configured-sources-title"><strong>{tr("已安裝")}</strong><span>{installed.length}</span></div>
    </div>
    {#if installed.length === 0}
      <p class="source-muted-note">{tr("尚未安裝預設。到「線上瀏覽」預覽喜歡的預設，再按「安裝」；沒有安裝預設時，特效不會顯示。")}</p>
    {:else}
      {#each installed as row (row.name)}
        {@const inUse = milkdropInstalledRowInUse({ name: row.name, presetMode, fixedPreset, current })}
        <div class="configured-source">
          {@render nameCopy(row.name)}
          <div class="configured-source-actions">
            <span>{sizeText(row.sizeBytes)}</span>
            <button class="soft-button" type="button" aria-pressed={inUse} class:is-active={inUse} onclick={() => onpickfixed(row.name)}>{inUse ? tr("使用中") : tr("使用")}</button>
            <button class="soft-button" type="button" onclick={() => void remove(row.name)}>{tr("移除")}</button>
          </div>
        </div>
      {/each}
    {/if}
  {:else}
    <div class="configured-sources-heading">
      <div class="configured-sources-title"><strong>{tr("線上瀏覽")}</strong><span>{online.length}</span></div>
      <button class="soft-button" type="button" disabled={onlineState === 'loading'} onclick={() => void loadOnline()}>{tr("重新整理")}</button>
    </div>
    <input
      class="text-field"
      type="search"
      value={query}
      placeholder={tr("搜尋作者或名稱")}
      aria-label={tr("搜尋作者或名稱")}
      oninput={(event) => { query = event.currentTarget.value; }}
    />
    {#if onlineState === 'loading'}
      <p class="source-muted-note">{tr("正在讀取線上預設清單…")}</p>
    {:else if onlineState === 'error'}
      <p class="source-error-message" role="alert">{tr("無法取得線上預設清單：{0}", [onlineError ?? ''])}</p>
    {:else if filtered.length === 0}
      <p class="source-muted-note">{online.length === 0 ? tr("線上清單是空的。") : tr("沒有符合的預設。")}</p>
    {:else}
      <div class="milkdrop-list-box">
      <PagedVirtualList
        totalCount={filtered.length}
        revision={listRevision}
        generation={0}
        scrollResetKey={query}
        {itemAt}
        getKey={(row: OnlineRow) => row.name}
        rowHeight={MILKDROP_ROW_PX}
        headerHeight={0}
        fillAvailable
        listId="milkdrop-online-presets"
        ariaLabel={tr("線上瀏覽")}
        columnCount={2}
        gridTemplate="minmax(0,1fr) auto"
        rowClassName="track-row virtual-track-row"
        listName="milkdrop-online"
        onRange={() => {}}
        onPlay={() => {}}
        rowActivates={false}
      >
        {#snippet row({ item })}
          {#if item}
            {@const state = milkdropRowState(item.name, installedNames, previewState)}
            <div role="gridcell">{@render nameCopy(item.name)}</div>
            <div class="configured-source-actions" role="gridcell">
              {#if state === 'installed'}
                <span>{tr("已安裝")}</span>
              {:else if state === 'loading'}
                <span>{tr("下載中…")}</span>
              {:else if state === 'previewing' || state === 'installing'}
                <span>{tr("預覽中")}</span>
                <button class="soft-button" type="button" disabled={state === 'installing'} onclick={() => void installPreviewed(item.name)}>{state === 'installing' ? tr("安裝中…") : tr("安裝")}</button>
                <button class="soft-button" type="button" disabled={state === 'installing'} onclick={stopPreview}>{tr("停止預覽")}</button>
              {:else}
                <button class="soft-button" type="button" onclick={() => startPreview(item.name)}>{tr("預覽")}</button>
              {/if}
            </div>
          {/if}
        {/snippet}
      </PagedVirtualList>
      </div>
    {/if}
    <p class="source-muted-note">{tr("預覽會顯示在播放頁的背景；按「安裝」後才會保存，安裝後可離線使用。")}</p>
  {/if}
  {#if actionError}<p class="source-error-message" role="alert">{actionError}</p>{/if}
</div>
<p class="source-muted-note">{tr("預設由 MilkDrop 社群作者創作，從 jberg/butterchurn-presets 線上取得；作者若要求移除請聯絡我們。")}</p>
