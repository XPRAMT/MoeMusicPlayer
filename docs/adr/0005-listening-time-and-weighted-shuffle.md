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
