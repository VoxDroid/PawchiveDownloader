import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';

const mount = vi.fn(() => ({}));
const uiReady = vi.fn(() => Promise.reject(new Error('not in the app')));
vi.mock('svelte', () => ({ mount }));
vi.mock('../../src/App.svelte', () => ({ default: 'the app' }));
vi.mock('../../src/lib/api', () => ({ api: { uiReady } }));

/** Whether a right click there would still open the browser's own menu. */
function menuOn(html: string): boolean {
  document.body.insertAdjacentHTML('beforeend', html);
  const target = document.body.lastElementChild!;
  return target.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
}

const start = () => {
  vi.resetModules();
  return import('../../src/main');
};

describe('the start of the interface', () => {
  beforeAll(() => {
    Object.defineProperty(document, 'fonts', {
      value: { ready: Promise.resolve() },
      configurable: true,
    });
    vi.stubGlobal('requestAnimationFrame', (frame: FrameRequestCallback) => (frame(0), 0));
  });
  afterAll(() => {
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
  });

  it('needs the place it is drawn into', async () => {
    document.body.innerHTML = '';
    await expect(start()).rejects.toThrow('Missing #app');
    expect(mount).not.toHaveBeenCalled();
  });

  it('draws the app there, then says it can be shown', async () => {
    document.body.innerHTML = '<div id="app"></div>';
    await start();
    expect(mount).toHaveBeenCalledWith('the app', { target: document.getElementById('app') });
    // (That it cannot be told outside the app is no matter.)
    await vi.waitFor(() => expect(uiReady).toHaveBeenCalledTimes(1));
  });

  it('keeps the browser menu out, except where text is', async () => {
    // While developing it stays, to look into the page.
    expect(menuOn('<p>words</p>')).toBe(true);
    vi.stubEnv('DEV', false);
    expect(menuOn('<p>words</p>')).toBe(false);
    expect(menuOn('<input />')).toBe(true);
    expect(menuOn('<textarea></textarea>')).toBe(true);
    expect(menuOn('<p class="selectable">an address</p>')).toBe(true);
  });
});
