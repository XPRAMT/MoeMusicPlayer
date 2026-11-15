package com.moemusicplayer.mediaindex

/**
 * Word-timed lyrics in the floating window (ADR 0041 D10), the same rules as `player-lyrics-rules/src/glide.rs` and
 * `words.rs` (the reference; checked against the vectors it generates): the smoothed
 * glide (hard knots exact, soft guides followed within 0.5x-1.5x of each stretch's average speed, monotone, C1) for the
 * karaoke edge, the strip's word glide (a monotone C1 cubic through per-line knots only: line starts, a word-timed
 * line's last-word end, the terminal estimate after a last line without word times), and the
 * static centre mask.
 */
internal object WordLyricsRules {
    const val GLIDE_MIN_SPEED = 0.2
    const val GLIDE_MAX_SPEED = 2.0
    /** A word is long when its speed is below this fraction of the line's average speed (`GLIDE_LONG_WORD_SPEED`). */
    const val GLIDE_LONG_WORD_SPEED = 0.5
    const val GLIDE_KNOT_WINDOW = 0.125
    const val MASK_BAND_EM = 1.0
    const val MASK_EDGE_EM = 1.0
    /** Half the karaoke edge's soft band in em of the line's font size (`KARAOKE_EDGE_EM`, the Now Playing value). */
    const val KARAOKE_EDGE_EM = 0.15

    /** `karaoke_edge_half_width`: half the soft band (px) of a line drawn at `fontPx`; 0 for an empty or invalid size. */
    fun karaokeEdgeHalfWidth(fontPx: Double): Double = if (fontPx.isFinite() && fontPx > 0) KARAOKE_EDGE_EM * fontPx else 0.0

    /**
     * `karaoke_edge_at`: the karaoke edge drawn at lyrics time `time`; null before the first word starts (the whole
     * line in the text colour, no accent at all), from then on the glide's value (resting at the last word's right).
     */
    fun karaokeEdgeAt(glide: List<GlidePiece>, time: Double): Double? =
        if (glide.isEmpty() || time < glide[0].t) null else glideValue(glide, time)

    /**
     * `karaoke_edge_centre`: where the soft band's centre is drawn for the glide's edge `edge` on a line whose edge
     * travels from `left` over `width` (first word's left to last word's right): the run stretched evenly so the centre
     * goes from `left - halfWidth` to `left + width + halfWidth` (the run's share clamped to 0..1), so the band comes in
     * and goes out completely. A `halfWidth` of 0, a `width` not above 0 or anything not finite returns `edge`.
     */
    fun karaokeEdgeCentre(edge: Double, left: Double, width: Double, halfWidth: Double): Double {
        if (!(halfWidth > 0 && halfWidth.isFinite() && width > 0 && width.isFinite()) || !(edge.isFinite() && left.isFinite())) {
            return edge
        }
        val share = ((edge - left) / width).coerceIn(0.0, 1.0)
        return left - halfWidth + share * (width + 2.0 * halfWidth)
    }

    /**
     * `karaoke_centre_at`: the soft band's centre at lyrics time `time` ([karaokeEdgeAt] mapped by [karaokeEdgeCentre]
     * over the glide's own run, its first value to its rest value); null before the first word starts.
     */
    fun karaokeCentreAt(glide: List<GlidePiece>, time: Double, halfWidth: Double): Double? {
        val edge = karaokeEdgeAt(glide, time) ?: return null
        val first = glide.first()
        return karaokeEdgeCentre(edge, first.v, glide.last().v - first.v, halfWidth)
    }

    /**
     * `karaoke_accent_share`: the share of the accent colour (0..1, the rest is the text colour) at `x` on a line whose
     * edge is at `edge` (null: not started, no accent): 1 up to `edge - halfWidth`, linear down to 0 at
     * `edge + halfWidth`, 0.5 on the edge; a `halfWidth` of 0 is a hard edge. What the text shader of
     * `GlLyricsRenderer` computes per pixel.
     */
    fun karaokeAccentShare(x: Double, edge: Double?, halfWidth: Double): Double = when {
        edge == null -> 0.0
        halfWidth > 0 -> ((edge + halfWidth - x) / (2 * halfWidth)).coerceIn(0.0, 1.0)
        x < edge -> 1.0
        else -> 0.0
    }

