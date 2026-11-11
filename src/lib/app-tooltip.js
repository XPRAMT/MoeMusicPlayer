// In-app tooltip. Display and placement are standard browser features: one `popover="manual"` element (top layer) is
// opened with `showPopover({ source })`, which makes the hovered element its implicit CSS anchor, and `.app-tooltip` in
// app.css positions it (above, flipping below, kept inside the window). No JS measuring.
//
// Why not `interestfor`: interest invokers only work on `<a>` and `<button>`, but tooltips are also put on `span`,
// `img`, `div` and `small` (truncated text labels, the Hi-Res badge). So hover/focus detection and the 500 ms delay
// stay here; only showing and positioning are native.

const APP_TOOLTIP_ID = 'moe-app-tooltip';
const APP_TOOLTIP_DELAY_MS = 500;

/** @type {HTMLDivElement | null} */
let tooltipElement = null;
/** @type {HTMLElement | null} */
let activeTarget = null;

function getTooltipElement() {
  if (tooltipElement?.isConnected) return tooltipElement;
  tooltipElement = document.createElement('div');
  tooltipElement.id = APP_TOOLTIP_ID;
  tooltipElement.className = 'app-tooltip floating-surface';
  tooltipElement.setAttribute('popover', 'manual');
  tooltipElement.setAttribute('role', 'tooltip');
  tooltipElement.setAttribute('aria-hidden', 'true');
  document.body.append(tooltipElement);
  return tooltipElement;
}

/** @param {HTMLElement | null} target */
function removeTooltipDescription(target) {
  if (!target) return;
  const ids = (target.getAttribute('aria-describedby') ?? '').split(/\s+/).filter(Boolean);
  const remaining = ids.filter((id) => id !== APP_TOOLTIP_ID);
  if (remaining.length) target.setAttribute('aria-describedby', remaining.join(' '));
  else target.removeAttribute('aria-describedby');
}

/** @param {HTMLElement} element */
function isPopoverOpen(element) {
  try {
    return element.matches(':popover-open');
  } catch {
    return false;
  }
}

function hideTooltip() {
  window.removeEventListener('scroll', hideTooltip, true);
  if (tooltipElement) {
    if (typeof tooltipElement.hidePopover === 'function' && isPopoverOpen(tooltipElement)) {
      try {
        tooltipElement.hidePopover();
      } catch {
        // Already hidden.
      }
    }
    tooltipElement.setAttribute('aria-hidden', 'true');
  }
  removeTooltipDescription(activeTarget);
  activeTarget = null;
}

/** @param {HTMLElement} target @param {string} text */
function showTooltip(target, text) {
  const element = getTooltipElement();
  if (activeTarget !== target) hideTooltip();
  activeTarget = target;
  const describedBy = (target.getAttribute('aria-describedby') ?? '').split(/\s+/).filter(Boolean);
  if (!describedBy.includes(APP_TOOLTIP_ID)) {
    target.setAttribute('aria-describedby', [...describedBy, APP_TOOLTIP_ID].join(' '));
  }
  element.textContent = text;
  // The tooltip is portaled to body; copy the settings values inherited from
  // the app shell so the floating surface exactly tracks its configured skin.
  const targetStyle = window.getComputedStyle(target);
  element.style.setProperty('--quick-settings-opacity', targetStyle.getPropertyValue('--quick-settings-opacity').trim() || '70%');
  element.style.setProperty('--quick-settings-blur', targetStyle.getPropertyValue('--quick-settings-blur').trim() || '12px');
  element.setAttribute('aria-hidden', 'false');
  // Already open for this same element (text update): keep it where it is.
  if (typeof element.showPopover === 'function' && !isPopoverOpen(element)) {
    try {
      element.showPopover({ source: target });
    } catch {
      // Not connected: stays hidden rather than misplaced.
    }
  }
  window.addEventListener('scroll', hideTooltip, true);
}

/**
 * Svelte action that replaces the browser's unstyled `title` popup with the
 * shared quick-settings floating surface while preserving hover and focus use.
 * @param {HTMLElement} node
 * @param {string | null | undefined} value
 */
export function appTooltip(node, value) {
  let text = normalizeText(value);
  let timer = 0;
  let pointerInside = false;
  let focused = false;
  let pointerDismissedFocus = false;

  function hasActiveTrigger() {
    return pointerInside || (focused && !pointerDismissedFocus);
  }

  function cancelTimer() {
    if (timer) window.clearTimeout(timer);
    timer = 0;
  }

  function schedule() {
    cancelTimer();
    if (!text || !hasActiveTrigger()) {
      if (activeTarget === node) hideTooltip();
      return;
    }
    timer = window.setTimeout(() => {
      timer = 0;
      if (hasActiveTrigger()) showTooltip(node, text);
    }, APP_TOOLTIP_DELAY_MS);
  }

  /** @param {PointerEvent} event */
  function onPointerEnter(event) {
    if (event.pointerType === 'touch') return;
    pointerInside = true;
    pointerDismissedFocus = false;
    schedule();
  }
  function onPointerLeave() {
    pointerInside = false;
    schedule();
  }
  function onFocusIn() {
    focused = true;
    pointerDismissedFocus = false;
    schedule();
  }
  /** @param {FocusEvent} event */
  function onFocusOut(event) {
    const next = event.relatedTarget;
    if (next instanceof Node && node.contains(next)) return;
    focused = false;
    pointerDismissedFocus = false;
    schedule();
  }
  /** @param {MouseEvent} event */
  function onClick(event) {
    // A pointer click can leave a button focused after the pointer moves away.
    // Keep keyboard-focus tooltips, but don't let that mouse focus pin a tooltip
    // open; pointerenter or a new focus transition can activate it again.
    if (event.detail > 0) {
      pointerDismissedFocus = true;
      schedule();
    }
  }

  node.addEventListener('pointerenter', onPointerEnter);
  node.addEventListener('pointerleave', onPointerLeave);
  node.addEventListener('focusin', onFocusIn);
  node.addEventListener('focusout', onFocusOut);
  node.addEventListener('click', onClick);

  return {
    /** @param {string | null | undefined} nextValue */
    update(nextValue) {
      text = normalizeText(nextValue);
      if (activeTarget === node && text && hasActiveTrigger()) showTooltip(node, text);
      else if (activeTarget === node) hideTooltip();
      else if (!text) schedule();
    },
    destroy() {
      cancelTimer();
      if (activeTarget === node) hideTooltip();
      node.removeEventListener('pointerenter', onPointerEnter);
      node.removeEventListener('pointerleave', onPointerLeave);
      node.removeEventListener('focusin', onFocusIn);
      node.removeEventListener('focusout', onFocusOut);
      node.removeEventListener('click', onClick);
    },
  };
}

/** @param {string | null | undefined} value */
function normalizeText(value) {
  return typeof value === 'string' && value.trim() ? value : '';
}
