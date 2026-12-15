/**
 * Word highlight on the Now Playing current line (ADR 0041 D8), karaoke style: ONE accent edge per line moves along
 * the smoothed karaoke glide (`karaokeGlide` in lyrics-glide.js, the same curve as the Windows and Android 「無」
 * mode): at the first word's start the edge is at the first word's left, at the last word's end the whole line is
 * lit; in between the words guide it with its speed kept within 0.5x-1.5x of the line's average. Sung text stays
 * accent until the line changes (fill mode `forwards`); unsung text keeps the line's own colour.
 *
 * The text is painted once and coloured by the compositor alone. The line has two still copies of its text, one in
 * the text colour and one in the accent colour. On every visual row each copy sits in a "window" (a clipping box over
 * that row): the window is translated along the row and the copy inside it by the opposite amount, so the glyphs
 * stay where they are and only the window's border moves. The text-colour window shows the row from the edge
 * onwards, the accent window up to the edge; their soft borders (a still mask, `2 * edge` wide) are complementary and
 * the accent layer is added to the other (`plus-lighter`), so every pixel is `accent * m + text * (1 - m)`.
 * The edge's coordinate is the share of the line's total width (the rows laid side by side in reading order); the soft
 * band's centre is that run stretched by half the band past both ends (`karaokeEdgeCentre`, the shared rule), so at
 * the first word's start no pixel has accent and from the last word's end on the whole line is accent.
 * This module holds the pure geometry: the curve's points (`karaokeLineAnimation`), each row's keyframes
 * (`karaokeRowFrames`) and the windows' boxes and shifts; `karaokeLine` in LyricsView.svelte measures the rows and
 * creates the animations. No style is written per frame: everything is set again only when the line, a seek,
 * play/pause, the offset or the wrapping changes. Word timing is not led (the 200 ms cue lead, ADR 0029, applies to
 * line changes), but a line whose end is too close to the next line's start arrives already compressed
 * (`sweepWordsBeforeNextLine`).
 * Reduced motion: no sweep; each word turns wholly accent when it starts (the points step) and the edge is hard.
 */

import { glideAt, karaokeGlide } from './lyrics-glide.js';

/** Quadratic glide pieces are sampled this many times inside for the piecewise-linear curve. */
export const KARAOKE_PIECE_SAMPLES = 4;

/**
 * The texts of the current line's words (Traditional when chosen).
 * @param {{ t: string }[]} words @param {string[] | null | undefined} texts same length, or none
 * @returns {string[]}
 */
export function wordTexts(words, texts) {
  return words.map((word, index) => (texts && texts.length === words.length ? texts[index] : word.t));
}

/**
 * The words the current line sweeps: its own word timing; for a line without word times that has its own end time
 * (`endMs` after `startMs`: SRT/ASS cue, yrc/QRC line), one word spanning the whole line from its start to its end
 * (`whole_line_word` in player-lyrics-rules); otherwise none (the line is not swept).
 * @param {{ startMs?: number | null, endMs?: number | null, text?: string | null, words?: { s: number, e: number, t: string }[] | null } | null | undefined} line
 * @returns {{ s: number, e: number, t: string }[]}
 */
export function karaokeWordsOf(line) {
  if (!line) return [];
  if (Array.isArray(line.words) && line.words.length > 0) return line.words;
  const { startMs, endMs, text } = line;
  if (!text || typeof startMs !== 'number' || !Number.isFinite(startMs)) return [];
  if (typeof endMs !== 'number' || !Number.isFinite(endMs) || !(endMs > startMs)) return [];
  return [{ s: startMs, e: endMs, t: text }];
}

/** @param {number} x */
const round = (x) => Math.round(x * 1e4) / 1e4;

/**
 * The single-edge animation of a word-timed line.
 * @param {{ s: number, e: number }[]} words word timing in lyric time (ms)
 * @param {number[]} widths each word's drawn width (px, any unit: only the shares count)
 * @param {number} positionMs the playback position now
 * @param {number} offsetMs the display offset (a line shows at `start - offset`)
 * @param {boolean} [reduced] prefers-reduced-motion: steps at the word starts instead of the sweep
 * @param {[number, number][]} [spaces] per word, the drawn width of the spaces at its start and at its end (same unit
 *   as `widths`): the line's spaces take no time and show no sweep, so a word's span leaves them out (`karaokeGlide`)
 * @param {{ timeAt: (positionMs: number) => number, bendsMs: number[] } | null} [timeline] how the playback
 *   clock maps positions onto time from now (`playbackClockTimeline`, ADR 0028): during a smooth correction the curve
 *   is laid out in wall time, with a point at each of the clock's rate changes, so the edge follows the clock's rate
 *   and equals its estimate at every moment. Without it the line runs at rate 1 from `positionMs`.
 * @returns {{ delayMs: number, durationMs: number, points: [number, number][] } | null} null when there is nothing
 *   to light; `points` are the curve as `[edge 0..1 (share of the line's total width), progress 0..1]`, linear between
 *   neighbours, progress never decreasing (two points at one progress are a jump)
 */
