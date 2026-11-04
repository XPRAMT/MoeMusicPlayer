<script lang="ts">
  // The "MilkDrop presets" effect style (ADR 0058): community MilkDrop presets drawn by Butterchurn (MIT) on its own
  // canvas, fixed over the whole window behind every now-playing control (same stacking as NowPlayingVisualizer). This
  // component is mounted only while `settings.style` is `milkdrop`; the engine bundle is loaded on the first activation.
  // Butterchurn takes the canvas over (a WebGL 2 context, opaque), so this canvas is never shared with the other styles
  // and the opacity setting is the canvas's CSS opacity. Each frame: one `visualizer_waveform` call (skipped, never
  // queued, while the previous one is open), the engine draws with the last waveform that arrived.
  // Runs (and asks Rust for waveforms) only while the effect is enabled, the overlay is open, the
  // window is visible (paused playback keeps it running on silence) and there is a preset to show; otherwise the rAF loop is stopped.
  import { onDestroy, onMount, untrack } from 'svelte';
  import {
    getVisualizerWaveform,
    readMilkdropPreset,
    setVisualizerActive,
    type VisualizerSettings,
  } from './ipc';
  import {
    createMilkdropCurrentReporter,
    createMilkdropCycleState,
    createMilkdropPaceState,
    isMilkdropActive,
    isMilkdropWaveformSilent,
    milkdropFrameSeconds,
    milkdropPace,
    milkdropRenderSize,
    parseMilkdropPreset,
    resolveButterchurn,
    resolveButterchurnExtraImages,
    splitMilkdropWaveform,
    stepMilkdropCycle,
  } from './milkdrop-engine.js';

  /** The Butterchurn visualizer object (no type declarations; only these members are used). */
  type Engine = {
    loadPreset: (preset: unknown, blendSeconds: number) => void;
    loadExtraImages: (images: unknown) => void;
    setRendererSize: (width: number, height: number, options?: Record<string, unknown>) => void;
    render: (options: { audioLevels: ReturnType<typeof splitMilkdropWaveform>; elapsedTime: number }) => void;
  };

  let { open, settings, installed, preview, jump, onunavailable, oncurrent }: {
    open: boolean;
    settings: VisualizerSettings;
    /** The names of the installed presets (App keeps the list; the library changes it). */
    installed: string[];
    /** The preset the library is previewing (temporary, not a setting); it replaces the cycle while set. */
    preview: { name: string; json: string } | null;
    /** A one-shot request from the library (cycle mode): show this installed preset now and restart the cycle clock; each `id` is used once. */
    jump: { name: string; id: number } | null;
    /** Why nothing can be drawn (`webgl2`, `context-lost`, `engine`), or null again. */
    onunavailable: (reason: string | null) => void;
    /** The preset being RENDERED: its name (`preview: true` for the library's temporary preview), or null when nothing is shown. Called only when it changes. */
    oncurrent: (name: string | null, options: { preview: boolean }) => void;
  } = $props();

  const reportCurrent = createMilkdropCurrentReporter((name, options) => oncurrent(name, options));

  let canvas = $state<HTMLCanvasElement | undefined>();
  let documentVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  let drawable = $state(true);
  /** Presets that failed to read or parse; they are left out of the cycle. */
  let broken = $state<string[]>([]);

  const values = $derived(settings.milkdrop);
  const usable = $derived(installed.filter((name) => !broken.includes(name)));
  const hasPreset = $derived(
    preview !== null || (values.presetMode === 'fixed' ? values.fixedPreset !== null && usable.includes(values.fixedPreset) : usable.length > 0),
  );
  const active = $derived(isMilkdropActive({
    enabled: settings.enabled,
    style: settings.style,
    overlayOpen: open,
    documentVisible,
    drawable,
    hasPreset,
  }));

  function unavailable(reason: string | null): void {
    drawable = reason === null;
    onunavailable(reason);
  }

  // ---- Size: measured on resize only ----
  let cssSize = { width: 0, height: 0, dpr: 1 };
  let sizeDirty = true;
  let lastResizeAt = 0;
  let shownSize = { width: 0, height: 0 };

  function measure(): void {
    cssSize = { width: window.innerWidth, height: window.innerHeight, dpr: window.devicePixelRatio || 1 };
    sizeDirty = true;
    lastResizeAt = performance.now();
  }

  function applySize(): void {
    if (!engine || !canvas) return;
    const { width, height } = milkdropRenderSize(cssSize.width, cssSize.height, cssSize.dpr);
    sizeDirty = false;
    if (width === shownSize.width && height === shownSize.height) return;
    shownSize = { width, height };
    canvas.width = width;
    canvas.height = height;
    engine.setRendererSize(width, height, { pixelRatio: 1 });
  }

  // ---- The engine ----
  let engine: Engine | null = null;
  let creating = false;
  let destroyed = false;

  async function createEngine(): Promise<void> {
    if (engine || creating || !canvas) return;
    creating = true;
    try {
      const [core, extra] = await Promise.all([
        import('butterchurn'),
        import('butterchurn/lib/butterchurnExtraImages.min.js').catch(() => null),
      ]);
      if (destroyed || !canvas) return;
      const factory = resolveButterchurn(core);
      if (!factory) { unavailable('engine'); return; }
      measure();
      const { width, height } = milkdropRenderSize(cssSize.width, cssSize.height, cssSize.dpr);
      canvas.width = width;
      canvas.height = height;
      shownSize = { width, height };
      // No audio context: the waveform comes from Rust through \`render\`; the engine only reads the sample rate (44.1 kHz).
      const created = factory.createVisualizer(null, canvas, { width, height, pixelRatio: 1, textureRatio: 1 }) as Engine;
      const images = extra ? resolveButterchurnExtraImages(extra) : null;
      if (images) created.loadExtraImages(images);
      engine = created;
      sizeDirty = false;
      cycle = createMilkdropCycleState();
      appliedPreview = null;
      if (active) startLoop();
    } catch (error) {
      console.warn('[milkdrop] engine setup failed', error);
      engine = null;
      unavailable('webgl2');
    } finally {
      creating = false;
    }
  }

  function dropEngine(): void {
    engine = null;
    shownSize = { width: 0, height: 0 };
  }

  function handleContextLost(event: Event): void {
    event.preventDefault();
    stopLoop();
    dropEngine();
    unavailable('context-lost');
  }

  function handleContextRestored(): void {
    // A restored context has lost every resource: the next start builds a new engine on it.
    dropEngine();
    unavailable(null);
  }

  // ---- Which preset is shown ----
  let cycle = createMilkdropCycleState();
  let appliedPreview: string | null = null;
  /** The last jump request seen (a request present at mount is old and is not replayed). */
  let handledJumpId = untrack(() => jump?.id ?? 0);
  /** Bumped by every load request; an answer for an older request is dropped. */
  let loadToken = 0;

  function applyPreset(json: string, blendSeconds: number): boolean {
    const parsed = parseMilkdropPreset(json);
    if (!parsed || !engine) return false;
    try {
      // The blend runs on the engine's clock, which the pace slows: scale it so it still takes `blendSeconds` of real time.
      engine.loadPreset(parsed, blendSeconds * pace.timeScale);
      return true;
    } catch (error) {
      console.warn('[milkdrop] preset failed', error);
      return false;
    }
  }

  function showInstalled(name: string, blendSeconds: number): void {
    const token = (loadToken += 1);
    readMilkdropPreset(name)
      .then((json) => {
        if (token !== loadToken || destroyed) return;
        if (applyPreset(json, blendSeconds)) reportCurrent(name, false);
        else broken = [...broken, name];
      })
      .catch(() => { if (token === loadToken && !destroyed) broken = [...broken, name]; });
  }

  /** Per frame: the preview if any, otherwise the scheduler's choice; a change loads the preset (async, no frame waits). */
  function choosePreset(now: number): void {
    const pending = jump && jump.id !== handledJumpId ? jump : null;
    if (pending) handledJumpId = pending.id;
    if (preview) {
      if (appliedPreview !== preview.name) {
        appliedPreview = preview.name;
        loadToken += 1;
        // The first picture has no blend; a preview that replaces something blends like a cycle step.
        if (applyPreset(preview.json, values.blendSeconds)) reportCurrent(preview.name, true);
        else appliedPreview = null;
      }
      return;
    }
    if (appliedPreview !== null) {
      // The preview ended: the scheduler picks again at once.
      appliedPreview = null;
      cycle = createMilkdropCycleState();
    }
    const step = stepMilkdropCycle(cycle, {
      nowMs: now,
      installed: usable,
      presetMode: values.presetMode,
      fixedPreset: values.fixedPreset,
      cycleSeconds: values.cycleSeconds,
      jump: pending?.name ?? null,
    });
    const first = cycle.name === null;
    cycle = step.state;
    if (step.switched && step.name) showInstalled(step.name, first ? 0 : values.blendSeconds);
  }

  // ---- The frame loop ----
  let frameId = 0;
  let lastFrameAt = 0;
  let latest: ArrayBuffer | null = null;
  let waveformPending = false;
  /** Paused / silent playback runs slowly and renders every Nth display frame (`milkdropPace`, ADR 0058). */
  let pace = createMilkdropPaceState();
  let renderEvery = 1;
  let frameCounter = 0;
  /** Real seconds since the last rendered frame (the skipped frames included). */
  let pendingSeconds = 0;

  function requestWaveform(): void {
    if (waveformPending) return;
    waveformPending = true;
    getVisualizerWaveform()
      .then((buffer) => { latest = buffer; })
      .catch(() => { latest = null; })
      .finally(() => { waveformPending = false; });
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const current = engine;
    if (!current) return;
    // A window being dragged to a new size resizes the engine once it has been still for a moment.
    if (sizeDirty && now - lastResizeAt > 120) applySize();
    choosePreset(now);
    pendingSeconds += milkdropFrameSeconds(lastFrameAt, now);
    lastFrameAt = now;
    frameCounter += 1;
    if (frameCounter % renderEvery !== 0) return;
    const step = milkdropPace(pace, isMilkdropWaveformSilent(latest), pendingSeconds);
    pace = step.state;
    renderEvery = step.renderEvery;
    const dt = pendingSeconds * step.timeScale;
    pendingSeconds = 0;
    try {
      current.render({ audioLevels: splitMilkdropWaveform(latest), elapsedTime: dt });
    } catch (error) {
      console.warn('[milkdrop] render failed', error);
      stopLoop();
      dropEngine();
      unavailable('engine');
      return;
    }
    requestWaveform();
  }

  function startLoop(): void {
    if (frameId !== 0) return;
    if (!engine) { void createEngine(); return; }
    lastFrameAt = 0;
    latest = null;
    pace = createMilkdropPaceState();
    renderEvery = 1;
    frameCounter = 0;
    pendingSeconds = 0;
    // The scheduler restarts so the first picture shows at once, without a blend from an old frame.
    cycle = createMilkdropCycleState();
    appliedPreview = null;
    frameId = requestAnimationFrame(frame);
  }

  function stopLoop(): void {
    if (frameId !== 0) cancelAnimationFrame(frameId);
    frameId = 0;
    latest = null;
    loadToken += 1;
    reportCurrent(null);
  }

  $effect(() => {
    if (active) untrack(startLoop);
    else untrack(stopLoop);
  });

  $effect(() => {
    const element = canvas;
    if (!element) return;
    element.addEventListener('webglcontextlost', handleContextLost);
    element.addEventListener('webglcontextrestored', handleContextRestored);
    return () => {
      element.removeEventListener('webglcontextlost', handleContextLost);
      element.removeEventListener('webglcontextrestored', handleContextRestored);
    };
  });

  // Tell Rust only when the state changes.
  let reportedActive = false;
  $effect(() => {
    const next = active;
    if (next === reportedActive) return;
    reportedActive = next;
    void setVisualizerActive(next).catch(() => {});
  });

  const onVisibility = () => { documentVisible = document.visibilityState === 'visible'; };

  onMount(() => {
    measure();
    window.addEventListener('resize', measure);
    document.addEventListener('visibilitychange', onVisibility);
  });

  onDestroy(() => {
    destroyed = true;
    stopLoop();
    if (typeof window !== 'undefined') window.removeEventListener('resize', measure);
    if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
    if (reportedActive) void setVisualizerActive(false).catch(() => {});
    engine = null;
    // Release the WebGL 2 context the engine created on this canvas.
    canvas?.getContext('webgl2')?.getExtension('WEBGL_lose_context')?.loseContext();
    onunavailable(null);
  });
</script>

<canvas
  bind:this={canvas}
  class="now-playing-visualizer"
  aria-hidden="true"
  hidden={!active}
  style:opacity={values.opacityPercent / 100}
></canvas>

<style>
  /* Stacking: identical to NowPlayingVisualizer's canvas (the first child of `.now-playing-overlay`): fixed over the
     whole window, a negative z-index so it paints under every in-flow child of the overlay and above its transparent
     background; the dock and the title bar are above the whole overlay. */
  .now-playing-visualizer {
    position: fixed;
    z-index: -1;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
</style>
