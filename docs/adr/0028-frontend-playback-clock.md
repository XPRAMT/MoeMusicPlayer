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
  time × rate while playing (standing still otherwise), clamped to 0..duration.
- The shown position never moves back or skips, except for a manual jump or a repeat (user decision, 2026-11-16:
  「除手動與循環外不倒退不跳動，只用變速」); every other correction is a change of speed. Values are the constants in
  `playback-clock.ts`. Jumps (bump `jumpId`): a seek or a track change the app sent itself (`force`: `App.svelte`
  passes it for the reply of `seekPlayback`, of the "previous restarts the track" seek and of every command that
  starts a track; play and pause are not forced), a new track id (natural advance, previous/next, a choice), and any
  sample more than `JUMP_DEVIATION_MS` (1 s) away from the shown estimate in either direction, whatever the play
  state: a seek nobody told the page about (SMTC, a headset, another window) or a repeat-one back to the start. The
  1 s threshold (it was 250 ms) is the user's decision; since the app's own seeks are forced, it only has to catch
  seeks from outside, and anything smaller is treated as the backend correcting its own position.
  - Playing: a deviation under `IGNORE_DEVIATION_MS` (30 ms) is ignored (the same object is returned, nothing
    reruns); a larger one is absorbed from the shown estimate by `convergencePlan`: rate = 1 + deviation /
    `CONVERGE_MS` (750 ms), clamped to `MIN_CONVERGE_RATE`..`MAX_CONVERGE_RATE` (1/3..3), for as long as it takes to
    absorb the whole deviation at that rate (750 ms unless clamped; 1 s behind: 2.33 × for 750 ms; 1 s ahead: 1/3 ×
    for 1000 / (1 − 1/3) = 1500 ms). The limits 1/3 and 3 are the user's decision: a clock ahead of the real position
    never stops or moves back. Within the 1 s threshold an unclamped plan stays at or below 2.33 ×, so the upper limit
    is reached only by deviations the threshold already jumps.
  - Not playing (paused, buffering, stopped, ended): the clock holds the shown estimate (it is not aligned with the
    backend, so a pause never steps back to the paused position); later not-playing samples within 1 s change
    nothing, beyond 1 s jump (a seek while paused). Playing again starts from the held position, and the resuming
    sample's own deviation is applied at once with the rules above (absorbed by a change of speed up to 1 s, a jump
    beyond; rate 1 when it is negligible), not left to the next sample (user decision).
  - A new duration is taken over without a jump (the estimate stays clamped to it).
