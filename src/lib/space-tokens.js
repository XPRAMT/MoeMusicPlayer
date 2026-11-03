/** The shared spacing scale (`--space-2` / `--space-4` / `--space-8` / `--space-16` in app.css) as pixel numbers for layout code
 * that must agree with the CSS. The CSS tokens are the only copy of the values; never write 2 / 4 / 8 / 16 again in JS. */
/** @param {2 | 4 | 8 | 16} step @returns {number} 0 when the token cannot be read (no document) */
export function readSpaceTokenPx(step) {
  if (typeof document === 'undefined' || typeof getComputedStyle !== 'function') return 0;
  const value = Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue(`--space-${step}`));
  return Number.isFinite(value) ? value : 0;
}