export function karaokeLineAnimation(words, widths, positionMs, offsetMs, reduced = false, spaces = [], timeline = null) {
  const n = Math.min(words.length, widths.length);
  const total = widths.slice(0, n).reduce((sum, w) => sum + Math.max(0, w || 0), 0);
  if (n === 0 || !(total > 0)) return null;
  /** @type {[number, number][]} */
  const spans = [];
  let x = 0;
  for (let i = 0; i < n; i += 1) {
    const w = Math.max(0, widths[i] || 0) / total;
    const lead = Math.min(w, Math.max(0, spaces[i]?.[0] || 0) / total);
    const trail = Math.min(w - lead, Math.max(0, spaces[i]?.[1] || 0) / total);
    spans.push([x + lead, x + w - trail]);
    x += w;
  }
  /** @type {[number, number][]} */
  const times = words.slice(0, n).map((w) => [w.s - offsetMs, w.e - offsetMs]);
  const glide = karaokeGlide(spans, times);
  const start = glide[0][0];
  const end = glide[glide.length - 1][0];
  const duration = Math.max(1, end - start);
  /** @type {[number, number][]} `[output 0..1, input 0..1]` */
  const points = [];
  if (reduced) {
    let lit = spans[0][0];
    points.push([lit, 0]);
    for (let i = 0; i < n; i += 1) {
      const at = Math.min(1, Math.max(0, (times[i][0] - start) / duration));
      points.push([lit, at]);
      lit = Math.max(lit, spans[i][1]);
      points.push([lit, at]);
    }
    points.push([1, 1]);
  } else {
    for (let i = 0; i + 1 < glide.length; i += 1) {
      const [t, , , c] = glide[i];
      const next = glide[i + 1][0];
      const steps = c !== 0 ? KARAOKE_PIECE_SAMPLES : 1;
      for (let k = 0; k < steps; k += 1) {
        const time = t + ((next - t) * k) / steps;
        points.push([glideAt(glide, time)[0], (time - start) / duration]);
      }
    }
    points.push([1, 1]);
  }
  if (timeline) return karaokeOnTimeline(points, start, duration, timeline);
  return {
    delayMs: Math.round(start - positionMs),
    durationMs: Math.round(duration),
    points: points.map(([v, p]) => [round(v), round(Math.min(1, Math.max(0, p)))]),
  };
}

/**
 * The same curve laid out on the clock's timeline: each point's progress becomes its share of the wall time from the
 * line's start to its end, and a point is added at each of the clock's rate changes (the edge there interpolated
 * between its neighbours), so the linear keyframe parts stay exact on both sides of every change.
 * @param {[number, number][]} points `[edge, progress]` over the position span `start..start + duration`
 * @param {number} start @param {number} duration
 * @param {{ timeAt: (positionMs: number) => number, bendsMs: number[] }} timeline
 */
function karaokeOnTimeline(points, start, duration, timeline) {
  const clamped = points.map(([v, p]) => /** @type {[number, number]} */ ([v, Math.min(1, Math.max(0, p))]));
  const bends = timeline.bendsMs.map((ms) => (ms - start) / duration);
  /** @type {[number, number][]} */
  const bent = [];
  for (const point of clamped) {
    const previous = bent[bent.length - 1];
    if (previous) {
      for (const bend of bends) {
        const from = bent[bent.length - 1];
        if (from[1] < bend && point[1] > bend) {
          const share = (bend - from[1]) / (point[1] - from[1]);
          bent.push([from[0] + (point[0] - from[0]) * share, bend]);
        }
      }
    }
    bent.push(point);
  }
  const begin = timeline.timeAt(start);
  const span = Math.max(1, timeline.timeAt(start + duration) - begin);
  return {
    delayMs: Math.round(begin),
    durationMs: Math.round(span),
    points: bent.map(([v, p]) => /** @type {[number, number]} */ ([round(v), round(Math.min(1, Math.max(0, (timeline.timeAt(start + p * duration) - begin) / span)))])),
  };
}