- A snapshot's position is the position at the moment the snapshot is read, on every platform; the clock treats it
  as "now". Windows: the engine's position moved in whole output buffers (rodio counts the samples each CPAL callback
  takes, in ~50 ms steps), and the worker copied it every 40 ms, so a plain copy was 0–50 ms old and the clock was
  pulled late. Both Windows backends now date the position where the audio is taken (shared mode: `PullClock`, the
  outermost source the CPAL callback pulls; exclusive: the render thread's `SampleRing::pop_into`), the snapshot keeps
  that measurement (`position_measured`), and `WindowsPlaybackService::snapshot` advances it to now with the same
  `player_output_rules::position::extrapolate_position_ms` as Android, capped at two reading intervals (the pull interval
  plus the worker's copy interval, `reading_interval_ms`, the same cap rule as Android) so a stalled callback stands
  still; any position the worker sets (load, seek, pause, play, a new state) is not advanced until the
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
  (`player_output_rules::position::extrapolate_position_ms`, capped at two reading intervals like Windows: the service
  sends `positionIntervalMs`, the sink's measured update interval plus its own report interval, so a blocked playback
  thread stands still; now from `libc::clock_gettime(CLOCK_MONOTONIC)`, the same clock as Kotlin's). Paused,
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
  sample that still sees it held is just a clock ahead of the backend (slowed, at least 1/3 ×, see above).
- Stalls (the backend still says "playing" while its position stands still, e.g. a remote stream waiting for data)
  have no rule of their own: plain extrapolation runs ahead of them, so the next samples slow the clock to 1/3 ×, and
  only a stall that lets it get more than 1 s ahead jumps back. This replaced a stall detector that froze the clock
  (rate 0, `frozen`, `runKey`, `STALL_*` constants, the previous sample kept for comparison): a frozen bar broke the
  "never stop" rule, and the detector also treated a short external seek back as a stall. `playbackClockRunning` is
  now just "playing".
- The progress bar is a Web Animation (`src/lib/progress-run.js`, `use:progressRun`) from the current ratio to 1
  over the remaining time, and it animates `transform` only, so it runs on the compositor and costs no style, layout or
  paint work per frame. The glow track is a fixed gradient band 3 × the track wide (`.progress-band`, translated by
  ratio / 3 of its own width) and the thumb sits in a mover as wide as its travel (`.progress-thumb-mover`, translated
  by ratio × 100%), so both positions are percentage based and a width change needs no position recalculation. It
  restarts from the current estimate (so the thumb never moves when it restarts) when `jumpId`, the play state or
  `convergeId` changes or a drag ends.
  - Anchoring: a run starts at the instant its ratio was computed. `PlaybackProgress.svelte` takes one
    `performance.now()` (`at`) for `playbackProgressRun` and passes it on (`ProgressMotion.at`); `progressRun` sets
    each new animation's `startTime` to it (`anchorAnimation`; the main document's timeline has the same time base as
    `performance.now()`). Why: a new Web Animation is "play pending" and only gets its start time when the next frame
    is committed; measured on Windows right after a restart, the first play started the run about 90 ms late, so the
    thumb stood still that long and then ran about 90 ms behind the clock until the next restart (a pause), which
    then jumped it forward. Setting `currentTime` instead would not help: the pending play still takes its start from
    the late ready time. The resize re-stepping (`setKeyframes`) never touches the start. The karaoke sweep is
    anchored the same way (below).
  - Smooth corrections: the clock bumps `convergeId` whenever it starts a convergence (a deviation between the
    ignore and the jump thresholds while playing; ignored samples return the same clock and change nothing). `playbackProgressRun` then describes the run in two parts: from the estimate to the position at
    `convergeUntil` (`via`, reached `convergeUntil − now` later) at the converging rate, then to the end at rate 1;
    when the track would end before `convergeUntil`, it is one part to the end at the converging rate. So the thumb
    equals `estimatePlaybackPosition` at every moment (less than one step behind) and the rate stays above 0.
  - Why: the bar used to keep its rate-1 run through a smooth correction while the clock (and the lyrics) converged,
    so it stayed off by the absorbed deviation until the next restart, and a pause then made it jump forward or back
    by that much. The Android backend corrects the position once about half a second after playback starts
    (ahead by about 120–180 ms, behind by about 30–90 ms after a track change or a seek), so the thumb lagged the
    lyrics for the whole track until the next pause.
  - Each part is a keyframe interval with its own `steps(n)` keyframe easing (n from that part's distance, below); the
    second keyframe's offset is the first part's share of the run's time, and the effect's easing is left at its
    default, so time maps straight onto the keyframes. One animation per element, still transform only.
- The run moves in half device pixel steps of the track, and the thumb and the band step at the same instants (owner
  decision, approved after an on-device preview), not linearly. The easing is `steps(n)` from the moment the animation
  is created: for each part of the run, n = max(1, round(|ratio change of the part| × the track's width in CSS px ×
  `devicePixelRatio` × `PROGRESS_STEPS_PER_DEVICE_PIXEL`)) (`progressRunSteps`; the constant is 2). The travel is
  always the track's (`.progress-track`, one `offsetWidth` read per run), never the moved element's own width, so the
  thumb mover and the band get the same n for every part, with the same duration, keyframe offsets and start time
  (`progressRunKeyframes` only differs in the transforms).
  - Why: a linear run of a whole track moves the bar about 0.05 device pixel per frame, which nobody can see, yet any
    running non-stepped compositor animation makes the whole page composite on every display frame. Measured on the
    NX809J (120 Hz) with only the progress bar moving, linear → quarter-pixel steps: GPU load about 32% → 18%,
    RenderThread CPU about 30% → 17%, app main process CPU about 74% → 53%. With steps the page composites only when
    the bar actually moves.
  - Why half a pixel: it is still finer than the 1 device pixel rule for CSS position animations, so the thumb reads
    as continuous motion, with half as many steps per run as quarter pixel steps.
  - Why the same step instants: each stepped animation makes the page produce a frame whenever it steps. With
    separate step counts (the earlier quarter pixel version measured each element: the mover travels track − thumb,
    the band the whole track, so a whole run had, for example, 4502 against 4625 steps) the two animations stepped at
    different instants and the page produced frames for both. With one shared n every step changes both in the same
    frame. The glow lags the linear position by less than one step (half a device pixel; at most 0.75 when a run is
    only about a device pixel long, because n is rounded); the thumb's steps are slightly shorter ((track − thumb) /
    track of that), so it never lags more than the glow. `tests/progress-run-steps.test.mjs` checks the count, the
    identical easings and the lag.
  - Steps follow distance, not time: each part of a run (see smooth corrections above) gets its own n from its own
    ratio change, so a part that moves faster than rate 1 still moves half a device pixel per step.
  - Size changes: the track's width is measured once when a run starts (one `offsetWidth` read, never per frame). A
    `ResizeObserver` on `.progress-hit` with `box: 'device-pixel-content-box'` reports when the bar's size in device
    pixels changes (window resize, rotation, a screen with another `devicePixelRatio`, the bar becoming visible); it
    then reads the track once, recomputes n for every part and, when it changed, applies the new keyframe easings to
    both running animations with `effect.setKeyframes()` (same positions and offsets), without restarting them (the
    position changes by less than one step), so they keep stepping together. No timers and no platform branches.
  - Rejected: keeping `linear` (the cost above); 1 device pixel steps (visible ticking on short tracks and wide
    bars); quarter device pixel steps counted from each element's own travel (twice the steps, and the thumb and the
    band stepping at different instants, see above); patching the easing from a timer (an earlier temporary preview
    did this; a timer is per-run work that the creation-time easing makes unnecessary); restarting the run on resize
    (needs the clock and would move the bar).
  - The looping marquee (`loop-marquee.ts`) stays linear and is not covered by this.
- Buffering cue (user-approved): when the snapshot state is `buffering` (today only Android reports it;
  `src/lib/buffering-cue.js`), the thumb (`.progress-thumb`, not its mover) pulses `filter: brightness()`
  1 → 0.8 → 1 over 1000 ms, ease-in-out, infinite (`.progress-row[data-buffering]`), but only after buffering has been
  seen continuously for 1 s (`BUFFERING_PULSE_DELAY_MS`, counted with performance.now() from the first buffering
  sample; one timer, cancelled when the state changes), so the short buffering after an ordinary seek does not show it.
  A 500 ms poll sees a spell end up to 500 ms late (a 0.6 s spell could look like 1 s), so while it is `buffering` the poll
  timer is restarted at 100 ms (`playbackPollIntervalMs`, `BUFFERING_POLL_MS`) and goes back to 500 ms as soon as the
  state changes; no second poll, and minimized windows keep polling as before. Buffering samples are not "playing"
  (`isPlaying && state === 'playing'`), so they hold the clock where it is shown; the playing sample after them
  resumes from there (`tests/playback-clock.test.mjs`). Every started cycle plays to its end, so it never snaps from a dimmed frame: a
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
- The Now Playing karaoke sweep (ADR 0041 D8) follows the clock's smooth corrections like the progress bar (user
  decision): `playbackClockTimeline` gives the wall time at which the clock reaches each position
  (`playbackClockTimeAt`, the inverse of the estimate) and the positions where its rate changes (the position now and
  `playbackClockBend`, the same bend as the bar's `via`); `karaokeLineAnimation` lays the line's curve out on it with
  a keyframe at each rate change, so the edge equals the clock's estimate at every moment. A new correction
  (`convergeId`) restarts only the line's animations from the clock's position then (`karaokeLine`'s `update` on a
  new `run`), on the layers already built: no new elements, no per-frame script, compositor only
  (`tests/karaoke-clock-timeline.test.mjs`). While playing, its animations are anchored with `anchorAnimation` at the
  instant the position and timeline were taken (`at`, also after a rebuild on resize, so the sweep carries on);
  paused ones are held at the time they had reached.
- Lyrics (Now Playing and taskbar) read the same clock and are woken by a timer at the next line start instead of
  recomputing per sample. The taskbar window no longer polls: the main window forwards each sample as
  `taskbar-lyrics-playback`, and the taskbar window asks with `taskbar-lyrics-playback-request` when it opens.
  The native windows' 「暫停時隱藏」 does not use these samples (they can stall while the page is throttled in the
  background); it follows the audio engine's state listener (ADR 0034 amendment).

