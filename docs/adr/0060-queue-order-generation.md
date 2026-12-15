# Queue order generation

Status: Accepted; implemented (core counter, page and snapshot fields, Windows event, Android announcement, unit tests). Not yet checked on a device: Shuffle + Repeat All wrap followed by a click on a cached queue row, on Windows and on Android.

## Context

With Shuffle + Repeat All, pressing Next on the last slot makes `PlaybackQueue::set_cursor` swap the planned `pending_round` in as the new `play_order`. The front end keeps a cached page of the queue list, so a click on a row sends a `traversalPosition` of the old order and the back end answers "the queue entry changed" (`playback_play_track` and the Android equivalent): the click silently did nothing.

`queue_revision` cannot tell the front end that the order changed: it is bumped on every track change, so a front end that reloaded on each bump would reload the list every song.

## Decision

- `PlaybackQueue::order_generation()` is a `u64` that gets a new value exactly when the traversal order or the entries change. Values come from one process-wide counter (`ORDER_GENERATION`), so a queue that replaces another never reuses a value the front end may still hold. Places that take a new value (`bump_order_generation`): construction, `restore`, `set_shuffle` (when the state changes), `set_shuffle_with_stats`, `set_cursor` when it commits the planned next round or returns to the previous round, `move_traversal` (when it moves something), `set_traversal_order`. Moving only the cursor, `set_repeat_mode` and `prepare_next_round` (which only plans) do not. It is not part of `PlaybackQueueSnapshot`, so schema, backups and `same_layout` are untouched; after `restore` it starts from a fresh value.
- Three channels carry it, all with the same fields on Windows and Android:
  1. Every `PlaybackSnapshot` has `queueOrderGeneration` (0 without a queue). Polling and command results reach every platform, so a missed event is caught by the next snapshot.
  2. Every `PlaybackQueuePage` has `orderGeneration`, the value the page was read at.
  3. An announcement `{ orderGeneration, total }`, sent when the generation differs from the last announced one. The rule is one shared type, `player_core::QueueOrderNotifier` (`should_announce`, `announcement_failed`), used by both platforms and pinned by one unit test; only the transport differs (below). The front end handles both transports with the same function (`observeQueueOrderGeneration`) and registers both listeners unconditionally.
- Windows transport: the Tauri event `playback-queue-changed`, from `notify_queue_order` / `notify_queue_order_if_changed`, called after every change site that rewrites the queue: reorder, column sort, shuffle toggle, new queue (`commit_track_change`), the cursor commit of a natural or manual wrap (`commit_track_change`), session restore and the Explorer-opened queue. The helper takes the queue the caller already holds, so it never locks `service.queue` again; emitting only hands a message to the event loop. `WindowsPlaybackService` receives its `AppHandle` once at startup (`set_app_handle`).
- Android transport: `android_playback.rs` deliberately keeps no Tauri `AppHandle` in its JNI entry points, so the Rust worker outlives the Activity and the WebView (the foreground media service lives longer than both). The announcement therefore travels as a command on the channel Rust already uses to talk to the service: `publish_queue`, where every Android queue change ends (new queue, restore, shuffle, reorder, column sort, any cursor commit including a wrap), calls `announce_queue_order`, which sends `queue_order_changed` (`orderGeneration`, `queueTotal`) with a non-blocking `try_send` and no wait for the acknowledgement (a full channel resets the notifier; the snapshot still carries the generation). `PlaybackService` hands it to `QueueOrderBridge`, a process-wide listener holder; `MainActivity` registers a listener in `onCreate`, removes it in `onDestroy`, and raises `window.dispatchEvent(new CustomEvent('moe:playback-queue-changed', { detail: { orderGeneration, total } }))` on the main thread (`WebView.post`). With no Activity the announcement is dropped (the bridge only remembers the last generation); the page, once recreated, catches up from the snapshot or page generation (channels 1 and 2). `publish_queue` stores the generation after the queue snapshot, and the page reader reads the generation first, so a racing change can only make a page look older than its contents.

## Rejected

- Using `queue_revision`: changes on every track change.
- Putting the counter in `PlaybackQueueSnapshot`: would enter the persisted session and backups.
- A per-queue counter starting at 0: a new queue could equal the old queue's value.
- A new `AppHandle` in the Android JNI path: breaks the design rule above.
