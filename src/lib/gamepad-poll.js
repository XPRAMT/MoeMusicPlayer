/**
 * Gamepad shortcut polling runs only while a pad is exposed. The Gamepad API has no button events, so the shortcuts
 * read `navigator.getGamepads()` every animation frame; with no pad that loop would keep the page producing frames for
 * nothing. `start()` polls at once (the browser exposes a pad, and fires `gamepadconnected`, on its first button press:
 * polling in the same task catches that press) and keeps polling each frame while `getGamepads()` returns a non-null
 * pad; the first frame that finds none ends the loop until the next `start()` (connect event or startup).
 */

/**
 * @param {ArrayLike<unknown> | null | undefined} pads
 * @returns {boolean} whether any slot holds a pad (`getGamepads()` keeps null slots for disconnected pads)
 */
export function hasExposedGamepad(pads) {
  if (!pads) return false;
  for (let index = 0; index < pads.length; index += 1) {
    if (pads[index]) return true;
  }
  return false;
}

/**
 * @template Pad
 * @param {{
 *   getGamepads: () => ArrayLike<Pad | null> | null | undefined,
 *   requestFrame: (callback: () => void) => number,
 *   cancelFrame: (handle: number) => void,
 *   onFrame: (pads: ArrayLike<Pad | null>) => void,
 *   onIdle?: () => void,
 * }} options `onFrame` reads the pads of one frame; `onIdle` runs when the loop stops because no pad is left.
 */
export function createGamepadPoller({ getGamepads, requestFrame, cancelFrame, onFrame, onIdle }) {
  let handle = 0;
  let polling = false;
  const poll = () => {
    handle = 0;
    const pads = getGamepads() ?? [];
    if (!hasExposedGamepad(pads)) {
      polling = false;
      onIdle?.();
      return;
    }
    polling = true;
    // Schedule first: a throwing shortcut handler must not end the loop while a pad is still there.
    handle = requestFrame(poll);
    onFrame(pads);
  };
  return {
    /** Poll now and keep polling while a pad is exposed; a no-op while the loop already runs. */
    start() {
      if (polling) return;
      poll();
    },
    stop() {
      if (handle) cancelFrame(handle);
      handle = 0;
      polling = false;
    },
    get running() {
      return polling;
    },
  };
}
