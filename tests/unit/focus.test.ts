import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { inOtherDialog, keepTab, onButton, takeFocus } from '../../src/ui/actions/focus';

const get = (id: string) => document.getElementById(id) as HTMLElement;

beforeEach(() => {
  // jsdom lays nothing out: here what is marked `hidden` has no place.
  vi.spyOn(HTMLElement.prototype, 'offsetParent', 'get').mockImplementation(function (
    this: HTMLElement,
  ) {
    return this.hidden ? null : document.body;
  });
  document.body.innerHTML = `
    <button id="page">page</button>
    <div id="box" tabindex="-1">
      <button id="hidden" hidden>hidden</button>
      <button id="backdrop" tabindex="-1">close</button>
      <button id="first">first</button>
      <button disabled>off</button>
      <input id="middle" />
      <a id="last" href="#x">last</a>
    </div>`;
});
afterEach(() => (document.body.innerHTML = ''));

/** Presses Tab on what has the focus; whether the box took it over. */
const tab = (shiftKey = false) => {
  const event = new KeyboardEvent('keydown', { key: 'Tab', shiftKey, cancelable: true });
  keepTab(get('box'), event);
  return event.defaultPrevented;
};

describe('a key', () => {
  /** What `asks` says of a key pressed on this element. */
  const pressed = (on: EventTarget, asks: (event: KeyboardEvent) => boolean) => {
    let said: boolean | undefined;
    const hear = (event: KeyboardEvent) => (said = asks(event));
    window.addEventListener('keydown', hear, { once: true });
    on.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }));
    return said;
  };

  it('is for the button or link that has the focus', () => {
    expect(pressed(get('first'), onButton)).toBe(true);
    expect(pressed(get('last'), onButton)).toBe(true);
    expect(pressed(get('middle'), onButton)).toBe(false);
    expect(pressed(window, onButton)).toBe(false);
  });

  it('is not for a dialog another one is open over', () => {
    const box = get('box');
    box.setAttribute('role', 'dialog');
    expect(pressed(get('first'), (e) => inOtherDialog(box, e))).toBe(false);
    box.insertAdjacentHTML('beforeend', '<p role="dialog"><button id="over">x</button></p>');
    expect(pressed(get('over'), (e) => inOtherDialog(box, e))).toBe(true);
  });
});

describe('keepTab', () => {
  it('goes from the last to the first and back', () => {
    get('last').focus();
    expect(tab()).toBe(true);
    expect(document.activeElement).toBe(get('first'));
    expect(tab(true)).toBe(true);
    expect(document.activeElement).toBe(get('last'));
  });

  it('goes backwards from the box itself to its end', () => {
    get('box').focus();
    expect(tab(true)).toBe(true);
    expect(document.activeElement).toBe(get('last'));
  });

  it('leaves the steps between to the browser', () => {
    get('middle').focus();
    expect([tab(), tab(true)]).toEqual([false, false]);
    get('first').focus();
    expect(tab()).toBe(false);
  });
});

describe('takeFocus', () => {
  it('moves the focus in and puts it back', () => {
    get('page').focus();
    const back = takeFocus(get('box'));
    expect(document.activeElement).toBe(get('box'));
    back();
    expect(document.activeElement).toBe(get('page'));
  });

  it('lets it be when where it came from is gone, or there is nothing to take it', () => {
    get('page').focus();
    const back = takeFocus(get('first'));
    get('page').remove();
    back();
    expect(document.activeElement).toBe(get('first'));
    takeFocus(null)();
    expect(document.activeElement).toBe(get('first'));
  });
});
