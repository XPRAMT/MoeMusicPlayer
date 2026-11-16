<script lang="ts">
  import { tr } from './i18n.js';
  import { displayUnknown } from './unknown-label.js';
  import { onDestroy, tick, untrack } from 'svelte';
  import { getAlbumIndexScrollTop, setAlbumIndexScrollTop } from './album-index-scroll.js';
  import { getErrorText, invokeCommand } from './ipc';
  import type { AlbumIndexEntry, AlbumIndexSort, AlbumIndexSortField } from './ipc';
  import TrackColumnCells from './TrackColumnCells.svelte';
  import AlbumCard from './AlbumCard.svelte';
  import { albumCardArtworkMemoryKey, getAlbumArtworkSelectionRevision } from './album-artwork.js';
  import { createAlbumCoverPrefetcher } from './album-card-cover';
  import { getAlbumPrefetchIndices } from './album-cover-prefetch.js';
  import { PagedListController } from './track-list-data.js';
  import { buildAlbumIndexRenderRows, buildAlbumIndexRows, DEFAULT_ALBUM_CARD_MAX_WIDTH_PX, findVisibleAlbumIndexRows, getAlbumCardGrid, getAlbumCardTextHeight, shouldGroupAlbumIndex } from './album-index-layout.js';
  import { readSpaceTokenPx } from './space-tokens.js';
  import { getQuickIndexAvailableWidth, getQuickIndexCellSizePx, getQuickIndexColumnCount, getQuickIndexDisplayLabel } from './quick-index.js';
  import { topLayerPopover } from './top-layer-popover.js';

  type AlbumIndexSortDirection = 'asc' | 'desc';

  interface Props {
    refreshKey: number;
    /** Keys the album card cover memory cache (defaults to refreshKey). A song details save refreshes the list but
     * keeps this, so only the edited album's covers are looked up again. */
    artworkKey?: number;
    active: boolean;
    rowHeightPx?: number;
    albumCardMaxWidthPx?: number;
    groupingEnabled?: boolean;
    onCountChange: (count: number | null) => void;
    onSelect: (album: AlbumIndexEntry, coverSources: string[]) => void;
  }
  let { refreshKey, artworkKey, active, rowHeightPx = 50, albumCardMaxWidthPx = DEFAULT_ALBUM_CARD_MAX_WIDTH_PX, groupingEnabled = true, onCountChange, onSelect }: Props = $props();
  let sortField = $state<AlbumIndexSortField>('title');
  let sortDirection = $state<AlbumIndexSortDirection>('asc');
  let loading = $state(false);
  let error = $state<string | null>(null);
  let viewport = $state<HTMLElement | undefined>(undefined);
  let viewportWidth = $state(0);
  let viewportHeight = $state(0);
  let devicePixelRatio = $state(1);
  let scrollTop = $state(0);
  let scrollPositionRestored = $state(false);
  let restoreFrame: number | null = null;
  let requestRevision = 0;
  let seenRefreshKey: number | null = null;
  let initialized = false;
  let sortLoaded = false;
  let quickIndexTotal = $state(0);
  let quickIndex = $state<{ labels: string[]; groups: { label: string; beforeIndex: number }[]; totalCount: number } | null>(null);
  let quickIndexOpen = $state(false);
  let quickIndexDialog: HTMLDivElement | undefined = $state();
  let quickIndexCenterX = $state(0);
  let quickIndexCenterY = $state(0);
  let quickIndexMaxWidth = $state(0);
  let quickIndexMaxHeight = $state(0);
  let quickIndexCellSizePx = $state(32);
  let quickIndexTrigger: HTMLButtonElement | null = null;
  let seenGroupingEnabled: boolean | null = null;
  type ListSnapshot = ReturnType<PagedListController<AlbumIndexEntry, string>['snapshot']>;
  let pageSnapshot = $state<ListSnapshot>({
    scope: null, totalCount: null, cachedPageCount: 0, cachedItemCount: 0,
    pendingPageCount: 0, refreshing: false, errors: [], generation: 0, revision: 0,
  });
  const listData = new PagedListController<AlbumIndexEntry, string>(
    async ({ scope, offset, limit }) => invokeCommand('library_get_album_index_snapshot_page', {
      snapshotId: String(scope ?? ''), offset, limit,
    }),
    { listName: tr('專輯'), onChange: () => { pageSnapshot = listData.snapshot(); } },
  );
  // One spacing for the grid padding, the gap between cards and the gap between rows: `--album-grid-spacing` (app.css:
  // 16px wide layout, 8px once the navigation bar is hidden). Read in measure() so the virtual row height follows it.
  const rootToken = (name: string): number => Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name));
  let gap = $state(Math.max(0, rootToken('--album-grid-spacing') || 0));
  /** The card's two text lines plus the cover-to-title and title-to-info gaps, from the CSS tokens (`--font-*`, `--album-card-line-height`, `--album-card-title-gap`, `--album-card-info-gap`). */
  function readCardTextHeight(): number {
    return getAlbumCardTextHeight(rootToken('--font-body'), rootToken('--font-caption'), rootToken('--album-card-line-height'), rootToken('--album-card-title-gap'), rootToken('--album-card-info-gap'));
  }
  let cardTextHeight = $state(readCardTextHeight());
  // The spacing between rows is measured from the edge of the card's text box (its last line box), so it is the grid spacing itself.
  const verticalGap = $derived(gap);
  const groupHeadingHeight = $derived(Math.max(30, rowHeightPx * 0.7));
  const overscanRows = 2;
  const albumColumns = [
    { id: 'title', label: tr('專輯') },
    { id: 'trackCount', label: tr('歌曲數量') },
    { id: 'played', label: tr('累積播放') },
    { id: 'duration', label: tr('播放時長') },
  ];

  const cardGrid = $derived(getAlbumCardGrid(viewportWidth, albumCardMaxWidthPx, gap));
  const columns = $derived(cardGrid.columns);
  const cardWidth = $derived(cardGrid.cardWidth);
  const cardHeight = $derived(cardWidth + cardTextHeight);
  const rowHeight = $derived(cardHeight + verticalGap);
  const totalCount = $derived(pageSnapshot.totalCount ?? quickIndexTotal);
  const shouldGroup = $derived(shouldGroupAlbumIndex({ sortField, groupingEnabled }));
  const groups = $derived(shouldGroup ? quickIndex?.groups ?? [] : []);
  const rowLayout = $derived(buildAlbumIndexRows({
    totalCount,
    columns,
    cardRowHeight: rowHeight,
    groupHeadingHeight,
    groupCardGap: verticalGap,
    groups,
  }));
  const visibleRows = $derived.by(() => {
    // Album entries live in a non-reactive paged controller. Rebuild the
    // virtual row collection whenever a page is committed so itemAt() is
    // evaluated again even when sorting leaves the grid geometry unchanged.
    pageSnapshot.revision;
    return findVisibleAlbumIndexRows(
      rowLayout.rows,
      scrollTop,
      viewportHeight,
      rowHeight * overscanRows,
    );
  });
  const visibleRenderRows = $derived.by(() => {
    const revision = pageSnapshot.revision;
    return buildAlbumIndexRenderRows(
      visibleRows,
      (index) => listData.itemAt(index),
      revision,
      refreshKey,
    );
  });
  const visibleDataRange = $derived.by(() => {
    pageSnapshot.revision;
    const cardRows = visibleRows.filter((row) => row.kind === 'cards');
    if (cardRows.length === 0) return null;
    return {
      start: Math.min(...cardRows.map((row) => row.start)),
      end: Math.max(...cardRows.map((row) => row.end)),
    };
  });
  // Cards actually in the viewport (no overscan): their start/end (primitives, so the effect below only reruns when they move)
  // define "one page" of cards for the cover prefetch.
  const viewCardRange = $derived.by(() => {
    const cardRows = findVisibleAlbumIndexRows(rowLayout.rows, scrollTop, viewportHeight, 0).filter((row) => row.kind === 'cards');
    if (cardRows.length === 0) return { start: -1, end: -1 };
    return { start: cardRows[0].start, end: cardRows[cardRows.length - 1].end };
  });
  const viewCardStart = $derived(viewCardRange.start);
  const viewCardEnd = $derived(viewCardRange.end);
  const coverPrefetcher = createAlbumCoverPrefetcher();
  let prefetchLastStart = -1;
  let prefetchDirection = 1;
  const availableQuickIndexLabels = $derived(new Set(groups.map(({ label }) => label)));

  async function load(): Promise<void> {
    const revision = ++requestRevision;
    loading = true;
    error = null;
    onCountChange(null);
    try {
      if (!sortLoaded) {
        try {
          const saved: AlbumIndexSort = await invokeCommand('settings_get_album_index_sort', {});
          if (revision !== requestRevision) return;
          sortField = saved.field;
          sortDirection = saved.direction;
        } catch (reason) {
          console.warn(tr('無法讀取專輯列表排序設定，使用預設排序'), reason);
        }
        sortLoaded = true;
      }
      if (revision !== requestRevision) return;
      await loadSnapshot(revision);
      if (viewport) scrollTop = viewport.scrollTop;
    } catch (reason) {
      if (revision === requestRevision) {
        error = getErrorText(reason);
        onCountChange(null);
      }
    } finally {
      if (revision === requestRevision) loading = false;
    }
  }

  async function loadSnapshot(revision = ++requestRevision): Promise<void> {
    if (revision !== requestRevision) return;
    loading = true;
    error = null;
    try {
      const info = await invokeCommand('library_create_album_index_snapshot', {
        sortField,
        direction: sortDirection,
        groupingEnabled: shouldGroupAlbumIndex({ sortField, groupingEnabled }),
      });
      if (revision !== requestRevision) return;
      quickIndexTotal = info.quickIndex.totalCount;
      quickIndex = {
        labels: info.quickIndex.labels,
        groups: info.quickIndex.groups,
        totalCount: info.quickIndex.totalCount,
      };
      listData.reset(info.snapshotId, info.snapshotId);
      pageSnapshot = listData.snapshot();
      onCountChange(info.quickIndex.totalCount);
    } catch (reason) {
      if (revision === requestRevision) {
        error = getErrorText(reason);
        onCountChange(null);
      }
    } finally {
      if (revision === requestRevision) loading = false;
    }
  }

  function changeSort(field: AlbumIndexSortField): void {
    if (field === sortField) {
      sortDirection = sortDirection === 'asc' ? 'desc' : 'asc';
    } else {
      sortField = field;
      sortDirection = field === 'title' ? 'asc' : 'desc';
    }
    const preference: AlbumIndexSort = { field, direction: sortDirection };
    void invokeCommand('settings_set_album_index_sort', { preference }).catch((reason) => {
      console.warn(tr('無法保存專輯列表排序設定'), reason);
    });
    if (viewport) {
      viewport.scrollTop = 0;
      scrollTop = 0;
      setAlbumIndexScrollTop(0);
    }
    void loadSnapshot();
  }

  function retryPage(offset: number): void {
    void listData.retry(offset);
  }

  $effect(() => {
    const range = visibleDataRange;
    if (pageSnapshot.scope !== null && range && range.end > range.start) {
      void listData.ensureRange(range.start, range.end);
    }
  });

  // Warm the covers of one page before and one page after the visible cards (low priority, after the scroll has been quiet).
  $effect(() => {
    const start = viewCardStart;
    const end = viewCardEnd;
    const revision = pageSnapshot.revision; // a page that arrives later makes more cards known
    const key = artworkKey ?? refreshKey;
    const ready = active && !loading && scrollPositionRestored && pageSnapshot.scope !== null && start >= 0;
    untrack(() => {
      if (!ready) { coverPrefetcher.cancel(); prefetchLastStart = -1; return; }
      if (prefetchLastStart >= 0 && start !== prefetchLastStart) prefetchDirection = start > prefetchLastStart ? 1 : -1;
      prefetchLastStart = start;
      void revision;
      const items = [];
      for (const index of getAlbumPrefetchIndices({ start, end, total: totalCount, direction: prefetchDirection })) {
        const album = listData.itemAt(index);
        if (album) items.push({ album, memoryKey: albumCardArtworkMemoryKey(key, album.key, getAlbumArtworkSelectionRevision(album.key)) });
      }
      coverPrefetcher.schedule(items);
    });
  });

  function openQuickIndex(event: MouseEvent): void {
    if (!viewport || groups.length === 0) return;
    const rect = viewport.getBoundingClientRect();
    quickIndexCenterX = rect.left + rect.width / 2;
    quickIndexCenterY = rect.top + rect.height / 2;
    quickIndexMaxWidth = getQuickIndexAvailableWidth(rect.width, window.innerWidth);
    quickIndexCellSizePx = getQuickIndexCellSizePx(Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--font-title')));
    quickIndexMaxHeight = Math.max(0, rect.height - 24);
    quickIndexTrigger = event.currentTarget as HTMLButtonElement;
    quickIndexOpen = true;
  }

  function chooseQuickIndexLabel(label: string): void {
    quickIndexOpen = false;
    const group = groups.find((candidate) => candidate.label === label);
    const groupRow = group && rowLayout.rows.find((row) => row.kind === 'group' && row.label === group.label);
    if (groupRow && viewport) {
      viewport.scrollTop = groupRow.top;
      scrollTop = groupRow.top;
      setAlbumIndexScrollTop(groupRow.top);
      viewport.focus();
    }
  }

  function closeQuickIndex(restoreFocus = true): void {
    quickIndexOpen = false;
    if (restoreFocus) queueMicrotask(() => quickIndexTrigger?.focus());
  }

  function handleQuickIndexDialogKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      closeQuickIndex();
      return;
    }
    if (event.key !== 'Tab' || !quickIndexDialog) return;
    const focusable = [...quickIndexDialog.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  /** Runs once the popover is shown in the top layer (a hidden [popover] cannot take focus). */
  function focusFirstQuickIndexLabel(layer: HTMLElement): void {
    layer.querySelector<HTMLButtonElement>('.album-quick-index-label:not(:disabled)')?.focus({ preventScroll: true });
  }

  function measure(): void {
    if (!viewport) return;
    devicePixelRatio = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
    const rootStyle = getComputedStyle(document.documentElement);
    cardTextHeight = readCardTextHeight();
    const style = getComputedStyle(viewport);
    const spacing = Number.parseFloat(style.getPropertyValue('--album-grid-spacing'));
    if (Number.isFinite(spacing) && spacing >= 0) gap = spacing;
    viewportWidth = Math.max(0, viewport.clientWidth - Number.parseFloat(style.paddingLeft) - Number.parseFloat(style.paddingRight));
    viewportHeight = Math.max(0, viewport.clientHeight - Number.parseFloat(style.paddingTop) - Number.parseFloat(style.paddingBottom));
    scrollTop = viewport.scrollTop;
  }

  function handleScroll(): void {
    measure();
    if (scrollPositionRestored && viewport) setAlbumIndexScrollTop(viewport.scrollTop);
  }

  $effect(() => {
    const element = viewport;
    if (!element) return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer?.disconnect();
  });
  $effect(() => {
    const current = refreshKey;
    if (!initialized) {
      seenRefreshKey = current;
      initialized = true;
      void load();
      return;
    }
    if (current === seenRefreshKey) return;
    seenRefreshKey = current;
    void load();
  });
  $effect(() => {
    const current = groupingEnabled;
    if (!initialized) return;
    if (seenGroupingEnabled === null) {
      seenGroupingEnabled = current;
      return;
    }
    if (current === seenGroupingEnabled) return;
    seenGroupingEnabled = current;
    if (shouldGroupAlbumIndex({ sortField, groupingEnabled: true })) void loadSnapshot();
  });
  $effect(() => {
    const element = viewport;
    if (!active || loading || !element || viewportWidth <= 0 || scrollPositionRestored) return;
    if (restoreFrame !== null) cancelAnimationFrame(restoreFrame);
    restoreFrame = requestAnimationFrame(() => {
      restoreFrame = null;
      if (!active || !viewport || scrollPositionRestored) return;
      const maxScrollTop = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
      const restored = Math.min(getAlbumIndexScrollTop(), maxScrollTop);
      viewport.scrollTop = restored;
      scrollTop = restored;
      setAlbumIndexScrollTop(restored);
      scrollPositionRestored = true;
    });
    return () => {
      if (restoreFrame !== null) cancelAnimationFrame(restoreFrame);
      restoreFrame = null;
    };
  });
  onDestroy(() => {
    requestRevision += 1;
    coverPrefetcher.cancel();
    if (restoreFrame !== null) cancelAnimationFrame(restoreFrame);
  });
</script>

<div class="album-index-shell" aria-label={tr("專輯卡片清單")}>
  {#if !error}
    <div class="paged-virtual-header album-index-sort-header">
      <div class="paged-virtual-header-shift">
        <div class="track-table-head track-list-header configurable-track-grid album-index-sort-row" role="row" aria-rowindex="1">
          <TrackColumnCells
            variant="header"
            columns={albumColumns}
            includeIndexColumn={false}
            sortable={true}
            sort={{ field: sortField, direction: sortDirection }}
            onSort={(field) => changeSort(field as AlbumIndexSortField)}
          />
        </div>
      </div>
    </div>
  {/if}
  {#if pageSnapshot.errors.length > 0}
    {@const pageError = pageSnapshot.errors[0]}
    <div class="album-index-page-error" role="alert">
      <span>{tr("專輯卡片載入失敗：")}{getErrorText(pageError?.message)}</span>
      {#if pageError}
        <button class="text-button" type="button" onclick={() => retryPage(pageError.offset)}>{tr("重試")}</button>
      {/if}
    </div>
  {/if}
  {#if error}
    <div class="album-index-message" role="alert"><span>{tr("無法載入專輯：")}{error}</span><button class="text-button" type="button" onclick={() => void load()}>{tr("重試")}</button></div>
  {:else if totalCount === 0 && loading}
    <div class="album-index-message" aria-hidden="true"></div>
  {:else if totalCount === 0}
    <div class="album-index-message" role="status">{tr("目前啟用的曲庫沒有專輯資料。")}</div>
  {:else}
    <div class="album-grid-viewport" bind:this={viewport} data-scroll-restored={scrollPositionRestored} onscroll={handleScroll}>
      <div class="album-grid-canvas" style={`height:${rowLayout.totalHeight}px;--album-card-width:${cardWidth}px;--album-card-text-height:${cardTextHeight}px`}>
        {#each visibleRenderRows as row (row.kind === 'group' ? `group:${row.beforeIndex}:${row.label}` : `cards:${row.start}`)}
          {#if row.kind === 'group'}
            <div class="album-index-group-row list-group-row-surface" style={`height:${row.height}px;transform:translateY(${row.top}px)`}>
              <button type="button" class="album-index-group-button" aria-label={tr("開啟「{0}」字首索引", [displayUnknown(row.label)])} onclick={openQuickIndex}>{displayUnknown(row.label)}</button>
            </div>
          {:else}
            <div class="album-index-card-row" style={`height:${row.height}px;transform:translateY(${row.top}px);grid-template-columns:repeat(${columns},minmax(0,1fr));column-gap:${gap}px`}>
              {#each row.items ?? [] as item (item.key)}
                {#if item.album}
                  <AlbumCard album={item.album} {active} refreshKey={artworkKey ?? refreshKey} {sortField} {onSelect} />
                {:else}
                  <div class="album-card-placeholder" aria-hidden="true"></div>
                {/if}
              {/each}
            </div>
          {/if}
        {/each}
      </div>
    </div>
  {/if}
</div>
{#if quickIndexOpen}
  <!-- Top layer (popover), as PagedVirtualList's quick index: viewport coordinates, plain .floating-surface look. -->
  <div class="album-quick-index-layer" popover="manual" use:topLayerPopover={{ onShown: focusFirstQuickIndexLabel }}>
  <button type="button" class="album-quick-index-backdrop" aria-label={tr("關閉首字索引")} onclick={() => closeQuickIndex()}></button>
  <div bind:this={quickIndexDialog} class="album-quick-index-popover floating-surface" style={`left:${quickIndexCenterX}px;top:${quickIndexCenterY}px;--quick-index-columns:${getQuickIndexColumnCount(quickIndex?.labels.length ?? 0, { availableWidthPx: quickIndexMaxWidth, cellSizePx: quickIndexCellSizePx, gapPx: readSpaceTokenPx(4) })};--quick-index-max-width:${quickIndexMaxWidth}px;--quick-index-max-height:${quickIndexMaxHeight}px`} role="dialog" aria-modal="true" aria-label={tr("快速首字查找")} tabindex="-1" onkeydown={handleQuickIndexDialogKeydown}>
    <div class="album-quick-index-label-grid">
      {#each quickIndex?.labels ?? [] as label (label)}
        {@const available = availableQuickIndexLabels.has(label)}
        <button type="button" class="album-quick-index-label" class:wide-label={label === '漢字'} class:unavailable={!available} disabled={!available} onclick={() => chooseQuickIndexLabel(label)}>{getQuickIndexDisplayLabel(label)}</button>
      {/each}
    </div>
  </div>
  </div>
{/if}

<style>
  .album-index-shell { display:flex; min-width:0; min-height:0; flex:1 1 auto; flex-direction:column; }
  .album-index-sort-header { position:relative; flex:0 0 auto; padding:0 var(--album-grid-spacing); }
  .album-index-sort-row { box-sizing:border-box; width:100%; min-width:0; --track-list-min-width:0px; --paged-grid-template:repeat(4,minmax(0,1fr)); }
  /* Center every label, including 專輯 (a non-numeric column that defaulted to left alignment).
     The 1fr | label | 1fr grid keeps the label centered whether or not the sort indicator is shown;
     the indicator sits in the right track. The measured optical offset (header-text-offset.js) on label/indicator is unchanged.
     The right track never shrinks below its content (min-content), so in the narrow layout a long label
     (累積播放) moves left instead of the indicator being clipped by the cell; with room to spare both side
     tracks stay equal and the label stays centered. The grid has no column gap: the indicator's own
     --space-4 left margin is the label-to-indicator spacing, so the empty right track adds no gap. */
  .album-index-sort-row :global(.column-sort-button) { display:grid; grid-template-columns:minmax(0,1fr) auto minmax(min-content,1fr); column-gap:0; justify-content:stretch; text-align:center; }
  .album-index-sort-row :global(.column-sort-button)::before { content:""; }
  .album-index-sort-row :global(.column-sort-label) { grid-column:2; }
  .album-index-sort-row :global(.column-sort-indicator) { grid-column:3; justify-self:start; margin-left:var(--space-4); }
  :global(.album-index-sort-row.track-list-header) { box-sizing:border-box; height:var(--paged-header-height,37px); min-height:var(--paged-header-height,37px); }
  .album-grid-viewport { min-width:0; min-height:0; flex:1 1 auto; overflow:auto; overscroll-behavior:none; padding:var(--album-grid-spacing) var(--album-grid-spacing) 0; scrollbar-color:rgba(var(--text-rgb),0.2) transparent; scrollbar-width:thin; }
  .album-grid-canvas { position:relative; min-width:0; }
  .album-index-group-row, .album-index-card-row { position:absolute; top:0; right:0; left:0; box-sizing:border-box; }
  .album-index-group-row { display:flex; align-items:center; }
  .album-index-group-row.list-group-row-surface { border-bottom:0; }
  .album-index-group-button { display:flex; width:100%; height:100%; min-width:0; align-items:center; justify-content:center; box-sizing:border-box; padding:0; border:0; border-radius:0; color:var(--text); background:transparent; cursor:pointer; font:inherit; }
  .album-index-group-button:focus-visible { outline: var(--focus-ring); outline-offset:-2px; }
  .album-index-card-row { display:grid; align-content:start; }
  .album-card-placeholder { width:var(--album-card-width); aspect-ratio:1; }
  /* The popover element: a transparent layer over the window; resets the UA [popover] box. */
  .album-quick-index-layer { position:fixed; inset:0; width:auto; height:auto; max-width:none; max-height:none; margin:0; padding:0; border:0; overflow:visible; color:inherit; background:transparent; }
  .album-quick-index-backdrop { position:fixed; z-index:220; inset:0; padding:0; border:0; background:transparent; }
  .album-quick-index-popover { position:fixed; z-index:221; display:flex; width:max-content; max-width:min(calc(100vw - 24px),var(--quick-index-max-width)); max-height:var(--quick-index-max-height); flex-direction:column; padding:12px; overflow:auto; box-sizing:border-box; transform:translate(-50%,-50%); }
  .album-quick-index-label-grid { display:grid; grid-template-columns:repeat(var(--quick-index-columns),2em); gap:var(--space-4); font-size:var(--font-title); }
  .album-quick-index-label { display:grid; width:2em; height:2em; box-sizing:border-box; min-height:0; place-items:center; border:1px solid transparent; border-radius:7px; color:var(--text); background:transparent; cursor:pointer; font:inherit; }
  .album-quick-index-label:hover:not(:disabled) { border-color:var(--line); background:rgba(var(--text-rgb),0.09); }
  .album-quick-index-label:focus-visible { outline: var(--focus-ring); outline-offset:0; }
  .album-quick-index-label.unavailable { color:var(--muted); }
  .album-index-message { display:flex; min-height:160px; flex:1; align-items:center; justify-content:center; gap:12px; color:var(--muted); font-size:var(--font-body); }
  .album-index-page-error { display:flex; flex:0 0 auto; align-items:center; justify-content:center; gap:12px; padding:var(--space-8) var(--space-16); color:var(--danger,var(--text)); font-size:var(--font-caption); }
</style>
