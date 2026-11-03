# ADR 0005: Listening-time accounting and weighted shuffle

## Status

Accepted

## Context

Shuffle should favor tracks with less listening relative to their duration while remaining random. Listening time must follow actual audio playback, including when the renderer is throttled or minimized, and must not be confused by seek jumps, pauses, queue duplicates, or rapid track changes. The active traversal also needs to remain stable so Previous and restart preserve the order already presented.

## Decisions

- The audio worker measures only Playing segments. For each segment, credited time is the increase in the lesser of monotonic elapsed time and natural audio-position advance, minus time already credited in that segment. State transitions, track changes, seeks, stops, and natural end close the segment before changing identity; a seek jump itself contributes no time. Muting does not stop accounting.
- The actor keeps cumulative per-track counters under opaque runtime identities and exposes dirty checkpoints. It does not write SQLite. A background service collector maps identities to stable Track IDs, persists batches transactionally, and clears only counters acknowledged by SQLite.
- SQLite uses a fresh runtime UUID plus owner PID and process-start identity. Checkpoints are idempotent watermarks. Normal shutdown pauses audio, flushes the final batch, then finishes the runtime. A missing process or reused PID can be cleaned up; unknown process identity or access errors preserve the runtime.
- The collector checkpoints at most every five seconds while healthy and wakes at playback boundaries. On database errors it retains dirty counters and retries; the five-second crash-loss bound applies only while persistence is healthy. Persistence errors are exposed through the existing playback snapshot error path without replacing an audio or restore error.
- Each slot's play ratio is `r = played_ms / duration_ms`; unknown or zero duration counts as `r = 0` (the former neutral weight). A new shuffle traversal ranks the remaining slots 0.. by ascending `r`, with equal ratios placed in random order, and scores each slot `rank + U * k` with `U ~ Uniform(0, 1)` and window `k = max(1, floor(queue_entries / 4))`, where `queue_entries` counts every queue entry including the selected one. Slots play in ascending score; the selected entry stays pinned first. Duplicate playlist entries remain separate slots but use their Track ID's shared statistics. (Rank window adopted 2026-10-30; it replaces `score = 1 / (1 + r) + U`.)
- Statistics are read when a new queue traversal is generated or shuffle is turned on. The current traversal is not reordered during playback.
- With Shuffle and Repeat All both on (since 2026-10-30, Windows and Android), reaching the last slot plans the next round from the latest statistics (Android writes pending listening time first) with the same rank window; it takes effect when the wrap is committed by Next or the natural-end walk. The new round's first track differs from the last track heard whenever the queue holds another track. The finished round is kept in memory as the previous round, so Previous from the first slot returns to its last track and Next then re-enters the planned round. Only the active traversal is saved in the session; after restart the next round is planned again. Any reorder, shuffle toggle or repeat-mode change discards the planned and previous rounds.
- Preferences (including shuffle/repeat mode) remain authoritative in versioned JSON. Queue/session and listening totals remain in App SQLite. No filesystem path is stored as a statistics identity.

## Alternatives considered

- Renderer polling was rejected because background timer throttling can miss playback and because it would make the UI clock authoritative.
- Lossy audio events were rejected as the sole counter because a full event queue can drop updates. The actor instead maintains cumulative dirty counters until database acknowledgement.
- Writing SQLite from the audio actor or once per position poll was rejected because blocking storage work would affect playback and create excessive writes.
- Reweighting each next track was rejected because it changes an already visible traversal and invalidates exact Previous/restart behavior. Replanning only at the Repeat-All boundary (2026-10-30) keeps the visible round intact and preserves Previous through the retained previous round.
- `score = 1 / (1 + r) + U` (used until 2026-10-30) was replaced because the weight flattens for frequently played tracks: weights below about 0.1 are swamped by `U`, so 10 and 11 plays averaged traversal positions 0.496 vs 0.504 in a 200-track simulation (no preference). Ranking makes every step of `r` count equally; the window `k` sets how far a track can move from its rank, keeping the order random (10 vs 11 plays: 0.254 vs 0.746).
- Strictly sorting by ratio alone was rejected because shuffle must remain randomized; the `U * k` window keeps randomness while still favoring lower ratios.

## Consequences

- Tracks with a lower played-to-duration ratio have a higher chance, not a guarantee, of appearing earlier in a newly generated traversal. Unknown-duration tracks remain eligible with neutral weight.
- Normal healthy operation persists within five seconds plus the final boundary flush. If SQLite remains unavailable, in-memory dirty increments are retained and the error is visible, but abrupt process loss can exceed that bound.
- The isolated service integration fixture uses a synthetic clocked audio backend; it verifies persistence and queue weighting but is not a Rodio, WASAPI, or real-device listening test. Real Tauri GUI and audio acceptance remain separate.

## Amendment (2026-11-03): user-selectable shuffle preference and randomness

Accepted. Shuffle is configured by two settings in `settings.json` (`shuffleMode`, shared by Windows and Android; Settings -> 播放 -> 隨機模式): a preference and a randomness percent `p` (integer 1-100, default 20, clamped on load and save).

- Preferences: `less` (default; ascending play ratio, the behaviour above), `more` (descending ratio), `newest` / `oldest` (release date, newest or oldest first; `YYYY` counts as `YYYY-01-01`, `YYYY-MM` as `YYYY-MM-01`, the `year` field is used when no date text exists) and `latest_added` / `earliest_added` (file creation time, falling back to the modified time). Equal keys are ties in random order. An unknown stored value falls back to `less`.
- Score: ranked slots score `rank / M * (1 - p) + U * p` with `U ~ Uniform(0, 1)`, rank 0.. among the non-pinned ranked slots and `M` = ranked slots plus the pinned entry (for the listening preferences every slot is ranked, so `M = queue_entries`, as before). At `p = 1` the order is uniformly random, at `p` = 1 % it is almost strictly sorted, and at the default 20 % it is the former rule: `0.8 * (rank + U * 0.25 * N) / N` orders slots exactly like `rank + U * k` with `k = N / 4` (the former `max(1, floor(N / 4))` differed only by rounding and for queues under four entries). Simulation of 200 slots (`less`, least-listened 10 % / most-listened 10 % mean position): 1 % 4.8 / 94.7, 20 % 7.0 / 92.5, 50 % 19.3 / 80.5, 100 % 49.6 / 49.8.
- Tracks without data for the chosen preference (no release date and year, or no creation and modified time, e.g. remote tracks) are not ranked: they score `U` alone, whatever `p` is, so they are scattered uniformly over the traversal; a queue where no track has data is a uniform random order. Listening preferences always rank every slot (unknown or zero duration is ratio 0).
- Data: the release/added data are read with the listening statistics when a traversal is generated (`Database::queue_order_info_for`, one batched read per catalog, only for the date preferences), so no extra work happens while playing and the same code serves both platforms.
- Timing is unchanged: the setting is read when a new traversal is generated, shuffle is turned on, or the Repeat-All next round is planned; the current traversal is never reordered when the setting changes. The process-wide current value lives in `src-tauri/src/lib.rs` (`publish_shuffle_mode`, set at startup and by `settings_set_shuffle_mode`).
- `random` (純隨機) is a seventh preference: nothing is ranked, so every slot scores `U` alone and the order is uniformly random whatever the randomness percent; the pinned entry stays first, and no statistics or release/added data are read for it.
