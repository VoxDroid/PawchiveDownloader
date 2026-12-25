/**
 * Shrinks the one-line labels inside a bar (tabs, a segmented control) until
 * they all fit, so a long translation or a large system text size (which
 * Android's WebView applies to every font size) still shows whole words. All
 * labels of the bar share one size, so they stay even. When they would
 * have to be much smaller, they switch to the narrower system font first. Pass
 * something that changes with the labels' text (the language) so they fit
 * again.
 */
export function fitText(node: HTMLElement, _key?: unknown) {
  const SELECTOR = '[data-fit]';
  // Never below less than half the size the labels would have had, and before
  // the words get hard to read the narrower font comes first.
  const FLOOR = 0.44;
  const READABLE = 0.8;
  let frame = 0;

  // Measured to the fraction of a pixel: scrollWidth is rounded, and a word
  // a third of a pixel too wide still loses its end. Boxes are laid out in
  // steps of 1/64 pixel, so one as wide as its text can be that much less.
  const range = document.createRange();
  const overflows = (labels: HTMLElement[]) =>
    labels.some((l) => {
      range.selectNodeContents(l);
      return range.getBoundingClientRect().width > l.getBoundingClientRect().width + 0.05;
    });

  /** The size they fit at, or 0 when not even the smallest does. */
  const shrink = (labels: HTMLElement[]) => {
    // em steps rather than px: a px size would be scaled by the text zoom
    // again, an em one only follows the box it sits in.
    for (let scale = 1; scale >= FLOOR; scale -= 0.05) {
      for (const l of labels) l.style.fontSize = scale === 1 ? '' : `${scale.toFixed(2)}em`;
      if (!overflows(labels)) return scale;
    }
    return 0;
  };

  const fit = () => {
    const labels = [...node.querySelectorAll<HTMLElement>(SELECTOR)].filter(
      (l) => l.clientWidth > 0,
    );
    delete node.dataset.narrow;
    for (const l of labels) {
      // (Without a transition: a size on its way is measured as the old one.)
      l.style.setProperty('transition', 'none', 'important');
      l.style.fontSize = '';
    }
    if (!overflows(labels)) return;
    const own = shrink(labels);
    if (own >= READABLE) return;
    node.dataset.narrow = '';
    // (Some systems have a wide font: then their own stays.)
    if (shrink(labels) > own || !own) return;
    delete node.dataset.narrow;
    shrink(labels);
  };

  const schedule = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(fit);
  };
  // The bar changes size with the window, and its labels with the text zoom.
  // (Every web view the app runs in has ResizeObserver; tests may not.)
  const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule);
  observer?.observe(node);
  for (const label of node.querySelectorAll(SELECTOR)) observer?.observe(label);
  schedule();
  return {
    update: schedule,
    destroy() {
      cancelAnimationFrame(frame);
      observer?.disconnect();
    },
  };
}
