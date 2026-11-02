<script lang="ts">
  import { tr } from './i18n.js';
  import { IconPlaylist } from '@tabler/icons-svelte-runes';
  import type { PlaylistSummary } from './ipc';
  import { appTooltip } from './app-tooltip.js';
  import MiddleEllipsis from './MiddleEllipsis.svelte';
  import { displayPlaylistName } from './unknown-label.js';

  interface Props {
    playlists: PlaylistSummary[];
    selectedPlaylistId: string | null;
    active: boolean;
    onOpen: () => void;
    onSelect: (playlistId: string) => void;
  }

  let { playlists, selectedPlaylistId, active, onOpen, onSelect }: Props = $props();
  function choosePlaylist(playlistId: string): void {
    onSelect(playlistId);
  }
</script>

<nav class="playlist-tree" aria-label={tr("播放清單")}>
  <div class="playlist-tree-heading" class:active>
    <button class="playlist-tree-open" class:active type="button" aria-current={active ? 'page' : undefined} onclick={onOpen}>
      <IconPlaylist size={17} stroke={1.7} aria-hidden="true" />
      <span class="playlist-tree-open-label">{tr("播放清單")}</span>
      <span class="playlist-tree-count" aria-label={tr("{0} 份播放清單", [playlists.length])}>{playlists.length.toLocaleString()}</span>
    </button>
  </div>

  <ul id="sidebar-playlist-items" class="playlist-tree-items">
    {#each playlists as playlist (playlist.id)}
      <li>
        <button
          class="playlist-tree-item"
          class:selected={active && selectedPlaylistId === playlist.id}
          type="button"
          aria-current={active && selectedPlaylistId === playlist.id ? 'page' : undefined}
          use:appTooltip={displayPlaylistName(playlist.name)}
          onclick={() => choosePlaylist(playlist.id)}
        >
          <span class="playlist-tree-copy">
            <strong><MiddleEllipsis text={displayPlaylistName(playlist.name)} mode="end" /></strong>
            <small>{playlist.entryCount.toLocaleString()} {tr("個項目")}</small>
          </span>
        </button>
      </li>
    {/each}
  </ul>
</nav>

<style>
  .playlist-tree {
    display: flex;
    width: 100%;
    min-width: 0;
    flex-direction: column;
    gap: var(--sidebar-item-gap);
  }

  .playlist-tree-heading {
    display: grid;
    width: 100%;
    min-height: var(--sidebar-nav-height);
    flex: 0 0 auto;
    grid-template-columns: minmax(0, 1fr);
    align-items: center;
    border-radius: var(--settings-card-radius);
  }
  .playlist-tree-heading.active .playlist-tree-open,
  .playlist-tree-heading.active .playlist-tree-open:hover,
  .playlist-tree-heading.active .playlist-tree-open:focus-visible {
    background: transparent;
  }
  .playlist-tree-open {
    display: flex;
    min-width: 0;
    min-height: var(--sidebar-nav-height);
    align-items: center;
    justify-content: center;
    border: 0;
    border-radius: var(--settings-card-radius);
    color: var(--text);
    background: transparent;
    font: inherit;
    font-size: var(--font-body);
    font-weight: 600;
    cursor: pointer;
  }

  .playlist-tree-open {
    justify-content: flex-start;
    gap: var(--sidebar-nav-gap);
    padding: 0 var(--sidebar-nav-padding-x);
    text-align: left;
  }

  .playlist-tree-open > :global(svg) {
    width: var(--sidebar-nav-icon);
    height: var(--sidebar-nav-icon);
    flex: 0 0 auto;
    color: var(--accent-text);
  }

  .playlist-tree-open-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .playlist-tree-open.active {
    color: var(--accent-text);
  }
  .playlist-tree-open:hover,
  .playlist-tree-open:focus-visible {
    background: rgba(var(--text-rgb), 0.05);
  }
  .playlist-tree-open:focus-visible {
    outline: var(--focus-ring);
    outline-offset: 1px;
  }

  .playlist-tree-count {
    margin-left: auto;
    color: var(--text-soft);
    font-family: inherit;
    font-variant-numeric: tabular-nums;
    font-size: var(--font-body);
    font-weight: 500;
  }

  .playlist-tree-items {
    display: grid;
    min-width: 0;
    gap: var(--sidebar-item-gap);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .playlist-tree-items li {
    min-width: 0;
  }

  .playlist-tree-item {
    display: grid;
    width: 100%;
    min-width: 0;
    min-height: var(--sidebar-nav-height);
    grid-template-columns: minmax(0, 1fr);
    align-items: center;
    /* The text starts where a navigation button's text starts: padding + icon + gap of a nav row. */
    padding: var(--sidebar-item-gap) var(--sidebar-nav-padding-x) var(--sidebar-item-gap) calc(var(--sidebar-nav-padding-x) + var(--sidebar-nav-icon) + var(--sidebar-nav-gap));
    border: 1px solid transparent;
    border-radius: var(--settings-card-radius);
    color: var(--text-soft);
    background: transparent;
    text-align: left;
    cursor: pointer;
    position: relative;
    isolation: isolate;
  }

  .playlist-tree-item:hover,
  .playlist-tree-item:focus-visible,
  .playlist-tree-item.selected {
    color: var(--text);
  }

  .playlist-tree-item::before {
    content: '';
    position: absolute;
    z-index: 0;
    inset: 0;
    border-radius: inherit;
    background: rgb(var(--text-rgb));
    opacity: 0;
    pointer-events: none;
  }

  .playlist-tree-item > * {
    position: relative;
    z-index: 1;
  }

  .playlist-tree-item:hover::before,
  .playlist-tree-item:focus-visible::before {
    opacity: 0.05;
  }

  .playlist-tree-item.selected::before,
  .playlist-tree-item.selected:hover::before,
  .playlist-tree-item.selected:focus-visible::before {
    opacity: 0.1;
  }

  .playlist-tree-copy {
    display: flex;
    min-width: 0;
    flex-direction: column;
    gap: var(--settings-title-gap);
  }

  .playlist-tree-copy strong,
  .playlist-tree-copy small {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .playlist-tree-copy strong {
    color: inherit;
    font-size: var(--font-body);
    font-weight: 600;
  }

  .playlist-tree-copy small {
    color: var(--text-soft);
    font-size: var(--font-caption);
  }
</style>
