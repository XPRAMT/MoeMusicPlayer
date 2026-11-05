/**
 * Narrow layouts: swiping right on the main workspace opens the navigation panel.
 *
 * Plan A: only the moment the finger goes down decides whether the gesture is ours. If the touched
 * element or an ancestor is a horizontally scrolled scroller, the native scroll brings the list back
 * first (a second swipe at scrollLeft 0 opens the panel). Touch events are used instead of pointer
 * events because the WebView fires `pointercancel` as soon as it starts a native horizontal pan,
 * while touch events keep arriving.
 */

/** Rightward travel (CSS px) that opens the panel. */
export const NAV_SWIPE_OPEN_PX = 56;
/** The horizontal travel must exceed this multiple of the vertical travel. */
export const NAV_SWIPE_RATIO = 1.5;
/** A leftward move beyond this (CSS px) cancels the gesture. */
export const NAV_SWIPE_CANCEL_LEFT_PX = 10;
/** A vertical move beyond this (CSS px), larger than the horizontal one, cancels the gesture. */
export const NAV_SWIPE_CANCEL_VERTICAL_PX = 24;
/** Touches starting inside these never start the gesture. */
export const NAV_SWIPE_IGNORE_SELECTOR =
  'input, select, textarea, [role="slider"], [contenteditable], [data-swipe-ignore], [class*="resize"], .nav-panel-toggle, .player-dock';

/**
 * @param {number} dx horizontal travel since touch start (right is positive)
 * @param {number} dy vertical travel since touch start
 * @returns {'pending' | 'open' | 'cancel'}
 */
export function navSwipeDecision(dx, dy) {
  if (dx < 0 && Math.abs(dx) > NAV_SWIPE_CANCEL_LEFT_PX) return 'cancel';
  if (Math.abs(dy) > NAV_SWIPE_CANCEL_VERTICAL_PX && Math.abs(dy) > Math.abs(dx)) return 'cancel';
  if (dx >= NAV_SWIPE_OPEN_PX && dx > NAV_SWIPE_RATIO * Math.abs(dy)) return 'open';
  return 'pending';
}

/**
 * True when the element or an ancestor is a horizontally scrolled scroller.
 * @param {Element | null} el
 * @param {(el: Element) => { overflowX: string }} [styleOf]
 */
export function isHorizontallyScrolled(el, styleOf = (n) => getComputedStyle(n)) {
  for (let n = el; n; n = n.parentElement) {
    if (n.scrollWidth > n.clientWidth + 1 && n.scrollLeft > 1) {
      const overflowX = styleOf(n).overflowX;
      if (overflowX === 'auto' || overflowX === 'scroll') return true;
    }
  }
  return false;
}

/**
 * Svelte action for the workspace element.
 * @param {HTMLElement} node
 * @param {{ enabled: boolean, onOpen: () => void }} params
 */
export function navSwipeOpen(node, params) {
  let current = params;
  /** @type {{ x: number, y: number } | null} */
  let start = null;

  /** @param {TouchEvent} event */
  const onStart = (event) => {
    start = null;
    if (!current.enabled || event.touches.length !== 1) return;
    const target = event.target instanceof Element ? event.target : null;
    if (!target || !node.contains(target) || target.closest(NAV_SWIPE_IGNORE_SELECTOR)) return;
    if (isHorizontallyScrolled(target)) return;
    const touch = event.touches[0];
    start = { x: touch.clientX, y: touch.clientY };
  };
  /** @param {TouchEvent} event */
  const onMove = (event) => {
    if (!start) return;
    if (!current.enabled || event.touches.length !== 1) { start = null; return; }
    const touch = event.touches[0];
    const decision = navSwipeDecision(touch.clientX - start.x, touch.clientY - start.y);
    if (decision === 'pending') return;
    start = null;
    if (decision === 'open') current.onOpen();
  };
  /** A drag in progress (long-press reorder) calls preventDefault on its row; never open then. @param {TouchEvent} event */
  const onMoveBubbled = (event) => { if (event.defaultPrevented) start = null; };
  const onEnd = () => { start = null; };

  node.addEventListener('touchstart', onStart, { capture: true, passive: true });
  node.addEventListener('touchmove', onMove, { capture: true, passive: true });
  node.addEventListener('touchmove', onMoveBubbled, { passive: true });
  node.addEventListener('touchend', onEnd, { capture: true, passive: true });
  node.addEventListener('touchcancel', onEnd, { capture: true, passive: true });
  return {
    /** @param {{ enabled: boolean, onOpen: () => void }} next */
    update(next) {
      current = next;
      if (!next.enabled) start = null;
    },
    destroy() {
      node.removeEventListener('touchstart', onStart, { capture: true });
      node.removeEventListener('touchmove', onMove, { capture: true });
      node.removeEventListener('touchmove', onMoveBubbled);
      node.removeEventListener('touchend', onEnd, { capture: true });
      node.removeEventListener('touchcancel', onEnd, { capture: true });
    },
  };
}