## Consequences

- About 10 → 2 snapshot calls per second (20 → 2 with taskbar lyrics); no per-frame JS work for the bar.
- Without backend events, a change the front end did not cause (end of track, SMTC/headset controls, buffering on a
  remote source, output reopen) shows up within 500 ms; when a remote stream stalls the bar and the lyrics slow down
  (at least 1/3 ×) instead of jumping back, and jump back only once they are more than 1 s ahead.
- The native lyric windows (ADR 0034) and the Android floating lyrics follow the same clock rule (user decision,
  2026-11-16: shared features follow one rule on both platforms): its reference is Rust
  `crates/player-output-rules/src/clock.rs` (the same constant names and values as `playback-clock.ts`), the Kotlin
  mirror is `PlaybackClockRules.kt`, and `tests/fixtures/playback-clock-vectors.json` (generated from Rust) is checked by
  Rust, `tests/playback-clock-vectors.test.mjs` and `PlaybackClockVectorsTest.kt`. Each reader samples at the page's pace
  (`SAMPLE_INTERVAL_MS` = `PLAYBACK_POLL_MS`) and at once after a change of track or state or a manual jump; the rule is
  laid out for that pace (a sample every frame would restart every correction). Windows reads the engine
  (`PlaybackSnapshot::position_now`) and takes the page's manual jumps from the forwarded `manualJumpId`; Android reads
  the position it reports to Rust (`reportedPosition`) and treats a Media3 seek discontinuity as a manual jump. Replaced:
  the Windows renderer's own 4 ms / 250 ms / 750 ms correction and its audio-clock averaging (`plan::Motion`,
  `AudioSync`), and Android's per-frame smoothing (`smoothPosition`, 250 ms jump, rate 0.5–1.5).
