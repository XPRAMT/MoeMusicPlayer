import { loopMarqueeLayout } from './loop-marquee-geometry.js';
import { loopMarqueeClock } from './loop-marquee-clock.js';

/** The one looping marquee (play dock title/artist, library rows, album cards, channel-matrix device names, spectrogram
 * info row). Markup: `<span class="loop-marquee" use:loopMarquee><span class="loop-marquee-track"><span class="loop-marquee-content">…`.
 * Only while the content overflows its clip does the track get an `aria-hidden` copy of the content and the
 * `is-overflowing` class, and the shared clock (`loop-marquee-clock.js`) moves its `transform`: every marquee together,
 * 30 steps per second at constant speed, no pauses; the clock sleeps while nothing visible moves. Measuring happens on
 * resize and text changes only; reduced motion keeps the ellipsis. */
export function loopMarquee(clip: HTMLElement): { destroy: () => void } {
  const track = clip.querySelector<HTMLElement>('.loop-marquee-track');
  const content = clip.querySelector<HTMLElement>('.loop-marquee-content');
  if (!track || !content) return { destroy() {} };
  const reduced = typeof window.matchMedia === 'function' ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  const clock = loopMarqueeClock();
  let copy: HTMLElement | null = null;

  const makeCopy = (): HTMLElement => {
    const node = content.cloneNode(true) as HTMLElement;
    node.classList.remove('loop-marquee-content');
    node.classList.add('loop-marquee-copy');
    node.setAttribute('aria-hidden', 'true');
    return node;
  };
  const removeCopy = (): void => {
    copy?.remove();
    copy = null;
  };
  const update = (): void => {
    const layout = loopMarqueeLayout(
      clip.getBoundingClientRect().width,
      content.getBoundingClientRect().width,
      reduced?.matches === true,
      // The gap before the copy is one full-width character: 1em, the content's own font size (the copy's margin-left in app.css).
      Number.parseFloat(getComputedStyle(content).fontSize),
    );
    clip.classList.toggle('is-overflowing', layout.overflowing);
    if (!layout.overflowing) {
      removeCopy();
      clock.remove(clip);
      return;
    }
    if (!copy) {
      copy = makeCopy();
      track.appendChild(copy);
    }
    clock.set(clip, track, layout.distancePx);
  };
  // The content is reactive: keep the copy equal to it when only its text changes; new text starts its loop from the beginning.
  const resync = (): void => {
    if (copy) {
      const fresh = makeCopy();
      copy.replaceWith(fresh);
      copy = fresh;
    }
    update();
    clock.restart(clip);
  };

  update();
  const resizeObserver = new ResizeObserver(update);
  resizeObserver.observe(clip);
  resizeObserver.observe(content);
  const mutationObserver = new MutationObserver(resync);
  mutationObserver.observe(content, { childList: true, characterData: true, subtree: true, attributes: true });
  reduced?.addEventListener?.('change', update);
  return {
    destroy() {
      resizeObserver.disconnect();
      mutationObserver.disconnect();
      reduced?.removeEventListener?.('change', update);
      clock.remove(clip);
      removeCopy();
    },
  };
}