/** The windows reach this far (in em) past their row's ends and past the line's first and last rows, for glyph ink
 *  outside the row's box. LyricsView.svelte clips the layers with the same margin. */
export const KARAOKE_WINDOW_PAD_EM = 0.5;

/**
 * The soft band's half width in px from the computed `--lyric-line-edge` (`0.15em`, `0em`, or px).
 * @param {string} value @param {number} fontPx
 */
export function karaokeEdgePx(value, fontPx) {
  const text = String(value ?? '').trim();
  const number = parseFloat(text);
  if (!Number.isFinite(number) || number <= 0) return 0;
  return /em$/i.test(text) ? number * Math.max(0, fontPx || 0) : number;
}

/**
 * Where the soft band's centre is drawn for the curve's edge `edge` on a line whose edge travels from `left` over
 * `width` (the first word's left to where the edge rests at the end): the run stretched evenly so the centre goes from
 * `left - halfWidth` to `left + width + halfWidth` (the run's share clamped to 0..1), so the band comes in and goes out
 * completely: at the first word's start the line has no accent, at the last word's end all of it is accent. A
 * `halfWidth` of 0 (reduced motion), a `width` not above 0 or anything not finite returns `edge`. The shared rule's
 * `karaoke_edge_centre` (player-lyrics-rules; vectors `karaokeEdgeCentre`).
 * @param {number} edge @param {number} left @param {number} width @param {number} halfWidth
 */
export function karaokeEdgeCentre(edge, left, width, halfWidth) {
  if (!(halfWidth > 0 && Number.isFinite(halfWidth) && width > 0 && Number.isFinite(width)) || !(Number.isFinite(edge) && Number.isFinite(left))) {
    return edge;
  }
  const share = Math.min(1, Math.max(0, (edge - left) / width));
  return left - halfWidth + share * (width + 2 * halfWidth);
}

/**
 * The band's centre (px along the rows laid side by side) at each of the curve's points: `F * total` stretched by
 * `karaokeEdgeCentre` over the curve's own run (its first point to its last).
 * @param {[number, number][]} points the curve (`karaokeLineAnimation().points`)
 * @param {number} total the sum of the rows' widths @param {number} edge the soft band's half width (px)
 * @returns {number[]}
 */
export function karaokeLineCentres(points, total, edge) {
  if (points.length === 0) return [];
  const left = points[0][0] * total;
  const width = points[points.length - 1][0] * total - left;
  return points.map(([f]) => karaokeEdgeCentre(f * total, left, width, edge));
}

/**
 * One visual row's edge keyframes. The band's centre inside the row is `q = clamp(x - rowStart, -edge, rowWidth + edge)`
 * (px from the row's left), `x` being the curve's value as the band's centre (`karaokeLineCentres`: from half the band
 * left of the line at the first word's start to half the band right of it at the end, so the first row starts with
 * no accent and the last ends wholly accent). A keyframe is added where `x` crosses the row's two clamp bounds,
 * `rowStart - edge` and `rowStart + rowWidth + edge`: without it the linear run between two curve points would round
 * the corner off.
 * @param {[number, number][]} points the curve (`karaokeLineAnimation().points`)
 * @param {number} total the sum of the rows' widths
 * @param {number} rowStart the sum of the widths of the rows before this one
 * @param {number} rowWidth @param {number} edge the soft band's half width (px)
 * @returns {{ q: number, offset: number }[]}
 */
export function karaokeRowFrames(points, total, rowStart, rowWidth, edge) {
  if (!(total > 0) || points.length === 0) return [];
  const xs = karaokeLineCentres(points, total, edge);
  const low = rowStart - edge;
  const high = rowStart + rowWidth + edge;
  const qAt = (/** @type {number} */ x) => Math.min(rowWidth + edge, Math.max(-edge, x - rowStart));
  /** @type {{ q: number, offset: number }[]} */
  const frames = [];
  for (let k = 0; k < points.length; k += 1) {
    const x = xs[k];
    const at = points[k][1];
    if (k > 0) {
      const x0 = xs[k - 1];
      const at0 = points[k - 1][1];
      const bounds = x >= x0 ? [low, high] : [high, low];
      for (const bound of bounds) {
        if ((x0 < bound && bound < x) || (x < bound && bound < x0)) {
          frames.push({ q: qAt(bound), offset: at0 + ((at - at0) * (bound - x0)) / (x - x0) });
        }
      }
    }
    frames.push({ q: qAt(x), offset: at });
  }
  return frames;
}