    /** From lyrics time `t` up to the next piece the value is `v + s u + c u^2` (`u` = time - `t`). */
    data class GlidePiece(val t: Double, val v: Double, val s: Double, val c: Double)

    /**
     * One line of the strip: its start, cell left edge, first glyph centre, last glyph centre and either its end (with
     * word times its last word's end, without them its own end time, not on the last line) or its duration cap
     * (`FloatingLyricsRules.lineCapMs`; null: none). [knotLineEnds] picks them per line.
     */
    class KnotLine(
        val startMs: Double,
        val cellStart: Double,
        val anchor: Double,
        val endMs: Double?,
        val lastCentre: Double,
        val capMs: Double? = null,
    )

    /**
     * `player-lyrics-rules` `knot_line_ends`, per line (never per file): with word times the last word's end; else the
     * line's own end time when it is after the start, except on the last line (its own end is the terminal knot,
     * `FloatingLyricsRules.terminalLineDurationMs`); else no end and the cap `FloatingLyricsRules.lineCapMs`.
     * Returns (endMs, capMs).
     */
    /**
     * `player-lyrics-rules` `whole_line_word`: the "none" mode karaoke word of a line without word times that has its
     * own end time, one word from its start to its end; null without an end after the start (not swept).
     */
    fun wholeLineWord(startMs: Double, ownEndMs: Double?): Pair<Double, Double>? =
        ownEndMs?.takeIf { it.isFinite() && it > startMs }?.let { startMs to it }

    fun knotLineEnds(startMs: Double, text: String, lastWordEndMs: Double?, ownEndMs: Double?, isLast: Boolean): Pair<Double?, Double?> {
        val own = ownEndMs?.takeIf { it.isFinite() && it > startMs && !isLast }
        val end = lastWordEndMs ?: own
        return end to (if (end == null) FloatingLyricsRules.lineCapMs(text).toDouble() else null)
    }

