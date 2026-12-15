<script lang="ts">
  import { sourceColumnWidthPx } from './source-column-width.js';
  import { audioFormatColumnWidthPx } from './audio-format-column-width.js';
  import { numericColumnWidths } from './numeric-column-widths.js';
  import { tr } from './i18n.js';
  import { isGroupedSortField } from './grouped-sorts.js';
  import { getErrorText, invokeCommand, type LibraryListSort, type PlaybackQueuePage, type PlaybackQueuePageItem, type TrackColumnWidths, type TrackListColumnPreference } from './ipc';
  import { formatDuration } from './format';
  import { formatListOrder } from './list-order.js';
  import {
    DEFAULT_TRACK_COLUMN_PREFERENCES,
    DEFAULT_TRACK_ROW_HEIGHT_PX,
    DEFAULT_TRACK_COLUMN_WIDTHS,
    TRACK_COLUMN_DEFINITIONS,
    formatTrackColumnValue,
    isHiResTrack,
    normalizeTrackColumnPreferences,
    normalizeTrackColumnWidths,
    normalizeLibrarySort,
    trackListColumnCount,
    trackListGridTemplate,
    trackListMinWidthPx,
    visibleTrackColumns,
  } from './track-columns.js';
  import { withLivePlayedMs } from './live-play-count.js';
  import { cacheQuickIndex, getCachedQuickIndex } from './quick-index.js';
  import { PagedListController, TRACK_PAGE_SIZE } from './track-list-data.js';
  import {
    adaptPlaybackQueuePage,
    isCurrentPlaybackQueueEntry,
    playbackQueueCurrentEntryPosition,
  } from './playback-queue-data.js';
  import PagedVirtualList from './PagedVirtualList.svelte';
  import type { VirtualListRow } from './PagedVirtualList.svelte';
  import TrackColumnCells from './TrackColumnCells.svelte';

  interface Props {
    resetKey: number;
    cursorChangeKey: number;
    columns?: TrackListColumnPreference[];
    columnWidths?: TrackColumnWidths;
    rowHeightPx?: number;
    groupingEnabled?: boolean;
    onColumnResize?: (columnId: TrackListColumnPreference['id'], widthPx: number) => void;
    sort?: LibraryListSort | null;
    hideSortDirection?: boolean;
    onSort?: (columnId: TrackListColumnPreference['id']) => void;
    fetchPage?: (request: { offset: number; limit: number }) => Promise<PlaybackQueuePage>;
    reorderPage?: (from: number, to: number) => Promise<void>;
    livePlayCount?: { trackId: string; playedMs: number }[];
    onPlay?: (entry: PlaybackQueuePageItem) => void;
    onTotalCount?: (count: number | null) => void;
    /** Every page the list fetches reports its order generation; the owner decides whether the cached pages are stale. */
    onOrderGeneration?: (generation: number | undefined) => void;
  }

  let {
    resetKey,
    cursorChangeKey,
    columns = DEFAULT_TRACK_COLUMN_PREFERENCES,
    columnWidths = DEFAULT_TRACK_COLUMN_WIDTHS,
    rowHeightPx = DEFAULT_TRACK_ROW_HEIGHT_PX,
    groupingEnabled = true,
    onColumnResize,
    sort = null,
    hideSortDirection = false,
    onSort,
    fetchPage,
    reorderPage,
    livePlayCount = [],
    onPlay = () => {},
    onTotalCount,
    onOrderGeneration,
  }: Props = $props();

  let normalizedColumns = $derived(normalizeTrackColumnPreferences(columns));
  let normalizedWidths = $derived(normalizeTrackColumnWidths(columnWidths));
  let visibleColumns = $derived(visibleTrackColumns(normalizedColumns).map(({ id }) =>
    TRACK_COLUMN_DEFINITIONS.find((definition) => definition.id === id)!,
  ));
  let listGridTemplate = $derived(trackListGridTemplate(normalizedColumns, normalizedWidths, $sourceColumnWidthPx, $audioFormatColumnWidthPx, $numericColumnWidths));
  let listMinWidth = $derived(trackListMinWidthPx(normalizedColumns, normalizedWidths, $sourceColumnWidthPx, $audioFormatColumnWidthPx, $numericColumnWidths));
  let listColumnCount = $derived(trackListColumnCount(normalizedColumns));
  let normalizedSort = $derived(sort ? normalizeLibrarySort(sort) : null);
  let queueScope = $derived(JSON.stringify({ resetKey, sort: normalizedSort }));
  let currentEntryPosition = $state<number | null>(null);
  let currentTraversalIndex = $state<number | null>(null);
  let cursorError = $state<string | null>(null);
  let locateError = $state<string | null>(null);
  let reorderError = $state<string | null>(null);
  let reordering = $state(false);
  let locating = $state(false);
  let cursorProbeGeneration = 0;
  let seenCursorChangeKey: number | undefined;
  let scrollToIndexRequest = $state<{ index: number; token: number } | null>(null);
  let scrollRequestToken = 0;

  type ListSnapshot = ReturnType<PagedListController<PlaybackQueuePageItem, string>['snapshot']>;
  let queueSnapshot = $state<ListSnapshot>({
    scope: null,
    totalCount: null,
    cachedPageCount: 0,
    cachedItemCount: 0,
    pendingPageCount: 0,
    refreshing: false,
    errors: [],
    generation: 0,
    revision: 0,
  });
  let quickIndex = $state<{ labels: string[]; groups: { label: string; beforeIndex: number }[] } | null>(null);
  let quickIndexReady = $state(false);
  let quickIndexGeneration = 0;

  const queue = new PagedListController<PlaybackQueuePageItem, string>(
    async ({ scope, offset, limit }) => {
      const requestCursorGeneration = cursorProbeGeneration;
      const page = await requestPage({ offset, limit });
      // A page of another order than the cached ones is never mixed in: the owner resets the list (new scope).
      if (scope === queueScope) onOrderGeneration?.(page.orderGeneration);
      updateCurrentEntry(page, scope, requestCursorGeneration);
      return adaptPlaybackQueuePage(page, { offset, limit });
    },
    { listName: tr('播放佇列'), onChange: () => { queueSnapshot = queue.snapshot(); } },
  );
  let snapshot = $derived(queueSnapshot);

  $effect(() => {
    onTotalCount?.(snapshot.totalCount);
  });

  $effect(() => {
    const currentResetKey = queueScope;
    cursorProbeGeneration += 1;
    currentEntryPosition = null;
    currentTraversalIndex = null;
    cursorError = null;
    queue.reset(currentResetKey, currentResetKey);
  });

  $effect(() => {
    const count = snapshot.totalCount;
    const currentSort = normalizedSort;
    const enabled = groupingEnabled && currentSort !== null && isGroupedSortField(currentSort.field);
    const generation = ++quickIndexGeneration;
    quickIndex = null;
    quickIndexReady = !enabled || count === 0;
    if (!enabled || count === null || count <= 0 || !currentSort) return;
    const cacheKey = JSON.stringify({ queueScope, sort: currentSort, count });
    const cached = getCachedQuickIndex(cacheKey);
    if (cached) {
      quickIndex = cached;
      quickIndexReady = true;
      return;
    }
    quickIndexReady = false;
    const isCurrent = () => generation === quickIndexGeneration;
    void invokeCommand('playback_get_queue_quick_index_groupings', {
      field: currentSort.field as 'title' | 'artist' | 'album',
    }).then((response) => ({ labels: response.labels, groups: response.groups })).then((result) => {
      if (isCurrent() && result) {
        cacheQuickIndex(cacheKey, result);
        quickIndex = result;
      }
      if (isCurrent()) quickIndexReady = true;
    }).catch((reason: unknown) => {
      if (isCurrent()) {
        console.error(tr('無法建立播放佇列首字索引'), reason);
        quickIndexReady = true;
      }
    });
  });

  $effect(() => {
    const currentCursorChangeKey = cursorChangeKey;
    if (seenCursorChangeKey === undefined) {
      seenCursorChangeKey = currentCursorChangeKey;
      return;
    }
    if (currentCursorChangeKey === seenCursorChangeKey) return;
    seenCursorChangeKey = currentCursorChangeKey;
    void refreshCurrentEntry();
  });

  async function requestPage(request: { offset: number; limit: number }): Promise<PlaybackQueuePage> {
    return fetchPage
      ? fetchPage(request)
      : invokeCommand('playback_get_queue_page', request);
  }

  function updateCurrentEntry(page: PlaybackQueuePage, requestedScope: string, requestedCursorGeneration: number): void {
    if (requestedScope !== queueScope || requestedCursorGeneration !== cursorProbeGeneration) return;
    currentEntryPosition = playbackQueueCurrentEntryPosition(page);
    const cursor = page.cursor;
    currentTraversalIndex = cursor === null || cursor === undefined
      ? null
      : Number.isSafeInteger(cursor) && cursor >= 0
        ? cursor
        : null;
  }

  async function refreshCurrentEntry(): Promise<PlaybackQueuePage | null> {
    const requestedScope = queueScope;
    const requestedCursorGeneration = ++cursorProbeGeneration;
    cursorError = null;
    try {
      const page = await requestPage({ offset: 0, limit: 1 });
      if (requestedScope === queueScope) onOrderGeneration?.(page.orderGeneration);
      updateCurrentEntry(page, requestedScope, requestedCursorGeneration);
      return page;
    } catch (error) {
      if (requestedScope === queueScope && requestedCursorGeneration === cursorProbeGeneration) {
        cursorError = getErrorText(error);
      }
      return null;
    }
  }

  function itemAt(index: number): PlaybackQueuePageItem | null {
    return queue.itemAt(index);
  }

  function handleRange(range: { start: number; end: number }): void {
    void queue.ensureRange(range.start, range.end);
  }

  function retryFirstError(): void {
    const error = snapshot.errors[0];
    if (error) void queue.retry(error.offset);
  }

  function isCurrent(item: PlaybackQueuePageItem): boolean {
    return isCurrentPlaybackQueueEntry(item, currentEntryPosition);
  }

  function displayValue(id: (typeof TRACK_COLUMN_DEFINITIONS)[number]['id'], item: PlaybackQueuePageItem): string {
    if (!item.track) return id === 'title' ? tr('曲目資訊暫不可用') : '—';
    return formatTrackColumnValue(id, withLivePlayedMs(item.track, livePlayCount), formatDuration);
  }

  async function handleReorder(from: number, to: number): Promise<void> {
    if (reordering || from === to) return;
    reordering = true;
    reorderError = null;
    try {
      if (reorderPage) {
        await reorderPage(from, to);
      } else {
        await invokeCommand('playback_reorder_queue', { from, to });
      }
      cursorProbeGeneration += 1;
      currentEntryPosition = null;
      currentTraversalIndex = null;
      queue.refresh();
    } catch (error) {
      reorderError = getErrorText(error);
    } finally {
      reordering = false;
    }
  }

  /** Scrolls to the playing entry; the page does this every time it opens (there is no locate button). */
  async function locateCurrentTrack(): Promise<void> {
    if (locating || snapshot.totalCount === 0) return;
    locating = true;
    locateError = null;
    try {
      let index = currentTraversalIndex;
      if (index === null) {
        const page = await refreshCurrentEntry();
        index = page && page.cursor !== null && Number.isSafeInteger(page.cursor) && page.cursor >= 0
          ? page.cursor
          : null;
      }
      // Nothing is playing: the list stays where it opened.
      if (index === null) return;
      const start = Math.max(0, index - Math.floor(TRACK_PAGE_SIZE / 2));
      await queue.ensureRange(start, start + TRACK_PAGE_SIZE);
      scrollRequestToken += 1;
      scrollToIndexRequest = { index, token: scrollRequestToken };
    } catch (error) {
      locateError = getErrorText(error);
    } finally {
      locating = false;
    }
  }

  // Every time the queue page opens (this component mounts per open), go to the playing entry once the count is known.
  let openedLocateDone = false;
  $effect(() => {
    const count = snapshot.totalCount;
    if (openedLocateDone || count === null) return;
    openedLocateDone = true;
    if (count > 0) void locateCurrentTrack();
  });
