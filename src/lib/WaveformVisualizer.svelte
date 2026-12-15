<script lang="ts">
  // The "waveform" effect style (ADR 0059): one or two curves through the 48 band levels, drawn by one
  // full-window WebGL 2 fragment shader on its own canvas, fixed over the whole window behind every now-playing
  // control (the same stacking as NowPlayingVisualizer). This component is mounted only while `settings.style` is
  // `waveform`. The data path is the one of the other styles: the `visualizer-bands` event (96 values, at the fixed
  // `VISUALIZER_SENSITIVITY_PERCENT`), the shared smoothing (`stepVisualizerBands`) and the shared energy / bass /
  // flow steps for the colour.
  // Each frame: one smoothing step, a 48 x 3 texture upload and one draw. Settings-derived uniforms are uploaded only
  // when the settings change, the size only when the window changes. The orientation and the flip are shader uniforms
  // (the canvas always has the window's size; nothing is rotated with CSS).
  // The optional frequency scale (`frequencyScale`) is a row of Hz labels along the bottom of the window (vertical: a
  // column along the left edge and the same column along the right edge), in the same layer; the label places follow the band scale of the drawing
  // (`frequencyScaleLabels`, with the orientation and the flip) at the event's `highHz`.
  // Runs (and asks Rust for bands) only while the effect is enabled, the overlay is open and the window is visible;
  // otherwise the rAF loop is stopped. Paused playback keeps it running on silence.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { isTauri } from '@tauri-apps/api/core';
  import { VISUALIZER_BANDS_EVENT, setVisualizerActive, type VisualizerBandsEvent, type VisualizerSettings } from './ipc';
  import {
    VISUALIZER_SENSITIVITY_PERCENT,
    VISUALIZER_STALE_MS,
    VISUALIZER_STEREO_BAND_COUNT,
    isVisualizerActive,
    parseRgbToken,
    stepVisualizerBands,
    stepVisualizerBass,
    stepVisualizerEnergy,
    visualizerFlowStep,
    visualizerLowMean,
    visualizerMixTargets,
    visualizerSpeedFactor,
    visualizerTargetsFromBands,
  } from './now-playing-visualizer.js';
  import {
    WAVEFORM_FRAGMENT_SHADER,
    WAVEFORM_ROW_COUNT,
    WAVEFORM_TEXTURE_BYTES,
    WAVEFORM_UNIFORMS,
    WAVEFORM_VERTEX_SHADER,
    WAVEFORM_SCALE_HIGH_HZ,
    createWaveformUniforms,
    frequencyScaleLabels,
    frequencyScaleLabelsInside,
    waveformCanvasSize,
    waveformTextureBytes,
    waveformUniforms,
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
  /** Upper edge of the highest band of the last frame (`visualizer-bands` `highHz`; min(20 kHz, Nyquist)). */
  let highHz = $state(WAVEFORM_SCALE_HIGH_HZ);
  const scaleLabels = $derived(frequencyScaleLabels(highHz, values.orientation, values.flip));
  // The vertical scale's visible band: its height and its CSS padding (the title bar / system bars, from the shared
  // variables) and the label height, in CSS pixels; measured when the element appears, resizes or changes orientation.
  let scaleElement = $state<HTMLDivElement | undefined>();
  let scaleBox = $state({ height: 0, top: 0, bottom: 0, label: 0 });
  const shownScaleLabels = $derived(frequencyScaleLabelsInside(scaleLabels, scaleBox));
  $effect(() => {
    const element = scaleElement;
    void values.orientation;
    if (!element) return;
    const measure = () => {
      const style = getComputedStyle(element);
      scaleBox = {
        height: element.clientHeight,
        top: parseFloat(style.paddingTop) || 0,
        bottom: parseFloat(style.paddingBottom) || 0,
        label: parseFloat(style.lineHeight) || 0,
      };
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  });
  const active = $derived(isVisualizerActive({
    enabled: settings.enabled,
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
      context.texImage2D(context.TEXTURE_2D, 0, context.R8, bandWidth, WAVEFORM_ROW_COUNT, 0, context.RED, context.UNSIGNED_BYTE, bytes);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.NEAREST);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.NEAREST);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
      context.uniform1i(uniforms.uBands, 0);
      context.enable(context.BLEND);
      context.blendFunc(context.ONE, context.ONE_MINUS_SRC_ALPHA);
      gl = context;
      built = { program, uniforms, texture };
      sizeDirty = true;
      uniformsDirty = true;
      colorsDirty = true;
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
  const settingUniforms = createWaveformUniforms();
  let uniformsDirty = true;
  $effect(() => {
    waveformUniforms(values, settingUniforms);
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

  // ---- Bands and the frame loop ----
  const bandWidth = WAVEFORM_TEXTURE_BYTES / WAVEFORM_ROW_COUNT;
  // The event's 96 targets (left then right), their smoothed levels and the 48 x 3 texture bytes; all fixed arrays.
  const rawTarget = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const target = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const shown = new Float32Array(VISUALIZER_STEREO_BAND_COUNT);
  const bytes = new Uint8Array(WAVEFORM_TEXTURE_BYTES);
  let lastBandsAt = -Infinity;
  let energy = 0;
  let bass = 0;
  /** The colour flow: time sped up by the loudness and the bass, x speed. */
  let flow = 0;
  let frameId = 0;
  let lastFrameAt = 0;
  let lastBeat = -1;

  function onBands(payload: VisualizerBandsEvent): void {
    if (!active) return;
    visualizerTargetsFromBands(payload?.bands, VISUALIZER_SENSITIVITY_PERCENT, rawTarget);
    lastBandsAt = performance.now();
    // Changes only with the analysed sample rate; an equal value does not touch the labels.
    const next = Number(payload?.highHz);
    if (Number.isFinite(next) && next > 0 && next !== highHz) highHz = next;
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    const program = built;
    if (!context || !program || context.isContextLost()) return;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 0;
    lastFrameAt = now;
    if (now - lastBandsAt > VISUALIZER_STALE_MS) rawTarget.fill(0);
    visualizerMixTargets(rawTarget, target, true);
    const mean = stepVisualizerBands(shown, target, dt, values.smoothingPercent);
    waveformTextureBytes(shown, bytes);
    energy = stepVisualizerEnergy(energy, mean, dt);
    bass = stepVisualizerBass(bass, visualizerLowMean(shown, true), dt);
    flow += visualizerFlowStep(dt, visualizerSpeedFactor(values), energy, bass);
    if (sizeDirty || window.devicePixelRatio !== canvasDpr) applySize(context, program);
    const { uniforms } = program;
    if (uniformsDirty) {
      context.uniform1fv(uniforms.uRow, settingUniforms.row);
      context.uniform1fv(uniforms.uPos, settingUniforms.pos);
      context.uniform1fv(uniforms.uSign, settingUniforms.sign);
      context.uniform1f(uniforms.uTwo, settingUniforms.two);
      context.uniform1f(uniforms.uFill, settingUniforms.fill);
      context.uniform1f(uniforms.uGrad, settingUniforms.grad);
      context.uniform1fv(uniforms.uBound, settingUniforms.bound);
      context.uniform1f(uniforms.uVertical, settingUniforms.vertical);
      context.uniform1f(uniforms.uFlip, settingUniforms.flip);
      context.uniform1fv(uniforms.uAmp, settingUniforms.amp);
      context.uniform1f(uniforms.uOpacity, settingUniforms.opacity);
      context.uniform1f(uniforms.uShape, settingUniforms.shape);
      context.uniform1f(uniforms.uGlow, settingUniforms.glow);
      uniformsDirty = false;
    }
    if (colorsDirty) {
      context.uniform3fv(uniforms.uA, colorText);
      context.uniform3fv(uniforms.uB, colorAccent);
      colorsDirty = false;
    }
    const beat = Math.min(1, bass);
    if (beat !== lastBeat) { context.uniform1f(uniforms.uBeat, beat); lastBeat = beat; }
    context.uniform1f(uniforms.uFlow, flow);
    context.clearColor(0, 0, 0, 0);
    context.clear(context.COLOR_BUFFER_BIT);
    context.bindTexture(context.TEXTURE_2D, program.texture);
    context.texSubImage2D(context.TEXTURE_2D, 0, 0, 0, bandWidth, WAVEFORM_ROW_COUNT, context.RED, context.UNSIGNED_BYTE, bytes);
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
    rawTarget.fill(0);
    target.fill(0);
    shown.fill(0);
    bytes.fill(0);
    energy = 0;
    bass = 0;
    lastBeat = -1;
    lastBandsAt = -Infinity;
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

  let unlistenBands: UnlistenFn | null = null;
  let themeObserver: MutationObserver | null = null;
  const onVisibility = () => { documentVisible = document.visibilityState === 'visible'; };

  onMount(() => {
    readColors();
    // Theme changes rewrite the root inline style (theme.js applyTheme); colors are re-read only then.
    themeObserver = new MutationObserver(readColors);
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'class'] });
    window.addEventListener('resize', markSize);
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
{#snippet scaleLabelSpans()}
  {#each shownScaleLabels as entry (entry.label)}
    <span
      style:left={entry.leftPercent === null ? null : `${entry.leftPercent}%`}
      style:top={entry.topPercent === null ? null : `${entry.topPercent}%`}
    >{entry.label}</span>
  {/each}
{/snippet}
{#if active && values.frequencyScale}
  <div bind:this={scaleElement} class="waveform-frequency-scale" class:is-vertical={values.orientation === 'vertical'} aria-hidden="true">
    {@render scaleLabelSpans()}
  </div>
  {#if values.orientation === 'vertical'}
    <!-- The same column mirrored to the right edge: same labels, same geometry (only the first column is measured). -->
    <div class="waveform-frequency-scale is-vertical is-right" aria-hidden="true">
      {@render scaleLabelSpans()}
    </div>
  {/if}
{/if}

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

  /* The frequency scale: the canvas's layer and stacking (after it in the DOM, so above it), across the whole window
     width like the canvas, at the bottom edge above the system bar. Each label is centred on its band's x. */
  .waveform-frequency-scale {
    position: fixed;
    z-index: -1;
    left: 0;
    right: 0;
    bottom: calc(var(--android-safe-bottom) + var(--space-4));
    height: calc(var(--font-caption) * var(--line-height-caption));
    font-size: var(--font-caption);
    line-height: var(--line-height-caption);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    pointer-events: none;
  }

  .waveform-frequency-scale span {
    position: absolute;
    bottom: 0;
    transform: translateX(-50%);
  }

  /* Vertical: a column along the left edge (inside the system bar), over the whole window height like the canvas, so a
     label's top percentage (of the padding box = the window height) is its band's y; each label is centred on it. The
     padding is the visible band the labels must stay in: below the title bar (`--window-titlebar-height`, 0 without the
     custom title bar) and the status bar, above the bottom system bar with the bottom gap of the horizontal scale. The
     component reads it and leaves out a label that would reach outside (`frequencyScaleLabelsInside`). */
  .waveform-frequency-scale.is-vertical {
    top: 0;
    right: auto;
    bottom: 0;
    left: calc(var(--android-safe-left) + var(--space-4));
    height: auto;
    padding-top: calc(var(--window-titlebar-height) + var(--android-safe-top) + var(--space-4));
    padding-bottom: calc(var(--android-safe-bottom) + var(--space-4));
  }

  .waveform-frequency-scale.is-vertical span {
    bottom: auto;
    left: 0;
    transform: translateY(-50%);
  }

  /* Vertical, right edge: the same column (same rules, labels and visible band) at the right edge, right-aligned. */
  .waveform-frequency-scale.is-vertical.is-right {
    right: calc(var(--android-safe-right) + var(--space-4));
    left: auto;
  }

  .waveform-frequency-scale.is-vertical.is-right span {
    right: 0;
    left: auto;
  }
</style>