    /** `smooth_glide`: hard knots `(t, v)`, guides between knot j and j + 1, eased (speed 0) ends or not. */
    fun smoothGlide(hard: List<Pair<Double, Double>>, guides: List<List<Pair<Double, Double>>>, easeEnds: Boolean): List<GlidePiece> {
        val knots = ArrayList<Pair<Double, Double>>()
        val between = ArrayList<List<Pair<Double, Double>>>()
        var dropped = false
        hard.forEachIndexed { j, (t, v) ->
            if (!t.isFinite() || !v.isFinite()) {
                dropped = true
                return@forEachIndexed
            }
            val prev = knots.lastOrNull()
            if (prev != null) {
                if (t <= prev.first) {
                    dropped = true
                    return@forEachIndexed
                }
                between.add(if (dropped) emptyList() else guides.getOrElse(j - 1) { emptyList() })
                knots.add(t to maxOf(v, prev.second))
            } else {
                knots.add(t to v)
            }
            dropped = false
        }
        val n = knots.size
        if (n == 0) return emptyList()
        if (n == 1) return listOf(GlidePiece(knots[0].first, knots[0].second, 0.0, 0.0))
        fun span(j: Int) = knots[j + 1].first - knots[j].first
        val avg = DoubleArray(n - 1) { (knots[it + 1].second - knots[it].second) / span(it) }
        val tangent = DoubleArray(n)
        val window = DoubleArray(n)
        for (j in 0 until n) {
            if (j == 0 || j == n - 1) {
                val edge = if (j == 0) 0 else n - 2
                tangent[j] = if (easeEnds) 0.0 else avg[edge]
                window[j] = GLIDE_KNOT_WINDOW * span(edge)
                continue
            }
            val aL = avg[j - 1]
            val aR = avg[j]
            val lo = GLIDE_MIN_SPEED * maxOf(aL, aR)
            val hi = GLIDE_MAX_SPEED * minOf(aL, aR)
            val base = if (aL + aR > 0) 2 * aL * aR / (aL + aR) else 0.0
            tangent[j] = if (lo <= hi) base.coerceIn(lo, hi) else hi
            window[j] = GLIDE_KNOT_WINDOW * minOf(span(j - 1), span(j))
        }
        val pt = ArrayList<Double>()
        val pv = ArrayList<Double>()
        val ph = ArrayList<Boolean>()
        fun point(t: Double, v: Double, isHard: Boolean) {
            pt.add(t)
            pv.add(v)
            ph.add(isHard)
        }
        point(knots[0].first, knots[0].second, true)
        for (j in 0 until n - 1) {
            val lo = GLIDE_MIN_SPEED * avg[j]
            val hi = GLIDE_MAX_SPEED * avg[j]
            val at = knots[j].first + window[j]
            val av = knots[j].second + tangent[j] * window[j]
            val bt = knots[j + 1].first - window[j + 1]
            val bv = knots[j + 1].second - tangent[j + 1] * window[j + 1]
            point(at, av, false)
            var prevT = at
            var prevV = av
            for ((t, v) in between[j]) {
                if (!(t > prevT && t < bt && v.isFinite())) continue
                val low = maxOf(prevV + lo * (t - prevT), bv - hi * (bt - t))
                val high = minOf(prevV + hi * (t - prevT), bv - lo * (bt - t))
                val value = if (low <= high) v.coerceIn(low, high) else (low + high) / 2
                prevT = t
                prevV = value
                point(t, value, false)
            }
            point(bt, bv, false)
            point(knots[j + 1].first, knots[j + 1].second, true)
        }
        fun slope(k: Int) = (pv[k + 1] - pv[k]) / (pt[k + 1] - pt[k])
        val pieces = ArrayList<GlidePiece>()
        var cursorT = pt[0]
        var cursorV = pv[0]
        for (k in 1 until pt.size) {
            val t = pt[k]
            val v = pv[k]
            val sIn = slope(k - 1)
            val sOut = if (k + 1 < pt.size) slope(k) else 0.0
            var r = 0.0
            if (!ph[k] && k + 1 < pt.size && kotlin.math.abs(sOut - sIn) > 1e-12) {
                r = minOf(t - pt[k - 1], pt[k + 1] - t) / 2
            }
            if (t - r > cursorT) pieces.add(GlidePiece(cursorT, cursorV, sIn, 0.0))
            if (r > 0) {
                pieces.add(GlidePiece(t - r, v - sIn * r, sIn, (sOut - sIn) / (4 * r)))
                cursorT = t + r
                cursorV = v + sOut * r
            } else {
                cursorT = t
                cursorV = v
            }
        }
        pieces.add(GlidePiece(cursorT, cursorV, 0.0, 0.0))
        return pieces
    }