</script>

<div class="track-list-shell queue-list-shell">
{#if snapshot.errors.length > 0}
  <div class="track-list-error" role="alert">
    <span>{getErrorText(snapshot.errors[0]?.message)}</span>
    <button type="button" class="text-button" onclick={retryFirstError}>{tr("重試載入")}</button>
  </div>
{/if}
{#if cursorError}
  <div class="queue-cursor-error" role="status">{tr("佇列位置更新失敗：")}{cursorError}</div>
{/if}
{#if reorderError}
  <div class="queue-cursor-error" role="alert">{tr("調整順序失敗：")}{reorderError}</div>
{/if}
{#if locateError}
  <div class="queue-cursor-error" role="status">{locateError}</div>
{/if}

{#if snapshot.totalCount === 0}
  <div class="empty-panel queue-empty" role="status">
    <h3>{tr("播放佇列是空的")}</h3>
    <p>{tr("從曲庫或播放清單開始播放歌曲後，佇列會顯示在這裡。")}</p>
  </div>
{:else}
  <PagedVirtualList
    totalCount={snapshot.totalCount}
    pending={snapshot.pendingPageCount > 0 || reordering || locating}
    revision={snapshot.revision}
    generation={snapshot.generation}
    scrollResetKey={queueScope}
    groupRows={groupingEnabled ? quickIndex?.groups : []}
    groupingReady={!groupingEnabled || quickIndexReady}
    quickIndexLabels={groupingEnabled ? quickIndex?.labels : []}
    {itemAt}
    getKey={(entry) => entry.entryPosition}
    isSelected={(entry) => isCurrent(entry)}
    rowHeight={rowHeightPx}
    compactRowHeight={rowHeightPx}
    shortDesktopRowHeight={rowHeightPx}
    headerHeight={37}
    compactHeaderHeight={37}
    fillAvailable={true}
    listId="playback-queue"
    ariaLabel={tr("目前播放佇列；長按拖曳可調整順序，使用方向鍵瀏覽，按 Enter 播放目前項目")}
    columnCount={listColumnCount}
    gridTemplate={listGridTemplate}
    minContentWidth={listMinWidth}
    className="track-list-viewport playback-queue-viewport"
    rowClassName="track-row virtual-track-row configurable-track-grid playback-queue-row"
    listName={tr("播放佇列")}
    longPressReorder={true}
    {scrollToIndexRequest}
    onRange={handleRange}
    onPlay={(entry) => {
      if (entry) onPlay(entry);
    }}
    onReorder={handleReorder}
  >
    {#snippet header()}
      <div class="track-table-head track-list-header configurable-track-grid" role="row" aria-rowindex="1">
        <TrackColumnCells
          variant="header"
          columns={visibleColumns}
          sortable={true}
          sort={normalizedSort}
          hideSortDirection={hideSortDirection}
          onSort={(columnId) => onSort?.(columnId as TrackListColumnPreference['id'])}
          resizable={true}
          onResize={(columnId, widthPx) => onColumnResize?.(columnId as TrackListColumnPreference['id'], widthPx)}
        />
      </div>
    {/snippet}
    {#snippet row(row: VirtualListRow<PlaybackQueuePageItem>)}
      {#if row.item}
        <TrackColumnCells
          variant="item"
          columns={visibleColumns}
          indexLabel={formatListOrder(row.item.traversalPosition)}
          cells={visibleColumns.map((column) => ({
            id: column.id,
            text: displayValue(column.id, row.item!),
            title: column.id === 'title' && row.item?.track === null ? tr('曲目目前無法取得中繼資料') : undefined,
            hiRes: column.id === 'audioFormat' ? isHiResTrack(row.item?.track) : false,
          }))}
        />
      {:else}
        <TrackColumnCells variant="placeholder" columns={visibleColumns} />
      {/if}
    {/snippet}
  </PagedVirtualList>
{/if}
</div>

<style>
  .track-list-shell {
    display: flex;
    min-width: 0;
    min-height: 0;
    flex: 1 1 auto;
    flex-direction: column;
  }

  .queue-list-shell {
    position: relative;
  }

  .queue-empty {
    margin: 12px 0;
  }

  .queue-cursor-error {
    margin: 0 0 var(--space-8);
    color: var(--text-soft);
    font-size: var(--font-caption);
  }
</style>
