<script lang="ts">
  // The "waveform" effect style (ADR 0059): one or two curves through the 48 band levels, drawn by one
  // full-window WebGL 2 fragment shader on its own canvas, fixed over the whole window behind every now-playing
  // control (the same stacking as NowPlayingVisualizer). This component is mounted only while `settings.style` is
  // `waveform`. The data path is the one of the other styles: the `visualizer-bands` event (96 values, at the fixed
  // `VISUALIZER_SENSITIVITY_PERCENT`), the shared smoothing (`stepVisualizerBands`) and the shared energy / bass /
  // flow steps for the colour.
  // Each frame: one smoothing step, a 48 x 3 texture upload, the colour flow and beat of the passes it draws and one draw
  // (fills) or up to three (thin lines: field, composite, strips; see "WebGL 2" below). Settings-derived uniforms are
  // uploaded only when the settings change, the size (and the glow field's texture) only when the window changes. The
  // orientation and the flip are shader uniforms (the canvas always has the window's size; nothing is rotated with CSS).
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
    WAVEFORM_GLOW_FIELD_EXP,
    WAVEFORM_GLOW_FIELD_SIGNED,
    WAVEFORM_GLOW_SHADERS,
    WAVEFORM_GLOW_UNIFORMS,
    WAVEFORM_ROW_COUNT,
    WAVEFORM_TEXTURE_BYTES,
    WAVEFORM_UNIFORMS,
    WAVEFORM_VERTEX_SHADER,
    WAVEFORM_SCALE_HIGH_HZ,
    createWaveformUniforms,
    frequencyScaleLabels,
    frequencyScaleLabelsInside,
    waveformCanvasSize,
    waveformGlowFieldSize,
    waveformStripColumns,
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
  // Programs (ADR 0059, "Thin lines: a low-resolution glow"): `full` is the single full-window shader; it draws the fills
  // (and thin lines when the glow field cannot be built). Thin lines are `glow`: the field pass into `glowTexture`
  // (through `framebuffer`), the composite pass and the strip pass, all without vertex buffers (an empty vertex array;
  // positions come from gl_VertexID / gl_InstanceID). The field format is `signed` (RGBA16F, 1/4 of the canvas per axis)
  // when the context can render half floats (EXT_color_buffer_float or EXT_color_buffer_half_float and a complete
  // framebuffer), else `exp` (RG8, 1/2 per axis; `WAVEFORM_GLOW_FACTORS`). Blending is off: every pixel is written by
  // one full-window pass (or the clear) and the strips overwrite theirs.
  type Pass = { program: WebGLProgram; uniforms: Record<string, WebGLUniformLocation | null> };
  type Glow = { format: WaveformGlowField; field: Pass; composite: Pass; strip: Pass };
  type Built = {
    full: Pass;
    glow: Glow | null;
    /** Every program, for the uploads that go to all of them (refilled only when `glow` changes). */
    passes: Pass[];
    bands: WebGLTexture;
    glowTexture: WebGLTexture;
    framebuffer: WebGLFramebuffer;
    vertexArray: WebGLVertexArrayObject;
  };
  type WaveformGlowField = typeof WAVEFORM_GLOW_FIELD_SIGNED | typeof WAVEFORM_GLOW_FIELD_EXP;
  let gl: WebGL2RenderingContext | null = null;
  let built: Built | null = null;

  function compile(context: WebGL2RenderingContext, type: number, source: string): WebGLShader {
    const shader = context.createShader(type);
    if (!shader) throw new Error('shader');
    context.shaderSource(shader, source);
    context.compileShader(shader);
    if (!context.getShaderParameter(shader, context.COMPILE_STATUS)) {
      const log = context.getShaderInfoLog(shader);
      context.deleteShader(shader);
      throw new Error(log ?? 'shader');
    }
    return shader;
  }

  function link(context: WebGL2RenderingContext, vertexSource: string, fragmentSource: string, names: readonly string[]): Pass {
    const program = context.createProgram();
    if (!program) throw new Error('program');
    try {
      for (const [type, source] of [[context.VERTEX_SHADER, vertexSource], [context.FRAGMENT_SHADER, fragmentSource]] as const) {
        const shader = compile(context, type, source);
        context.attachShader(program, shader);
        // The program keeps the attached shader; it is freed with the program.
        context.deleteShader(shader);
      }
      context.linkProgram(program);
      if (!context.getProgramParameter(program, context.LINK_STATUS)) throw new Error(context.getProgramInfoLog(program) ?? 'link');
    } catch (error) {
      context.deleteProgram(program);
      throw error;
    }
    const uniforms: Pass['uniforms'] = {};
    for (const name of names) uniforms[name] = context.getUniformLocation(program, name);
    // Fixed texture units: the bands on 0, the glow field on 1.
    context.useProgram(program);
    context.uniform1i(uniforms.uBands, 0);
    if (uniforms.uGlowTex) context.uniform1i(uniforms.uGlowTex, 1);
    return { program, uniforms };
  }

  function linkGlow(context: WebGL2RenderingContext, format: WaveformGlowField): Glow {
    const shaders = WAVEFORM_GLOW_SHADERS[format];
    const made: Pass[] = [];
    try {
      for (const [vertex, fragment] of [
        [WAVEFORM_VERTEX_SHADER, shaders.field],
        [WAVEFORM_VERTEX_SHADER, shaders.composite],
        [shaders.stripVertex, shaders.stripFragment],
      ]) made.push(link(context, vertex, fragment, WAVEFORM_GLOW_UNIFORMS));
    } catch (error) {
      for (const pass of made) context.deleteProgram(pass.program);
      throw error;
    }
    return { format, field: made[0], composite: made[1], strip: made[2] };
  }

  function deleteGlow(context: WebGL2RenderingContext, glow: Glow | null): void {
    if (!glow) return;
    context.deleteProgram(glow.field.program);
    context.deleteProgram(glow.composite.program);
    context.deleteProgram(glow.strip.program);
  }

  function setGlow(resources: Built, glow: Glow | null): void {
    resources.glow = glow;
    resources.passes = glow ? [resources.full, glow.field, glow.composite, glow.strip] : [resources.full];
    // New programs start without any uniform values.
    uniformsDirty = true;
    colorsDirty = true;
  }

  function deleteBuilt(context: WebGL2RenderingContext, resources: Built): void {
    deleteGlow(context, resources.glow);
    context.deleteProgram(resources.full.program);
    context.deleteTexture(resources.bands);
    context.deleteTexture(resources.glowTexture);
    context.deleteFramebuffer(resources.framebuffer);
    context.deleteVertexArray(resources.vertexArray);
  }

  function initGl(): boolean {
    if (gl && built && !gl.isContextLost()) return true;
    if (!canvas) return false;
    let context: WebGL2RenderingContext | null = null;
    let full: Pass | null = null;
    let glow: Glow | null = null;
    let bands: WebGLTexture | null = null;
    let glowTexture: WebGLTexture | null = null;
    let framebuffer: WebGLFramebuffer | null = null;
    let vertexArray: WebGLVertexArrayObject | null = null;
    try {
      context = canvas.getContext('webgl2', { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false });
      if (!context) { drawable = false; return false; }
      bands = context.createTexture();
      glowTexture = context.createTexture();
      framebuffer = context.createFramebuffer();
      vertexArray = context.createVertexArray();
      if (!bands || !glowTexture || !framebuffer || !vertexArray) throw new Error('resource');
      full = link(context, WAVEFORM_VERTEX_SHADER, WAVEFORM_FRAGMENT_SHADER, WAVEFORM_UNIFORMS);
      // Rendering into a half-float texture needs one of these extensions (getExtension also enables it); without them,
      // or when a program fails to build, thin lines step down to the 8-bit field and then to the full-window program.
      const halfFloat = !!(context.getExtension('EXT_color_buffer_float') || context.getExtension('EXT_color_buffer_half_float'));
      for (const format of halfFloat ? [WAVEFORM_GLOW_FIELD_SIGNED, WAVEFORM_GLOW_FIELD_EXP] : [WAVEFORM_GLOW_FIELD_EXP]) {
        try { glow = linkGlow(context, format); break; } catch (error) { console.warn(`[waveform] ${format} glow programs failed`, error); }
      }
      context.activeTexture(context.TEXTURE1);
      context.bindTexture(context.TEXTURE_2D, glowTexture);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.LINEAR);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
      context.activeTexture(context.TEXTURE0);
      context.bindTexture(context.TEXTURE_2D, bands);
      context.pixelStorei(context.UNPACK_ALIGNMENT, 1);
      context.texImage2D(context.TEXTURE_2D, 0, context.R8, bandWidth, WAVEFORM_ROW_COUNT, 0, context.RED, context.UNSIGNED_BYTE, bytes);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MIN_FILTER, context.NEAREST);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_MAG_FILTER, context.NEAREST);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_S, context.CLAMP_TO_EDGE);
      context.texParameteri(context.TEXTURE_2D, context.TEXTURE_WRAP_T, context.CLAMP_TO_EDGE);
      context.bindVertexArray(vertexArray);
      context.disable(context.BLEND);
      const resources: Built = { full, glow: null, passes: [], bands, glowTexture, framebuffer, vertexArray };
      setGlow(resources, glow);
      gl = context;
      built = resources;
      sizeDirty = true;
      return true;
    } catch (error) {
      console.warn('[waveform] WebGL 2 setup failed', error);
      if (context && !context.isContextLost()) {
        deleteGlow(context, glow);
        if (full) context.deleteProgram(full.program);
        context.deleteTexture(bands);
        context.deleteTexture(glowTexture);
        context.deleteFramebuffer(framebuffer);
        context.deleteVertexArray(vertexArray);
      }
      gl = null;
      built = null;
      drawable = false;
      return false;
    }
  }

  function handleContextLost(event: Event): void {
    event.preventDefault();
    stopLoop();
    // Every resource of a lost context is gone with it (delete calls would be no-ops); the restore builds them all again.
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
  /** The canvas in device pixels, its capped pixel ratio and the glow field's size; set by applySize. */
  let canvasWidth = 1;
  let canvasHeight = 1;
  let canvasRatio = 1;
  let fieldWidth = 2;
  let fieldHeight = 2;
  /** The strip pass's grid columns per line and its instance count; recomputed when the size or the settings change. */
  let layoutDirty = true;
  let stripInstances = 0;
  /** The resources whose glow field was last allocated (a rebuilt context needs a new one even at the same size). */
  let fieldAllocatedFor: Built | null = null;

  /**
   * (Re)allocates the glow field at the field size of the canvas, only on a size change. A framebuffer that is not
   * complete steps the thin lines down: `signed` to `exp`, `exp` to none (the full-window program draws them).
   */
  function allocateGlowField(context: WebGL2RenderingContext, resources: Built): void {
    while (resources.glow) {
      const signed = resources.glow.format === WAVEFORM_GLOW_FIELD_SIGNED;
      const size = waveformGlowFieldSize(canvasWidth, canvasHeight, resources.glow.format);
      fieldWidth = size.width;
      fieldHeight = size.height;
      context.activeTexture(context.TEXTURE1);
      context.bindTexture(context.TEXTURE_2D, resources.glowTexture);
      if (signed) context.texImage2D(context.TEXTURE_2D, 0, context.RGBA16F, fieldWidth, fieldHeight, 0, context.RGBA, context.HALF_FLOAT, null);
      else context.texImage2D(context.TEXTURE_2D, 0, context.RG8, fieldWidth, fieldHeight, 0, context.RG, context.UNSIGNED_BYTE, null);
      context.activeTexture(context.TEXTURE0);
      context.bindFramebuffer(context.FRAMEBUFFER, resources.framebuffer);
      context.framebufferTexture2D(context.FRAMEBUFFER, context.COLOR_ATTACHMENT0, context.TEXTURE_2D, resources.glowTexture, 0);
      const complete = context.checkFramebufferStatus(context.FRAMEBUFFER) === context.FRAMEBUFFER_COMPLETE;
      context.bindFramebuffer(context.FRAMEBUFFER, null);
      if (complete) return;
      console.warn(`[waveform] the ${resources.glow.format} glow field cannot be rendered to`);
      let next: Glow | null = null;
      if (signed) {
        try { next = linkGlow(context, WAVEFORM_GLOW_FIELD_EXP); } catch (error) { console.warn('[waveform] exp glow programs failed', error); }
      }
      deleteGlow(context, resources.glow);
      setGlow(resources, next);
    }
  }

  function applySize(context: WebGL2RenderingContext, resources: Built): void {
    if (!canvas) return;
    const size = waveformCanvasSize(window.innerWidth, window.innerHeight, window.devicePixelRatio || 1);
    sizeDirty = false;
    canvasDpr = window.devicePixelRatio || 1;
    if (canvas.width !== size.width || canvas.height !== size.height) {
      canvas.width = size.width;
      canvas.height = size.height;
    }
    const resized = size.width !== canvasWidth || size.height !== canvasHeight;
    canvasWidth = size.width;
    canvasHeight = size.height;
    canvasRatio = size.dpr;
    // A new size, or the first size of a (re)built context: the field is allocated again; otherwise it is kept.
    if (resized || fieldAllocatedFor !== resources) {
      allocateGlowField(context, resources);
      fieldAllocatedFor = resources;
    }
    context.viewport(0, 0, size.width, size.height);
    const { passes } = resources;
    for (let i = 0; i < passes.length; i += 1) {
      context.useProgram(passes[i].program);
      context.uniform2f(passes[i].uniforms.uRes, size.width, size.height);
      context.uniform1f(passes[i].uniforms.uDpr, size.dpr);
    }
    layoutDirty = true;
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

  function onBands(payload: VisualizerBandsEvent): void {
    if (!active) return;
    visualizerTargetsFromBands(payload?.bands, VISUALIZER_SENSITIVITY_PERCENT, rawTarget);
    lastBandsAt = performance.now();
    // Changes only with the analysed sample rate; an equal value does not touch the labels.
    const next = Number(payload?.highHz);
    if (Number.isFinite(next) && next > 0 && next !== highHz) highHz = next;
  }

  function uploadSettings(context: WebGL2RenderingContext, { program, uniforms }: Pass): void {
    context.useProgram(program);
    context.uniform1fv(uniforms.uRow, settingUniforms.row);
    context.uniform1fv(uniforms.uPos, settingUniforms.pos);
    context.uniform1fv(uniforms.uSign, settingUniforms.sign);
    context.uniform1f(uniforms.uTwo, settingUniforms.two);
    context.uniform1f(uniforms.uFill, settingUniforms.fill);
    context.uniform1fv(uniforms.uBound, settingUniforms.bound);
    context.uniform1f(uniforms.uVertical, settingUniforms.vertical);
    context.uniform1f(uniforms.uFlip, settingUniforms.flip);
    context.uniform1fv(uniforms.uAmp, settingUniforms.amp);
    context.uniform1f(uniforms.uOpacity, settingUniforms.opacity);
    context.uniform1f(uniforms.uShape, settingUniforms.shape);
    context.uniform1f(uniforms.uGlow, settingUniforms.glow);
  }

  /** Makes a pass current with this frame's colour flow and beat. */
  function usePass(context: WebGL2RenderingContext, { program, uniforms }: Pass, beat: number): void {
    context.useProgram(program);
    context.uniform1f(uniforms.uFlow, flow);
    context.uniform1f(uniforms.uBeat, beat);
  }

  function frame(now: number): void {
    frameId = requestAnimationFrame(frame);
    const context = gl;
    const resources = built;
    if (!context || !resources || context.isContextLost()) return;
    const dt = lastFrameAt > 0 ? Math.min(0.1, (now - lastFrameAt) / 1000) : 0;
    lastFrameAt = now;
    if (now - lastBandsAt > VISUALIZER_STALE_MS) rawTarget.fill(0);
    visualizerMixTargets(rawTarget, target, true);
    const mean = stepVisualizerBands(shown, target, dt, values.smoothingPercent);
    waveformTextureBytes(shown, bytes);
    energy = stepVisualizerEnergy(energy, mean, dt);
    bass = stepVisualizerBass(bass, visualizerLowMean(shown, true), dt);
    flow += visualizerFlowStep(dt, visualizerSpeedFactor(values), energy, bass);
    if (sizeDirty || window.devicePixelRatio !== canvasDpr) applySize(context, resources);
    const { passes } = resources;
    if (uniformsDirty) {
      for (let i = 0; i < passes.length; i += 1) uploadSettings(context, passes[i]);
      uniformsDirty = false;
      layoutDirty = true;
    }
    if (colorsDirty) {
      for (let i = 0; i < passes.length; i += 1) {
        context.useProgram(passes[i].program);
        context.uniform3fv(passes[i].uniforms.uA, colorText);
        context.uniform3fv(passes[i].uniforms.uB, colorAccent);
      }
      colorsDirty = false;
    }
    const glow = resources.glow;
    if (layoutDirty) {
      const columns = waveformStripColumns(canvasWidth, canvasHeight, canvasRatio, settingUniforms.vertical);
      stripInstances = columns * (settingUniforms.two ? 2 : 1);
      if (glow) {
        context.useProgram(glow.strip.program);
        context.uniform1f(glow.strip.uniforms.uCols, columns);
      }
      layoutDirty = false;
    }
    const beat = Math.min(1, bass);
    context.clearColor(0, 0, 0, 0);
    context.clear(context.COLOR_BUFFER_BIT);
    context.bindTexture(context.TEXTURE_2D, resources.bands);
    context.texSubImage2D(context.TEXTURE_2D, 0, 0, 0, bandWidth, WAVEFORM_ROW_COUNT, context.RED, context.UNSIGNED_BYTE, bytes);
    if (settingUniforms.fill || !glow) {
      // Fills (and thin lines without a glow field): the one full-window program.
      usePass(context, resources.full, beat);
      context.drawArrays(context.TRIANGLES, 0, 3);
      return;
    }
    if (settingUniforms.glow > 0) {
      // The glow field at its lower resolution, then every pixel's glow rebuilt from it.
      context.bindFramebuffer(context.FRAMEBUFFER, resources.framebuffer);
      context.viewport(0, 0, fieldWidth, fieldHeight);
      usePass(context, glow.field, beat);
      context.drawArrays(context.TRIANGLES, 0, 3);
      context.bindFramebuffer(context.FRAMEBUFFER, null);
      context.viewport(0, 0, canvasWidth, canvasHeight);
      usePass(context, glow.composite, beat);
      context.drawArrays(context.TRIANGLES, 0, 3);
    }
    // The exact core (and the glow next to it) on one box per line and grid column, over the composite.
    usePass(context, glow.strip, beat);
    context.drawArraysInstanced(context.TRIANGLES, 0, 6, stripInstances);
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
    if (gl && built && !gl.isContextLost()) deleteBuilt(gl, built);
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
