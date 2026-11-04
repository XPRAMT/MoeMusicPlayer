<script lang="ts">
  // The "horizontal waveform" effect style (ADR 0059): one or two waveform lanes drawn by one full-window WebGL 2
  // fragment shader on its own canvas, fixed over the whole window behind every now-playing control (the same stacking
  // as NowPlayingVisualizer). This component is mounted only while `settings.style` is `waveform`. Each frame: one
  // `visualizer_waveform` call (skipped, never queued, while the previous one is open), the analysis and smoothing in
  // `waveform-visualizer.js`, one 1024 x 3 texture upload and one draw. Settings-derived uniforms are uploaded only
  // when the settings change, the size only when the window changes.
  // Runs (and asks Rust for waveforms) only while the effect is enabled, the overlay is open, the window is visible
  // and at least one lane is on; otherwise the rAF loop is stopped. Paused playback keeps it running on silence.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { getVisualizerWaveform, setVisualizerActive, type VisualizerSettings } from './ipc';
  import { isVisualizerActive, parseRgbToken } from './now-playing-visualizer.js';
  import {
    WAVEFORM_BYTE_COUNT,
    WAVEFORM_FRAGMENT_SHADER,
    WAVEFORM_SAMPLE_COUNT,
    WAVEFORM_UNIFORMS,
    WAVEFORM_VERTEX_SHADER,
    WAVEFORM_ZERO,
    createWaveformAnalysis,
    createWaveformLaneUniforms,
    createWaveformSmoother,
    stepWaveformAnalysis,
    stepWaveformSmoothing,
    waveformCanvasSize,
    waveformGain,
    waveformLanePlan,
    waveformLaneUniforms,
  } from './waveform-visualizer.js';

  let { open, settings }: {
    open: boolean;
    settings: VisualizerSettings;
  } = $props();

  let canvas = $state<HTMLCanvasElement | undefined>();
  let documentVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  /** False after WebGL 2 failed to start or while the context is lost. */
  let drawable = $state(true);

  const values = $derived(settings.waveform);
  /** No lane on = nothing to draw: the loop stays stopped. */
  const hasLane = $derived(waveformLanePlan(values.lanes).count > 0);
  const active = $derived(isVisualizerActive({
    enabled: settings.enabled && hasLane,
    overlayOpen: open,
    documentVisible,
    drawable,
  }));

  // ---- WebGL 2 ----
  type Program = { program: WebGLProgram; uniforms: Record<string, WebGLUniformLocation | null>; texture: WebGLTexture };
  let gl: WebGL2RenderingContext | null = null;
  let built: Program | null = null;

  function compile(context: WebGL2RenderingContext, type: number, source: string): WebGLShader {
    const shader = context.createShader(type);
    if (!shader) throw new Error('shader');
    context.shaderSource(shader, source);
    context.compileShader(shader);
    if (!context.getShaderParameter(shader, context.COMPILE_STATUS)) throw new Error(context.getShaderInfoLog(shader) ?? 'shader');
    return shader;
  }

  function initGl(): boolean {
    if (gl && built && !gl.isContextLost()) return true;
    if (!canvas) return false;
    try {
      const context = canvas.getContext('webgl2', { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false });
      if (!context) { drawable = false; return false; }
      const program = context.createProgram();
      const texture = context.createTexture();
      if (!program || !texture) throw new Error('resource');
      context.attachShader(program, compile(context, context.VERTEX_SHADER, WAVEFORM_VERTEX_SHADER));
      context.attachShader(program, compile(context, context.FRAGMENT_SHADER, WAVEFORM_FRAGMENT_SHADER));
      context.linkProgram(program);
      if (!context.getProgramParameter(program, context.LINK_STATUS)) throw new Error(context.getProgramInfoLog(program) ?? 'link');
      context.useProgram(program);
      const uniforms: Program['uniforms'] = {};
      for (const name of WAVEFORM_UNIFORMS) uniforms[name] = context.getUniformLocation(program, name);
      context.bindTexture(context.TEXTURE_2D, texture);
      context.pixelStorei(context.UNPACK_ALIGNMENT, 1);
      context.texImage2D(context.TEXTURE_2D, 0, context.R8, WAVEFORM_SAMPLE_COUNT, 3, 0, context.RED, context.UNSIGNED_BYTE, shownBytes);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
      context.uniform1i(uniforms.uWave, 0);
      context.enable(context.BLEND);
      context.blendFunc(context.ONE, context.ONE_MINUS_SRC_ALPHA);
      gl = context;
      built = { program, uniforms, texture };
      sizeDirty = true;
      uniformsDirty = true;
      colorsDirty = true;
      lastGain = -1;
      return true;
    } catch (error) {
      console.warn('[waveform] WebGL 2 setup failed', error);
      gl = null;
      built = null;
      drawable = false;
      return false;
    }
  }

  function handleContextLost(event: Event): void {
    event.preventDefault();
    stopLoop();
    gl = null;
    built = null;
    drawable = false;
  }

  function handleContextRestored(): void {
    // A restored context has lost every resource: the next start builds them again.
    gl = null;
    built = null;
    drawable = true;
  }

  // ---- Colours: read on theme changes only ----
  let colorText = [1, 1, 1];
  let colorAccent = [1, 1, 1];
  let colorsDirty = true;
  function readColors(): void {
    const style = getComputedStyle(document.documentElement);
    colorText = parseRgbToken(style.getPropertyValue('--text-rgb'));
    colorAccent = parseRgbToken(style.getPropertyValue('--accent-rgb'));
    colorsDirty = true;
  }

  // ---- Settings-derived uniforms: refilled when the settings change, uploaded by the next frame ----
  const laneUniforms = createWaveformLaneUniforms();
  let uniformsDirty = true;
  let uniformAmp = 0.06;
  let uniformOpacity = 0.85;
  $effect(() => {
    waveformLaneUniforms(values.lanes, laneUniforms);
    uniformAmp = values.heightPercent / 100;
    uniformOpacity = values.opacityPercent / 100;
    uniformsDirty = true;
  });

  // ---- Size: measured on resize only, applied by the next frame ----
  let sizeDirty = true;
  let canvasDpr = 0;
  const markSize = () => { sizeDirty = true; };

  function applySize(context: WebGL2RenderingContext, program: Program): void {
    if (!canvas) return;
    const size = waveformCanvasSize(window.innerWidth, window.innerHeight, window.devicePixelRatio || 1);
    sizeDirty = false;
    canvasDpr = window.devicePixelRatio || 1;
    if (canvas.width !== size.width || canvas.height !== size.height) {
      canvas.width = size.width;
      canvas.height = size.height;
    }
    context.viewport(0, 0, size.width, size.height);
    context.uniform2f(program.uniforms.uRes, size.width, size.height);
    context.uniform1f(program.uniforms.uDpr, size.dpr);
  }

  // ---- Data and the frame loop ----
  /** The last response (128 = zero); fixed arrays, nothing is allocated per frame. */
  const raw = new Uint8Array(WAVEFORM_BYTE_COUNT).fill(WAVEFORM_ZERO);
  const shownBytes = new Uint8Array(WAVEFORM_BYTE_COUNT).fill(WAVEFORM_ZERO);
  const analysis = createWaveformAnalysis();
  const smoother = createWaveformSmoother();
  let waveformPending = false;
  let frameId = 0;
  let lastFrameAt = 0;
  let lastGain = -1;
  let lastBeat = -1;

  function requestWaveform(): void {
    if (waveformPending) return;
    waveformPending = true;
    getVisualizerWaveform()
      .then((buffer) => {
        if (buffer.byteLength >= WAVEFORM_BYTE_COUNT) raw.set(new Uint8Array(buffer, 0, WAVEFORM_BYTE_COUNT));
      })
      .catch(() => { raw.fill(WAVEFORM_ZERO); })
      .finally(() => { waveformPending = false; });
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    const program = built;
    if (!context || !program || context.isContextLost()) return;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 1 / 60;
    lastFrameAt = now;
    requestWaveform();
    stepWaveformAnalysis(analysis, raw, dt, values.speedPercent);
    stepWaveformSmoothing(smoother, raw, dt, values.smoothingPercent, shownBytes);
    if (sizeDirty || window.devicePixelRatio !== canvasDpr) applySize(context, program);
    const { uniforms } = program;
    if (uniformsDirty) {
      context.uniform1fv(uniforms.uOn, laneUniforms.on);
      context.uniform1fv(uniforms.uRow, laneUniforms.row);
      context.uniform1fv(uniforms.uCentre, laneUniforms.centre);
      context.uniform1fv(uniforms.uDirUp, laneUniforms.dirUp);
      context.uniform1fv(uniforms.uFill, laneUniforms.fill);
      context.uniform1fv(uniforms.uGrad, laneUniforms.grad);
      context.uniform1f(uniforms.uAmp, uniformAmp);
      context.uniform1f(uniforms.uOpacity, uniformOpacity);
      uniformsDirty = false;
    }
    if (colorsDirty) {
      context.uniform3fv(uniforms.uA, colorText);
      context.uniform3fv(uniforms.uB, colorAccent);
      colorsDirty = false;
    }
    const gain = waveformGain(analysis.peakEnv, values.sensitivityPercent);
    if (gain !== lastGain) { context.uniform1f(uniforms.uGain, gain); lastGain = gain; }
    if (analysis.beatEnv !== lastBeat) { context.uniform1f(uniforms.uBeat, analysis.beatEnv); lastBeat = analysis.beatEnv; }
    context.uniform1f(uniforms.uFlow, analysis.flow);
    context.clearColor(0, 0, 0, 0);
    context.clear(context.COLOR_BUFFER_BIT);
    context.bindTexture(context.TEXTURE_2D, program.texture);
    context.texSubImage2D(context.TEXTURE_2D, 0, 0, 0, WAVEFORM_SAMPLE_COUNT, 3, context.RED, context.UNSIGNED_BYTE, shownBytes);
    context.drawArrays(context.TRIANGLES, 0, 3);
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
    raw.fill(WAVEFORM_ZERO);
    shownBytes.fill(WAVEFORM_ZERO);
    smoother.shown.fill(0);
    analysis.peakEnv = 0.2;
    analysis.meanRms = 0;
    analysis.beatEnv = 0;
    lastBeat = -1;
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

  let themeObserver: MutationObserver | null = null;
  const onVisibility = () => { documentVisible = document.visibilityState === 'visible'; };

  onMount(() => {
    readColors();
    // Theme changes rewrite the root inline style (theme.js applyTheme); colors are re-read only then.
    themeObserver = new MutationObserver(readColors);
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'class'] });
    window.addEventListener('resize', markSize);
    document.addEventListener('visibilitychange', onVisibility);
  });

  onDestroy(() => {
    stopLoop();
    themeObserver?.disconnect();
    if (typeof window !== 'undefined') window.removeEventListener('resize', markSize);
    if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
    if (reportedActive) void setVisualizerActive(false).catch(() => {});
    if (gl && built && !gl.isContextLost()) {
      gl.deleteTexture(built.texture);
      gl.deleteProgram(built.program);
    }
    gl?.getExtension('WEBGL_lose_context')?.loseContext();
    gl = null;
    built = null;
  });
</script>

<canvas bind:this={canvas} class="now-playing-visualizer" aria-hidden="true" hidden={!active}></canvas>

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