- Later: a backend `playback-state-changed` event (position, rate, sequence) emitted on play/pause/seek/track change/
  buffering/output reopen for both Windows and Android would let the poll drop to a slow backstop.

## 目前設計細節（自 AGENTS.md 移入）

以下是目前仍有效的實作細節；AGENTS.md 只保留摘要與指向本節的連結。

播放進度時鐘（ADR 0028）：主視窗每 500 ms 取播放快照（`App.svelte` 的 `PLAYBACK_POLL_MS`，最小化時照跑），之間由 `src/lib/playback-clock.ts` 推算（基準＋`performance.now()` 經過時間 × rate，限制在 0..曲長）；除了 App 自己送出的跳轉與換曲（`force`）、換歌、偏差超過 `JUMP_DEVIATION_MS` 直接跳（`jumpId` +1）之外，畫面位置不倒退、不跳動（使用者定案）：偏差 < `IGNORE_DEVIATION_MS` 忽略，其餘以 `convergencePlan` 變速吸收（速度夾在 `MIN_CONVERGE_RATE`～`MAX_CONVERGE_RATE`，夾住時延長校正時間，剛好吸收完）；不在播放時停在當下推算值、不對齊後端，恢復播放從停住的位置出發並立即依該筆取樣變速；卡住（播放中但位置不動）沒有專屬規則，視為時鐘超前而減速；送指令後、`visibilitychange`、focus、`audio-devices-changed`、推算到曲長時立即再取。進度條：`PlaybackProgress.svelte` 的 `use:progressRun`（`src/lib/progress-run.js`）只在 `jumpId`／狀態／`convergeId`（平滑校正開始）／`runKey` 改變或拖動結束時，從目前推算位置以半個實體像素步進（每段各自 `steps(n)`，步數由軌道寬度算、圓點與光暈相同而同時步進，見上方 Decision）的 Web Animation 走到 1（`run.name` 交替作為重啟鍵；平滑校正期間分兩段：先以校正速率走到 `convergeUntil` 的位置，再以 1 倍速走到結尾，曲尾在校正結束前就到時只有一段），暫停或拖動時固定在該比例；只動畫 `transform`（`.progress-band` 寬 300% 的固定光暈漸層平移 ratio/3、`.progress-thumb-mover` 平移 ratio×100%），不動畫 `left`／`width`／漸層停點／自訂屬性，所以每幀不產生樣式重算或排版；Web Animation 不受 `prefers-reduced-motion` 影響，維持真實時間；光暈為固定形狀（±32% 後 34% 漸弱到底色 alpha），與舊版在軌道兩端夾限的停點僅在兩端約 32% 內有 ≤ 0.1 alpha 差異；經過時間文字每整秒重讀。`LyricsView` 只在下一句開始時由計時器喚醒（`nextCuePosition`＋`msUntilPlaybackPosition`）。上一首 3 秒判斷與鍵盤／手把快轉用 `currentPlaybackPositionMs()`。後端事件推送尚未做。測試 `tests/playback-clock.test.mjs`。
