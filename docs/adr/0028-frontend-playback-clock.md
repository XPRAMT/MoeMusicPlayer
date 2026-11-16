# Front-end playback clock instead of 10 Hz position polling

Status: Accepted and implemented on 2026-10-22 (front end only; backend push not done yet)

Decision date: 2026-10-22, Asia/Taipei (UTC+08:00)

## Context

The main window called `playback_get_snapshot` every 100 ms just to move the progress bar and the lyrics, and the
taskbar lyrics window ran its own 100 ms poll (20 IPC calls per second with both open). The backend pushes no
playback-state events, so the poll did two jobs at once: animating the position and noticing state changes.

## Decision

- The main window samples every 500 ms (`PLAYBACK_POLL_MS`), also while minimized, and takes a sample at once after
  any playback command, when the page becomes visible, on window focus, on `audio-devices-changed` and when the clock
  reaches the end of the track.
- `src/lib/playback-clock.ts` estimates the position between samples: base position + elapsed `performance.now()`
  time × rate (1 while playing, 0 otherwise), clamped to 0..duration. Corrections: deviation < 30 ms ignored;
  30–250 ms absorbed by a rate change over 750 ms (rate stays above 0, so never backwards); anything larger, a new
  track, a play/pause change or a new duration jumps and bumps `jumpId`.
