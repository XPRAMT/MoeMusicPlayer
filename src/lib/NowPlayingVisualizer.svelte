<script lang="ts">
  // Now-playing visual effect (ADR 0056): one WebGL canvas fixed over the whole window (title bar and dock included),
  // painted behind every now-playing control. The style (`settings.style`) is one entry of `VISUALIZER_EFFECTS`: its
  // own WebGL program and static vertex data, built on first use, so switching the style swaps the program on the
  // same canvas. The band data, smoothing, speed-scaled time, colors and activation below are shared by every style.
  // Runs (and asks Rust for bands) only while the effect is enabled, the overlay is open, and the
  // window is visible (paused playback keeps it running on silence); otherwise the rAF loop is stopped.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { isTauri } from '@tauri-apps/api/core';
  import { VISUALIZER_BANDS_EVENT, setVisualizerActive, type VisualizerBandsEvent, type VisualizerSettings } from './ipc';
  import {
    VISUALIZER_BAND_COUNT,
    VISUALIZER_SENSITIVITY_PERCENT,
    VISUALIZER_STEREO_BAND_COUNT,
    VISUALIZER_STALE_MS,
    VISUALIZER_UNIFORMS,
    isVisualizerActive,
    parseRgbToken,
    stepVisualizerBands,
    stepVisualizerBass,
    stepVisualizerEnergy,
    visualizerCoverCenter,
    visualizerEffect,
    visualizerFlowStep,
    visualizerLowMean,
    visualizerMixTargets,
    visualizerParticleSpinStep,
    visualizerParticleUniforms,
    visualizerRingGeometry,
    visualizerRingRotationStep,
    visualizerSpeedFactor,
    visualizerStyleSettings,
    visualizerTargetsFromBands,
    visualizerVertexCount,
    type VisualizerEffect,
  } from './now-playing-visualizer.js';

  let { cover, open, settings }: {
    /** `.cover-stage`; its centre is where the radial particles start (the window centre without a cover). The ring
     *  is centred on `.now-playing-lyrics`, found inside the same overlay. */
    cover: HTMLElement | null;
    open: boolean;
    settings: VisualizerSettings;
  } = $props();

  let canvas = $state<HTMLCanvasElement | undefined>();
  /** CSS px size of the window (the canvas covers it through CSS); read on resize only. */
  let viewport = $state<{ width: number; height: number } | null>(null);
  /** The cover centre in clip space; read only when the layout changes. */
  let coverCenter = $state<[number, number]>([0, 0]);
  /** The lyrics area in CSS px (the ring's centre); read only when the layout changes. */
  let lyricsRect = $state<{ left: number; top: number; width: number; height: number } | null>(null);
  let documentVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  /** False after WebGL failed to start or while the context is lost. */
  let drawable = $state(true);

  const styleId = $derived(settings.style === 'ribbons' || settings.style === 'particles' ? settings.style : 'ring');
  /** The shown style's own values (speed, opacity, smoothing, spread mode); switching the style switches them. */
  const values = $derived(visualizerStyleSettings(settings));
  /** Measuring needs the overlay to be open; it is skipped while nothing could be shown. */
  const measuring = $derived(settings.enabled && open && documentVisible);
  const active = $derived(isVisualizerActive({
    enabled: settings.enabled,
    overlayOpen: open,
    documentVisible,
    drawable,
  }));

  // ---- Layout (on window / cover / lyrics / card changes, never per frame) ----
  function lyricsElement(): HTMLElement | null {
    return canvas?.parentElement?.querySelector<HTMLElement>('.now-playing-lyrics') ?? null;
  }

  function measure(): void {
    viewport = { width: window.innerWidth, height: window.innerHeight };
    coverCenter = visualizerCoverCenter(cover?.getBoundingClientRect(), window.innerWidth, window.innerHeight);
    const rect = lyricsElement()?.getBoundingClientRect();
    lyricsRect = rect ? { left: rect.left, top: rect.top, width: rect.width, height: rect.height } : null;
  }

  $effect(() => {
    const stage = cover;
    if (!measuring) return;
    let observer: ResizeObserver | null = null;
    let mutations: MutationObserver | null = null;
    untrack(() => {
      measure();
      window.addEventListener('resize', measure);
      observer = new ResizeObserver(() => measure());
      if (stage) observer.observe(stage);
      const lyrics = lyricsElement();
      if (lyrics) observer.observe(lyrics);
      // Swapping the cover and lyrics panes moves them without resizing either; the card's children change then.
      const card = lyrics?.parentElement;
      if (card) {
        observer.observe(card);
        mutations = new MutationObserver(() => measure());
        mutations.observe(card, { childList: true });
      }
    });
    return () => {
      window.removeEventListener('resize', measure);
      observer?.disconnect();
      mutations?.disconnect();
    };
  });

  // ---- WebGL ----
  type EffectProgram = {
    effect: VisualizerEffect;
    program: WebGLProgram;
    buffer: WebGLBuffer | null;
    vertexCount: number;
    uniforms: Record<string, WebGLUniformLocation | null>;
  };
  let gl: WebGLRenderingContext | null = null;
  let texture: WebGLTexture | null = null;
  /** One linked program (with its static vertex buffer) per style, built the first time that style is drawn. */
  let programs = new Map<string, EffectProgram>();
  let current: EffectProgram | null = null;
  let currentId = '';
  let geometryDirty = true;
  let colorsDirty = true;
  let colorText = [1, 1, 1];
  let colorAccent = [1, 1, 1];

  function forgetPrograms(): void {
    programs = new Map();
    current = null;
    currentId = '';
  }

  function initGl(): boolean {
    if (gl && !gl.isContextLost()) return true;
    if (!canvas) return false;
    const context = canvas.getContext('webgl', { premultipliedAlpha: true, alpha: true, antialias: false });
    if (!context) { drawable = false; return false; }
    texture = context.createTexture();
    context.bindTexture(context.TEXTURE_2D, texture);
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.LINEAR);
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.LINEAR);
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
    context.pixelStorei(context.UNPACK_ALIGNMENT, 1);
    context.texImage2D(context.TEXTURE_2D, 0, context.LUMINANCE, VISUALIZER_BAND_COUNT, 1, 0, context.LUMINANCE, context.UNSIGNED_BYTE, bytes);
    bandCount = VISUALIZER_BAND_COUNT;
    context.enable(context.BLEND);
    gl = context;
    forgetPrograms();
    return true;
  }

  function buildProgram(context: WebGLRenderingContext, effect: VisualizerEffect): EffectProgram {
    const compile = (type: number, source: string): WebGLShader => {
      const shader = context.createShader(type)!;
      context.shaderSource(shader, source);
      context.compileShader(shader);
      if (!context.getShaderParameter(shader, context.COMPILE_STATUS)) throw new Error(context.getShaderInfoLog(shader) ?? 'shader');
      return shader;
    };
    const linked = context.createProgram()!;
    context.attachShader(linked, compile(context.VERTEX_SHADER, effect.vertexShader));
    context.attachShader(linked, compile(context.FRAGMENT_SHADER, effect.fragmentShader));
    // Attributes get the locations 0, 1, ... in their declared order, so a switch only re-points those.
    effect.attributes.forEach((attribute, index) => context.bindAttribLocation(linked, index, attribute.name));
    context.linkProgram(linked);
    if (!context.getProgramParameter(linked, context.LINK_STATUS)) throw new Error(context.getProgramInfoLog(linked) ?? 'link');
    const vertices = effect.vertices();
    const buffer = context.createBuffer();
    context.bindBuffer(context.ARRAY_BUFFER, buffer);
    context.bufferData(context.ARRAY_BUFFER, vertices, context.STATIC_DRAW);
    return {
      effect,
      program: linked,
      buffer,
      vertexCount: visualizerVertexCount(effect, vertices),
      uniforms: Object.fromEntries(VISUALIZER_UNIFORMS.map((name) => [name, context.getUniformLocation(linked, name)])),
    };
  }

  /** Switches to the program of style `id` (built on first use): vertex layout, blending, then its uniforms are re-sent. */
  function selectEffect(context: WebGLRenderingContext, id: string): EffectProgram | null {
    if (current && currentId === id) return current;
    let entry = programs.get(id);
    if (!entry) {
      try {
        entry = buildProgram(context, visualizerEffect(id));
      } catch (error) {
        console.warn('[visualizer] WebGL setup failed', error);
        drawable = false;
        return null;
      }
      programs.set(id, entry);
    }
    context.useProgram(entry.program);
    context.bindBuffer(context.ARRAY_BUFFER, entry.buffer);
    const { attributes } = entry.effect;
    const stride = attributes.reduce((sum, attribute) => sum + attribute.size, 0) * 4;
    let offset = 0;
    attributes.forEach((attribute, index) => {
      context.enableVertexAttribArray(index);
      context.vertexAttribPointer(index, attribute.size, context.FLOAT, false, stride, offset);
      offset += attribute.size * 4;
    });
    const maxAttributes = context.getParameter(context.MAX_VERTEX_ATTRIBS) as number;
    for (let index = attributes.length; index < Math.min(maxAttributes, 4); index += 1) context.disableVertexAttribArray(index);
    if (entry.effect.blend === 'add') context.blendFunc(context.ONE, context.ONE);
    else context.blendFunc(context.ONE, context.ONE_MINUS_SRC_ALPHA);
    const filter = entry.effect.bandFilter === 'nearest' ? context.NEAREST : context.LINEAR;
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, filter);
    context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, filter);
    bandState = entry.effect.bandState?.() ?? null;
    // A stereo style (the ring) sees left 48 then right 48 bands in a 96-wide texture; the others the 48 averages.
    const count = 'stereo' in entry.effect && entry.effect.stereo ? VISUALIZER_STEREO_BAND_COUNT : VISUALIZER_BAND_COUNT;
    if (count !== bandCount || !current) {
      bandCount = count;
      target = targetAll.subarray(0, count);
      shown = shownAll.subarray(0, count);
      bytes = bytesAll.subarray(0, count);
      shown.fill(0);
      bytes.fill(0);
      context.texImage2D(context.TEXTURE_2D, 0, context.LUMINANCE, count, 1, 0, context.LUMINANCE, context.UNSIGNED_BYTE, bytes);
    }
    current = entry;
    currentId = id;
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
  // The event's 96 targets (left then right); the style's views (48 averages, or all 96 for a stereo style) are smoothed.
  const rawTarget = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const targetAll = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const shownAll = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const bytesAll = new Uint8Array(VISUALIZER_STEREO_BAND_COUNT);
  let target = targetAll.subarray(0, VISUALIZER_BAND_COUNT);
  let shown = shownAll.subarray(0, VISUALIZER_BAND_COUNT);
  let bytes = bytesAll.subarray(0, VISUALIZER_BAND_COUNT);
  let bandCount = VISUALIZER_BAND_COUNT;
  let lastBandsAt = -Infinity;
  /** The current style's own band state (`bandState` / `prepareBands`, e.g. the ring's running means). */
  let bandState: Float32Array | null = null;
  let energy = 0;
  let bass = 0;
  /** Motion time, advanced by dt × speed (so a speed change never jumps). */
  let time = 0;
  /** The particles' flow: time sped up by the loudness and the bass, × speed. */
  let flow = 0;
  /** The ring's rotation (radians), × speed. */
  let rot = 0;
  /** The slow turn of the radial particle modes (radians), × speed. */
  let spin = 0;
  let frameId = 0;
  let lastFrameAt = 0;
  let canvasDpr = 0;

  function onBands(payload: VisualizerBandsEvent): void {
    if (!active) return;
    visualizerTargetsFromBands(payload?.bands, VISUALIZER_SENSITIVITY_PERCENT, rawTarget);
    lastBandsAt = performance.now();
  }

  function setFloat(uniforms: EffectProgram['uniforms'], name: string, value: number): void {
    const location = uniforms[name];
    if (location && gl) gl.uniform1f(location, value);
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
    if (uniforms.px) context.uniform2f(uniforms.px, 1 / width, 1 / height);
    if (uniforms.size) context.uniform2f(uniforms.size, width, height);
    setFloat(uniforms, 'dpr', dpr);
    if (uniforms.center) context.uniform2f(uniforms.center, coverCenter[0], coverCenter[1]);
    if (uniforms.ringCenter) {
      const ring = visualizerRingGeometry(lyricsRect, viewport.width, viewport.height, dpr);
      context.uniform2f(uniforms.ringCenter, ring.center[0], ring.center[1]);
      setFloat(uniforms, 'radius', ring.radius);
      setFloat(uniforms, 'reach', ring.reach);
    }
    geometryDirty = false;
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    if (!context || context.isContextLost()) return;
    const entry = selectEffect(context, styleId);
    if (!entry) return;
    const { uniforms } = entry;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 0;
    lastFrameAt = now;
    if (now - lastBandsAt > VISUALIZER_STALE_MS) rawTarget.fill(0);
    visualizerMixTargets(rawTarget, target, bandCount === VISUALIZER_STEREO_BAND_COUNT);
    const mean = stepVisualizerBands(shown, target, dt, values.smoothingPercent, bytes);
    if (entry.effect.prepareBands && bandState) entry.effect.prepareBands(shown, bandState, dt, bytes);
    energy = stepVisualizerEnergy(energy, mean, dt);
    bass = stepVisualizerBass(bass, visualizerLowMean(shown, bandCount === VISUALIZER_STEREO_BAND_COUNT), dt);
    const speed = visualizerSpeedFactor(values);
    time += dt * speed;
    flow += visualizerFlowStep(dt, speed, energy, bass);
    rot += visualizerRingRotationStep(dt, speed, energy, bass);
    spin += visualizerParticleSpinStep(dt, speed);
    if (geometryDirty || window.devicePixelRatio !== canvasDpr) applyGeometry(context, uniforms);
    if (colorsDirty) {
      context.uniform3fv(uniforms.cText, colorText);
      context.uniform3fv(uniforms.cAccent, colorAccent);
      colorsDirty = false;
    }
    context.clearColor(0, 0, 0, 0);
    context.clear(context.COLOR_BUFFER_BIT);
    context.texSubImage2D(context.TEXTURE_2D, 0, 0, 0, bandCount, 1, context.LUMINANCE, context.UNSIGNED_BYTE, bytes);
    setFloat(uniforms, 't', time);
    setFloat(uniforms, 'opacity', values.opacityPercent / 100);
    setFloat(uniforms, 'energy', energy);
    setFloat(uniforms, 'flow', flow);
    setFloat(uniforms, 'bass', bass);
    setFloat(uniforms, 'rot', rot);
    setFloat(uniforms, 'spin', spin);
    const direction = visualizerParticleUniforms(values);
    setFloat(uniforms, 'inward', direction.inward);
    setFloat(uniforms, 'linear', direction.linear);
    setFloat(uniforms, 'heading', direction.heading);
    setFloat(uniforms, 'spread', direction.spread);
    context.drawArrays(entry.effect.primitive === 'points' ? context.POINTS : context.TRIANGLES, 0, entry.vertexCount);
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
    rawTarget.fill(0);
    targetAll.fill(0);
    shownAll.fill(0);
    bytesAll.fill(0);
    energy = 0;
    bass = 0;
    lastBandsAt = -Infinity;
    // The next start begins the style's own band state from scratch.
    bandState = current?.effect.bandState?.() ?? null;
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

  // The canvas size and the cover centre follow the layout; the next frame applies them.
  $effect(() => {
    void viewport;
    void coverCenter;
    void lyricsRect;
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
  /* Stacking: the canvas is the first child of `.now-playing-overlay`, its own stacking context (z-index 20; above
     the cover backdrop at 15, below the dock at 21 and the window title bar at 50, all in `.app-shell`). Fixed (a
     fixed box is not clipped by the overlay's overflow and not positioned by it) over the whole window, with a
     negative z-index so it paints right after the overlay's own transparent background and under every in-flow child
     of the overlay (the top bar and the body: cover, lyrics, buttons); the dock and the title bar are above the whole
     overlay. */
  .now-playing-visualizer {
    position: fixed;
    z-index: -1;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
</style>
