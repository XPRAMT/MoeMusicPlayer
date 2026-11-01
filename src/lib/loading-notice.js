/**
 * The 「讀取中...」 notice for a track change the user asked for that is slow (ADR 0036).
 *
 * When the user starts another track (a click in a list, Enter, previous/next) and the switch has not succeeded
 * `LOADING_NOTICE_DELAY_MS` after the command was sent, the notice shows so the click does not look ignored. A start
 * that is quicker shows nothing; the natural end of a track is not a user choice and never calls this. Only the newest
 * start counts (the same order as `playback-command-order.js`): the notice goes away when the newest start answers, a
 * failure then shows the failure notice (`start-failure-notice.js`) instead, a late result of an older command changes
 * nothing, and a newer choice keeps a visible notice on screen until it has its own result. Nothing here touches the
 * failure notice's dedupe state.
 */

/** How long a user-started track change may take before the notice shows, measured from the moment the command is sent. */
export const LOADING_NOTICE_DELAY_MS = 500;

/**
 * Whether a start sent at `startedMs` and still pending shows the notice at `nowMs`.
 * @param {number} startedMs
 * @param {number} nowMs
 * @returns {boolean}
 */
export function shouldShowLoadingNotice(startedMs, nowMs) {
  return nowMs - startedMs >= LOADING_NOTICE_DELAY_MS;
}

/**
 * The state of the notice: the newest pending start (a command token) and whether the notice is visible.
 * @returns {{
 *   begin: (token: number, nowMs: number, startsTrack: boolean) => boolean,
 *   expire: (token: number) => boolean,
 *   result: (token: number) => boolean,
 *   isVisible: () => boolean,
 *   pendingToken: () => number | null,
 *   pendingSinceMs: () => number | null,
 * }} every method returns whether the notice is visible afterwards (except the two readers)
 */
export function createLoadingNotice() {
  /** @type {number | null} */
  let token = null;
  /** @type {number | null} */
  let startedMs = null;
  let visible = false;
  return {
    /**
     * A playback command is sent. A track start becomes the newest pending one (the delay counts from its own send
     * time unless the notice is already visible); any other command supersedes the pending start and ends the notice.
     */
    begin(newToken, nowMs, startsTrack) {
      if (!startsTrack) {
        token = null;
        startedMs = null;
        visible = false;
        return visible;
      }
      token = newToken;
      if (!visible) startedMs = nowMs;
      return visible;
    },
    /** The delay of `token` ran out: the notice shows when that start is still the newest pending one. */
    expire(expiredToken) {
      if (token !== null && expiredToken === token) visible = true;
      return visible;
    },
    /** `token` answered (ok or failed). Only the newest start ends the notice; an older answer changes nothing. */
    result(answeredToken) {
      if (token !== null && answeredToken === token) {
        token = null;
        startedMs = null;
        visible = false;
      }
      return visible;
    },
    isVisible: () => visible,
    pendingToken: () => token,
    pendingSinceMs: () => startedMs,
  };
}
