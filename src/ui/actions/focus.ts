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

/** Whether a key was pressed in a dialog that is open over this one. */
export function inOtherDialog(box: HTMLElement, event: KeyboardEvent): boolean {
  // (By where it was pressed: Escape has closed that dialog by now.)
  const dialog = (el: EventTarget) => el instanceof Element && el.matches('[role="dialog"]');
  return event.composedPath().some((el) => el !== box && dialog(el));
}

/** Whether a key is for the button that has the focus: Space presses it. */
export const onButton = (event: KeyboardEvent): boolean =>
  event.target instanceof Element && event.target.closest('button, a') !== null;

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
