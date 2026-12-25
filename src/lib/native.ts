/**
 * Keeps what a web page does, and a program does not, out of the window:
 * reloading, printing, the browser's own search bar, saving the page, opening
 * a link of the app in a window of its own, dragging pictures and links about,
 * opening what is dropped in place of the app, scrolling with the wheel button
 * held.
 */

const KEYS = new Set(['F3', 'F5', 'F7']);
const WITH_CTRL = new Set(['r', 'p', 'f', 'g', 'h', 'j', 'o', 's', 'u']);

const inText = (target: EventTarget | null) =>
  target instanceof Element && !!target.closest('input, textarea, .selectable');

/** Whether this key would do something of the browser's. */
export function isBrowserKey(event: KeyboardEvent): boolean {
  if (KEYS.has(event.key)) return true;
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return false;
  const key = event.key.toLowerCase();
  // Selecting everything is for text, not for the whole window.
  return WITH_CTRL.has(key) || (key === 'a' && !inText(event.target));
}

export function feelNative(on: Window): void {
  on.addEventListener('keydown', (event) => {
    if (isBrowserKey(event)) event.preventDefault();
  });
  on.addEventListener('contextmenu', (event) => {
    if (!inText(event.target)) event.preventDefault();
  });
  on.addEventListener('dragstart', (event) => event.preventDefault());
  // What takes links and files has seen the event by now. Text can still be
  // dropped in a field.
  for (const type of ['dragover', 'drop'] as const)
    on.addEventListener(type, (event) => {
      const field = event.target instanceof Element && event.target.closest('input, textarea');
      if (!field || event.dataTransfer?.types.includes('Files')) event.preventDefault();
    });
  on.addEventListener('mousedown', (event) => {
    if (event.button === 1) event.preventDefault();
  });
  const link = (event: MouseEvent) =>
    event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href]') : null;
  on.addEventListener('auxclick', (event) => {
    if (link(event)) event.preventDefault();
  });
  // With Ctrl or Shift held, a page of the app opens here all the same.
  on.addEventListener('click', (event) => {
    if (!event.ctrlKey && !event.shiftKey && !event.metaKey) return;
    const hash = link(event)?.hash;
    if (!hash) return;
    event.preventDefault();
    on.location.hash = hash;
  });
}
