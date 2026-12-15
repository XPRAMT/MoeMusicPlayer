// The smoothed karaoke glide (ADR 0041 D10) of the Now Playing page (`lyrics-word-highlight.js`): the same curve as
// `smooth_glide` / `karaoke_glide` in `crates/player-lyrics-rules/src/glide.rs` (the reference, which also drives the
// Windows 「無」 mode; Kotlin `WordLyricsRules` drives Android's) and checked against the vectors the Rust rules generate
// (`tests/lyrics-rules-vectors.test.mjs`). The continuous strip of the lyric windows is native only.
//
// Hard knots (the line start and end of a karaoke line) are hit exactly. Between two hard knots the curve
// follows soft guides (the words) but its speed stays within GLIDE_MIN_SPEED..GLIDE_MAX_SPEED x the stretch's average
// speed. Construction: a polyline through the hard knots and the guides, each guide clamped into what the speed band
// can reach from the previous point and still reach the end; each hard knot gets a tangent (a straight run of
// GLIDE_KNOT_WINDOW of the shorter neighbouring stretch on each side); every other corner is rounded by a symmetric
// quadratic blend over half of each neighbouring run. The speed is then piecewise linear between polyline slopes, so
// it never leaves the band, never goes negative (monotone) and is continuous (C1).
//
// A glide is a list of pieces `[t, v, s, c]`: from lyrics time `t` up to the next piece the value is
// `v + s u + c u^2` (`u = time - t`); the last piece is the rest value (s = c = 0). Before the first piece the value is
// the first piece's `v`.

export const GLIDE_MIN_SPEED = 0.2;
export const GLIDE_MAX_SPEED = 2.0;
/** Each hard knot's straight run on each side, as a fraction of the shorter neighbouring stretch. */
export const GLIDE_KNOT_WINDOW = 0.125;
/**
 * A word is long when its own speed (its width over its time) is below this fraction of the line's average speed: a
 * long word's start and end are hard knots (`karaokeGlide`).
 */
export const GLIDE_LONG_WORD_SPEED = 0.5;

/** @typedef {[number, number, number, number]} GlidePiece */

/** @param {number} x @param {number} lo @param {number} hi */
const clamp = (x, lo, hi) => Math.min(hi, Math.max(lo, x));

/**
 * The smoothed glide through hard knots `[t, v]` (strictly increasing times; later knots with an earlier or equal time
 * are dropped, values are made non-decreasing), with soft guides `guides[j]` (`[t, v]`, in time order) between knot j
 * and knot j + 1. `easeEnds`: the curve starts and stops with speed 0 (the strip rests outside it); otherwise it starts
 * and ends at the first and last stretch's average speed (the karaoke edge).
 * @param {[number, number][]} hard @param {[number, number][][]} guides @param {boolean} easeEnds
 * @returns {GlidePiece[]}
 */
