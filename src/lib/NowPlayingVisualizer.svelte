<script lang="ts">
  // Now-playing "flowing light ribbons" (ADR 0056): one WebGL canvas fixed over the whole window (title bar and dock
  // included), painted behind every now-playing control. The style is one entry of `VISUALIZER_EFFECTS` (one WebGL
  // program per style, built on first use); the band data, smoothing, colors and activation below are shared by every
  // style. Runs (and asks Rust for bands) only while the effect is enabled, the overlay is open, playback is playing
  // and the window is visible; otherwise the rAF loop is stopped.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { isTauri } from '@tauri-apps/api/core';
  import { VISUALIZER_BANDS_EVENT, setVisualizerActive, type VisualizerBandsEvent, type VisualizerSettings } from './ipc';
  import {
    VISUALIZER_BAND_COUNT,
    VISUALIZER_DEFAULT_EFFECT,
    VISUALIZER_STALE_MS,
    VISUALIZER_UNIFORMS,
    VISUALIZER_VERTEX_SHADER,
    isVisualizerActive,
    parseRgbToken,
    stepVisualizerBands,
    stepVisualizerEnergy,
    visualizerEffect,
    visualizerQuadVertices,
    visualizerTargetsFromBands,
  } from './now-playing-visualizer.js';

  let { open, playing, settings }: {
    open: boolean;
    playing: boolean;
    settings: VisualizerSettings;
  } = $props();

  let canvas = $state<HTMLCanvasElement | undefined>();
  /** CSS px size of the window (the canvas covers it through CSS); read on resize only. */
  let viewport = $state<{ width: number; height: number } | null>(null);
  let documentVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  /** False after WebGL failed to start or while the context is lost. */
  let drawable = $state(true);

  /** Measuring needs the overlay to be open; it is skipped while nothing could be shown. */
  const measuring = $derived(settings.enabled && open && documentVisible);
  const active = $derived(isVisualizerActive({
    enabled: settings.enabled,
    overlayOpen: open,
    playing,
    documentVisible,
    drawable,
  }));

  // ---- Size (on window resize, never per frame) ----
  function measure(): void {
    viewport = { width: window.innerWidth, height: window.innerHeight };
  }

  $effect(() => {
    if (!measuring) return;
    untrack(measure);
    window.addEventListener('resize', measure);
    return () => window.removeEventListener('resize', measure);
  });

  // ---- WebGL ----
  type EffectProgram = { program: WebGLProgram; uniforms: Record<string, WebGLUniformLocation | null> };
  let gl: WebGLRenderingContext | null = null;
  let texture: WebGLTexture | null = null;
  let vertexBuffer: WebGLBuffer | null = null;
  /** One linked program per style, built the first time that style is drawn. */
  let programs = new Map<string, EffectProgram>();
  let current: EffectProgram | null = null;
  let currentEffect = '';
  let geometryDirty = true;
  let colorsDirty = true;
  let colorText = [1, 1, 1];
  let colorAccent = [1, 1, 1];
  // Both attributes are bound to fixed locations before linking, so every program shares one vertex layout.
  const POSITION_ATTRIBUTE = 0;
  const UV_ATTRIBUTE = 1;
  const QUAD = visualizerQuadVertices();

  function forgetPrograms(): void {
    programs = new Map();
    current = null;
    currentEffect = '';
  }

  function initGl(): boolean {
    if (gl && !gl.isContextLost()) return true;
    if (!canvas) return false;
    const context = canvas.getContext('webgl', { premultipliedAlpha: true, alpha: true, antialias: false });
    if (!context) { drawable = false; return false; }
    vertexBuffer = context.createBuffer();
    context.bindBuffer(context.ARRAY_BUFFER, vertexBuffer);
    context.bufferData(context.ARRAY_BUFFER, QUAD, context.STATIC_DRAW);
    context.enableVertexAttribArray(POSITION_ATTRIBUTE);
    context.vertexAttribPointer(POSITION_ATTRIBUTE, 2, context.FLOAT, false, 16, 0);
    context.enableVertexAttribArray(UV_ATTRIBUTE);
    context.vertexAttribPointer(UV_ATTRIBUTE, 2, context.FLOAT, false, 16, 8);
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
    gl = context;
    forgetPrograms();
    return true;
  }

  function buildProgram(context: WebGLRenderingContext, fragmentShader: string): EffectProgram {
    const compile = (type: number, source: string): WebGLShader => {
      const shader = context.createShader(type)!;
      context.shaderSource(shader, source);
      context.compileShader(shader);
      if (!context.getShaderParameter(shader, context.COMPILE_STATUS)) throw new Error(context.getShaderInfoLog(shader) ?? 'shader');
      return shader;
    };
    const linked = context.createProgram()!;
    context.attachShader(linked, compile(context.VERTEX_SHADER, VISUALIZER_VERTEX_SHADER));
    context.attachShader(linked, compile(context.FRAGMENT_SHADER, fragmentShader));
    context.bindAttribLocation(linked, POSITION_ATTRIBUTE, 'p');
    context.bindAttribLocation(linked, UV_ATTRIBUTE, 'uv');
    context.linkProgram(linked);
    if (!context.getProgramParameter(linked, context.LINK_STATUS)) throw new Error(context.getProgramInfoLog(linked) ?? 'link');
    return {
      program: linked,
      uniforms: Object.fromEntries(VISUALIZER_UNIFORMS.map((name) => [name, context.getUniformLocation(linked, name)])),
    };
  }

  /** Switches to the program of style `id` (built on first use); its uniforms are re-sent after a switch. */
  function selectEffect(context: WebGLRenderingContext, id: string): EffectProgram | null {
    if (current && currentEffect === id) return current;
    let entry = programs.get(id);
    if (!entry) {
      try {
        entry = buildProgram(context, visualizerEffect(id).fragmentShader);
      } catch (error) {
        console.warn('[visualizer] WebGL setup failed', error);
        drawable = false;
        return null;
      }
      programs.set(id, entry);
    }
    context.useProgram(entry.program);
    current = entry;
    currentEffect = id;
    geometryDirty = true;
    colorsDirty = true;
    return entry;
  }

  function handleContextLost(event: Event): void {
    event.preventDefault();
    stopLoop();
    forgetPrograms();
    drawable = false;
  }

  function handleContextRestored(): void {
    gl = null;
    forgetPrograms();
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

  function applyGeometry(context: WebGLRenderingContext, uniforms: EffectProgram['uniforms']): void {
    if (!canvas || !viewport) return;
    const dpr = window.devicePixelRatio || 1;
    const width = Math.max(1, Math.round(viewport.width * dpr));
    const height = Math.max(1, Math.round(viewport.height * dpr));
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    canvasDpr = dpr;
    context.viewport(0, 0, width, height);
    context.uniform2f(uniforms.px, 1 / width, 1 / height);
    geometryDirty = false;
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    if (!context || context.isContextLost()) return;
    const effect = selectEffect(context, VISUALIZER_DEFAULT_EFFECT);
    if (!effect) return;
    const { uniforms } = effect;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 0;
    lastFrameAt = now;
    if (now - lastBandsAt > VISUALIZER_STALE_MS) target.fill(0);
    const mean = stepVisualizerBands(shown, target, dt, settings.smoothingPercent, bytes);
    energy = stepVisualizerEnergy(energy, mean, dt);
    if (geometryDirty || window.devicePixelRatio !== canvasDpr) applyGeometry(context, uniforms);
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
    context.drawArrays(context.TRIANGLES, 0, QUAD.length / 4);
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

  // The canvas size follows the window; the next frame applies it.
  $effect(() => {
    void viewport;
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
    themeObserver?.disconnect();
    unlistenBands?.();
    if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
    if (reportedActive) void setVisualizerActive(false).catch(() => {});
    gl?.getExtension('WEBGL_lose_context')?.loseContext();
    gl = null;
  });
</script>

<canvas bind:this={canvas} class="now-playing-visualizer" aria-hidden="true" hidden={!active}></canvas>

<style>
  /* Stacking: the canvas is a child of `.now-playing-overlay`, its own stacking context (z-index 20; above the cover
     backdrop at 15, below the dock at 21 and the window title bar at 50, all in `.app-shell`). Fixed (a fixed box is
     not clipped by the overlay's overflow and not positioned by it) over the whole window, with a negative z-index so
     it paints right after the overlay's own transparent background and under every in-flow child of the overlay (the
     top bar and the body: cover, lyrics, buttons); the dock and the title bar are above the whole overlay. */
  .now-playing-visualizer {
    position: fixed;
    z-index: -1;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
</style>
