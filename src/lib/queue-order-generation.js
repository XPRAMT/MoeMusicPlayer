/**
 * The playback queue's order generation (ADR 0060).
 *
 * The backend numbers the traversal order: the number grows whenever the order or the entries change (a new round of a
 * shuffled queue, a sort, a reorder, a new queue), never when only the cursor moves. Three things carry it to the
 * page, and all of them go through `decideQueueOrderReset`: the `playback-queue-changed` event, the `queueOrderGeneration`
 * of every playback snapshot (the safety net when an event was missed), and the
 * `orderGeneration` of every queue page the list fetches. The event has two transports with the same payload: the Tauri
 * event (Windows) and the window event `moe:playback-queue-changed` that the Android activity raises.
 */

/** Event the backend sends when the order generation changed. Payload: `QueueChangedPayload`. */
export const PLAYBACK_QUEUE_CHANGED_EVENT = 'playback-queue-changed';

/** The same announcement on Android, raised on `window` by `MainActivity` (`detail`: `QueueChangedPayload`). */
export const PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT = 'moe:playback-queue-changed';

/** Stable text of the backend error for a start request that names an entry of an old order (`player-core`). */
export const QUEUE_CHANGED_ERROR_MARKER = '播放佇列項目已變更';

/**
 * A usable generation, or `null` for a missing or malformed one (an older backend): such a value never causes a reset.
 * @param {unknown} value
 * @returns {number | null}
 */
export function readOrderGeneration(value) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null;
}

/**
 * Compare a newly seen generation with the one the list is based on.
 * @param {number | null} known the generation the list is based on (`null`: none seen yet)
 * @param {unknown} observed what an event, a snapshot or a page reported
 * @returns {{ known: number | null, reset: boolean }} the generation to remember, and whether the list must reload:
 *   only when both are known and differ
 */
export function decideQueueOrderReset(known, observed) {
  const generation = readOrderGeneration(observed);
  if (generation === null) return { known, reset: false };
  if (known === null) return { known: generation, reset: false };
  return { known: generation, reset: generation !== known };
}