export function smoothGlide(hard, guides, easeEnds) {
  /** @type {[number, number][]} */
  const knots = [];
  /** @type {[number, number][][]} */
  const between = [];
  let dropped = false;
  hard.forEach(([t, v], j) => {
    if (!Number.isFinite(t) || !Number.isFinite(v)) { dropped = true; return; }
    if (knots.length > 0 && t <= knots[knots.length - 1][0]) { dropped = true; return; }
    if (knots.length > 0) between.push(dropped ? [] : (guides[j - 1] ?? []));
    knots.push([t, knots.length > 0 ? Math.max(v, knots[knots.length - 1][1]) : v]);
    dropped = false;
  });
  const n = knots.length;
  if (n === 0) return [];
  if (n === 1) return [[knots[0][0], knots[0][1], 0, 0]];
  const avg = [];
  for (let j = 0; j + 1 < n; j += 1) avg.push((knots[j + 1][1] - knots[j][1]) / (knots[j + 1][0] - knots[j][0]));
  const span = (/** @type {number} */ j) => knots[j + 1][0] - knots[j][0];
  const tangent = [];
  const window = [];
  for (let j = 0; j < n; j += 1) {
    if (j === 0 || j === n - 1) {
      const a = avg[j === 0 ? 0 : n - 2];
      tangent.push(easeEnds ? 0 : a);
      window.push(GLIDE_KNOT_WINDOW * span(j === 0 ? 0 : n - 2));
      continue;
    }
    const aL = avg[j - 1];
    const aR = avg[j];
    const lo = GLIDE_MIN_SPEED * Math.max(aL, aR);
    const hi = GLIDE_MAX_SPEED * Math.min(aL, aR);
    const base = aL + aR > 0 ? (2 * aL * aR) / (aL + aR) : 0;
    tangent.push(lo <= hi ? clamp(base, lo, hi) : hi);
    window.push(GLIDE_KNOT_WINDOW * Math.min(span(j - 1), span(j)));
  }
  // The polyline: [t, v, hard].
  /** @type {[number, number, boolean][]} */
  const points = [[knots[0][0], knots[0][1], true]];
  for (let j = 0; j + 1 < n; j += 1) {
    const lo = GLIDE_MIN_SPEED * avg[j];
    const hi = GLIDE_MAX_SPEED * avg[j];
    const a = [knots[j][0] + window[j], knots[j][1] + tangent[j] * window[j]];
    const b = [knots[j + 1][0] - window[j + 1], knots[j + 1][1] - tangent[j + 1] * window[j + 1]];
    points.push([a[0], a[1], false]);
    let prev = a;
    for (const [t, v] of between[j] ?? []) {
      if (!(t > prev[0]) || !(t < b[0]) || !Number.isFinite(v)) continue;
      const low = Math.max(prev[1] + lo * (t - prev[0]), b[1] - hi * (b[0] - t));
      const high = Math.min(prev[1] + hi * (t - prev[0]), b[1] - lo * (b[0] - t));
      const value = low <= high ? clamp(v, low, high) : (low + high) / 2;
      prev = [t, value];
      points.push([t, value, false]);
    }
    points.push([b[0], b[1], false]);
    points.push([knots[j + 1][0], knots[j + 1][1], true]);
  }
  const slope = (/** @type {number} */ k) => (points[k + 1][1] - points[k][1]) / (points[k + 1][0] - points[k][0]);
  /** @type {GlidePiece[]} */
  const pieces = [];
  let cursor = [points[0][0], points[0][1]];
  for (let k = 1; k < points.length; k += 1) {
    const [t, v, isHard] = points[k];
    const sIn = slope(k - 1);
    const sOut = k + 1 < points.length ? slope(k) : 0;
    let r = 0;
    if (!isHard && k + 1 < points.length && Math.abs(sOut - sIn) > 1e-12) {
      r = Math.min(t - points[k - 1][0], points[k + 1][0] - t) / 2;
    }
    if (t - r > cursor[0]) pieces.push([cursor[0], cursor[1], sIn, 0]);
    if (r > 0) {
      pieces.push([t - r, v - sIn * r, sIn, (sOut - sIn) / (4 * r)]);
      cursor = [t + r, v + sOut * r];
    } else {
      cursor = [t, v];
    }
  }
  pieces.push([cursor[0], cursor[1], 0, 0]);
  return pieces;
}

/** Index of the piece in effect at `time` (-1 before the first). @param {GlidePiece[]} pieces @param {number} time */
function pieceIndex(pieces, time) {
  let lo = 0;
  let hi = pieces.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (pieces[mid][0] <= time) lo = mid + 1; else hi = mid;
  }
  return lo - 1;
}

/**
 * The glide at lyrics time `time` as `[value, speed, halfAcceleration]`: the value at `time + u` is
 * `value + speed u + halfAcceleration u^2` up to the next piece. `[0, 0, 0]` for an empty glide.
 * @param {GlidePiece[]} pieces @param {number} time @returns {[number, number, number]}
 */
export function glideAt(pieces, time) {
  if (pieces.length === 0) return [0, 0, 0];
  const i = pieceIndex(pieces, time);
  if (i < 0) return [pieces[0][1], 0, 0];
  const [t, v, s, c] = pieces[i];
  const u = time - t;
  return [v + u * (s + c * u), s + 2 * c * u, c];
}

