import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { feelNative, isBrowserKey } from '../../src/lib/native';

const KEY = { bubbles: true, cancelable: true };
const mouse = (type: string, more: MouseEventInit = {}) =>
  new MouseEvent(type, { ...KEY, ...more });
/** Whether the window kept this from happening. */
const stopped = (on: EventTarget, event: Event) => !on.dispatchEvent(event);

describe('what a program does not do', () => {
  beforeAll(() => feelNative(window));
  beforeEach(() => {
    location.hash = '';
    document.body.innerHTML =
      '<p>words</p><input /><a id="page" href="#help"><b>Help</b></a><a id="web" href="https://a.example/">Web</a>';
  });
  const at = (what: string) => document.querySelector<HTMLElement>(what)!;
  const key = (on: EventTarget, name: string, more: KeyboardEventInit = {}) =>
    stopped(on, new KeyboardEvent('keydown', { ...KEY, key: name, ...more }));

  it('has no keys of a browser', () => {
    const ctrlKey = true;
    for (const name of ['F3', 'F5', 'F7']) expect(key(at('p'), name), name).toBe(true);
    for (const name of ['r', 'R', 'p', 'f', 'g', 'h', 'j', 'o', 's', 'u'])
      expect(key(at('p'), name, { ctrlKey }), name).toBe(true);
    expect(key(at('p'), 'r', { metaKey: true })).toBe(true);
    // Typing, the clipboard and AltGr are left alone.
    expect(key(at('input'), 'r')).toBe(false);
    for (const name of ['c', 'v', 'x', 'z'])
      expect(key(at('input'), name, { ctrlKey })).toBe(false);
    expect(key(at('input'), 's', { ctrlKey, altKey: true })).toBe(false);
  });

  it('selects everything only where there is text to edit', () => {
    expect(key(at('p'), 'a', { ctrlKey: true })).toBe(true);
    expect(key(at('input'), 'a', { ctrlKey: true })).toBe(false);
    expect(isBrowserKey(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true }))).toBe(true);
  });

  it('has a menu of the system only for text', () => {
    expect(stopped(at('p'), mouse('contextmenu'))).toBe(true);
    expect(stopped(at('input'), mouse('contextmenu'))).toBe(false);
  });

  it('drags nothing out and scrolls by no wheel button', () => {
    expect(stopped(at('b'), new Event('dragstart', KEY))).toBe(true);
    expect(stopped(at('p'), mouse('mousedown', { button: 1 }))).toBe(true);
    expect(stopped(at('p'), mouse('mousedown'))).toBe(false);
  });

  it('opens nothing that is dropped, but lets text into a field', () => {
    const over = (type: string, kinds?: string[]) =>
      Object.assign(new Event(type, KEY), kinds && { dataTransfer: { types: kinds } });
    for (const type of ['dragover', 'drop']) {
      expect(stopped(at('p'), over(type, ['text/plain']))).toBe(true);
      expect(stopped(at('input'), over(type, ['Files']))).toBe(true);
      expect(stopped(at('input'), over(type, ['text/plain']))).toBe(false);
      expect(stopped(at('input'), over(type))).toBe(false);
      const outside = over(type);
      window.dispatchEvent(outside);
      expect(outside.defaultPrevented).toBe(true);
    }
  });

  it('opens no second window for a page of the app', () => {
    expect(stopped(at('b'), mouse('auxclick', { button: 1 }))).toBe(true);
    expect(stopped(at('p'), mouse('auxclick', { button: 1 }))).toBe(false);
    for (const held of [{ ctrlKey: true }, { shiftKey: true }, { metaKey: true }]) {
      location.hash = '';
      expect(stopped(at('b'), mouse('click', held))).toBe(true);
      expect(location.hash).toBe('#help');
    }
    // Other clicks, and web addresses, are for whoever handles them.
    expect(stopped(at('p'), mouse('click', { ctrlKey: true }))).toBe(false);
    window.dispatchEvent(mouse('click', { ctrlKey: true }));
    at('#web').addEventListener('click', (e) => e.preventDefault(), { once: true });
    at('#web').dispatchEvent(mouse('click', { ctrlKey: true }));
    expect(location.hash).toBe('#help');
    at('b').dispatchEvent(mouse('click'));
  });
});
