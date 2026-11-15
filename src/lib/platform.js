// The one place the front end learns which platform it runs on: the backend's `capabilities.platform`
// (`platform_name()` in `src-tauri/src/lib.rs`), handed over by App right after `get_runtime_capabilities`.
// Nothing else in `src/` may guess the platform (no `navigator.userAgent` / `navigator.platform`;
// `tests/platform-source.test.mjs`). Until the capabilities arrive the platform is unknown (`null`), and every
// helper answers as if it were neither Android nor Windows; reads inside `$derived` / `$effect` update when it arrives.
import { createSubscriber } from 'svelte/reactivity';

/** @typedef {import('./ipc').RuntimeCapabilities['platform']} RuntimePlatform */

/** @type {RuntimePlatform | null} */
let current = null;
/** @type {(() => void) | null} */
let notify = null;
const subscribe = createSubscriber((update) => {
  notify = update;
  return () => {
    notify = null;
  };
});

/**
 * Record the platform the backend reported (App calls this whenever it reads the capabilities).
 * @param {RuntimePlatform | null | undefined} platform
 */
export function setRuntimePlatform(platform) {
  const next = platform ?? null;
  if (next === current) return;
  current = next;
  notify?.();
}

/** The backend-reported platform, or `null` before the capabilities are read. @returns {RuntimePlatform | null} */
export function runtimePlatform() {
  subscribe();
  return current;
}

/** Whether the backend reported Android. */
export function isAndroidPlatform() {
  return runtimePlatform() === 'android';
}

/** Whether the backend reported Windows. */
export function isWindowsPlatform() {
  return runtimePlatform() === 'windows';
}