/**
 * The karaoke edge of one line (「無」 mode, Now Playing): the x (in the row's own px, or any word-width coordinate)
 * up to which the line is lit. Hard at the first word's start (its left edge) and the last word's end (its right edge,
 * the whole line lit); each word's start (left edge) and end (right edge) guide it in between.
 * @param {[number, number][]} spans `[left, right]` per word @param {[number, number][]} words `[start, end]` per word
 * @returns {GlidePiece[]}
 */
export function karaokeGlide(spans, words) {
  const n = Math.min(spans.length, words.length);
  if (n === 0) return [];
  /** @type {[number, number][]} */
  const closed = [];
  /** @type {[number, number][]} `[closed x of the gap, its width]` */
  const bounds = [];
  let removed = 0;
  for (let i = 0; i < n; i += 1) {
    if (i > 0) {
      const gap = spans[i][0] - spans[i - 1][1];
      if (gap > 0) {
        bounds.push([spans[i - 1][1] - removed, gap]);
        removed += gap;
      }
    }
    closed.push([spans[i][0] - removed, spans[i][1] - removed]);
  }
  const start = words[0][0];
  let end = words[n - 1][1];
  if (!(end > start)) end = start + 1;
  // Hard knots: the line's start and end and, for every long word (slower than GLIDE_LONG_WORD_SPEED x the line's
  // average speed), its start and its end; the other words are soft guides inside the stretch they fall in. A line
  // without a long word is one stretch between its two ends.
  const average = (closed[n - 1][1] - closed[0][0]) / (end - start);
  const long = (/** @type {number} */ i) => {
    const width = closed[i][1] - closed[i][0];
    const time = words[i][1] - words[i][0];
    return width > 0 && time > 0 && width / time < GLIDE_LONG_WORD_SPEED * average;
  };
  /** @type {[number, number][]} */
  const hard = [[start, closed[0][0]]];
  /** @type {[number, number][][]} */
  const guides = [[]];
  for (let i = 0; i < n; i += 1) {
    if (long(i)) {
      for (const knot of /** @type {[number, number][]} */ ([[words[i][0], closed[i][0]], [words[i][1], closed[i][1]]])) {
        if (knot[0] > hard[hard.length - 1][0] && knot[0] < end) {
          hard.push(knot);
          guides.push([]);
        }
      }
    } else {
      const stretch = guides[guides.length - 1];
      if (i > 0) stretch.push([words[i][0], closed[i][0]]);
      if (i < n - 1 && words[i][1] < words[i + 1][0]) stretch.push([words[i][1], closed[i][1]]);
    }
  }
  hard.push([end, closed[n - 1][1]]);
  return expandGaps(smoothGlide(hard, guides, false), bounds);
}

/**
 * Opens the gaps `bounds` (`[x, width]` in the closed coordinate, ascending) of a glide that ran without them: from the
 * instant the curve reaches a gap's x on, every value is `width` larger. A piece that crosses a gap is split there.
 * @param {GlidePiece[]} pieces @param {[number, number][]} bounds @returns {GlidePiece[]}
 */
function expandGaps(pieces, bounds) {
  if (bounds.length === 0) return pieces;
  const offset = (/** @type {number} */ v) => {
    let sum = 0;
    for (const [x, width] of bounds) {
      if (x > v + 1e-9) break;
      sum += width;
    }
    return sum;
  };
  /** @type {GlidePiece[]} */
  const out = [];
  pieces.forEach((piece, i) => {
    const until = i + 1 < pieces.length ? pieces[i + 1][0] : Infinity;
    const c = piece[3];
    let [t, v, s] = piece;
    for (;;) {
      out.push([t, v + offset(v), s, c]);
      const bound = bounds.find((b) => b[0] > v + 1e-9);
      if (!bound) break;
      const x = bound[0];
      const d = v - x;
      let u = Infinity;
      if (Math.abs(c) < 1e-12) {
        if (s > 0) u = -d / s;
      } else {
        const disc = s * s - 4 * c * d;
        if (disc >= 0) {
          const r = Math.sqrt(disc);
          for (const root of [(-s - r) / (2 * c), (-s + r) / (2 * c)]) if (root > 1e-9 && root < u) u = root;
        }
      }
      if (!Number.isFinite(u) || t + u >= until - 1e-9) break;
      t += u;
      v = x;
      s += 2 * c * u;
    }
  });
  return out;
}
