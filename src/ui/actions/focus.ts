const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** Moves the focus into something opened over the page; the answer puts it back. */
export function takeFocus(target: HTMLElement | null | undefined): () => void {
  const before = document.activeElement as HTMLElement | null;
  target?.focus({ preventScroll: true });
  return () => {
    if (before?.isConnected) before.focus();
  };
}

/** Keeps Tab going round inside `box`, which always has a button to close it. */
export function keepTab(box: HTMLElement, event: KeyboardEvent): void {
  const items = [...box.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (el) => el.offsetParent !== null && el.tabIndex >= 0,
  );
  const first = items[0]!;
  const last = items[items.length - 1]!;
  const at = document.activeElement;
  if (event.shiftKey ? at === first || at === box : at === last) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
  }
}