- A snapshot's position is the position at the moment the snapshot is read, on every platform; the clock treats it
  as "now". Windows: the engine's position moved in whole output buffers (rodio counts the samples each CPAL callback
  takes, in ~50 ms steps), and the worker copied it every 40 ms, so a plain copy was 0–50 ms old and the clock was
  pulled late. Both Windows backends now date the position where the audio is taken (shared mode: `PullClock`, the
  outermost source the CPAL callback pulls; exclusive: the render thread's `SampleRing::pop_into`), the snapshot keeps
  that measurement (`position_measured`), and `WindowsPlaybackService::snapshot` advances it to now with the same
  `player_output_rules::position::extrapolate_position_ms` as Android, capped at two pull intervals so a stalled
  callback stands still; any position the worker sets (load, seek, pause, play, a new state) is not advanced until the
  audio thread measures again. Exclusive mode subtracts the endpoint buffer; shared mode cannot (rodio does not expose
  the callback's playback timestamp). Android's `PlaybackService` reports
  `player.currentPosition` only every 250 ms (`SNAPSHOT_SAMPLE_INTERVAL_MS`), so a plain copy was old when the page
  read it: measured on the NX809J it was 133 ms old on average (p95 245 ms, at most 264 ms) while the IPC round trip
  had a median of 1.1 ms, and the lyrics and the bar ran about 130 ms late. So every Android position report (the
  periodic snapshot, command ACK snapshots, a transport seek) carries `positionAtNanos`, `System.nanoTime()`
  (CLOCK_MONOTONIC) taken where `currentPosition` is read, and `speed`; Rust (`android_playback.rs`) keeps the reading
  next to the published snapshot (`PublishedSnapshot`) and `snapshot()` (what `playback_get_snapshot` returns), as
  well as a command's reply, advances it to the moment it is handed out: while the state is `playing`, position =
  reported + (now − read time) × speed, clamped to the track length and never below the reported position
  (`player_output_rules::position::extrapolate_position_ms`, no age cap since the service reports stalls as
  `buffering`; now from `libc::clock_gettime(CLOCK_MONOTONIC)`, the same clock as Kotlin's). Paused,
  buffering, stopped, ready and ended states, events without a reading time, and any position the actor sets itself
  (end of track, pause/play without a snapshot) are not advanced. The session checkpoint and the listening meter keep
  the reported position: they are not shown live, and the meter measures time between readings itself. The page
  clock is unchanged. The output device's own latency is not compensated.
- Android position source (amendment): the reported position is the output sink's own record, not a reading of
  `currentPosition` (`SinkPositionRecord`, `PlaybackPositionRules`, `docs/status/android-platform.md`). Media3's sink
  position starts every course (play after a pause, a new track's output, a seek) from an estimate (frames the mixer
  took minus a latency guess, smoothed near 1 ×) and moves onto the AudioTrack timestamp only later, in one step; so the
  AudioTrack output is wrapped (`TimestampedAudioOutput`, a public `ForwardingAudioOutput`; nothing Media3 does or
  returns changes) and polls the public `AudioTrack.getTimestamp` on the playback thread. Once a timestamp is valid
  (taken after the start, two in a row agreeing, as Media3 checks it) the record is the sink's answer moved by
  (timestamp output position − Media3's output position): what the track presents now. Before that the record is the
  start of the course marked "not sounding", reported with `positionAtNanos` null, so Rust does not carry it forward;
  waiting too long gives up and reports Media3's position. After a pause the course starts where the track was
  paused (the timestamp carried to the pause, also reported while paused): Media3's position after a pause counts
  frames the mixer took but did not play yet and stands ahead. At the end of a track Media3 calls `AudioTrack.stop()`;
  the track still plays what it holds, but `getTimestamp` fails once it is stopped (AOSP `AudioTrack.cpp`), so the
  position at the stop runs on at 1 × up to what was written. The USB exclusive output (its own device frame count) and
  any speed other than 1 × keep the sink's answer. Not changed: the page clock runs from the held position at once; a
  sample that still sees it held is taken as a stall (the bar freezes where it is shown and resumes when the real
  position moves, see the stall rule above).
- Stalls never move the clock back. When a remote stream waits for data the backend still reports "playing" while its
  position stands still; plain extrapolation ran ~500 ms ahead, the next sample jumped it back, and the bar and the
  lyrics showed a sawtooth with the poll period. The clock keeps the previous sample (`lastSample`, a class instance
  so Svelte's deep `$state` does not proxy it; ignored samples update it in place and still return the same clock, so
  nothing reruns). A playing sample is stalled when at least `STALL_MIN_WALL_MS` (250 ms, half a poll) passed since
  the previous one and the position advanced by less than `STALL_MAX_RATE` (0.5) of that time without going back by
  more than 30 ms. A stalled sample 30 ms–`STALL_HOLD_MAX_MS` (1000 ms, two polls) behind the estimate freezes the
  clock where it is shown (`frozen`, rate 0, `playing` stays true). A frozen clock stays put until the real position
  is within 30 ms of it, or is moving again (not stalled) and at most 250 ms behind; then it resumes from the frozen
  position with the usual convergence (rate > 0). So it only waits, at most about the time it had shown ahead. Still
  jumping at once: a new track, state or duration, `force` (user seeks), a sample ahead by more than 250 ms, and a
  sample behind by more than 1000 ms (e.g. an external seek back, or a stall after a long gap between samples). An
  external seek back by less than about 250 ms looks like a stall and is waited out instead of jumped.
- Freeze and resume do not bump `jumpId` (they are not seeks); they bump `runKey`. While frozen
  `playbackClockRunning` is false: `msUntilPlaybackPosition` returns null (no cue or second timers), the estimate is
  the frozen position, `playbackProgressRun` parks the bar, and the Now Playing karaoke sweep stops; on resume each
  restarts from the frozen position.
- The progress bar is a Web Animation (`src/lib/progress-run.js`, `use:progressRun`) from the current ratio to 1
  over the remaining time, and it animates `transform` only, so it runs on the compositor and costs no style, layout or
  paint work per frame. The glow track is a fixed gradient band 3 × the track wide (`.progress-band`, translated by
  ratio / 3 of its own width) and the thumb sits in a mover as wide as its travel (`.progress-thumb-mover`, translated
  by ratio × 100%), so both positions are percentage based and a width change needs no position recalculation. It
  restarts from the current estimate (so the thumb never moves when it restarts) when `jumpId`, the play state,
  `convergeId` or `runKey` (stall freeze/resume) changes or a drag ends.
  - Smooth corrections: `run()` in the clock bumps `convergeId` whenever it starts a convergence (a 30–250 ms
    deviation, also on a stall resume that has one to absorb; ignored samples return the same clock and change
    nothing). `playbackProgressRun` then describes the run in two parts: from the estimate to the position at
    `convergeUntil` (`via`, reached `convergeUntil − now` later) at the converging rate, then to the end at rate 1;
    when the track would end before `convergeUntil`, it is one part to the end at the converging rate. So the thumb
    equals `estimatePlaybackPosition` at every moment (less than one step behind) and the rate stays above 0.
  - Why: the bar used to keep its rate-1 run through a smooth correction while the clock (and the lyrics) converged,
    so it stayed off by the absorbed deviation until the next restart, and a pause then made it jump forward or back
    by that much. The Android backend corrects the position once about half a second after playback starts
    (ahead by about 120–180 ms, behind by about 30–90 ms after a track change or a seek), so the thumb lagged the
    lyrics for the whole track until the next pause.
  - Each part is a keyframe interval with its own `steps(n)` keyframe easing (n from that part's travel, below); the
    second keyframe's offset is the first part's share of the run's time, and the effect's easing is left at its
    default, so time maps straight onto the keyframes. One animation per element, still transform only.
- The run moves in quarter device pixel steps (user-approved), not linearly. The easing is `steps(n)` from the moment
  the animation is created: n = max(1, round(travel in device pixels × `PROGRESS_STEPS_PER_DEVICE_PIXEL`)), where the
  travel is |translateX distance in %| / 100 × the element's width in CSS px × `devicePixelRatio`
  (`progressRunSteps`, one pure function shared by the thumb mover and the band; the constant is 4).
  - Why: a linear run of a whole track moves the bar about 0.05 device pixel per frame, which nobody can see, yet any
    running non-stepped compositor animation makes the whole page composite on every display frame. Measured on the
    NX809J (120 Hz) with only the progress bar moving, linear → quarter-pixel steps: GPU load about 32% → 18%,
    RenderThread CPU about 30% → 17%, app main process CPU about 74% → 53%. With steps the page composites only when
    the bar actually moves.
  - Why a quarter pixel: it is finer than the 1 device pixel rule for CSS position animations, so the thumb still
    reads as continuous motion, while frames are produced a few tens of times per second on a typical track
    instead of on every display frame.
  - Thumb and band: the mover travels (track − thumb) and the band travels the track width, so their step counts
    differ slightly and their steps do not land on the same instants. Each lags the linear position by less than one
    of its own steps (a quarter device pixel; at most 0.375 when a run is only a pixel or two long, because n is
    rounded), so the thumb and the glow edge are never further apart than that relative to the linear run. Equal
    travel gives equal steps (same function). `tests/linear-position-animations.test.mjs` checks both.
  - Steps follow distance, not time: each part of a run (see smooth corrections above) gets its own n from its own
    travel, so a part that moves faster than rate 1 still moves a quarter device pixel per step.
  - Size changes: n is measured once when a run starts (one `offsetWidth` read per element, never per frame). A
    `ResizeObserver` on `.progress-hit` with `box: 'device-pixel-content-box'` reports when the bar's size in device
    pixels changes (window resize, rotation, a screen with another `devicePixelRatio`, the bar becoming visible); it
    then recomputes n for every part and applies the new keyframe easings to the running animations with
    `effect.setKeyframes()` (same positions and offsets), without restarting them (the position changes by less than
    one step). No timers and no platform branches.
  - Rejected: keeping `linear` (the cost above); 1 device pixel steps (visible ticking on short tracks and wide
    bars); patching the easing from a timer (the temporary preview did this; a timer is per-run work that the
    creation-time easing makes unnecessary); restarting the run on resize (needs the clock and would move the bar).
  - The looping marquee (`loop-marquee.ts`) stays linear and is not covered by this.
- Buffering cue (user-approved): when the snapshot state is `buffering` (today only Android reports it;
  `src/lib/buffering-cue.js`), the thumb (`.progress-thumb`, not its mover) pulses `filter: brightness()`
  1 → 0.8 → 1 over 1000 ms, ease-in-out, infinite (`.progress-row[data-buffering]`), but only after buffering has been
  seen continuously for 1 s (`BUFFERING_PULSE_DELAY_MS`, counted with performance.now() from the first buffering
  sample; one timer, cancelled when the state changes), so the short buffering after an ordinary seek does not show it.
  A 500 ms poll sees a spell end up to 500 ms late (a 0.6 s spell could look like 1 s), so while it is `buffering` the poll
  timer is restarted at 100 ms (`playbackPollIntervalMs`, `BUFFERING_POLL_MS`) and goes back to 500 ms as soon as the
  state changes; no second poll, and minimized windows keep polling as before. Buffering samples are not "playing"
  (`isPlaying && state === 'playing'`), so they park the clock and never reach the stall check; the playing sample
  after them jumps and the next one comes 500 ms later, so `STALL_MIN_WALL_MS` keeps working
  (`tests/playback-clock.test.mjs`). Every started cycle plays to its end, so it never snaps from a dimmed frame: a
  "pulsing" flag (`nextBufferingPulse`) is set once that second has passed and cleared only at a cycle boundary
  (`animationiteration` on the thumb) when buffering is over (`bufferingPulseStartMs`/`bufferingPulseStopMs`: 0.8 s of
  buffering never pulses; 1.3 s starts at 1.0 s and stops at 2.0 s); buffering again during that last cycle just
  carries on without restarting. No per-frame JS. This is the only buffering cue: no text, label or tooltip changes,
  and the play button keeps its pause icon. The 1 s period is a user-approved exception to the 200 ms animation rule;
  `prefers-reduced-motion: reduce` turns the pulse off (and, having no cycle boundary, the flag clears at once). The
  mover's transform run is untouched. Test `tests/buffering-cue.test.mjs`.
  Why not an animated `@property --progress-ratio` (the first version): that custom property fed `left` and the
  gradient stops, which forced one style recalculation and one layout every frame (measured on the Release player at
  120 Hz while playing: 244 layouts and 245 style recalculations in 2 s, 196 ms of main-thread task time, against 4,
  31 and 40 ms with animations paused).
- Dock edge timeline geometry (`data-timeline-style="edge"`): the 3 px line is its own band, an `.app-shell`
  grid row (`--dock-timeline-band` = `--dock-edge-progress-track`, 0 for the other styles) between the content area
  and the dock, so the content ends at the band top and nothing of the timeline (paint or hit) overlaps it — a wide
  track list's horizontal scrollbar sits fully above the line. The click target (`.progress-slider`) is the band plus
  `--dock-edge-progress-hit-below` (10 px) down into the dock (13 px in all), never upward; the 10 px painted thumb
  may overhang the band visually but its rail does not take pointer events. The time labels start
  `--dock-edge-progress-label-top` (11.5 px) below the dock top. The dock keeps its own height (`--dock-height`), so
  fixed elements placed from it are unchanged; the narrow nav panel adds the band (`--nav-panel-dock-overhang` =
  `--dock-timeline-band`) and so stops at the line's top. Why not an absolutely positioned line over the dock top
  with a hit band centred on it (the first version): the line and the upper half of the hit area lay on the bottom
  of the content area and covered its horizontal scrollbar. Test `tests/dock-timeline-band.test.mjs`.
- Lyrics (Now Playing and taskbar) read the same clock and are woken by a timer at the next line start instead of
  recomputing per sample. The taskbar window no longer polls: the main window forwards each sample as
  `taskbar-lyrics-playback`, and the taskbar window asks with `taskbar-lyrics-playback-request` when it opens.
  The native windows' 「暫停時隱藏」 does not use these samples (they can stall while the page is throttled in the
  background); it follows the audio engine's state listener (ADR 0034 amendment).

## Consequences

- About 10 → 2 snapshot calls per second (20 → 2 with taskbar lyrics); no per-frame JS work for the bar.
- Without backend events, a change the front end did not cause (end of track, SMTC/headset controls, buffering on a
  remote source, output reopen) shows up within 500 ms; when a remote stream stalls the bar and the lyrics freeze up to
  one poll ahead of the real position and wait for it instead of jumping back.
- The native lyric windows (ADR 0034) do not use this clock: they follow the audio engine's own reading
  (`position_ms` at `position_at`, the time the audio thread measured it), so during a stall in which no new
  reading comes (a blocked callback) they keep extrapolating and correct once (slew or jump back) when the audio
  moves again.
- Later: a backend `playback-state-changed` event (position, rate, sequence) emitted on play/pause/seek/track change/
  buffering/output reopen for both Windows and Android would let the poll drop to a slow backstop.

## 目前設計細節（自 AGENTS.md 移入）

以下是目前仍有效的實作細節；AGENTS.md 只保留摘要與指向本節的連結。

播放進度時鐘（ADR 0028）：主視窗每 500 ms 取播放快照（`App.svelte` 的 `PLAYBACK_POLL_MS`，最小化時照跑），之間由 `src/lib/playback-clock.ts` 推算（基準＋`performance.now()` 經過時間 × rate，限制在 0..曲長）；偏差 < 30 ms 忽略、30–250 ms 以 750 ms 微調速率（恆 > 0）、> 250 ms／換歌／狀態或曲長改變直接跳（`jumpId` +1）；卡住（播放中但位置不動，判定與門檻見上方 Decision）時凍結在畫面位置（`frozen`、`runKey` +1、不動 `jumpId`），不往回跳，真實位置追上或恢復前進且落後 ≤ 250 ms 才從凍結位置繼續（`playbackClockRunning`）；送指令後、`visibilitychange`、focus、`audio-devices-changed`、推算到曲長時立即再取。進度條：`PlaybackProgress.svelte` 的 `use:progressRun`（`src/lib/progress-run.js`）只在 `jumpId`／狀態／`convergeId`（平滑校正開始）／`runKey` 改變或拖動結束時，從目前推算位置以四分之一實體像素步進（每段各自 `steps(n)`，見上方 Decision）的 Web Animation 走到 1（`run.name` 交替作為重啟鍵；平滑校正期間分兩段：先以校正速率走到 `convergeUntil` 的位置，再以 1 倍速走到結尾，曲尾在校正結束前就到時只有一段），暫停或拖動時固定在該比例；只動畫 `transform`（`.progress-band` 寬 300% 的固定光暈漸層平移 ratio/3、`.progress-thumb-mover` 平移 ratio×100%），不動畫 `left`／`width`／漸層停點／自訂屬性，所以每幀不產生樣式重算或排版；Web Animation 不受 `prefers-reduced-motion` 影響，維持真實時間；光暈為固定形狀（±32% 後 34% 漸弱到底色 alpha），與舊版在軌道兩端夾限的停點僅在兩端約 32% 內有 ≤ 0.1 alpha 差異；經過時間文字每整秒重讀。`LyricsView` 只在下一句開始時由計時器喚醒（`nextCuePosition`＋`msUntilPlaybackPosition`）。上一首 3 秒判斷與鍵盤／手把快轉用 `currentPlaybackPositionMs()`。後端事件推送尚未做。測試 `tests/playback-clock.test.mjs`。