    private fun pieceIndex(pieces: List<GlidePiece>, time: Double): Int {
        var lo = 0
        var hi = pieces.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (pieces[mid].t <= time) lo = mid + 1 else hi = mid
        }
        return lo - 1
    }

    /** `[value, speed, half acceleration]` at `time` (`glide_at`). */
    fun glideAt(pieces: List<GlidePiece>, time: Double): DoubleArray {
        if (pieces.isEmpty()) return doubleArrayOf(0.0, 0.0, 0.0)
        val i = pieceIndex(pieces, time)
        if (i < 0) return doubleArrayOf(pieces[0].v, 0.0, 0.0)
        val p = pieces[i]
        val u = time - p.t
        return doubleArrayOf(p.v + u * (p.s + p.c * u), p.s + 2 * p.c * u, p.c)
    }

    /** The value at `time` (`glide_at`'s first component) without an allocation. */
    fun glideValue(pieces: List<GlidePiece>, time: Double): Double {
        if (pieces.isEmpty()) return 0.0
        val i = pieceIndex(pieces, time)
        if (i < 0) return pieces[0].v
        val p = pieces[i]
        val u = time - p.t
        return p.v + u * (p.s + p.c * u)
    }

    /** True while the glide still moves at `time` (frames are wanted). */
    fun glideMoving(pieces: List<GlidePiece>, time: Double): Boolean =
        pieces.size > 1 && time >= pieces[0].t && time < pieces[pieces.size - 1].t

    /** The karaoke edge of one line (`karaoke_glide`): hard at the first word's start and the last word's end. */
    fun karaokeGlide(spans: List<Pair<Double, Double>>, words: List<Pair<Double, Double>>): List<GlidePiece> {
        val n = minOf(spans.size, words.size)
        if (n == 0) return emptyList()
        // A gap between one word's right and the next word's left (the line's spaces, left out of the spans) takes no
        // time: the curve runs as if the gaps were not there and the edge jumps across a gap at the word's end.
        val closed = ArrayList<Pair<Double, Double>>(n)
        val bounds = ArrayList<Pair<Double, Double>>()
        var removed = 0.0
        for (i in 0 until n) {
            if (i > 0) {
                val gap = spans[i].first - spans[i - 1].second
                if (gap > 0.0) {
                    bounds.add((spans[i - 1].second - removed) to gap)
                    removed += gap
                }
            }
            closed.add((spans[i].first - removed) to (spans[i].second - removed))
        }
        val start = words[0].first
        var end = words[n - 1].second
        if (!(end > start)) end = start + 1
        // Hard knots: the line's start and end and, for every long word (slower than GLIDE_LONG_WORD_SPEED x the line's
        // average speed), its start and end; the other words are soft guides inside the stretch they fall in.
        val average = (closed[n - 1].second - closed[0].first) / (end - start)
        fun isLong(i: Int): Boolean {
            val width = closed[i].second - closed[i].first
            val time = words[i].second - words[i].first
            return width > 0.0 && time > 0.0 && width / time < GLIDE_LONG_WORD_SPEED * average
        }
        val hard = ArrayList<Pair<Double, Double>>()
        hard.add(start to closed[0].first)
        val guides = ArrayList<ArrayList<Pair<Double, Double>>>()
        guides.add(ArrayList())
        for (i in 0 until n) {
            if (isLong(i)) {
                for (knot in listOf(words[i].first to closed[i].first, words[i].second to closed[i].second)) {
                    if (knot.first > hard[hard.size - 1].first && knot.first < end) {
                        hard.add(knot)
                        guides.add(ArrayList())
                    }
                }
            } else {
                val stretch = guides[guides.size - 1]
                if (i > 0) stretch.add(words[i].first to closed[i].first)
                if (i < n - 1 && words[i].second < words[i + 1].first) stretch.add(words[i].second to closed[i].second)
            }
        }
        hard.add(end to closed[n - 1].second)
        return expandGaps(smoothGlide(hard, guides, false), bounds)
    }

    /** Opens the gaps `bounds` (`(x, width)` in the closed coordinate) of a glide that ran without them (`expand_gaps`). */
    private fun expandGaps(pieces: List<GlidePiece>, bounds: List<Pair<Double, Double>>): List<GlidePiece> {
        if (bounds.isEmpty()) return pieces
        fun offset(v: Double): Double {
            var sum = 0.0
            for ((x, width) in bounds) {
                if (x > v + 1e-9) break
                sum += width
            }
            return sum
        }
        val out = ArrayList<GlidePiece>(pieces.size + bounds.size)
        for ((i, piece) in pieces.withIndex()) {
            val until = if (i + 1 < pieces.size) pieces[i + 1].t else Double.POSITIVE_INFINITY
            val c = piece.c
            var t = piece.t
            var v = piece.v
            var s = piece.s
            while (true) {
                out.add(GlidePiece(t, v + offset(v), s, c))
                val x = bounds.firstOrNull { it.first > v + 1e-9 }?.first ?: break
                val d = v - x
                var u = Double.POSITIVE_INFINITY
                if (Math.abs(c) < 1e-12) {
                    if (s > 0.0) u = -d / s
                } else {
                    val disc = s * s - 4.0 * c * d
                    if (disc >= 0.0) {
                        val r = Math.sqrt(disc)
                        for (root in doubleArrayOf((-s - r) / (2.0 * c), (-s + r) / (2.0 * c))) {
                            if (root > 1e-9 && root < u) u = root
                        }
                    }
                }
                if (!u.isFinite() || t + u >= until - 1e-9) break
                t += u
                v = x
                s += 2.0 * c * u
            }
        }
        return out
    }

    /**
     * The continuous strip's glide knots `(lyrics ms, strip px)` (`word_strip_knots`), for line- and word-timed lyrics
     * alike. Each line is judged on its own: every line has its start knot, a word-timed line (`endMs`) its last word's
     * end, a line without word times that is not the last line one at `startMs + capMs` (its duration cap); an end knot
     * is skipped for one glyph, an end not after the start, a next start at or before it (a capped line then moves as
     * before), or a gap to the next start faster than the line. When the last line has no word times `finalArrivalMs`
     * adds the terminal knot (its last glyph centre), as the line glide does.
     */
    fun wordStripKnots(lines: List<KnotLine>, finalArrivalMs: Double? = null): List<Pair<Double, Double>> {
        val knots = ArrayList<Pair<Double, Double>>(lines.size * 2)
        fun push(t: Double, v: Double) {
            if (!t.isFinite() || !v.isFinite()) return
            while (knots.isNotEmpty() && knots[knots.size - 1].first >= t) knots.removeAt(knots.size - 1)
            knots.add(t to if (knots.isNotEmpty()) maxOf(v, knots[knots.size - 1].second) else v)
        }
        fun startOf(line: KnotLine) = line.cellStart + maxOf(0.0, line.anchor)
        for ((i, line) in lines.withIndex()) {
            val start = startOf(line)
            push(line.startMs, start)
            // A line without word times ends at its cap, unless it is the last line (the terminal knot below).
            val cap = line.capMs
            val end = line.endMs ?: (if (cap != null && cap > 0.0 && i + 1 < lines.size) line.startMs + cap else null) ?: continue
            val value = line.cellStart + maxOf(0.0, line.lastCentre)
            if (!(end > line.startMs && value > start)) continue
            // The gap to the next start is faster than the line when (next - value) / (nextMs - end) >
            // (value - start) / (end - start); cross-multiplied (both spans positive) so every language agrees.
            var next: KnotLine? = null
            for (j in i + 1 until lines.size) {
                if (lines[j].startMs.isFinite() && startOf(lines[j]).isFinite()) { next = lines[j]; break }
            }
            if (next != null) {
                val gapMs = next.startMs - end
                if (gapMs <= 0.0 || (startOf(next) - value) * (end - line.startMs) > (value - start) * gapMs) continue
            } else if (line.endMs == null) {
                continue // a capped line only ends before a next line
            }
            push(end, value)
        }
        val last = lines.lastOrNull()
        if (last != null && last.endMs == null && finalArrivalMs != null && finalArrivalMs > last.startMs) {
            push(finalArrivalMs, maxOf(startOf(last), last.cellStart + maxOf(0.0, last.lastCentre)))
        }
        return knots
    }

    /** The strip's word glide knots as parallel arrays (lyrics ms, strip px), built once per strip for [knotValue]. */
    class WordKnots(val times: DoubleArray, val values: DoubleArray) {
        companion object {
            fun of(knots: List<Pair<Double, Double>>): WordKnots =
                WordKnots(DoubleArray(knots.size) { knots[it].first }, DoubleArray(knots.size) { knots[it].second })
        }
    }

    /**
     * The word glide at lyrics time `time` as `[value, speed, c2, c3]` (`knot_cubic`): the monotone C1 cubic Hermite
     * through [knots] (tangents 0 at the first and last knot, inside the weighted harmonic mean of the neighbouring
     * slopes, Fritsch-Butland); the value at `time + u` is `value + speed u + c2 u^2 + c3 u^3` up to the next knot.
     */
    fun knotCubic(knots: List<Pair<Double, Double>>, time: Double): DoubleArray {
        if (knots.isEmpty()) return doubleArrayOf(0.0, 0.0, 0.0, 0.0)
        val k = WordKnots.of(knots)
        val out = DoubleArray(4)
        knotEval(k.times, k.values, time, out)
        return out
    }

    fun knotValue(knots: List<Pair<Double, Double>>, time: Double): Double = knotCubic(knots, time)[0]

    /** [knotValue] on prepared knots: a binary search for the segment, no allocation, the same numbers. */
    fun knotValue(knots: WordKnots, time: Double): Double = knotEval(knots.times, knots.values, time, null)

    /** The value at `time`; with `out` also `[value, speed, c2, c3]` written into it. */
    private fun knotEval(times: DoubleArray, values: DoubleArray, time: Double, out: DoubleArray?): Double {
        val count = times.size
        if (count == 0) {
            out?.fill(0.0)
            return 0.0
        }
        // The last knot at or before `time` (-1 before the first).
        var lo = 0
        var hi = count
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (times[mid] <= time) lo = mid + 1 else hi = mid
        }
        val index = lo - 1
        if (index < 0 || index >= count - 1) {
            val value = values[if (index < 0) 0 else count - 1]
            if (out != null) {
                out[0] = value
                out[1] = 0.0
                out[2] = 0.0
                out[3] = 0.0
            }
            return value
        }
        val t0 = times[index]
        val v0 = values[index]
        val h = times[index + 1] - t0
        val m0 = knotTangent(times, values, index)
        val m1 = knotTangent(times, values, index + 1)
        val d = (values[index + 1] - v0) / h
        val c2 = (3 * d - 2 * m0 - m1) / h
        val c3 = (m0 + m1 - 2 * d) / (h * h)
        val u = time - t0
        val value = v0 + u * (m0 + u * (c2 + u * c3))
        if (out != null) {
            out[0] = value
            out[1] = m0 + u * (2 * c2 + 3 * c3 * u)
            out[2] = c2 + 3 * c3 * u
            out[3] = c3
        }
        return value
    }

    private fun knotTangent(times: DoubleArray, values: DoubleArray, k: Int): Double {
        val count = times.size
        if (k == 0 || k >= count - 1) return 0.0
        val h0 = times[k] - times[k - 1]
        val h1 = times[k + 1] - times[k]
        if (h0 <= 0 || h1 <= 0) return 0.0
        val d0 = (values[k] - values[k - 1]) / h0
        val d1 = (values[k + 1] - values[k]) / h1
        if (d0 <= 0 || d1 <= 0) return 0.0
        val w0 = 2 * h1 + h0
        val w1 = h1 + 2 * h0
        return (w0 + w1) / (w0 / d0 + w1 / d1)
    }

    /**
     * The static continuous-mode mask's gradient stops `(offset 0..1, opacity)` (`centre_mask_stops`, experimental):
     * 0 -> `secondary` over the edge em, `secondary` -> `main` up to a `main` plateau of one em at the centre, mirrored
     * (absolute opacities, each clamped on its own, NaN = 1, secondary may exceed main); below four em the em shrinks
     * to a quarter of the area.
     */
    fun centreMaskStops(areaWidth: Double, emPx: Double, main: Double, secondary: Double): List<Pair<Double, Double>> {
        if (!(areaWidth > 0) || !(emPx > 0)) return emptyList()
        fun unit(v: Double) = if (v.isNaN()) 1.0 else v.coerceIn(0.0, 1.0)
        val m = unit(main)
        val a = unit(secondary)
        val e = minOf(emPx, areaWidth / 4)
        val edge = MASK_EDGE_EM * e
        val half = MASK_BAND_EM * e / 2
        val c = areaWidth / 2
        return listOf(0.0 to 0.0, edge to a, c - half to m, c + half to m, areaWidth - edge to a, areaWidth to 0.0)
            .map { (x, o) -> x / areaWidth to o }
    }

    fun centreMaskOpacity(x: Double, areaWidth: Double, emPx: Double, main: Double, secondary: Double): Double {
        val stops = centreMaskStops(areaWidth, emPx, main, secondary)
        if (stops.isEmpty()) return 0.0
        val p = (x / areaWidth).coerceIn(0.0, 1.0)
        var value = stops[0].second
        for (i in 0 until stops.size - 1) {
            val (a, va) = stops[i]
            val (b, vb) = stops[i + 1]
            if (p >= a && p <= b) {
                value = if (b > a) va + (vb - va) * (p - a) / (b - a) else vb
                if (p < b) break
            }
        }
        return value
    }
}
