<script lang="ts">
  import { tr } from './i18n.js';
  import { onDestroy, tick, untrack } from 'svelte';
  import { emit, listen } from '@tauri-apps/api/event';
  import { IconPlayerPlay } from '@tabler/icons-svelte-runes';
  import { defaultLyricsApi, type LyricsApi } from './lyrics-api';
  import { invokeCommand, seekPlayback } from './ipc';
  import { formatDuration } from './format';
  import { appTooltip } from './app-tooltip.js';
  import {
    accumulateWheelSteps,
    browseButtonIndex,
    browseButtonOpacity,
    browseCueAction,
    browseHoldAfterScroll,
    browseSeekPositionMs,
    centredRowScrollTop,
    clampScrollTop,
    findBrowseCentreRow,
    initialWheelStepState,
    shouldPlayAfterBrowseSeek,
    wheelNotches,
    wheelTargetRow,
  } from './lyrics-browse.js';
  import type {
    LyricLine,
    LyricsCandidate,
    LyricsPreferences,
    LyricsTrackResult,
    PlaybackState,
    TrackLyrics,
  } from './ipc';
  import { createLyricsController } from './lyrics-controller.js';
  import { lyricsProviderLabel } from './lyrics-source-label.js';
  import { lyricsForDisplay } from './lyrics-traditional.js';
  import { anchorAnimation } from './progress-run.js';
  import { KARAOKE_WINDOW_PAD_EM, karaokeEdgePx, karaokeLineAnimation, karaokeRowFrames, karaokeWindowBoxes, karaokeWindowKeyframes, karaokeWordsOf, wordTexts } from './lyrics-word-highlight.js';
  import {
    estimatePlaybackPosition,
    msUntilPlaybackPosition,
    playbackClockRunning,
    playbackClockTimeline,
    type PlaybackClock,
    type PlaybackClockTimeline,
  } from './playback-clock';
  import {
    LYRIC_CUE_LEAD_MS,
    LYRIC_OFFSET_GLIDE_MS,
    cueAnimationMs,
    sweepWordsBeforeNextLine,
    displayCuePositions,
    findDisplayCueIndex,
    nextDisplayCuePosition,
  } from './lyrics-cue-timing';
  import {
    glidePosition,
    planTimedScroll,
    restingGlide,
    retargetGlide,
    snapToDevicePixel,
    timedNavigationKind,
    type ScrollGlide,
  } from './lyrics-scroll-glide';
  import { autoOnlineSearchAllowed, ensureLyricsSearchSettingsLoaded, lyricsSearchState } from './lyrics-search-state.svelte';
  import { frozenRowWidth } from './lyrics-layout-freeze.js';
  import { APP_FONT_STACK_CSS, fontFamilyCss } from './font-picker.js';
  import { isAndroidPlatform } from './platform.js';
  import { effectiveCandidateFilter, filterLyricsCandidates, getCandidatePresentation } from './lyrics-candidate-preview.js';
  import {
    DEFAULT_LYRICS_PREFERENCES,
    getDisplayActiveLyricIndex,
    getLyricLineOpacity,
    lyricsAuxiliaryFontSizePx,
    lyricsAuxiliaryWeight,
    normalizeLyricsPreferences,
  } from './lyrics-preferences.js';
  import {
    buildLyricsLayout,
    buildTimedLyricTimeline,
    computeLyricsInkLineHeight,
    DROP_SHADOW_BLUR_TO_SIGMA,
    LYRIC_GLOW_BLUR_PX,
    LYRIC_SHADOW_BLUR_PX,
    LYRICS_AUXILIARY_LINE_HEIGHT,
    LYRICS_INK_ASCENT_SAMPLE,
    LYRICS_INK_DESCENT_SAMPLE,
    LYRICS_PRIMARY_LINE_HEIGHT,
    findLyricsRowAtOffset,
    timedCueScrollTop,
    findActiveLyricIndex,
    getPlainLyricWindow,
    getTimedLyricWindow,
    sameLyricWindow,
    getLyricsOffset,
    updateLyricsRowHeight,
  } from './lyrics-window.js';
  import {
    LYRICS_TIMING_OFFSET_MAX_SEC,
    LYRICS_TIMING_OFFSET_MIN_SEC,
    LYRICS_TIMING_OFFSET_STEP_SEC,
    clampLyricsTimingOffsetSec,
    formatLyricsTimingOffsetSec,
    loadLyricsTimingOffsetSec,
    LYRICS_TIMING_OFFSET_EVENT,
    lyricsDisplayOffsetMs,
    lyricsShiftShownSec,
    lyricsShiftStoredSec,
    saveLyricsTimingOffsetSec,
  } from './lyrics-timing-offset.js';

  type LyricsViewState = {
    trackId: string | null;
    phase: 'idle' | 'loading' | 'ready' | 'empty' | 'candidates' | 'searching' | 'error';
    lyrics: TrackLyrics | null;
    lyricsRemoved: boolean;
    candidates: LyricsCandidate[];
    error: string | null;
    isSearching: boolean;
    selectingCandidateId: string | null;
    selectionMode: boolean;
    failedStage: 'load' | 'search' | 'selection' | null;
    pickerClosed: boolean;
    manualOpen: boolean;
    hasMore: boolean;
    isLoadingMore: boolean;
  };

  export type LyricsTopbarStatus = {
    source: string;
    sync: string;
    canAdjustTiming: boolean;
    timingPanelOpen: boolean;
    openManualSelection: () => void;
    toggleTimingOffset: () => void;
  };

  interface Props {
    trackId: string | null;
    positionMs: number;
    /** The shell's playback clock. When given, the active line follows it: the view wakes once when the next line
     *  starts (and again when the clock is corrected), instead of recomputing on every position sample. */
    playbackClock?: PlaybackClock | null;
    isPlaying: boolean;
    playbackState?: PlaybackState;
    lyricsPreferences?: LyricsPreferences;
    onPreferencesChange?: (patch: Partial<LyricsPreferences>) => void;
    onLyricsRemovedChange?: (removed: boolean) => void;
    onStatusChange?: (status: LyricsTopbarStatus | null) => void;
    api?: LyricsApi;
    /** The app shell's lyrics controller and its state. When given, this view only shows them (the shell loads the
     *  lyrics once for every consumer, for example the taskbar lyrics); alone it creates its own. */
    sharedController?: ReturnType<typeof createLyricsController>;
    sharedState?: LyricsViewState;
    /** True while the cover is being zoomed: the text layout stays at the last settled size (the column only clips it) and
     *  is rebuilt once, instantly, when this turns false. */
    layoutFrozen?: boolean;
    /** Seeks for the browse-and-seek play button (the shell's own seek, which goes through `seekPlayback`); alone the
     *  view calls `seekPlayback` itself. Resolving to `false` (or throwing) means the seek did not happen. */
    onSeek?: (positionMs: number) => Promise<unknown>;
    /** After the play button's seek succeeded while the track is not playing: start playing the current track (the
     *  shell's play command, which keeps the queue); alone the view sends `playback_play` itself. */
    onPlay?: () => Promise<unknown>;
    /** The track's length: a line whose seek target is at or past it gets no play button. Unknown: not limited. */
    durationMs?: number | null;
  }

  let {
    trackId,
    positionMs = 0,
    playbackClock = null,
    isPlaying = false,
    playbackState,
    lyricsPreferences = DEFAULT_LYRICS_PREFERENCES,
    onPreferencesChange = () => {},
    onLyricsRemovedChange,
    onStatusChange,
    api = defaultLyricsApi,
    sharedController,
    sharedState,
    layoutFrozen = false,
    onSeek = (positionMs: number) => seekPlayback(positionMs),
    onPlay = () => (trackId ? invokeCommand('playback_play', { trackId }) : Promise.resolve()),
    durationMs = null,
  }: Props = $props();

  // One id per mounted LyricsView: several can be mounted at once and each carries its own shadow filter.
  const instanceId = $props.id();
  const shadowFilterId = `lyric-shadow-${instanceId}`;

  let ownState = $state<LyricsViewState>({
    trackId: null,
    phase: 'idle',
    lyrics: null,
    lyricsRemoved: false,
    candidates: [],
    error: null,
    isSearching: false,
    selectingCandidateId: null,
    selectionMode: false,
    failedStage: null,
    pickerClosed: false,
    manualOpen: false,
    hasMore: false,
    isLoadingMore: false,
  });
  let viewState = $derived(sharedState ?? ownState);
  let timedViewport = $state<HTMLDivElement | null>(null);
  let plainViewport = $state<HTMLDivElement | null>(null);
  let plainScrollTop = $state(0);
  let plainViewportHeight = $state(480);
  let timedViewportHeight = $state(480);
  let layoutWidth = $state(0);
  let lyricsRoot = $state<HTMLElement | null>(null);
  // Line-height = font-specific ink fit (ascenders + descenders, no extra leading); the row padding adds
  // the 3px first-shadow extent. Measured once per font so 2-line clamping never cuts descenders.
  let inkLineHeights = $state({ primary: LYRICS_PRIMARY_LINE_HEIGHT, auxiliary: LYRICS_AUXILIARY_LINE_HEIGHT });
  function measureInkLineHeight(context: CanvasRenderingContext2D, font: string, fallback: number): number {
    context.font = font;
    const ascent = context.measureText(LYRICS_INK_ASCENT_SAMPLE);
    const descent = context.measureText(LYRICS_INK_DESCENT_SAMPLE);
    return computeLyricsInkLineHeight({
      fontAscent: ascent.fontBoundingBoxAscent / 100,
      fontDescent: ascent.fontBoundingBoxDescent / 100,
      inkAscent: Math.max(ascent.actualBoundingBoxAscent, descent.actualBoundingBoxAscent) / 100,
      inkDescent: Math.max(ascent.actualBoundingBoxDescent, descent.actualBoundingBoxDescent) / 100,
    }, fallback);
  }
  function measureInkLineHeights(): void {
    const root = lyricsRoot;
    const context = root ? document.createElement('canvas').getContext('2d') : null;
    if (!root || !context) return;
    const family = getComputedStyle(root).fontFamily;
    const primary = measureInkLineHeight(context, `${preferences.fontWeight} 100px ${family}`, LYRICS_PRIMARY_LINE_HEIGHT);
    const auxiliary = measureInkLineHeight(context, `${lyricsAuxiliaryWeight(preferences.fontWeight)} 100px ${family}`, LYRICS_AUXILIARY_LINE_HEIGHT);
    if (primary !== inkLineHeights.primary || auxiliary !== inkLineHeights.auxiliary) inkLineHeights = { primary, auxiliary };
  }
  $effect(() => {
    if (!lyricsRoot) return;
    void preferences.fontWeight; // re-measure when the weight changes
    void lyricFontFamily; // or the font
    measureInkLineHeights();
    void document.fonts?.ready.then(() => measureInkLineHeights());
  });
  let layoutRevision = $state(0);
  let previousTrackId: string | null | undefined;
  let previousPlainLayout: ReturnType<typeof buildLyricsLayout> | null = null;
  let previousTimedNavigation: {
    trackId: string | null;
    generation: number;
    index: number;
    viewport: HTMLDivElement;
    height: number;
    jumpId: number | null;
    clockPlaying: boolean | null;
    offsetMs: number;
  } | null = null;
  // Cue scroll tween (ADR 0029): fixed length (the cue animation), ease-out, requestAnimationFrame only while it runs.
  // It replaces the browser's smooth scrollTo, whose length the browser picks, so the scroll can end on the line start.
  // Both the cue advance and the delay-change glide are one retargetable Hermite glide (lyrics-scroll-glide.ts), so a new
  // target taken mid-flight keeps the position and speed continuous. Positions are written in whole device pixels.
  // The same glide also carries the user's wheel steps (one line per notch); `wheelGliding` tells them apart: while it
  // is the wheel's, the view is browsing and following the current line never takes it over (`userScrollActive`).
  let cueScrollFrame = 0;
  let cueGlide: ScrollGlide | null = null;
  let wheelGliding = false;
  /** The row the running wheel glide goes to (-1: none, or its target was clamped at an end). */
  let wheelTargetIndex = -1;
  function stopCueScroll(): void {
    if (cueScrollFrame) cancelAnimationFrame(cueScrollFrame);
    cueScrollFrame = 0;
    cueGlide = null;
    wheelGliding = false;
    wheelTargetIndex = -1;
    timedSmoothScrolling = false;
  }
  function runCueGlide(element: HTMLDivElement, glide: ScrollGlide, byWheel = false): void {
    cueGlide = glide;
    wheelGliding = byWheel;
    timedSmoothScrolling = true;
    // Rows the glide brings in are rendered before it moves (union of the view and the glide's range).
    refreshTimedWindow();
    if (cueScrollFrame) return; // the running frame loop picks up the new glide
    const step = (now: number) => {
      const current = cueGlide;
      if (!current || timedUserScrolling) { stopCueScroll(); return; }
      const top = snapToDevicePixel(glidePosition(current, now), window.devicePixelRatio);
      if (Math.abs(element.scrollTop - top) >= 0.5 / (window.devicePixelRatio || 1)) element.scrollTop = top;
      if (now < current.startedAt + current.durationMs) { cueScrollFrame = requestAnimationFrame(step); return; }
      const endedWheel = wheelGliding;
      cueScrollFrame = 0;
      cueGlide = null;
      wheelGliding = false;
      wheelTargetIndex = -1;
      timedSmoothScrolling = false;
      correctTimedCenter();
      // The wheel's scroll ended: the browse hold starts (once the scroll event of this last write has been handled).
      if (endedWheel) {
        noteBrowseScrollEnded();
        requestAnimationFrame(() => noteBrowseScrollEnded());
      }
    };
    cueScrollFrame = requestAnimationFrame(step);
  }
  function startCueScroll(element: HTMLDivElement, targetTop: number, durationMs: number): void {
    runCueGlide(element, restingGlide(element.scrollTop, targetTop, performance.now(), durationMs));
  }
  function glideCueScroll(element: HTMLDivElement, targetTop: number): void {
    runCueGlide(element, retargetGlide(cueGlide, element.scrollTop, targetTop, performance.now(), LYRIC_OFFSET_GLIDE_MS));
  }
  let timedSmoothScrolling = false;
  let timedUserScrolling = false;
  let userScrollResetTimer: ReturnType<typeof setTimeout> | null = null;
  // Browse and seek (ADR 0029): a scroll by the user starts browsing; the line at the viewport centre (when it is not
  // the current line) shows a play button that seeks to it. After the scroll ends, line changes are ignored for
  // BROWSE_HOLD_MS; the first line change after that ends browsing and the view returns to the current line.
  let browsing = $state(false);
  let browseCentreIndex = $state(-1);
  /** When the hold after the user's last scroll ends (performance.now() time); null while the user is scrolling. */
  let browseHoldUntil: number | null = null;
  /** A scroll (the user's or its momentum) is running while browsing; cleared by `scrollend`. */
  let browseScrolling = false;
  let pointerHeld = false;
  let touchHeld = false;
  let timingOffsetSec = $state(0);
  let timingPanelOpen = $state(false);
  let timingShownSec = $derived(lyricsShiftShownSec(timingOffsetSec));
  let timingPanelElement = $state<HTMLDivElement | null>(null);
  let candidateQuery = $state('');
  /** The text of the search whose results are on screen (typed text equal to it is not filtered again). */
  let submittedQuery = $state('');

  // svelte-ignore state_referenced_locally
  const controller = sharedController ?? createLyricsController({
    api: {
      getTrack: (args) => api.getTrack(args),
      search: (args) => api.search(args),
      selectCandidate: (args) => api.selectCandidate(args),
      cancelSearch: (args) => api.cancelSearch(args),
      clearTrack: (args) => api.clearTrack(args),
      loadMore: (args) => api.loadMore?.(args) ?? Promise.resolve({ lyrics: null, candidates: [], status: 'empty', error: null, hasMore: false }),
    },
    autoSearchAllowed: autoOnlineSearchAllowed,
    onChange(nextState: LyricsViewState) {
      ownState = nextState;
    },
  });

  let preferences = $derived(normalizeLyricsPreferences(lyricsPreferences));
  // The playing page's own font (ADR 0042); unset: the interface font. A missing font falls through to the stack.
  const lyricFontFamily = $derived(fontFamilyCss(preferences.fontFamily, APP_FONT_STACK_CSS, { android: isAndroidPlatform() }));

  $effect(() => {
    if (viewState.phase === 'loading' || viewState.phase === 'idle') return;
    onLyricsRemovedChange?.(viewState.lyricsRemoved && !selectionUiOpen);
  });

  // The Traditional spelling arrives with the lines (ADR 0030), so it can never belong to another track.
  let lines = $derived<LyricLine[]>(
    viewState.lyrics ? lyricsForDisplay(viewState.lyrics, preferences.simplifiedToTraditional).lines : [],
  );
  let effectivePlaybackState = $derived(playbackState ?? (isPlaying ? 'playing' : 'paused'));
  let timedLines = $derived(
    viewState.lyrics?.synced ? buildTimedLyricTimeline(lines) : [],
  );
  let timedOffsetMs = $derived(lyricsDisplayOffsetMs(viewState.lyrics?.offsetMs, timingOffsetSec));
  // Bumped by the cue timer below; the clock estimate is read again only then (or when the clock itself changes).
  let cueTick = $state(0);
  // The offset is read too: right after a delay step the index must come from a fresh position, not the estimate of
  // the last cue tick (a stale position picked a wrong line that the next timer then flipped back).
  let cuePositionMs = $derived.by(() => {
    cueTick;
    timedOffsetMs;
    return playbackClock ? estimatePlaybackPosition(playbackClock, performance.now()) : positionMs;
  });
  let timedStartTimes = $derived(timedLines.map((entry) => entry.startMs));
  // While playing, a line is shown LYRIC_CUE_LEAD_MS early (shorter when the gap is) so its change animation ends on
  // the line start (ADR 0029). Paused, a line is shown at its own start.
  let cueLeading = $derived(isPlaying && effectivePlaybackState === 'playing');
  let timedDisplayPositions = $derived(displayCuePositions(timedStartTimes, timedOffsetMs, cueLeading));
  $effect(() => {
    const clock = playbackClock;
    const shown = timedDisplayPositions;
    cueTick;
    if (!clock || !clock.playing || shown.length === 0) return;
    const now = performance.now();
    const next = nextDisplayCuePosition(shown, estimatePlaybackPosition(clock, now));
    const wait = next === null ? null : msUntilPlaybackPosition(clock, now, next);
    if (wait === null) return;
    const timer = setTimeout(() => { cueTick += 1; }, wait + 2);
    return () => clearTimeout(timer);
  });
  /** The line that is really playing (by its own start time); play counts and the like never lead. */
  let activeTimedIndex = $derived(findActiveLyricIndex(timedLines, cuePositionMs, timedOffsetMs));
  /** The line drawn as current: it leads activeTimedIndex by the cue animation. */
  let displayTimedIndex = $derived(findDisplayCueIndex(timedDisplayPositions, cuePositionMs));
  /** How long the change to the line now shown animates (the time left until it really starts). */
  let cueAnimationDurationMs = $derived(cueAnimationMs(timedStartTimes, timedOffsetMs, displayTimedIndex, cuePositionMs));
  let displayActiveTimedIndex = $derived(
    getDisplayActiveLyricIndex(displayTimedIndex, effectivePlaybackState),
  );
  let layoutPreferences = $derived({ ...preferences, primaryLineHeight: inkLineHeights.primary, auxiliaryLineHeight: inkLineHeights.auxiliary });
  let timedLayout = $derived(buildLyricsLayout(timedLines, layoutPreferences, preferences.lineGapPx, layoutWidth));
  let visibleActiveTimedIndex = $derived(
    displayActiveTimedIndex >= 0 && timedLayout.heights[displayActiveTimedIndex] > 0
      ? displayActiveTimedIndex
      : -1,
  );
  /** The row showing the browse-and-seek play button, or -1. */
  let browseButtonRow = $derived(browseButtonIndex({
    browsing,
    centreIndex: browseCentreIndex,
    currentIndex: visibleActiveTimedIndex,
    seekPositionMs: timedLines[browseCentreIndex] ? browseSeekPositionMs(timedLines[browseCentreIndex].startMs, timedOffsetMs) : undefined,
    durationMs,
  }));
  let plainLayout = $derived(buildLyricsLayout(lines, layoutPreferences, preferences.lineGapPx, layoutWidth));
  // Word highlight (ADR 0041 D8): only the current line with word timing (or its own end time) is split into words, and
  // compositor animations move a single accent edge over it (`karaokeLine`). Recomputed only on a line change, seek,
  // play/pause or offset change; a smooth correction of the clock (`convergeId`) only restarts its animations at the
  // clock's rate (`timeline`, ADR 0028); the clock's other samples do not touch it, so no style is written while a line
  // plays.
  // A clock that is not playing (ADR 0028: held where it is shown) stops the sweep too; it restarts from there on resume.
  let wordsPlaying = $derived(effectivePlaybackState === 'playing' && (playbackClock ? playbackClockRunning(playbackClock) : isPlaying));
  let currentLineWords = $derived.by(() => {
    const index = visibleActiveTimedIndex;
    const line = index >= 0 ? timedLines[index]?.line : undefined;
    // A line with its own end but no word times is swept as one word spanning it (`karaokeWordsOf`).
    // When the next line's change animation would cut its tail, the sweep is compressed into the room before it.
    const prevStartMs = index >= 0 ? timedLines[index].startMs : 0;
    const nextStartMs = index >= 0 ? timedLines[index + 1]?.startMs : undefined;
    const words = sweepWordsBeforeNextLine(karaokeWordsOf(line), prevStartMs, nextStartMs);
    // Romanization rows get word effects only with their own word timing; translation rows never do.
    const romanizationWords = sweepWordsBeforeNextLine(line?.romanizationWords ?? [], prevStartMs, nextStartMs);
    if (words.length === 0 && romanizationWords.length === 0) return null;
    const jump = playbackClock?.jumpId ?? 0;
    const converge = playbackClock?.convergeId ?? 0;
    const playing = wordsPlaying;
    const offset = timedOffsetMs;
    // Position and timeline from the same instant, so the sweep equals the clock's estimate from then on.
    // `at` is that instant: the running animations are anchored there, not at their first frame.
    const { position, timeline, at } = untrack(() => {
      const now = performance.now();
      return playbackClock
        ? { position: estimatePlaybackPosition(playbackClock, now), timeline: playbackClockTimeline(playbackClock, now), at: now }
        : { position: positionMs, timeline: null, at: now };
    });
    return {
      index,
      key: `${index}:${jump}:${playing}:${offset}:${timedLayout.generation}`,
      run: String(converge),
      position,
      timeline,
      at,
      offset,
      playing,
      words: words.length > 0 ? words : null,
      romanizationWords: romanizationWords.length > 0 ? romanizationWords : null,
    };
  });
  let timedTotalHeight = $derived.by(() => { layoutRevision; return timedLayout.totalHeight; });
  let timedCanvasHeight = $derived(timedTotalHeight + timedViewportHeight);
  let timedEdgePadding = $derived(timedViewportHeight / 2);
  let plainTotalHeight = $derived.by(() => { layoutRevision; return plainLayout.totalHeight; });
  // Rendered by scroll position (plus overscan and a running glide's range), not by the active line, so hand
  // scrolling never shows blank spacers. Reassigned only when the rows or spacer heights actually change.
  let timedWindow = $state<ReturnType<typeof getTimedLyricWindow>>({ start: 0, end: 0, beforeHeight: 0, afterHeight: 0, rows: [] });
  function refreshTimedWindow(extraScrollTops: number[] = []): void {
    const element = timedViewport;
    const glide = cueGlide;
    const tops = glide ? [glide.from, glide.to, ...extraScrollTops] : extraScrollTops;
    const next = getTimedLyricWindow(
      timedLayout,
      element ? element.scrollTop : 0,
      element ? element.clientHeight || timedViewportHeight : timedViewportHeight,
      timedEdgePadding,
      tops,
    );
    const current = untrack(() => timedWindow);
    if (!sameLyricWindow(current, next) || current.rows.length !== next.rows.length) timedWindow = next;
  }
  $effect(() => {
    layoutRevision;
    timedLayout;
    timedViewportHeight;
    timedEdgePadding;
    timedViewport;
    untrack(() => refreshTimedWindow());
  });
  let timedRenderedRows = $derived(timedWindow.rows.filter((index) => timedLayout.heights[index] > 0));
  let plainWindow = $derived.by(() => {
    layoutRevision;
    return getPlainLyricWindow(plainLayout, plainScrollTop, plainViewportHeight);
  });
  let plainRenderedRows = $derived(plainWindow.rows.filter((index) => plainLayout.heights[index] > 0));
  let isTimed = $derived(timedLines.length > 0);
  let selectionUiOpen = $derived(
    viewState.selectionMode
      || viewState.isSearching
      || viewState.phase === 'candidates'
      || viewState.phase === 'searching',
  );
  let filteredCandidates = $derived(
    filterLyricsCandidates(viewState.candidates, effectiveCandidateFilter(candidateQuery, submittedQuery)),
  );
  // The picker opens by itself (after the automatic search, or when a track has no lyrics) only while the online
  // search master switch is on; with it off only the user's own action (「歌詞」 button, search buttons) opens it.
  $effect(() => { void ensureLyricsSearchSettingsLoaded(); });
  let pickerMayOpen = $derived(viewState.manualOpen || lyricsSearchState.settings.enabled);
  let showCandidatePicker = $derived(
    pickerMayOpen
      && !viewState.pickerClosed
      && !viewState.isSearching
      && (
        viewState.candidates.length > 0
        || viewState.selectionMode
        // Empty after a failed/empty search may open the picker; cleared tracks keep
        // pickerClosed=true so they stay on the empty playback UI until 「手動指定」.
        || (viewState.phase === 'empty' && !viewState.error && !viewState.lyrics)
      ),
  );

  function correctTimedCenter(): void {
    const element = timedViewport;
    const activeIndex = displayActiveTimedIndex;
    if (!element || activeIndex < 0 || timedSmoothScrolling || timedUserScrolling || browsing) return;
    const targetTop = timedCueScrollTop(timedLayout, activeIndex, timedViewportHeight, element.clientHeight);
    if (Math.abs(element.scrollTop - targetTop) > 1) element.scrollTo({ top: targetTop, behavior: 'instant' });
  }

  /** Whether correctTimedCenter would recenter now; otherwise a measured row keeps the top row in place instead. */
  function timedCenterFollows(): boolean {
    return displayActiveTimedIndex >= 0 && !timedSmoothScrolling && !timedUserScrolling && !browsing;
  }

  function userScrollActive(): boolean {
    return pointerHeld || touchHeld || timedUserScrolling || wheelGliding;
  }
  /** Browsing: the row under the viewport centre, from the layout the virtual window already uses (no DOM reads
   *  beyond the scroll position and height the window reads too). */
  function updateBrowseCentre(element: HTMLDivElement): void {
    const index = findBrowseCentreRow(timedLayout, element.scrollTop, element.clientHeight || timedViewportHeight, timedEdgePadding);
    if (index !== browseCentreIndex) browseCentreIndex = index;
  }
  function endBrowse(): void {
    browsing = false;
    browseCentreIndex = -1;
    browseHoldUntil = null;
    browseScrolling = false;
  }
  /** A scroll signal (`scrollend`, input release, the wheel guard ending): once the user is idle the hold starts. */
  function noteBrowseScrollEnded(): void {
    if (!browsing) return;
    browseHoldUntil = browseHoldAfterScroll(browseHoldUntil, { userActive: userScrollActive() || browseScrolling, now: performance.now() });
  }
  // Wheel steps one line per notch (ADR 0029), on the timed and the plain lyrics alike: the count (`wheelNotches`,
  // `accumulateWheelSteps`) and the target row (`wheelTargetRow`) are the shared pure functions; the move is the one
  // lyric glide (`retargetGlide`, LYRIC_OFFSET_GLIDE_MS), so quick notches bend the running glide toward the new line.
  let wheelSteps = initialWheelStepState();
  function prefersReducedMotion(): boolean {
    return window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
  }
  /** Whole lines of this wheel event (0 while a notch is still being collected). */
  function takeWheelSteps(event: WheelEvent, viewportHeight: number): number {
    const next = accumulateWheelSteps(wheelSteps, { notches: wheelNotches(event, viewportHeight), now: performance.now() });
    wheelSteps = next.state;
    return next.steps;
  }
  function glideRunning(glide: ScrollGlide | null, now: number): glide is ScrollGlide {
    return glide !== null && now < glide.startedAt + glide.durationMs;
  }
  function onTimedWheel(element: HTMLDivElement, event: WheelEvent): void {
    if (event.ctrlKey) return; // the zoom gesture
    event.preventDefault();
    const height = element.clientHeight || timedViewportHeight;
    const steps = takeWheelSteps(event, height);
    if (steps === 0) return;
    const now = performance.now();
    const running = glideRunning(cueGlide, now);
    // A running glide (the wheel's own or the cue's) counts from where it is going, not from where it is now.
    const reference = running && cueGlide ? cueGlide.to : element.scrollTop;
    const index = wheelTargetRow(timedLayout, {
      centreOffset: reference + height / 2 - timedEdgePadding,
      steps,
      anchorIndex: running && wheelGliding ? wheelTargetIndex : -1,
    });
    if (index < 0) return;
    const ideal = timedCueScrollTop(timedLayout, index, timedViewportHeight, element.clientHeight);
    const top = clampScrollTop(ideal, element.scrollHeight - element.clientHeight);
    // The wheel is the user's scroll: browsing starts (the centre row and its play button follow the scroll events).
    browsing = true;
    browseHoldUntil = null;
    if (prefersReducedMotion()) {
      stopCueScroll();
      element.scrollTo({ top, behavior: 'instant' });
      requestAnimationFrame(() => noteBrowseScrollEnded());
      return;
    }
    runCueGlide(element, retargetGlide(running ? cueGlide : null, element.scrollTop, top, now, LYRIC_OFFSET_GLIDE_MS), true);
    wheelTargetIndex = Math.abs(top - ideal) < 0.5 ? index : -1;
  }

  // The plain lyrics' wheel glide (no cue there, nothing else moves the list).
  let plainGlide: ScrollGlide | null = null;
  let plainGlideFrame = 0;
  let plainWheelTargetIndex = -1;
  function stopPlainGlide(): void {
    if (plainGlideFrame) cancelAnimationFrame(plainGlideFrame);
    plainGlideFrame = 0;
    plainGlide = null;
    plainWheelTargetIndex = -1;
  }
  function runPlainGlide(element: HTMLDivElement, glide: ScrollGlide): void {
    plainGlide = glide;
    if (plainGlideFrame) return; // the running frame loop picks up the new glide
    const step = (now: number) => {
      const current = plainGlide;
      if (!current) { stopPlainGlide(); return; }
      const top = snapToDevicePixel(glidePosition(current, now), window.devicePixelRatio);
      if (Math.abs(element.scrollTop - top) >= 0.5 / (window.devicePixelRatio || 1)) element.scrollTop = top;
      if (now < current.startedAt + current.durationMs) { plainGlideFrame = requestAnimationFrame(step); return; }
      plainGlideFrame = 0;
      plainGlide = null;
      plainWheelTargetIndex = -1;
    };
    plainGlideFrame = requestAnimationFrame(step);
  }
  function onPlainWheel(element: HTMLDivElement, event: WheelEvent): void {
    if (event.ctrlKey) return; // the zoom gesture
    event.preventDefault();
    const height = element.clientHeight || plainViewportHeight;
    const steps = takeWheelSteps(event, height);
    if (steps === 0) return;
    const now = performance.now();
    const running = glideRunning(plainGlide, now);
    const reference = running && plainGlide ? plainGlide.to : element.scrollTop;
    const index = wheelTargetRow(plainLayout, {
      centreOffset: reference + height / 2,
      steps,
      anchorIndex: running ? plainWheelTargetIndex : -1,
    });
    if (index < 0) return;
    const ideal = centredRowScrollTop(plainLayout, index, height, 0, Infinity);
    const top = clampScrollTop(ideal, element.scrollHeight - element.clientHeight);
    if (prefersReducedMotion()) {
      stopPlainGlide();
      element.scrollTo({ top, behavior: 'instant' });
      return;
    }
    runPlainGlide(element, retargetGlide(running ? plainGlide : null, element.scrollTop, top, now, LYRIC_OFFSET_GLIDE_MS));
    plainWheelTargetIndex = Math.abs(top - ideal) < 0.5 ? index : -1;
  }

  /** The play button: seek to where the browsed line becomes current (its start and the display offset, no lead).
   *  The seek is a jump, so the view lands on the line at once (the navigation effect below). */
  function seekToBrowsedLine(timelineIndex: number): void {
    const entry = timedLines[timelineIndex];
    if (!entry) return;
    endBrowse();
    // Paused (or stopped): the seek also starts playing; a seek that failed does not.
    void Promise.resolve(onSeek(browseSeekPositionMs(entry.startMs, timedOffsetMs)))
      .then((result) => (shouldPlayAfterBrowseSeek(result, isPlaying) ? onPlay() : undefined))
      .catch(() => {})
      .finally(() => requestAnimationFrame(() => correctTimedCenter()));
  }
  /** Row under the top edge and the distance into it, so re-measured rows above it do not shift the view. */
  function captureScrollAnchor(layout: ReturnType<typeof buildLyricsLayout>, viewport: HTMLDivElement, timed: boolean) {
    if (timed && timedCenterFollows()) return null;
    const pad = timed ? timedEdgePadding : 0;
    const top = viewport.scrollTop - pad;
    if (timed && top < 0) return null;
    const index = findLyricsRowAtOffset(layout, top);
    return index < 0 ? null : { index, offset: top - getLyricsOffset(layout, index), pad };
  }
  function restoreScrollAnchor(layout: ReturnType<typeof buildLyricsLayout>, viewport: HTMLDivElement, anchor: { index: number; offset: number; pad: number } | null): void {
    if (!anchor) return;
    viewport.scrollTop = anchor.pad + getLyricsOffset(layout, anchor.index) + anchor.offset;
  }

  const rowObserver = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver((entries) => {
    const layout = isTimed ? timedLayout : plainLayout;
    const viewport = isTimed ? timedViewport : plainViewport;
    if (!viewport) return;
    const anchor = captureScrollAnchor(layout, viewport, isTimed);
    let changed = false;
    for (const entry of entries) {
      const row = entry.target as HTMLElement;
      if (Number(row.dataset.layoutGeneration) !== layout.generation) continue;
      const index = Number(row.dataset.layoutIndex);
      if (updateLyricsRowHeight(layout, index, row.getBoundingClientRect().height)) changed = true;
    }
    if (!changed) return;
    layoutRevision += 1;
    if (isTimed) correctTimedCenter();
    restoreScrollAnchor(layout, viewport, anchor);
    if (!isTimed && anchor) plainScrollTop = viewport.scrollTop;
  });

  // The karaoke edge of the current line (ADR 0041 D8), for the primary line and the romanization alike. `node` is the
  // line's text span, which stays in the flow (layout, measuring, assistive technology). Built once per line state:
  // the word spans and the visual rows are measured, then still copies of the text are put in per-row windows (text
  // colour and accent) whose `translateX` animations run on the compositor; the copy in a window moves by the opposite
  // amount, so the glyphs stay still and only the window's border travels. Before the first word starts the plain
  // text shows (no accent); from then on it is hidden and the layers show, both by a step in two opacity animations
  // with the same timing. Nothing runs per frame in script and no style is written while the line plays: the layers
  // are built again only when the line's box or its wrapping changes (ResizeObserver), from the time they had reached.
  interface KaraokeLineParams {
    words: { s: number; e: number }[];
    position: number;
    offset: number;
    playing: boolean;
    /** The clock's timeline when `position` was taken (null without a clock: rate 1). */
    timeline: PlaybackClockTimeline | null;
    /** performance.now() when `position` and `timeline` were taken: the running animations start there. */
    at: number;
    /** Changes when the clock starts a smooth correction: the sweep restarts from the clock's position then. */
    run: string;
  }

  /** One row window of a karaoke layer and the still copy inside it, moved by opposite animations. */
  interface KaraokeTarget { window: HTMLElement; copy: HTMLElement; layer: 'base' | 'accent'; rowStart: number; rowWidth: number }

  // The sweep follows the clock's smooth corrections (ADR 0028) like the progress bar: `timeline` lays the curve out
  // in wall time with a keyframe at the clock's bend, and a new correction (`run`, the clock's `convergeId`) only
  // restarts the animations from the clock's position then, on the layers already built (no new elements).
  function karaokeLine(node: HTMLElement, initial: KaraokeLineParams) {
    const line = node.parentElement;
    if (!line) return;
    let params = initial;
    let layers: HTMLElement | null = null;
    let animations: Animation[] = [];
    let signature = '';
    // What `animate` needs from the last build (measured once per build, never per frame).
    let measured: {
      root: HTMLElement;
      widths: number[];
      spaces: [number, number][];
      reduced: boolean;
      total: number;
      edge: number;
      targets: KaraokeTarget[];
    } | null = null;

    const animate = (reached: number) => {
      for (const animation of animations) animation.cancel();
      animations = [];
      if (!measured) return;
      const animation = karaokeLineAnimation(params.words, measured.widths, params.position, params.offset, measured.reduced, measured.spaces, params.timeline);
      if (!animation) return;
      const timing: KeyframeAnimationOptions = { delay: animation.delayMs, duration: animation.durationMs, easing: 'linear' };
      const moving: Animation[] = [];
      for (const target of measured.targets) {
        const frames = karaokeRowFrames(animation.points, measured.total, target.rowStart, target.rowWidth, measured.edge);
        const keyframes = karaokeWindowKeyframes(target.layer, frames, target.rowWidth);
        moving.push(target.window.animate(keyframes.window, { ...timing, fill: 'both' }), target.copy.animate(keyframes.copy, { ...timing, fill: 'both' }));
      }
      // The step from the plain text to the layers at the first word's start, then the windows.
      animations = [
        measured.root.animate([{ opacity: 1 }, { opacity: 1 }], { ...timing, fill: 'forwards' }),
        node.animate([{ opacity: 0 }, { opacity: 0 }], { ...timing, fill: 'forwards' }),
        ...moving,
      ];
      // One time for all of them, so a window and its copy are always exact opposites. Playing: anchored at the instant
      // the position and timeline were taken (`anchorAnimation`; the same origin after a rebuild, so it carries on);
      // paused: held where it had reached.
      for (const created of animations) {
        if (params.playing) {
          anchorAnimation(created, params.at);
        } else {
          created.currentTime = reached;
          created.pause();
        }
      }
    };

    const element = (className: string) => {
      const created = document.createElement('span');
      created.className = className;
      return created;
    };
    // A still copy of the line's text: the same word spans, so the glyphs sit exactly where the line's own are.
    const textCopy = (className: string, left: number, top: number, width: number) => {
      const box = element(className);
      box.style.left = `${left}px`;
      box.style.top = `${top}px`;
      box.style.width = `${width}px`;
      const copy = node.cloneNode(true) as HTMLElement;
      copy.removeAttribute('style');
      copy.className = 'lyric-karaoke-copy';
      box.append(copy);
      return box;
    };

    const build = () => {
      const lineBox = line.getBoundingClientRect();
      const rowRects = Array.from(node.getClientRects()).filter((rect) => rect.width > 0);
      const next = `${lineBox.width}|${lineBox.height}|${rowRects.map((rect) => `${rect.left - lineBox.left},${rect.top - lineBox.top},${rect.width},${rect.height}`).join(';')}`;
      if (layers && next === signature) return;
      signature = next;
      // Where the running animations are, so a rebuild continues from there.
      const reached = Number(animations[0]?.currentTime ?? 0);
      for (const animation of animations) animation.cancel();
      animations = [];
      layers?.remove();
      layers = null;
      measured = null;

      const widths = Array.from(node.children, (child) =>
        Array.from(child.getClientRects()).reduce((sum, rect) => sum + rect.width, 0),
      );
      // The spaces at a word's two ends take no time and show no sweep: measure them so the word's span leaves them out.
      const spaces = Array.from(node.children, (child): [number, number] => {
        const text = child.firstChild;
        const value = text?.textContent ?? '';
        if (!text || text.nodeType !== Node.TEXT_NODE || value.length === 0) return [0, 0];
        const lead = value.length - value.trimStart().length;
        const trail = value.length - value.trimEnd().length;
        const measure = (from: number, to: number) => {
          if (to <= from) return 0;
          const range = document.createRange();
          range.setStart(text, from);
          range.setEnd(text, to);
          return Array.from(range.getClientRects()).reduce((sum, rect) => sum + rect.width, 0);
        };
        // A word of only spaces is timed by the file itself: it keeps its width, as on Windows and Android.
        if (lead >= value.length) return [0, 0];
        return [measure(0, lead), measure(value.length - trail, value.length)];
      });
      const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (!karaokeLineAnimation(params.words, widths, params.position, params.offset, reduced, spaces) || rowRects.length === 0) return;

      const textStyle = getComputedStyle(node);
      const fontPx = parseFloat(textStyle.fontSize) || 0;
      const edge = karaokeEdgePx(textStyle.getPropertyValue('--lyric-line-edge'), fontPx);
      const pad = KARAOKE_WINDOW_PAD_EM * fontPx;
      const lineStyle = getComputedStyle(line);
      // The copies are laid out in a box equal to the line's content box, so they wrap as the line does.
      const contentLeft = parseFloat(lineStyle.paddingLeft) || 0;
      const contentTop = parseFloat(lineStyle.paddingTop) || 0;
      const contentWidth = lineBox.width - contentLeft - (parseFloat(lineStyle.paddingRight) || 0);
      const total = rowRects.reduce((sum, rect) => sum + rect.width, 0);
      const boxes = karaokeWindowBoxes(
        rowRects.map((rect) => ({ left: rect.left - lineBox.left, top: rect.top - lineBox.top, bottom: rect.bottom - lineBox.top, width: rect.width })),
        lineBox.height,
        edge,
        pad,
      );

      const root = element('lyric-karaoke-layers');
      root.setAttribute('aria-hidden', 'true');
      root.style.setProperty('--lyric-karaoke-band', `${2 * edge}px`);
      // A text-shadow would be cut by the windows: a still copy under them draws only the shadow.
      if (lineStyle.textShadow && lineStyle.textShadow !== 'none') {
        root.append(textCopy('lyric-karaoke-box lyric-karaoke-under', contentLeft, contentTop, contentWidth));
      }
      const group = element('lyric-karaoke-group');
      root.append(group);
      const targets: KaraokeTarget[] = [];
      for (const layer of ['base', 'accent'] as const) {
        const layerElement = element(`lyric-karaoke-layer lyric-karaoke-${layer}`);
        group.append(layerElement);
        for (const box of boxes) {
          const left = layer === 'base' ? box.baseLeft : box.accentLeft;
          const windowElement = element('lyric-karaoke-window');
          windowElement.style.left = `${left}px`;
          windowElement.style.top = `${box.top}px`;
          windowElement.style.width = `${box.width}px`;
          windowElement.style.height = `${box.height}px`;
          const copyBox = textCopy('lyric-karaoke-box lyric-karaoke-still', contentLeft - left, contentTop - box.top, contentWidth);
          windowElement.append(copyBox);
          layerElement.append(windowElement);
          targets.push({ window: windowElement, copy: copyBox, layer, rowStart: box.rowStart, rowWidth: box.rowWidth });
        }
      }
      line.append(root);
      layers = root;
      measured = { root, widths, spaces, reduced, total, edge, targets };
      animate(reached);
    };

    build();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(build);
    observer?.observe(line);
    return {
      update(next: KaraokeLineParams) {
        const restart = next.run !== params.run;
        params = next;
        // A new smooth correction: run again from the clock's position now, at its rate (no rebuild, no new layers).
        if (restart) {
          if (measured) animate(0);
          else build();
        }
      },
      destroy() {
        observer?.disconnect();
        for (const animation of animations) animation.cancel();
        animations = [];
        layers?.remove();
        layers = null;
        measured = null;
      },
    };
  }

  // Rows are keyed by their line index only (not by layout generation): a re-wrap (the cover zoom settles, the column
  // width changes) updates the existing row elements in place, so the browser keeps their layers and nothing blanks
  // while new rows would be rasterised. The generation is passed in so the row is re-tagged and measured again.
  function observeLyricRow(node: HTMLElement, row: { index: number; generation: number }) {
    const update = (next: { index: number; generation: number }) => {
      node.dataset.layoutIndex = String(next.index);
      node.dataset.layoutGeneration = String(next.generation);
      rowObserver?.observe(node, { box: 'border-box' });
    };
    update(row);
    return {
      update,
      destroy() { rowObserver?.unobserve(node); },
    };
  }

  function measureVisibleRows(generation: number) {
    void tick().then(() => {
      const layout = isTimed ? timedLayout : plainLayout;
      const viewport = isTimed ? timedViewport : plainViewport;
      if (!viewport || generation !== layout.generation) return;
      const anchor = captureScrollAnchor(layout, viewport, isTimed);
      let changed = false;
      for (const row of viewport.querySelectorAll<HTMLElement>(`.lyric-line[data-layout-generation="${generation}"]`)) {
        changed = updateLyricsRowHeight(layout, Number(row.dataset.layoutIndex), row.getBoundingClientRect().height) || changed;
      }
      if (!changed) return;
      layoutRevision += 1;
      if (isTimed) correctTimedCenter();
      restoreScrollAnchor(layout, viewport, anchor);
      if (!isTimed && anchor) plainScrollTop = viewport.scrollTop;
    });
  }

  $effect(() => {
    const generation = isTimed ? timedLayout.generation : plainLayout.generation;
    measureVisibleRows(generation);
  });

  $effect(() => {
    const viewport = isTimed ? timedViewport : plainViewport;
    if (!viewport) return;
    const observer = new ResizeObserver(() => {
      if (layoutFrozen) return; // re-measured once when the freeze ends (below)
      const nextWidth = Math.round(viewport.clientWidth);
      if (nextWidth !== layoutWidth) layoutWidth = nextWidth;
      if (isTimed) timedViewportHeight = viewport.clientHeight;
      else plainViewportHeight = viewport.clientHeight;
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  });

  // The freeze ended: take the settled column size once (one re-wrap and one instant re-centre).
  $effect(() => {
    if (layoutFrozen) return;
    untrack(() => {
      const viewport = isTimed ? timedViewport : plainViewport;
      if (!viewport) return;
      const nextWidth = Math.round(viewport.clientWidth);
      if (nextWidth !== layoutWidth) layoutWidth = nextWidth;
      if (isTimed) { if (viewport.clientHeight !== timedViewportHeight) timedViewportHeight = viewport.clientHeight; }
      else if (viewport.clientHeight !== plainViewportHeight) plainViewportHeight = viewport.clientHeight;
    });
  });

  $effect(() => {
    layoutRevision;
    timedLayout.generation;
    plainLayout.generation;
    timingPanelOpen;
    timingOffsetSec;
    const source = viewState.lyrics ? sourceLabel(viewState.lyrics) : tr('尚未載入');
    const sync = viewState.lyrics ? (isTimed ? tr('同步歌詞') : tr('純歌詞')) : tr('沒有歌詞');
    onStatusChange?.({
      source,
      sync,
      canAdjustTiming: isTimed,
      timingPanelOpen,
      openManualSelection: () => {
        if (!trackId) return;
        void controller.searchAgain();
      },
      toggleTimingOffset: () => {
        if (!isTimed) return;
        timingPanelOpen = !timingPanelOpen;
      },
    });
  });

  $effect(() => {
    const element = plainViewport;
    const nextLayout = plainLayout;
    if (!element) {
      previousPlainLayout = nextLayout;
      return;
    }

    if (previousPlainLayout && previousPlainLayout !== nextLayout && previousPlainLayout.heights.length > 0) {
      const firstVisibleIndex = findLyricsRowAtOffset(previousPlainLayout, element.scrollTop);
      if (firstVisibleIndex >= 0) {
        const intraRowOffset = element.scrollTop - getLyricsOffset(previousPlainLayout, firstVisibleIndex);
        element.scrollTop = getLyricsOffset(nextLayout, Math.min(firstVisibleIndex, nextLayout.heights.length)) + intraRowOffset;
      }
      plainScrollTop = element.scrollTop;
    }
    previousPlainLayout = nextLayout;
  });

  $effect(() => {
    const nextTrackId = trackId;
    if (nextTrackId === previousTrackId) return;
    previousTrackId = nextTrackId;
    plainScrollTop = 0;
    if (plainViewport) plainViewport.scrollTop = 0;
    if (timedViewport) timedViewport.scrollTop = 0;
    untrack(() => endBrowse());
    timingPanelOpen = false;
    candidateQuery = '';
    submittedQuery = '';
    timingOffsetSec = 0;
    void loadLyricsTimingOffsetSec(nextTrackId).then((value) => { if (trackId === nextTrackId) timingOffsetSec = value; });
    if (!sharedController) void controller.setTrack(nextTrackId);
  });

  $effect(() => {
    const element = plainViewport;
    if (!element) return;

    const updateViewport = () => {
      plainScrollTop = element.scrollTop;
      if (!layoutFrozen) plainViewportHeight = element.clientHeight;
    };
    const onWheel = (event: WheelEvent) => onPlainWheel(element, event);
    // A touch or a scrollbar drag takes over from a running wheel glide.
    const onUserInput = () => stopPlainGlide();
    element.addEventListener('scroll', updateViewport, { passive: true });
    element.addEventListener('wheel', onWheel, { passive: false });
    element.addEventListener('pointerdown', onUserInput, { passive: true });
    element.addEventListener('touchstart', onUserInput, { passive: true });
    const observer = typeof ResizeObserver === 'undefined'
      ? null
      : new ResizeObserver(updateViewport);
    observer?.observe(element);
    updateViewport();

    return () => {
      element.removeEventListener('scroll', updateViewport);
      element.removeEventListener('wheel', onWheel);
      element.removeEventListener('pointerdown', onUserInput);
      element.removeEventListener('touchstart', onUserInput);
      observer?.disconnect();
      stopPlainGlide();
    };
  });

  $effect(() => {
    const element = timedViewport;
    const activeIndex = displayTimedIndex;
    const animationMs = untrack(() => cueAnimationDurationMs);
    const jumpId = playbackClock?.jumpId ?? null;
    const clockPlaying = playbackClock?.playing ?? null;
    const layout = timedLayout;
    const currentTrackId = trackId;
    const currentlyPlaying = isPlaying && effectivePlaybackState === 'playing';
    const viewportHeight = timedViewportHeight;
    const offsetMs = timedOffsetMs;
    if (!element) return;

    const previous = previousTimedNavigation;
    const sameTrackAndLayout = previous?.trackId === currentTrackId && previous.generation === layout.generation;
    if (
      sameTrackAndLayout
      && previous?.index === activeIndex
      && previous.viewport === element
      && previous.height === viewportHeight
    ) {
      // Same line: remember the clock state so a later normal advance is not mistaken for a seek.
      previous.jumpId = jumpId;
      previous.clockPlaying = clockPlaying;
      previous.offsetMs = offsetMs;
      return;
    }
    // A seek while playing (the clock jumped without a play/pause change) lands at once, like a track change.
    const seeked = previous !== null && previous.jumpId !== jumpId && previous.clockPlaying === clockPlaying;
    const kind = timedNavigationKind({
      sameTrackAndLayout: Boolean(sameTrackAndLayout && previous?.viewport === element && previous.height === viewportHeight),
      seeked,
      offsetChanged: previous !== null && previous.offsetMs !== offsetMs,
      playing: currentlyPlaying,
      previousIndex: previous?.index ?? -1,
      index: activeIndex,
      glideRunning: cueGlide !== null,
    });
    const cueChanged = previous === null || previous.index !== activeIndex || previous.trackId !== currentTrackId;
    const jumped = seeked || previous?.trackId !== currentTrackId;
    previousTimedNavigation = { trackId: currentTrackId, generation: layout.generation, index: activeIndex, viewport: element, height: viewportHeight, jumpId, clockPlaying, offsetMs };

    const frame = requestAnimationFrame(() => {
      // Browsing keeps the user's position until the first line change after the hold (a seek or track change: at once).
      const browse = browseCueAction({ browsing, cueChanged, jumped, userActive: userScrollActive() || browseScrolling, holdUntil: browseHoldUntil, now: performance.now() });
      if (browse === 'keep') return;
      if (browse === 'return') endBrowse();
      const reducedMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
      const targetTop = timedCueScrollTop(layout, activeIndex, viewportHeight, element.clientHeight);
      const plan = planTimedScroll({ kind, glideRunning: cueGlide !== null, animationMs, reducedMotion, distancePx: targetTop - element.scrollTop });
      if (plan === 'retarget') glideCueScroll(element, targetTop);
      else if (plan === 'rest') startCueScroll(element, targetTop, animationMs);
      else if (plan === 'instant') {
        stopCueScroll();
        element.scrollTo({ top: targetTop, behavior: 'instant' });
        refreshTimedWindow();
      }
    });
    return () => cancelAnimationFrame(frame);
  });

  $effect(() => {
    const element = timedViewport;
    if (!element) return;
    const onScrollEnd = () => {
      if (cueScrollFrame) return; // the cue tween's own frames; it corrects the center when it ends
      const shouldCorrectCenter = timedSmoothScrolling && !timedUserScrolling;
      timedSmoothScrolling = false;
      timedUserScrolling = false;
      if (userScrollResetTimer) clearTimeout(userScrollResetTimer);
      userScrollResetTimer = null;
      if (shouldCorrectCenter) correctTimedCenter();
      browseScrolling = false;
      noteBrowseScrollEnded();
    };
    // The browse play button is not a scroll: pressing it must neither stop the cue scroll nor start browsing.
    const fromBrowseButton = (event: Event) => event.target instanceof Element && event.target.closest('.lyric-browse-seek') !== null;
    const onUserScroll = (event: Event) => {
      if (fromBrowseButton(event)) return;
      if (event.type === 'pointerdown' && (event as PointerEvent).pointerType !== 'touch') pointerHeld = true;
      else if (event.type === 'touchstart') touchHeld = true;
      stopCueScroll();
      timedUserScrolling = true;
      if (userScrollResetTimer) clearTimeout(userScrollResetTimer);
      userScrollResetTimer = setTimeout(() => { timedUserScrolling = false; userScrollResetTimer = null; noteBrowseScrollEnded(); }, 300);
    };
    const onPointerRelease = () => {
      if (!pointerHeld) return;
      pointerHeld = false;
      noteBrowseScrollEnded();
    };
    const onTouchRelease = (event: TouchEvent) => {
      if (!touchHeld || event.touches.length > 0) return;
      touchHeld = false;
      noteBrowseScrollEnded();
    };
    // Without `scrollend` a momentum scroll cannot be told apart, so browsing then waits only for the input guard.
    const tracksScrollEnd = 'onscrollend' in element;
    const onScroll = () => {
      refreshTimedWindow();
      // Every scroll while browsing is the user's (or its momentum): the view's own scrolls run only when not browsing.
      if (!browsing && userScrollActive() && !cueGlide) browsing = true;
      if (!browsing) return;
      if (tracksScrollEnd) browseScrolling = true;
      browseHoldUntil = null; // a new scroll restarts the hold when it ends
      updateBrowseCentre(element);
    };
    // The wheel steps one line per notch (it cancels the default scroll, so it is not passive).
    const onWheel = (event: WheelEvent) => onTimedWheel(element, event);
    element.addEventListener('scroll', onScroll, { passive: true });
    element.addEventListener('scrollend', onScrollEnd);
    element.addEventListener('wheel', onWheel, { passive: false });
    element.addEventListener('pointerdown', onUserScroll, { passive: true });
    element.addEventListener('touchstart', onUserScroll, { passive: true });
    window.addEventListener('pointerup', onPointerRelease, { passive: true });
    window.addEventListener('pointercancel', onPointerRelease, { passive: true });
    window.addEventListener('touchend', onTouchRelease, { passive: true });
    window.addEventListener('touchcancel', onTouchRelease, { passive: true });
    return () => {
      element.removeEventListener('scroll', onScroll);
      element.removeEventListener('scrollend', onScrollEnd);
      element.removeEventListener('wheel', onWheel);
      element.removeEventListener('pointerdown', onUserScroll);
      element.removeEventListener('touchstart', onUserScroll);
      window.removeEventListener('pointerup', onPointerRelease);
      window.removeEventListener('pointercancel', onPointerRelease);
      window.removeEventListener('touchend', onTouchRelease);
      window.removeEventListener('touchcancel', onTouchRelease);
      if (userScrollResetTimer) clearTimeout(userScrollResetTimer);
      userScrollResetTimer = null;
      pointerHeld = false;
      touchHeld = false;
      untrack(() => endBrowse());
    };
  });

  // The per-track delay was changed elsewhere (the song details page resets it after saving imported lyrics
  // that already have it baked in): read it again for the shown track.
  $effect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void listen<{ trackId: string; delaySec: number }>(LYRICS_TIMING_OFFSET_EVENT, (event) => {
      const shown = untrack(() => trackId);
      if (shown && event.payload?.trackId === shown) {
        void loadLyricsTimingOffsetSec(shown).then((value) => { if (untrack(() => trackId) === shown) timingOffsetSec = value; });
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  // Tags were saved for the playing track: read its (possibly embedded) lyrics again.
  $effect(() => {
    // With the shell's controller the shell reloads it.
    if (sharedController) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void listen<string | null>('current-track-refreshed', (event) => {
      if (event.payload && event.payload === viewState.trackId) void controller.reload();
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  onDestroy(() => { stopCueScroll(); stopPlainGlide(); onStatusChange?.(null); if (!sharedController) controller.dispose(); rowObserver?.disconnect(); });

  function sourceLabel(lyrics: TrackLyrics): string {
    switch (lyrics.source) {
      case 'local': return tr('本機 LRC');
      case 'embedded': return tr('內嵌歌詞');
      case 'netease': return tr('網易雲');
      case 'qqmusic': return tr('QQ 音樂');
      case 'hanserlyrics': return lyricsProviderLabel('hanserlyrics', lyrics.providerName, tr);
      case 'manual': return tr('手動指定');
    }
  }

  function providerLabel(candidate: LyricsCandidate): string {
    return lyricsProviderLabel(candidate.provider, candidate.providerName, tr);
  }

  function formatCandidateDuration(durationMs: number | null): string {
    if (durationMs === null || !Number.isFinite(durationMs) || durationMs < 0) return tr('長度未知');
    const totalSeconds = Math.floor(durationMs / 1000);
    return `${Math.floor(totalSeconds / 60)}:${String(totalSeconds % 60).padStart(2, '0')}`;
  }

  function retry(): void {
    void controller.retry();
  }

  function searchAgain(): void {
    void controller.searchAgain();
  }

  function submitCandidateSearch(event?: Event): void {
    event?.preventDefault?.();
    // Typed text filters current results; submitting re-queries providers (optional query override), and the results
    // that come back are that query's answer, so the same text no longer filters them.
    submittedQuery = candidateQuery.trim();
    void controller.searchAgain({ query: candidateQuery.trim() || undefined });
  }

  function onCandidateQueryInput(event: Event): void {
    const target = event.currentTarget as HTMLInputElement;
    candidateQuery = target.value;
  }

  function cancelSearch(): void {
    controller.cancelSearch();
  }

  function dismissSelection(): void {
    candidateQuery = '';
    submittedQuery = '';
    controller.dismissSelection();
  }

  function removeLyrics(): void {
    candidateQuery = '';
    submittedQuery = '';
    void controller.removeLyrics();
  }

  function selectCandidate(candidateId: string): void {
    void controller.selectCandidate(candidateId);
  }

  function setTimingOffsetSec(next: number): void {
    const id = trackId;
    timingOffsetSec = clampLyricsTimingOffsetSec(next);
    // Stored in the library database; other lyric windows (taskbar lyrics) follow once it is written. Outside Tauri
    // there is nobody to tell.
    void saveLyricsTimingOffsetSec(id, next)
      .then((stored) => {
        if (untrack(() => trackId) === id) timingOffsetSec = stored;
        if (id) return emit(LYRICS_TIMING_OFFSET_EVENT, { trackId: id, delaySec: stored });
      })
      .catch(() => {});
  }

  function onTimingOffsetInput(event: Event): void {
    const target = event.currentTarget as HTMLInputElement;
    setTimingOffsetSec(lyricsShiftStoredSec(Number(target.value)));
  }

  function nudgeTimingOffset(deltaSec: number): void {
    // The panel works on the shown value (shown = −stored).
    setTimingOffsetSec(lyricsShiftStoredSec(timingShownSec + deltaSec));
  }

  function resetTimingOffset(): void {
    setTimingOffsetSec(0);
  }

  function handleTimingPanelOutsidePointerDown(event: PointerEvent): void {
    if (!timingPanelOpen || !(event.target instanceof Node)) return;
    if (timingPanelElement?.contains(event.target)) return;
    if (event.target instanceof Element && event.target.closest(`[aria-label="${tr('同步歌詞延遲調整')}"]`)) return;
    timingPanelOpen = false;
  }
</script>

<!-- The words of a karaoke line: the line itself and its still shadow copy share them (no whitespace between the spans). -->
{#snippet karaokeWordSpans(words: { t: string }[])}{#each wordTexts(words, null) as text, wordIndex (wordIndex)}<span class="lyric-word">{text}</span>{/each}{/snippet}

<svelte:window onpointerdown={handleTimingPanelOutsidePointerDown} />

<div
  bind:this={lyricsRoot}
  class="lyrics-view"
  data-testid="lyrics-view"
  data-track-id={viewState.trackId ?? ''}
  data-phase={viewState.phase}
  data-playing={isPlaying ? 'true' : 'false'}
  data-playback-state={effectivePlaybackState}
  data-line-gap={preferences.lineGapPx}
  data-text-effect={preferences.textEffect}
  data-active-cue-index={displayTimedIndex}
  data-current-cue-index={activeTimedIndex}
  data-layout-revision={layoutRevision}
  style={`--lyric-browse-opacity:${browseButtonOpacity(preferences.secondaryOpacityPercent)};--lyric-cue-ms:${cueAnimationDurationMs > 0 ? cueAnimationDurationMs : LYRIC_CUE_LEAD_MS}ms;--lyric-primary-font-size:${preferences.primaryFontSizePx}px;--lyric-auxiliary-font-size:${lyricsAuxiliaryFontSizePx(preferences)}px;--lyric-font-family:${lyricFontFamily};--lyric-primary-weight:${preferences.fontWeight};--lyric-auxiliary-weight:${lyricsAuxiliaryWeight(preferences.fontWeight)};--lyric-primary-line-height:${inkLineHeights.primary};--lyric-auxiliary-line-height:${inkLineHeights.auxiliary};--lyric-shadow-blur:${LYRIC_SHADOW_BLUR_PX}px;--lyric-glow-blur:${LYRIC_GLOW_BLUR_PX}px`}
>
  {#if preferences.textEffect === 'shadow'}
    <!-- The two drop-shadows of the shadow text effect without the text itself, for the still copy under the karaoke
         line: s1 = the tight shadow, s2 = the glow of (s1 + text), output = s2 under s1. -->
    <svg class="lyric-shadow-defs" width="0" height="0" aria-hidden="true" focusable="false">
      <filter id={shadowFilterId} x="-20%" y="-300%" width="140%" height="700%" color-interpolation-filters="sRGB">
        <feGaussianBlur in="SourceAlpha" stdDeviation={LYRIC_SHADOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA} result="a1" />
        <feFlood class="lyric-shadow-flood" flood-opacity="0.6" />
        <feComposite in2="a1" operator="in" result="s1" />
        <feMerge result="t1"><feMergeNode in="s1" /><feMergeNode in="SourceGraphic" /></feMerge>
        <feGaussianBlur in="t1" stdDeviation={LYRIC_GLOW_BLUR_PX * DROP_SHADOW_BLUR_TO_SIGMA} result="b2" />
        <feFlood class="lyric-shadow-flood" flood-opacity="0.38" />
        <feComposite in2="b2" operator="in" result="s2" />
        <feMerge><feMergeNode in="s2" /><feMergeNode in="s1" /></feMerge>
      </filter>
    </svg>
  {/if}
  {#if !trackId}
    <p class="lyrics-placeholder" role="status">{tr("播放歌曲後會在此顯示歌詞。")}</p>
  {:else if viewState.phase === 'loading' && !viewState.lyrics}
    <!-- Reading is fast: no text and no placeholder while loading. -->
  {:else}
    {#if timingPanelOpen && isTimed}
      <div bind:this={timingPanelElement} class="lyrics-timing-panel floating-surface" role="group" aria-label={tr("歌詞同步")} data-testid="lyrics-timing-panel">
        <div class="lyrics-timing-panel-header">
          <strong>{tr("歌詞同步")}</strong>
          <span class="lyrics-timing-value" data-testid="lyrics-timing-value">{formatLyricsTimingOffsetSec(timingShownSec)}</span>
          <button type="button" class="soft-button" onclick={resetTimingOffset}>{tr("重設")}</button>
        </div>
        <div class="lyrics-timing-controls">
          <button type="button" class="soft-button" aria-label={tr("歌詞同步減少 0.1 秒")} onclick={() => nudgeTimingOffset(-LYRICS_TIMING_OFFSET_STEP_SEC)}>−0.1</button>
          <input
            class="lyrics-timing-slider"
            type="range"
            min={LYRICS_TIMING_OFFSET_MIN_SEC}
            max={LYRICS_TIMING_OFFSET_MAX_SEC}
            step={LYRICS_TIMING_OFFSET_STEP_SEC}
            value={timingShownSec}
            aria-label={tr("歌詞同步秒數")}
            aria-valuemin={LYRICS_TIMING_OFFSET_MIN_SEC}
            aria-valuemax={LYRICS_TIMING_OFFSET_MAX_SEC}
            aria-valuenow={timingShownSec}
            oninput={onTimingOffsetInput}
          />
          <button type="button" class="soft-button" aria-label={tr("歌詞同步增加 0.1 秒")} onclick={() => nudgeTimingOffset(LYRICS_TIMING_OFFSET_STEP_SEC)}>+0.1</button>
        </div>
      </div>
    {/if}
    {#if viewState.lyrics && isTimed && !selectionUiOpen}
      <div
        class="lyrics-lines-viewport timed-lyrics-viewport"
        role="region"
        aria-label={tr("同步歌詞")}
        aria-live="off"
        bind:this={timedViewport}
        data-layout-frozen={layoutFrozen ? '' : undefined}
        style:--lyrics-frozen-width={frozenRowWidth(layoutFrozen, layoutWidth)}
        data-testid="timed-lyrics"
        data-rendered-count={timedRenderedRows.length}
        data-window-start={timedWindow.start}
        data-window-end={timedWindow.end}
        data-total-height={timedCanvasHeight}
      >
        <div class="lyrics-spacer lyrics-edge-spacer" data-edge-spacer="head" style={`height:${timedEdgePadding}px`} aria-hidden="true"></div>
        <div class="lyrics-spacer" data-virtual-spacer="before" style={`height:${timedWindow.beforeHeight}px`} aria-hidden="true"></div>
        {#each timedRenderedRows as timelineIndex (timelineIndex)}
          {@const row = timedLines[timelineIndex]}
          <div
            class="lyric-line"
            class:empty={timedLayout.heights[timelineIndex] === 0}
            class:active={timelineIndex === visibleActiveTimedIndex}
            data-lyric-index={row.index}
            data-timeline-index={timelineIndex}
            use:observeLyricRow={{ index: timelineIndex, generation: timedLayout.generation }}
            style={`--lyric-text-opacity:${getLyricLineOpacity(timelineIndex, visibleActiveTimedIndex, preferences.mainOpacityPercent, preferences.secondaryOpacityPercent)};--lyric-gap-after:${timedLayout.gaps[timelineIndex]}px`}
            aria-current={timelineIndex === visibleActiveTimedIndex ? 'true' : undefined}
          >
            {#if timelineIndex === browseButtonRow}
              {@const seekLabel = formatDuration(browseSeekPositionMs(row.startMs, timedOffsetMs))}
              <button
                type="button"
                class="lyric-browse-seek"
                data-swipe-ignore
                data-testid="lyric-browse-seek"
                aria-label={tr('從這句開始播放（{0}）', [seekLabel])}
                use:appTooltip={tr('從這句開始播放（{0}）', [seekLabel])}
                onclick={() => seekToBrowsedLine(timelineIndex)}
              >
                <IconPlayerPlay stroke={2} aria-hidden="true" />
              </button>
            {/if}
            {#if row.line.text?.trim()}
              {#if currentLineWords?.words && currentLineWords.index === timelineIndex}
                {#key currentLineWords.key}
                  <div class="lyric-primary-stack">
                    {#if preferences.textEffect === 'shadow'}<p class="lyric-primary lyric-primary-shadow" aria-hidden="true" style:filter={`url(#${shadowFilterId})`}><span class="lyric-karaoke-copy">{@render karaokeWordSpans(currentLineWords.words)}</span></p>{/if}
                    <p class="lyric-primary has-words" data-word-count={currentLineWords.words.length}><span class="lyric-karaoke" use:karaokeLine={{ words: currentLineWords.words, position: currentLineWords.position, offset: currentLineWords.offset, playing: currentLineWords.playing, timeline: currentLineWords.timeline, at: currentLineWords.at, run: currentLineWords.run }}>{@render karaokeWordSpans(currentLineWords.words)}</span></p>
                  </div>
                {/key}
              {:else}<p class="lyric-primary">{row.line.text}</p>{/if}
            {/if}
            {#if preferences.showRomanization && row.line.romanization?.trim()}
              {#if currentLineWords?.romanizationWords && currentLineWords.index === timelineIndex}
                {#key currentLineWords.key}
                  <p class="lyric-romanization has-words"><span class="lyric-karaoke" use:karaokeLine={{ words: currentLineWords.romanizationWords, position: currentLineWords.position, offset: currentLineWords.offset, playing: currentLineWords.playing, timeline: currentLineWords.timeline, at: currentLineWords.at, run: currentLineWords.run }}>{@render karaokeWordSpans(currentLineWords.romanizationWords)}</span></p>
                {/key}
              {:else}<p class="lyric-romanization">{row.line.romanization}</p>{/if}
            {/if}
            {#if preferences.showTranslation && row.line.translation?.trim()}<p class="lyric-translation">{row.line.translation}</p>{/if}
          </div>
        {/each}
        <div class="lyrics-spacer" data-virtual-spacer="after" style={`height:${timedWindow.afterHeight}px`} aria-hidden="true"></div>
        <div class="lyrics-spacer lyrics-edge-spacer" data-edge-spacer="tail" style={`height:${timedEdgePadding}px`} aria-hidden="true"></div>
      </div>
    {:else if viewState.lyrics && lines.length > 0 && !selectionUiOpen}
      <div
        class="lyrics-lines-viewport plain-lyrics-viewport"
        role="region"
        aria-label={tr("純歌詞，可捲動瀏覽")}
        aria-live="off"
        bind:this={plainViewport}
        data-layout-frozen={layoutFrozen ? '' : undefined}
        style:--lyrics-frozen-width={frozenRowWidth(layoutFrozen, layoutWidth)}
        data-testid="plain-lyrics"
        data-rendered-count={plainRenderedRows.length}
        data-window-start={plainWindow.start}
        data-window-end={plainWindow.end}
        data-total-height={plainTotalHeight}
      >
        <div class="lyrics-spacer" style={`height:${plainWindow.beforeHeight}px`} aria-hidden="true"></div>
        {#each plainRenderedRows as rowIndex (rowIndex)}
          {@const line = lines[rowIndex]}
          <div class="lyric-line plain-lyric-line" class:empty={plainLayout.heights[rowIndex] === 0} data-lyric-index={rowIndex} use:observeLyricRow={{ index: rowIndex, generation: plainLayout.generation }} style={`--lyric-gap-after:${plainLayout.gaps[rowIndex]}px`}>
            {#if line.text?.trim()}<p class="lyric-primary">{line.text}</p>{/if}
            {#if preferences.showRomanization && line.romanization?.trim()}<p class="lyric-romanization">{line.romanization}</p>{/if}
            {#if preferences.showTranslation && line.translation?.trim()}<p class="lyric-translation">{line.translation}</p>{/if}
          </div>
        {/each}
        <div class="lyrics-spacer" style={`height:${plainWindow.afterHeight}px`} aria-hidden="true"></div>
      </div>
    {:else if viewState.lyrics && !selectionUiOpen}
      <p class="lyrics-placeholder" role="status">{tr("這份歌詞沒有可顯示的文字。")}</p>
    {/if}

    {#if viewState.error}
      <div class="lyrics-message lyrics-error" role="alert">
        <span>{viewState.error}</span>
        {#if viewState.failedStage === 'load'}
          <button type="button" class="soft-button" onclick={retry}>{tr("重試讀取")}</button>
          <button type="button" class="soft-button" onclick={searchAgain}>{tr("線上搜尋")}</button>
        {:else if viewState.failedStage === 'selection'}
          <button type="button" class="soft-button" onclick={retry}>{tr("重試指定")}</button>
        {:else}
          <button type="button" class="soft-button" onclick={searchAgain}>{tr("重試搜尋")}</button>
        {/if}
      </div>
    {/if}

    {#if viewState.isSearching}
      <div class="lyrics-message lyrics-searching" role="status">
        <span>{tr("正在搜尋網易雲與 QQ 音樂歌詞…")}</span>
        <button type="button" class="soft-button" onclick={cancelSearch}>{tr("取消搜尋")}</button>
      </div>
    {:else if showCandidatePicker}
      <section class="lyrics-candidates" aria-label={tr("歌詞候選")} data-testid="lyrics-candidates">
        <form class="lyrics-candidates-search" onsubmit={submitCandidateSearch}>
          <input
            class="lyrics-candidates-search-input"
            type="search"
            value={candidateQuery}
            oninput={onCandidateQueryInput}
            placeholder={tr("搜尋歌詞關鍵字…")}
            aria-label={tr("搜尋歌詞關鍵字")}
            autocomplete="off"
            spellcheck="false"
            data-testid="lyrics-candidates-search"
          />
          <div class="lyrics-candidates-actions">
            <button type="submit" class="soft-button">{tr("搜尋")}</button>
            <button type="button" class="soft-button" data-testid="lyrics-remove" onclick={removeLyrics}>{tr("不再搜尋")}</button>
            <button type="button" class="soft-button" data-testid="lyrics-dismiss" onclick={dismissSelection}>{tr("關閉")}</button>
          </div>
        </form>
        <ul>
          {#each filteredCandidates as candidate (candidate.id)}
            {@const presentation = getCandidatePresentation(candidate)}
            <li class="lyrics-candidate">
              <div class="candidate-copy">
                <strong>{candidate.title}</strong>
                <span>{candidate.artist}{candidate.album ? ` · ${candidate.album}` : ''}</span>
                <small>{providerLabel(candidate)} {tr("· 分數")} {candidate.score.toFixed(2)} · {formatCandidateDuration(candidate.durationMs)} · {presentation.formatLabel}</small>
                {#if candidate.previewLines.length > 0}
                  <span class="candidate-preview">{candidate.previewLines.slice(0, 2).join(' / ')}</span>
                {:else if presentation.previewNotice}
                  <span class="candidate-preview-note" role="note">{presentation.previewNotice}</span>
                {/if}
                {#if candidate.reasons.length > 0}
                  <small>{candidate.reasons.join('；')}</small>
                {/if}
              </div>
              <button
                type="button"
                class="soft-button"
                disabled={viewState.selectingCandidateId !== null}
                onclick={() => selectCandidate(candidate.id)}
              >
                {viewState.selectingCandidateId === candidate.id ? tr('套用中…') : tr('選擇')}
              </button>
            </li>
          {:else}
            <li class="lyrics-candidate-empty" role="status">
              {#if viewState.candidates.length === 0}
                {tr("找不到符合的歌詞。可輸入關鍵字後再搜尋。")}
              {:else}
                {tr("沒有符合「{0}」的候選。", [candidateQuery.trim()])}
              {/if}
            </li>
          {/each}
          {#if viewState.hasMore}
            <li class="lyrics-load-more">
              <button
                type="button"
                class="soft-button"
                data-testid="lyrics-load-more"
                disabled={viewState.isLoadingMore}
                onclick={() => void controller.loadMore()}
              >
                {viewState.isLoadingMore ? tr('載入中…') : tr('載入更多歌詞')}
              </button>
            </li>
          {/if}
        </ul>
      </section>
    {/if}
  {/if}
</div>

<style>
  .lyrics-view {
    position: relative;
    display: flex;
    font-family: var(--lyric-font-family, inherit);
    min-width: 0;
    min-height: 0;
    flex: 1 1 auto;
    flex-direction: column;
    gap: 12px;
  }

  .lyrics-placeholder {
    display: grid;
    min-height: 150px;
    flex: 1 1 auto;
    place-items: center;
    margin: 0;
    color: var(--muted);
    font-size: var(--font-body);
    line-height: 1.7;
    text-align: center;
  }

  .lyrics-lines-viewport {
    position: relative;
    /* Rows and the column's other contents cannot invalidate (or be invalidated by) the rest of the page. */
    contain: layout paint;
    min-height: 168px;
    max-height: min(56vh, 620px);
    flex: 1 1 auto;
    /* Never scrolls sideways (rows wrap to the width). Hidden at all times, not only while frozen, so the freeze ending
       changes no scroller property (the scroll layer stays as it is; ADR 0036). */
    overflow-x: hidden;
    overflow-y: auto;
    overscroll-behavior: contain;
    -webkit-mask-image: linear-gradient(to bottom, transparent 0%, #000 24%, #000 76%, transparent 100%);
    mask-image: linear-gradient(to bottom, transparent 0%, #000 24%, #000 76%, transparent 100%);
    scrollbar-color: color-mix(in srgb, var(--accent) 42%, transparent) transparent;
    scrollbar-width: thin;
  }

  /* The cover is being zoomed: the rows keep the text layout of the last settled width and the narrowing column clips them
     (layout only; the viewport already clips sideways). */
  .lyrics-lines-viewport[data-layout-frozen] .lyric-line {
    width: var(--lyrics-frozen-width, 100%);
    max-width: none;
    flex-shrink: 0;
  }

  .lyrics-spacer {
    width: 1px;
    pointer-events: none;
  }

  .lyrics-edge-spacer {
    flex: 0 0 auto;
  }

  /* Shadow geometry shared by text-shadow/filter and row padding: each row's vertical padding equals the
     first (tight) shadow's blur radius, so at line spacing 0 neighbouring tight shadows just touch; the wider
     glow may overlap neighbours. The spacing setting adds on top.
     `--lyric-shadow-blur` / `--lyric-glow-blur` are written on `.lyrics-view` from LYRIC_SHADOW_BLUR_PX /
     LYRIC_GLOW_BLUR_PX (lyrics-window.js), which also give LYRICS_ROW_VERTICAL_PADDING_PX and the SVG filter. */

  .lyric-line {
    display: flex;
    box-sizing: border-box;
    width: 100%;
    height: auto;
    flex: 0 0 auto;
    flex-direction: column;
    justify-content: center;
    gap: var(--space-2);
    /* Visible so the glow is never hard-cut at the row edge (the viewport still clips/masks). */
    overflow: visible;
    padding: var(--lyric-shadow-blur) var(--space-8);
    margin-bottom: var(--lyric-gap-after, 0px);
    border-bottom: 0;
    color: var(--muted);
    transition: color var(--lyric-cue-ms) ease;
  }

  .lyric-line.active {
    color: var(--text);
    background: transparent;
  }

  /* Browse and seek (ADR 0029): the play button of the centre line while browsing sits in a gutter that every timed
     row always reserves on BOTH sides (symmetric, so centred text stays centred), so the button never covers text and
     rows never reflow when it appears. The rows are border-box, so their measured heights, the karaoke word widths and
     the cover-zoom frozen width all include the gutter as they are. The button is as tall and wide as one primary text
     line (the rows' own primary font size x line height, so it follows the 原文 size setting) and is centred on the
     whole row; the gutter is the button plus 1px on each side of it. */
  .timed-lyrics-viewport {
    --lyric-browse-button: calc(var(--lyric-primary-font-size, var(--font-body)) * var(--lyric-primary-line-height, 1.35));
    --lyric-browse-inset: 1px;
    --lyric-browse-gutter: calc(var(--lyric-browse-button) + 2 * var(--lyric-browse-inset));
  }

  .timed-lyrics-viewport .lyric-line {
    position: relative;
    padding-inline: var(--lyric-browse-gutter);
  }

  .lyric-browse-seek {
    position: absolute;
    z-index: 1;
    /* Centred on the whole row (the original with its translation / romanization); the row's vertical padding is
       symmetric, so this is the middle of its text. */
    top: 50%;
    left: var(--lyric-browse-inset);
    display: inline-flex;
    box-sizing: border-box;
    width: var(--lyric-browse-button);
    height: var(--lyric-browse-button);
    align-items: center;
    justify-content: center;
    padding: 0;
    border: 0;
    border-radius: 6px;
    color: var(--accent);
    background: transparent;
    line-height: 1;
    cursor: pointer;
    transform: translateY(-50%);
    /* The Now Playing 次要透明度; hover and focus feedback leave it as it is. */
    opacity: var(--lyric-browse-opacity, 0.5);
    animation: lyric-browse-seek-in 200ms ease-out;
  }

  /* The icon fills the button; its stroke is in the icon's own units, so it scales with the size. */
  .lyric-browse-seek :global(svg) {
    width: 100%;
    height: 100%;
  }

  .lyric-browse-seek:hover {
    background: rgba(var(--text-rgb), 0.1);
  }

  .lyric-browse-seek:focus-visible {
    outline-offset: -1px;
  }

  /* No `to`: the fade ends at the button's own opacity (`--lyric-browse-opacity`). */
  @keyframes lyric-browse-seek-in {
    from { opacity: 0; }
  }

  @media (prefers-reduced-motion: reduce) {
    .lyric-browse-seek {
      animation: none;
    }
  }

  .lyric-line.empty {
    height: 0;
    min-height: 0;
    padding: 0;
    margin: 0;
    border: 0;
  }


  .lyrics-view[data-text-effect='shadow'] .lyric-translation,
  .lyrics-view[data-text-effect='shadow'] .lyric-romanization {
    text-shadow:
      0 0 var(--lyric-shadow-blur) rgba(var(--text-inverse-rgb), 0.6),
      0 0 var(--lyric-glow-blur) rgba(var(--text-inverse-rgb), 0.38);
  }

  /* The primary line must clip (2-line clamp; later lines are still painted), and a text-shadow would be
     clipped with it. A filter is applied after the element's own overflow clip, so the same shadow drawn
     as drop-shadow fades out naturally past the clamped box. */
  .lyrics-view[data-text-effect='shadow'] .lyric-primary {
    text-shadow: none;
    filter:
      drop-shadow(0 0 var(--lyric-shadow-blur) rgba(var(--text-inverse-rgb), 0.6))
      drop-shadow(0 0 var(--lyric-glow-blur) rgba(var(--text-inverse-rgb), 0.38));
  }

  /* A filter on the karaoke line would recompute both shadows on every frame of its animation. So its shadow comes
     from a still copy of the text under it (`.lyric-primary-shadow`, whose inline filter is the SVG filter above: the
     same two shadows without the text), and the animated line has no filter. A filtered element is painted with the
     stacking contexts, above plain text, so the line is one too (`.has-words` below) and, coming later, covers the copy. */
  .lyrics-view[data-text-effect='shadow'] .lyric-primary.has-words {
    filter: none;
  }

  .lyric-shadow-defs {
    position: absolute;
    pointer-events: none;
  }

  .lyric-shadow-flood {
    flood-color: rgb(var(--text-inverse-rgb));
  }

  .lyrics-view[data-text-effect='stroke'] .lyric-primary,
  .lyrics-view[data-text-effect='stroke'] .lyric-translation,
  .lyrics-view[data-text-effect='stroke'] .lyric-romanization {
    text-shadow: none;
    -webkit-text-stroke: 0.08em rgba(var(--text-inverse-rgb), 0.5);
    paint-order: stroke fill;
  }

  /* The primary line is clipped to its own box at the measured ink height, with no room beyond the descenders; the
     outline reaches half its width (0.04em) past the glyphs and the bottoms of y, j, g and q were cut. Give the clip box
     that room as padding and take it back with a negative margin, so the layout does not move. */
  .lyrics-view[data-text-effect='stroke'] .lyric-primary {
    padding-block: 0.06em;
    margin-block: -0.06em;
  }

  .lyrics-view[data-text-effect='none'] .lyric-primary,
  .lyrics-view[data-text-effect='none'] .lyric-translation,
  .lyrics-view[data-text-effect='none'] .lyric-romanization {
    text-shadow: none;
    -webkit-text-stroke: 0;
  }

  /* No line limit (user decision): a long primary line wraps onto as many lines as it needs and is shown in full. */
  .lyric-primary {
    display: block;
    box-sizing: border-box;
    min-width: 0;
    flex: 0 1 auto;
    margin: 0;
    overflow: hidden;
    color: inherit;
    font-size: var(--lyric-primary-font-size, var(--font-body));
    font-weight: var(--lyric-primary-weight, 500);
    /* Measured ink fit (ascenders + descenders, no extra leading); vertical room comes from the shadow padding. */
    line-height: var(--lyric-primary-line-height, 1.35);
    text-align: center;
    opacity: var(--lyric-text-opacity, 1);
    transition: opacity var(--lyric-cue-ms) ease;
  }

  /* The karaoke line and, in shadow mode, its still shadow copy share one grid cell, so both have the same box and wrap
     the same way with no script. The stack takes the line's place in the row and carries the line's opacity, so a
     translucent line fades as one group instead of showing the shadow through the text. */
  .lyric-primary-stack {
    display: grid;
    box-sizing: border-box;
    min-width: 0;
    flex: 0 1 auto;
    grid-template-columns: minmax(0, 1fr);
    opacity: var(--lyric-text-opacity, 1);
    transition: opacity var(--lyric-cue-ms) ease;
  }

  .lyric-primary-stack > .lyric-primary {
    grid-area: 1 / 1;
    opacity: 1;
    transition: none;
  }

  .lyric-primary-shadow {
    pointer-events: none;
    user-select: none;
  }

  /* Word highlight (ADR 0041 D8), karaoke style: ONE accent edge per line, drawn by the compositor alone. The line's
     words sit in one inline span (`.lyric-karaoke`, plain text, in the flow); `karaokeLine` adds `.lyric-karaoke-layers`
     over the line: per visual row a text-colour window and an accent window, each a clipping box holding a still copy
     of the text. A window is translated along its row and its copy by the opposite amount, so the glyphs stay still
     and only the window's border travels. The borders are soft by a still mask as wide as the band
     (`--lyric-karaoke-band` = 2 x `--lyric-line-edge`, written by `karaokeLine`), complementary in the two layers, and
     the accent layer is added to the text-colour one (`plus-lighter` inside the isolated group): each pixel is
     accent x m + text x (1 - m), so glyph edges are not drawn twice. The copies are painted like the old gradient
     line (transparent fill, a plain background clipped to the glyphs) and keep the word spans, so they match the
     line's own glyphs; the outline (`-webkit-text-stroke`) is inherited by both copies and adds up the same way. */
  .lyric-karaoke {
    --lyric-line-edge: 0.15em;
  }

  /* The line holds the layers and is a stacking context: it paints above the filtered shadow copy before it. */
  .has-words {
    position: relative;
    isolation: isolate;
  }

  /* Shown from the first word's start on (an opacity animation with fill forwards, `karaokeLine`); before it the
     line's plain text shows. */
  :global(.lyric-karaoke-layers) {
    position: absolute;
    inset: 0;
    display: block;
    opacity: 0;
    pointer-events: none;
    user-select: none;
  }

  :global(.lyric-karaoke-box) {
    position: absolute;
    display: block;
    margin: 0;
  }

  /* Only the line's text-shadow (the romanization in shadow mode): nothing else of this copy is painted. */
  :global(.lyric-karaoke-under) {
    color: transparent;
    -webkit-text-stroke-color: transparent;
  }

  /* The windows travel up to a row's width past the line: clipped here, so they never add scrollable overflow. */
  :global(.lyric-karaoke-group) {
    position: absolute;
    inset: 0;
    display: block;
    overflow: clip;
    overflow-clip-margin: 0.5em;
    isolation: isolate;
    text-shadow: none;
  }

  :global(.lyric-karaoke-layer) {
    position: absolute;
    inset: 0;
    display: block;
  }

  :global(.lyric-karaoke-accent) {
    mix-blend-mode: plus-lighter;
    --lyric-karaoke-ink: var(--accent);
  }

  :global(.lyric-karaoke-window) {
    position: absolute;
    display: block;
    overflow: hidden;
    will-change: transform;
  }

  :global(.lyric-karaoke-base > .lyric-karaoke-window) {
    -webkit-mask-image: linear-gradient(to right, transparent 0, #000 var(--lyric-karaoke-band));
    mask-image: linear-gradient(to right, transparent 0, #000 var(--lyric-karaoke-band));
  }

  :global(.lyric-karaoke-accent > .lyric-karaoke-window) {
    -webkit-mask-image: linear-gradient(to left, transparent 0, #000 var(--lyric-karaoke-band));
    mask-image: linear-gradient(to left, transparent 0, #000 var(--lyric-karaoke-band));
  }

  :global(.lyric-karaoke-still) {
    will-change: transform;
  }

  /* Also the still shadow copy of the primary line: the same glyph edges as the copies above. */
  :global(.lyric-karaoke-copy) {
    color: transparent;
    background-image: linear-gradient(var(--lyric-karaoke-ink, var(--text)), var(--lyric-karaoke-ink, var(--text)));
    -webkit-background-clip: text;
    background-clip: text;
    -webkit-box-decoration-break: slice;
    box-decoration-break: slice;
  }

  /* Reduced motion: no sweep (the curve steps at each word start, `karaokeLineAnimation`) and a hard edge,
     so each word turns wholly accent when it starts and stays accent. */
  @media (prefers-reduced-motion: reduce) {
    .lyric-karaoke {
      --lyric-line-edge: 0em;
    }
  }

  .lyric-translation,
  .lyric-romanization {
    display: block;
    box-sizing: border-box;
    min-width: 0;
    max-height: none;
    flex: 0 1 auto;
    margin: 0;
    overflow: visible;
    color: var(--muted);
    font-size: var(--lyric-auxiliary-font-size, var(--font-caption));
    font-weight: var(--lyric-auxiliary-weight, 500);
    line-height: var(--lyric-auxiliary-line-height, 1.35);
    white-space: normal;
    overflow-wrap: anywhere;
    word-break: break-word;
    text-overflow: clip;
    text-align: center;
    opacity: var(--lyric-text-opacity, 1);
    transition: opacity var(--lyric-cue-ms) ease;
  }

  .lyrics-message {
    display: flex;
    min-width: 0;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-8);
    color: var(--muted);
    font-size: var(--font-caption);
  }

  .lyrics-error {
    color: var(--status-danger, #ff8b88);
  }

  .lyrics-view :global(.soft-button) {
    flex: 0 0 auto;
  }

  .lyrics-candidates {
    display: flex;
    box-sizing: border-box;
    min-height: 0;
    flex: 1 1 auto;
    flex-direction: column;
    gap: var(--space-8);
    overflow: hidden;
    max-height: min(50vh, 480px);
    border: 0;
    background: transparent;
  }

  .lyrics-candidates-search {
    display: flex;
    min-width: 0;
    flex: 0 0 auto;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-8);
  }

  .lyrics-candidates-actions {
    display: flex;
    flex: 0 0 auto;
    align-items: center;
    justify-content: flex-end;
    margin-left: auto;
    gap: 6px;
  }

  .lyrics-candidates-search-input {
    box-sizing: border-box;
    min-width: 0;
    flex: 1 1 180px;
    min-height: 34px;
    padding: 0 11px;
    border: 1px solid rgba(var(--text-rgb), 0.18);
    border-radius: 10px;
    color: var(--text);
    background: transparent;
    font: inherit;
    font-size: var(--font-caption);
  }

  .lyrics-candidates-search-input::placeholder {
    color: var(--muted);
  }

  /*
   * .lyrics-candidates (and .now-playing-lyrics) clip overflow so the list can scroll inside a
   * cover-height panel. An outset focus ring would be cut off at the panel edge, so draw it inset.
   */
  .lyrics-candidates-search-input:focus-visible {
    border-color: var(--accent);
    outline: var(--focus-ring);
    outline-offset: -2px;
  }

  .lyrics-candidates :global(.soft-button:focus-visible) {
    outline-offset: -2px;
  }

  .lyrics-candidates ul {
    display: grid;
    min-height: 0;
    flex: 1 1 auto;
    gap: var(--space-8);
    margin: 0;
    padding: 0 0 var(--space-4);
    overflow: auto;
    overscroll-behavior: contain;
    list-style: none;
    scrollbar-color: color-mix(in srgb, var(--accent) 42%, transparent) transparent;
    scrollbar-width: thin;
  }

  .lyrics-load-more {
    display: flex;
    justify-content: center;
    padding: var(--space-8) 0 var(--space-4);
    list-style: none;
  }

  .lyrics-candidate-empty {
    padding: var(--space-16) var(--space-8);
    color: var(--muted);
    font-size: var(--font-title);
    line-height: 1.6;
    text-align: center;
    list-style: none;
  }

  .lyrics-candidate {
    display: flex;
    min-width: 0;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-8);
    padding: var(--space-8);
    border: 1px solid rgba(var(--text-rgb), 0.14);
    border-radius: 8px;
    background: transparent;
  }

  .candidate-copy {
    display: grid;
    min-width: 0;
    gap: var(--space-4);
  }

  .candidate-copy strong,
  .candidate-copy span,
  .candidate-copy small {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .candidate-copy strong {
    color: var(--text);
    font-size: var(--font-title);
    line-height: 1.35;
  }

  .candidate-copy span,
  .candidate-copy small {
    color: var(--muted);
    font-size: var(--font-body);
    line-height: 1.4;
  }

  .candidate-preview {
    color: var(--text-soft) !important;
  }

  .candidate-preview-note {
    color: var(--muted);
    font-size: var(--font-body);
    line-height: 1.5;
  }

  .lyrics-timing-panel {
    position: absolute;
    z-index: 3;
    top: 0;
    right: 0;
    left: 0;
    display: grid;
    gap: var(--space-8);
    padding: var(--space-8) var(--space-8) var(--space-8);
  }

  .lyrics-timing-panel-header {
    display: flex;
    min-width: 0;
    align-items: center;
    gap: var(--space-8);
  }

  .lyrics-timing-panel-header strong {
    color: var(--text-soft);
    font-size: var(--font-caption);
    font-weight: 600;
  }

  .lyrics-timing-value {
    margin-right: auto;
    color: var(--text);
    font-size: var(--font-body);
    font-variant-numeric: tabular-nums;
  }

  .lyrics-timing-controls {
    display: flex;
    min-width: 0;
    align-items: center;
    gap: var(--space-8);
  }

  .lyrics-timing-slider {
    min-width: 0;
    flex: 1 1 auto;
    accent-color: var(--accent);
  }

  @media (max-width: 560px) {
    .lyrics-candidate {
      align-items: flex-start;
    }

    .lyrics-timing-controls {
      flex-wrap: wrap;
    }
  }
</style>
