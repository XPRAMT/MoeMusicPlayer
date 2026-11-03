<script lang="ts">
  // Now-playing "flowing light ribbons" (ADR 0056): one WebGL canvas laid over the overlay body that draws only in the
  // two mirrored side zones. Runs (and asks Rust for bands) only while the effect is enabled, the overlay is open,
  // playback is playing, the window is visible and the zone is wide enough; otherwise the rAF loop is stopped.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { isTauri } from '@tauri-apps/api/core';
  import { VISUALIZER_BANDS_EVENT, setVisualizerActive, type VisualizerBandsEvent, type VisualizerSettings } from './ipc';
  import {
    VISUALIZER_BAND_COUNT,
    VISUALIZER_CONTENT_GAP_SPACE_STEP,
    VISUALIZER_FRAGMENT_SHADER,
    VISUALIZER_MIN_ZONE_SPACE_STEP,
    VISUALIZER_STALE_MS,
    VISUALIZER_VERTEX_SHADER,
    computeVisualizerZoneWidth,
    isVisualizerActive,
    parseRgbToken,
    stepVisualizerBands,
    stepVisualizerEnergy,
    visualizerQuadVertices,
    visualizerTargetsFromBands,
  } from './now-playing-visualizer.js';
  import { readSpaceTokenPx } from './space-tokens.js';

  let { body, open, playing, settings }: {
    /** `.now-playing-overlay-body`; the canvas is its sibling and covers exactly its box. */
    body: HTMLElement | null;
    open: boolean;
    playing: boolean;
    settings: VisualizerSettings;
  } = $props();

  type Layout = {
    top: number;
    left: number;
    width: number;
    height: number;
    bodyLeft: number;
    bodyRight: number;
    contentRects: { left: number; right: number; width: number }[];
    windowWidth: number;
    gapPx: number;
    minPx: number;
  };

  let canvas = $state<HTMLCanvasElement | undefined>();
  let layout = $state<Layout | null>(null);
  let documentVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  /** False after WebGL failed to start or while the context is lost. */
  let drawable = $state(true);

  const zoneWidth = $derived(layout
    ? computeVisualizerZoneWidth({ mode: settings.widthMode, widthPercent: settings.widthPercent, ...layout })
    : 0);
  /** Measuring needs the overlay to be open; it is skipped while nothing could be shown. */
  const measuring = $derived(settings.enabled && open && documentVisible);
  const active = $derived(isVisualizerActive({
    enabled: settings.enabled,
    overlayOpen: open,
    playing,
    documentVisible,
    zoneWidthPx: zoneWidth,
    drawable,
  }));

  // ---- Layout (on resize / content change, never per frame) ----
  let resizeObserver: ResizeObserver | null = null;
  let mutationObserver: MutationObserver | null = null;
  let observedContent: Element[] = [];

  function contentElements(root: HTMLElement): Element[] {
    return ['.cover-stage', '.lyrics-lines-viewport']
      .map((selector) => root.querySelector(selector))
      .filter((element): element is Element => element !== null);
  }

  function measure(): void {
    if (!body) { layout = null; return; }
    const bodyRect = body.getBoundingClientRect();
    // The canvas is positioned inside the same parent (its padding box), so offsets are taken from inside its border.
    const parent = body.offsetParent ?? body.parentElement;
    const parentRect = parent?.getBoundingClientRect();
    layout = {
      top: bodyRect.top - (parentRect?.top ?? 0) - (parent?.clientTop ?? 0),
      left: bodyRect.left - (parentRect?.left ?? 0) - (parent?.clientLeft ?? 0),
      width: bodyRect.width,
      height: bodyRect.height,
      bodyLeft: bodyRect.left,
      bodyRight: bodyRect.right,
      contentRects: observedContent.map((element) => {
        const rect = element.getBoundingClientRect();
        return { left: rect.left, right: rect.right, width: rect.width };
      }),
      windowWidth: window.innerWidth,
      gapPx: readSpaceTokenPx(VISUALIZER_CONTENT_GAP_SPACE_STEP),
      minPx: readSpaceTokenPx(VISUALIZER_MIN_ZONE_SPACE_STEP),
    };
  }

  /** Observe the body plus the cover and lyrics boxes; re-done only when those elements are replaced. */
  function syncObservedContent(): void {
    if (!body || !resizeObserver) return;
    const next = contentElements(body);
    if (next.length === observedContent.length && next.every((element, index) => element === observedContent[index])) return;
    for (const element of observedContent) resizeObserver.unobserve(element);
    observedContent = next;
    for (const element of observedContent) resizeObserver.observe(element);
    measure();
  }

  function stopMeasuring(): void {
    resizeObserver?.disconnect();
    mutationObserver?.disconnect();
    resizeObserver = null;
    mutationObserver = null;
    observedContent = [];
    window.removeEventListener('resize', measure);
  }

  $effect(() => {
    const target = body;
    if (!measuring || !target) return;
    untrack(() => {
      resizeObserver = new ResizeObserver(() => measure());
      resizeObserver.observe(target);
      mutationObserver = new MutationObserver(() => syncObservedContent());
      mutationObserver.observe(target, { childList: true, subtree: true });
      window.addEventListener('resize', measure);
      syncObservedContent();
      measure();
    });
    return stopMeasuring;
  });

  // ---- WebGL ----
  let gl: WebGLRenderingContext | null = null;
  let program: WebGLProgram | null = null;
  let texture: WebGLTexture | null = null;
  let vertexBuffer: WebGLBuffer | null = null;
  let uniforms: Record<string, WebGLUniformLocation | null> = {};
  let geometryDirty = true;
  let colorsDirty = true;
  let colorText = [1, 1, 1];
  let colorAccent = [1, 1, 1];

  function initGl(): boolean {
    if (gl && !gl.isContextLost() && program) return true;
    if (!canvas) return false;
    const context = canvas.getContext('webgl', { premultipliedAlpha: true, alpha: true, antialias: false });
    if (!context) { drawable = false; return false; }
    try {
      const compile = (type: number, source: string): WebGLShader => {
        const shader = context.createShader(type)!;
        context.shaderSource(shader, source);
        context.compileShader(shader);
        if (!context.getShaderParameter(shader, context.COMPILE_STATUS)) throw new Error(context.getShaderInfoLog(shader) ?? 'shader');
        return shader;
      };
      const linked = context.createProgram()!;
      context.attachShader(linked, compile(context.VERTEX_SHADER, VISUALIZER_VERTEX_SHADER));
      context.attachShader(linked, compile(context.FRAGMENT_SHADER, VISUALIZER_FRAGMENT_SHADER));
      context.linkProgram(linked);
      if (!context.getProgramParameter(linked, context.LINK_STATUS)) throw new Error(context.getProgramInfoLog(linked) ?? 'link');
      context.useProgram(linked);
      vertexBuffer = context.createBuffer();
      context.bindBuffer(context.ARRAY_BUFFER, vertexBuffer);
      const position = context.getAttribLocation(linked, 'p');
      const uv = context.getAttribLocation(linked, 'uv');
      context.enableVertexAttribArray(position);
      context.vertexAttribPointer(position, 2, context.FLOAT, false, 16, 0);
      context.enableVertexAttribArray(uv);
      context.vertexAttribPointer(uv, 2, context.FLOAT, false, 16, 8);
      texture = context.createTexture();
      context.bindTexture(context.TEXTURE_2D, texture);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
      context.pixelStorei(context.UNPACK_ALIGNMENT, 1);
      context.texImage2D(context.TEXTURE_2D, 0, context.LUMINANCE, VISUALIZER_BAND_COUNT, 1, 0, context.LUMINANCE, context.UNSIGNED_BYTE, bytes);
      context.enable(context.BLEND);
      context.blendFunc(context.ONE, context.ONE_MINUS_SRC_ALPHA);
      uniforms = Object.fromEntries(['t', 'cText', 'cAccent', 'opacity', 'energy', 'px']
        .map((name) => [name, context.getUniformLocation(linked, name)]));
      gl = context;
      program = linked;
      geometryDirty = true;
      colorsDirty = true;
      return true;
    } catch (error) {
      console.warn('[visualizer] WebGL setup failed', error);
      drawable = false;
      return false;
    }
  }

  function handleContextLost(event: Event): void {
    event.preventDefault();
    stopLoop();
    program = null;
    drawable = false;
  }

  function handleContextRestored(): void {
    gl = null;
    program = null;
    drawable = true;
  }

  function readColors(): void {
    const style = getComputedStyle(document.documentElement);
    colorText = parseRgbToken(style.getPropertyValue('--text-rgb'));
    colorAccent = parseRgbToken(style.getPropertyValue('--accent-rgb'));
    colorsDirty = true;
  }

  // ---- Bands and the frame loop ----
  const target = new Float32Array(VISUALIZER_BAND_COUNT);
  const shown = new Float32Array(VISUALIZER_BAND_COUNT);
  const bytes = new Uint8Array(VISUALIZER_BAND_COUNT);
  let lastBandsAt = -Infinity;
  let energy = 0;
  let frameId = 0;
  let lastFrameAt = 0;
  let canvasDpr = 0;

  function onBands(payload: VisualizerBandsEvent): void {
    if (!active) return;
    visualizerTargetsFromBands(payload?.bands, settings.intensityPercent, target);
    lastBandsAt = performance.now();
  }

  function applyGeometry(context: WebGLRenderingContext): void {
    if (!canvas || !layout) return;
    const dpr = window.devicePixelRatio || 1;
    const width = Math.max(1, Math.round(layout.width * dpr));
    const height = Math.max(1, Math.round(layout.height * dpr));
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    canvasDpr = dpr;
    context.viewport(0, 0, width, height);
    context.bindBuffer(context.ARRAY_BUFFER, vertexBuffer);
    context.bufferData(context.ARRAY_BUFFER, visualizerQuadVertices(zoneWidth, layout.width), context.STATIC_DRAW);
    context.uniform2f(uniforms.px, 1 / (zoneWidth * dpr), 1 / (layout.height * dpr));
    geometryDirty = false;
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    if (!context || !program || context.isContextLost()) return;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 0;
    lastFrameAt = now;
    if (now - lastBandsAt > VISUALIZER_STALE_MS) target.fill(0);
    const mean = stepVisualizerBands(shown, target, dt, settings.smoothingPercent, bytes);
    energy = stepVisualizerEnergy(energy, mean, dt);
    if (geometryDirty || window.devicePixelRatio !== canvasDpr) applyGeometry(context);
    if (colorsDirty) {
      context.uniform3fv(uniforms.cText, colorText);
      context.uniform3fv(uniforms.cAccent, colorAccent);
      colorsDirty = false;
    }
    context.clearColor(0, 0, 0, 0);
    context.clear(context.COLOR_BUFFER_BIT);
    context.texSubImage2D(context.TEXTURE_2D, 0, 0, 0, VISUALIZER_BAND_COUNT, 1, context.LUMINANCE, context.UNSIGNED_BYTE, bytes);
    context.uniform1f(uniforms.t, now / 1000);
    context.uniform1f(uniforms.opacity, settings.opacityPercent / 100);
    context.uniform1f(uniforms.energy, energy);
    context.drawArrays(context.TRIANGLES, 0, 12);
  }

  function startLoop(): void {
    if (frameId !== 0 || !initGl()) return;
    lastFrameAt = 0;
    frameId = requestAnimationFrame(frame);
  }

  function stopLoop(): void {
    if (frameId !== 0) cancelAnimationFrame(frameId);
    frameId = 0;
    // Leave an empty canvas so the next start never shows an old frame.
    if (gl && !gl.isContextLost()) {
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    target.fill(0);
    shown.fill(0);
    bytes.fill(0);
    energy = 0;
    lastBandsAt = -Infinity;
  }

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

  // Geometry follows the measured layout and the zone width; the next frame applies it.
  $effect(() => {
    void layout;
    void zoneWidth;
    geometryDirty = true;
  });

  $effect(() => {
    if (active) untrack(startLoop);
    else untrack(stopLoop);
  });

  // Tell Rust only when the state changes.
  let reportedActive = false;
  $effect(() => {
    const next = active;
    if (next === reportedActive) return;
    reportedActive = next;
    void setVisualizerActive(next).catch(() => {});
  });

  let unlistenBands: UnlistenFn | null = null;
  let themeObserver: MutationObserver | null = null;
  const onVisibility = () => { documentVisible = document.visibilityState === 'visible'; };

  onMount(() => {
    readColors();
    // Theme changes rewrite the root inline style (theme.js applyTheme); colors are re-read only then.
    themeObserver = new MutationObserver(readColors);
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'class'] });
    document.addEventListener('visibilitychange', onVisibility);
    if (isTauri()) {
      void listen<VisualizerBandsEvent>(VISUALIZER_BANDS_EVENT, (event) => onBands(event.payload))
        .then((unlisten) => { if (destroyed) unlisten(); else unlistenBands = unlisten; })
        .catch(() => {});
    }
  });

  let destroyed = false;
  onDestroy(() => {
    destroyed = true;
    stopLoop();
    stopMeasuring();
    themeObserver?.disconnect();
    unlistenBands?.();
    if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
    if (reportedActive) void setVisualizerActive(false).catch(() => {});
    gl?.getExtension('WEBGL_lose_context')?.loseContext();
    gl = null;
  });
</script>

<canvas
  bind:this={canvas}
  class="now-playing-visualizer"
  aria-hidden="true"
  hidden={!active}
  style:top={layout ? `${layout.top}px` : undefined}
  style:left={layout ? `${layout.left}px` : undefined}
  style:width={layout ? `${layout.width}px` : undefined}
  style:height={layout ? `${layout.height}px` : undefined}
></canvas>

<style>
  .now-playing-visualizer {
    position: absolute;
    pointer-events: none;
  }
</style>