/**
 * How far a row's window is translated when the edge is at `q`: the text-colour window (`base`) starts at the edge,
 * the accent window ends at it. The copy inside the window is translated by the opposite amount.
 * @param {'base' | 'accent'} layer @param {number} q @param {number} rowWidth
 */
export function karaokeWindowShift(layer, q, rowWidth) {
  return layer === 'base' ? q : q - rowWidth;
}

/**
 * The transform keyframes of one row's window and of the copy inside it (opposite, so the glyphs stay still).
 * @param {'base' | 'accent'} layer @param {{ q: number, offset: number }[]} frames @param {number} rowWidth
 * @returns {{ window: { transform: string, offset: number }[], copy: { transform: string, offset: number }[] }}
 */
export function karaokeWindowKeyframes(layer, frames, rowWidth) {
  const shifts = frames.map(({ q, offset }) => ({
    x: Math.round(karaokeWindowShift(layer, q, rowWidth) * 1000) / 1000 || 0,
    offset: Math.min(1, Math.max(0, offset)),
  }));
  return {
    window: shifts.map(({ x, offset }) => ({ transform: `translateX(${x}px)`, offset })),
    copy: shifts.map(({ x, offset }) => ({ transform: `translateX(${-x || 0}px)`, offset })),
  };
}

/**
 * The windows' boxes for a line's rows, in px from the line box's origin. A window is as wide as its row plus the
 * soft band (`2 * edge`) and the pad; the text-colour window's mask fades in over the band from its left side, the
 * accent window's fades out over the band to its right side, so with the shifts above both borders are centred on
 * the edge. Neighbouring rows meet halfway between them; the first and last rows reach `pad` past the line.
 * @param {{ left: number, top: number, bottom: number, width: number }[]} rows the rows' boxes
 * @param {number} lineHeight the line box's height @param {number} edge @param {number} pad
 * @returns {{ top: number, height: number, width: number, baseLeft: number, accentLeft: number, rowStart: number, rowWidth: number }[]}
 */
export function karaokeWindowBoxes(rows, lineHeight, edge, pad) {
  let rowStart = 0;
  return rows.map((row, index) => {
    const top = index === 0 ? -pad : (rows[index - 1].bottom + row.top) / 2;
    const bottom = index === rows.length - 1 ? lineHeight + pad : (row.bottom + rows[index + 1].top) / 2;
    const box = {
      top,
      height: bottom - top,
      width: row.width + 2 * edge + pad,
      baseLeft: row.left - edge,
      accentLeft: row.left - edge - pad,
      rowStart,
      rowWidth: row.width,
    };
    rowStart += row.width;
    return box;
  });
}

/**
 * What a row's window lets through at `x` (px from the row's left) when the edge is at `q`: 0 outside the window,
 * the mask's ramp over the band (`2 * edge`) at its soft side, 1 elsewhere. The two layers' values add up to 1 over
 * the row, and the accent's is the shared rule's `karaoke_accent_share` (player-lyrics-rules).
 * @param {'base' | 'accent'} layer @param {number} x @param {number} q @param {number} rowWidth
 * @param {number} edge @param {number} pad
 */
export function karaokeWindowAlpha(layer, x, q, rowWidth, edge, pad) {
  const [box] = karaokeWindowBoxes([{ left: 0, top: 0, bottom: 0, width: rowWidth }], 0, edge, pad);
  const left = (layer === 'base' ? box.baseLeft : box.accentLeft) + karaokeWindowShift(layer, q, rowWidth);
  const right = left + box.width;
  if (x < left || x > right) return 0;
  const band = 2 * edge;
  const inside = layer === 'base' ? x - left : right - x;
  if (!(band > 0)) return inside > 0 ? 1 : 0;
  return Math.min(1, Math.max(0, inside / band));
}

/**
 * The index of the word sung at `positionMs`, or -1 (before, after, or in a gap between words).
 * Zero-length words are never current.
 *
 * @param {{ s: number, e: number }[]} words
 * @param {number} positionMs
 * @param {number} offsetMs
 */
export function currentWordIndex(words, positionMs, offsetMs) {
  const t = positionMs + offsetMs;
  for (let index = words.length - 1; index >= 0; index -= 1) {
    const word = words[index];
    if (word.e > word.s && t >= word.s && t < word.e) return index;
  }
  return -1;
}
