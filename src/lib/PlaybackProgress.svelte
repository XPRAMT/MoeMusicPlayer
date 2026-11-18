<script lang="ts">
  import { untrack } from 'svelte';
  import { tr } from './i18n.js';
  import { formatDuration } from './format';
  import {
    clampPlaybackPosition,
    isPlaybackSeekableDuration,
    playbackSeekDisplayPosition,
    shouldReleasePlaybackSeekDraft,
  } from './playback-scrubber';
  import { playbackSeekKeyStepMs } from './shortcuts.js';
  import { progressRun, type ProgressMotion } from './progress-run.js';
  import { bufferingCueVisible, msUntilBufferingPulse, nextBufferingPulse } from './buffering-cue.js';
  import type { TimelineStyle } from './ipc';
  import {
    estimatePlaybackPosition,
    msUntilPlaybackPosition,
    playbackProgressRun,
    type PlaybackClock,
    type PlaybackProgressRun,
  } from './playback-clock';

  let {
    positionMs = 0,
    durationMs = null,
    trackId = null,
    canControl = false,
    isSending = false,
    timelineStyle = 'edge',
    clock = null,
    playbackState = null,
    onSeek,
  }: {
    positionMs: number;
    durationMs: number | null;
    trackId: string | null;
    canControl: boolean;
    isSending: boolean;
    timelineStyle?: TimelineStyle;
    /** Playback clock (ADR 0028). Without it the bar shows `positionMs` as is. */
    clock?: PlaybackClock | null;
    /** Snapshot state; `buffering` pulses the thumb (the only buffering cue). */
    playbackState?: string | null;
    onSeek: (positionMs: number) => boolean | void | Promise<boolean | void>;
  } = $props();

  let draftPositionMs = $state<number | null>(null);
  let draftTrackId = $state<string | null>(null);
  let seekBaselineMs = $state<number | null>(null);
  let seekSettled = $state(false);
  let pointerActive = false;
  let seekInFlight = false;

  // The elapsed time text is re-read once per whole second (secondTick); the bar itself runs as a CSS animation.
  let secondTick = $state(0);
  const clockPositionMs = $derived.by(() => {
    secondTick;
    return clock ? estimatePlaybackPosition(clock, performance.now()) : positionMs;
  });
  $effect(() => {
    secondTick;
    const current = clock;
    if (!current?.playing) return;
    const now = performance.now();
    const wait = msUntilPlaybackPosition(current, now, (Math.floor(estimatePlaybackPosition(current, now) / 1000) + 1) * 1000);
    if (wait === null) return;
    const timer = setTimeout(() => { secondTick += 1; }, wait + 5);
    return () => clearTimeout(timer);
  });
  // Buffering pulse: starts once `buffering` has been seen continuously for BUFFERING_PULSE_DELAY_MS (one timer from
  // the first sight, cancelled when the state changes; the shell samples every 100 ms meanwhile). Once buffering ends it
  // stops only at the end of the running cycle (animationiteration), so a started cycle always completes, and buffering
  // again during that cycle carries on. The pulse is a CSS animation on `.progress-thumb` (app.css); no per-frame JS.
  const buffering = $derived(bufferingCueVisible(playbackState));
  let bufferingLongEnough = $state(false);
  $effect(() => {
    if (!buffering) {
      bufferingLongEnough = false;
      return;
    }
    const since = performance.now();
    const timer = setTimeout(() => {
      bufferingLongEnough = true;
    }, msUntilBufferingPulse('buffering', since, since) ?? 0);
    return () => clearTimeout(timer);
  });
  let pulsing = $state(false);
  $effect(() => {
    const start = bufferingLongEnough;
    const reducedMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    untrack(() => {
      pulsing = nextBufferingPulse(pulsing, { type: 'state', buffering: start, reducedMotion });
    });
  });
  function handlePulseCycleEnd(event: AnimationEvent): void {
    if (event.animationName !== 'progress-thumb-buffering') return;
    pulsing = nextBufferingPulse(pulsing, { type: 'cycle-end', buffering });
  }
  const hasDraft = $derived(draftTrackId === trackId && draftPositionMs !== null);
  const displayedPositionMs = $derived(
    playbackSeekDisplayPosition(
      clockPositionMs,
      durationMs,
      draftTrackId === trackId ? draftPositionMs : null,
    ),
  );
  const progressPercent = $derived(
    durationMs != null && durationMs > 0
      ? Math.min(100, Math.max(0, (displayedPositionMs / durationMs) * 100))
      : 0,
  );
  // Compositor run of the bar (progress-run.js): from the current ratio to 1 in the remaining time, transform
  // only, so it costs no style, layout or paint work per frame. It restarts from the current estimate when the clock
  // jumps (a seek or track change sent here, a new track, a deviation over JUMP_DEVIATION_MS), holds or resumes (the
  // play state), starts a smooth correction (`convergeId`) or a drag ends; the clock itself never moves back or skips
  // otherwise (ADR 0028). While a correction runs the run has two parts (`via`): at the clock's converging rate until
  // `convergeUntil`, then at rate 1, so the thumb stays on the clock and never jumps when the run is restarted later.
  // `run.name` alternates so that a restart at identical numbers is still a change. It moves in half device pixel
  // steps of the track, the thumb and the band at the same instants (ADR 0028).
  let run = $state<PlaybackProgressRun & { name: string; at: number }>({ ratio: 0, remainingMs: null, via: null, name: 'playback-progress-run-a', at: 0 });
  $effect(() => {
    const current = clock;
    current?.jumpId;
    current?.playing;
    // A smooth correction restarts the run with the converging rate (ADR 0028); an ignored sample changes nothing.
    current?.convergeId;
    if (hasDraft) return;
    // The run starts at the instant its ratio was computed (`at`), not when the animation gets its first frame.
    const at = performance.now();
    const next = playbackProgressRun(current, at);
    const name = untrack(() => run.name) === 'playback-progress-run-a' ? 'playback-progress-run-b' : 'playback-progress-run-a';
    run = { ...next, name, at };
  });
  const progressMotion = $derived.by((): ProgressMotion => {
    if (hasDraft || !clock || durationMs == null || durationMs <= 0 || durationMs !== clock.durationMs) {
      return { ratio: progressPercent / 100, remainingMs: null, key: 'parked' };
    }
    if (run.remainingMs === null) return { ratio: run.ratio, remainingMs: null, key: 'parked' };
    const via = run.via ? { ratio: run.via.ratio, ms: Math.round(run.via.ms) } : null;
    return { ratio: run.ratio, remainingMs: Math.round(run.remainingMs), key: run.name, via, at: run.at };
  });
  const seekEnabled = $derived(canControl && trackId !== null && isPlaybackSeekableDuration(durationMs));
  // Keep the range input enabled while non-seek commands are busy so :disabled opacity does not flash the timeline.

  function discardSeekDraft(): void {
    pointerActive = false;
    draftPositionMs = null;
    draftTrackId = null;
    seekBaselineMs = null;
    seekSettled = false;
  }

  $effect(() => {
    if (draftTrackId !== null && draftTrackId !== trackId) {
      discardSeekDraft();
      return;
    }
    if (shouldReleasePlaybackSeekDraft(positionMs, draftPositionMs, pointerActive, seekSettled, seekBaselineMs)) {
      draftPositionMs = null;
      draftTrackId = null;
      seekBaselineMs = null;
      seekSettled = false;
    }
  });

  function beginPointerSeek(): void {
    if (!seekEnabled || isSending) return;
    pointerActive = true;
    draftTrackId = trackId;
  }

  function updateDraft(event: Event): void {
    if (!seekEnabled || isSending) return;
    const value = Number((event.currentTarget as HTMLInputElement).value);
    if (!pointerActive) {
      draftTrackId = trackId;
      draftPositionMs = displayedPositionMs;
    }
    draftPositionMs = clampPlaybackPosition(value, durationMs);
  }

  function commitDraft(): void {
    if (draftPositionMs === null) return;
    if (draftTrackId !== trackId) {
      discardSeekDraft();
      return;
    }
    const requestedPositionMs = draftPositionMs;
    pointerActive = false;
    if (!seekEnabled || requestedPositionMs === positionMs) {
      discardSeekDraft();
      return;
    }
    if (isSending || seekInFlight) return;
    seekBaselineMs = positionMs;
    seekSettled = false;
    seekInFlight = true;
    void Promise.resolve(onSeek(requestedPositionMs)).then((accepted) => {
      seekInFlight = false;
      if (pointerActive || draftPositionMs !== requestedPositionMs) return;
      if (accepted === false) {
        discardSeekDraft();
        return;
      }
      seekSettled = true;
    });
  }

  function cancelDraft(): void {
    if (!pointerActive) return;
    pointerActive = false;
    draftPositionMs = null;
    draftTrackId = null;
  }

  // Arrow / Page keys on the focused bar: the native range step is 1 ms and starts from the once-a-second text
  // position, so it would seek slightly backwards. Seek from the live clock instead (bound shortcuts run first and
  // already called preventDefault). Home/End stay native (absolute).
  function handleSeekKeydown(event: KeyboardEvent): void {
    if (event.defaultPrevented) return;
    const step = playbackSeekKeyStepMs(event.key);
    if (step === null) return;
    event.preventDefault();
    if (event.repeat || !seekEnabled || isSending || seekInFlight) return;
    const now = clock ? estimatePlaybackPosition(clock, performance.now()) : positionMs;
    void onSeek(clampPlaybackPosition(now + step, durationMs));
  }

  function finishPointerSeek(): void {
    if (pointerActive) commitDraft();
  }
</script>

<svelte:window onpointerup={finishPointerSeek} onpointercancel={cancelDraft} />

<div class="progress-row" data-timeline-style={timelineStyle} data-buffering={pulsing ? 'true' : undefined}>
  <span class="progress-time progress-time-elapsed">{formatDuration(displayedPositionMs)}</span>
  <div class="progress-hit" use:progressRun={progressMotion}>
    <div class="progress-track" aria-hidden="true"><div class="progress-band"></div></div>
    <input
      class="progress-slider"
      type="range"
      min="0"
      max={Math.max(1, durationMs ?? 0)}
      value={displayedPositionMs}
      aria-label={tr("播放進度")}
      disabled={!seekEnabled}
      onpointerdown={beginPointerSeek}
      onkeydown={handleSeekKeydown}
      oninput={updateDraft}
      onchange={commitDraft}
      onblur={commitDraft}
    />
    <div class="progress-thumb-rail" aria-hidden="true"><div class="progress-thumb-mover"><span class="progress-thumb" onanimationiteration={handlePulseCycleEnd}></span></div></div>
  </div>
  <span class="progress-time progress-time-duration">{formatDuration(durationMs)}</span>
</div>
