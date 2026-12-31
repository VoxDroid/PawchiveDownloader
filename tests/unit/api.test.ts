import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, errorText, on, openUrl, pickFolder, setBackend } from '../../src/lib/api';

/** The commands of the Rust side: name -> the arguments the interface sends. */
function rustCommands(): Map<string, Array<{ name: string; optional: boolean }>> {
  const dir = 'src-tauri/src';
  const source = readdirSync(dir)
    .filter((f) => f.endsWith('.rs'))
    .map((f) => readFileSync(join(dir, f), 'utf8'))
    .join('\n');
  const camel = (s: string) => s.replace(/_(\w)/g, (_, c: string) => c.toUpperCase());
  const found = new Map<string, Array<{ name: string; optional: boolean }>>();
  const command =
    /#\[tauri::command[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub )?(?:async )?fn (\w+)(?:<[^>]*>)?\(([\s\S]*?)\)\s*(?:->|\{)/g;
  for (const [, name = '', args = ''] of source.matchAll(command)) {
    const names = [...args.replace(/\/\/.*/g, '').matchAll(/(\w+)\s*:(?!:)\s*([\w:]+)/g)]
      .filter(([, , type = '']) => !/^(tauri::)?(AppHandle|State|WebviewWindow|Window)$/.test(type))
      .map(([, arg = '', type]) => ({ name: camel(arg), optional: type === 'Option' }));
    found.set(name, names);
  }
  return found;
}

const calls: Array<[string, Record<string, unknown> | undefined]> = [];
beforeEach(() => {
  calls.length = 0;
  setBackend({
    invoke: async (command, args) => {
      calls.push([command, args]);
      return undefined as never;
    },
    listen: async (_event, handler) => {
      handler('hello' as never);
      return () => undefined;
    },
  });
});

describe('the bridge to the Rust side', () => {
  it('only asks for commands that exist, with the arguments they take', async () => {
    const rust = rustCommands();
    const registered = readFileSync('src-tauri/src/lib.rs', 'utf8');
    expect(rust.size).toBeGreaterThan(70);
    for (const [name, ask] of Object.entries(api)) {
      calls.length = 0;
      await (ask as (...args: unknown[]) => Promise<unknown>)('a', 'b', 'c', 'd');
      const [command, args] = calls[0]!;
      const takes = rust.get(command);
      expect(takes, `${name} asks for ${command}`).toBeDefined();
      expect(registered, `${command} is registered`).toMatch(new RegExp(`\\b${command},`));
      // An argument that may be missing may be left out, any other is sent,
      // and nothing is sent that the Rust side would ignore.
      const sent = Object.keys(args ?? {}).sort();
      const known = takes!.filter((a) => !a.optional || sent.includes(a.name)).map((a) => a.name);
      expect(sent, `arguments of ${command}`).toEqual(known.sort());
    }
  });

  it('leaves out what was not given', async () => {
    await api.searchCreators('x');
    await api.getRecentPosts(0, null);
    await api.queueLinks('x');
    await api.markWatchSeen('k');
    await api.checkWatch();
    await api.queueWatchNew('k');
    await api.checkConnection();
    expect(calls.map(([, args]) => args)).toEqual([
      {
        query: 'x',
        service: null,
        sort: null,
        limit: null,
        offset: null,
        refresh: null,
        site: null,
        all: null,
        ready: null,
      },
      { offset: 0, query: null, site: 'pawchive' },
      { text: 'x', options: null },
      { key: 'k', ids: null },
      { keys: null },
      { key: 'k', ids: null },
      { proxy: null },
    ]);
  });

  it('passes events on', async () => {
    const heard = vi.fn();
    await on('jobs', heard);
    expect(heard).toHaveBeenCalledWith('hello');
  });

  it('reads an error of any kind', () => {
    expect(errorText('a')).toBe('a');
    expect(errorText(new Error('b'))).toBe('b');
    expect(errorText(3)).toBe('3');
  });
});

describe('in a plain browser', () => {
  it('opens web pages and mail, and nothing else', async () => {
    const open = vi.spyOn(window, 'open').mockReturnValue(null);
    await openUrl('https://pawchive.pw');
    for (const bad of ['file:///c:/x', 'javascript:alert(1)', 'ms-settings:', ''])
      await openUrl(bad);
    expect(open.mock.calls).toEqual([['https://pawchive.pw', '_blank', 'noopener']]);
  });

  it('has no pickers and no window', async () => {
    const { pickFile, pickSavePath } = await import('../../src/lib/api');
    const { watchMaximized, windowAction } = await import('../../src/lib/window');
    expect(await pickFolder('t')).toBeNull();
    expect(await pickFile('t', [])).toBeNull();
    const { pickFiles } = await import('../../src/lib/api');
    expect(await pickFiles('t', [])).toEqual([]);
    // A UI test can say what a dialog would answer.
    vi.stubGlobal('__demo', { pick: 'C:\\picked' });
    expect(await pickFolder('t')).toBe('C:\\picked');
    vi.stubGlobal('__demo', { pick: 'C:\\a|C:\\b' });
    expect(await pickFiles('t', [])).toEqual(['C:\\a', 'C:\\b']);
    vi.unstubAllGlobals();
    expect(await pickSavePath('t', 'n', [])).toBeNull();
    await windowAction('close');
    await windowAction('toggleMaximize');
    // Maximize only changes its look there.
    const tell = vi.fn();
    const stop = watchMaximized(tell);
    await windowAction('toggleMaximize');
    await windowAction('toggleMaximize');
    expect(tell.mock.calls).toEqual([[false], [true]]);
    stop();
  });

  it('uses the full screen of the page', async () => {
    const { isFullscreen, onFullscreen, setFullscreen } = await import('../../src/lib/fullscreen');
    let element: Element | null = null;
    Object.defineProperty(document, 'fullscreenElement', {
      configurable: true,
      get: () => element,
    });
    const root = document.documentElement;
    root.requestFullscreen = vi.fn(async () => void (element = root));
    document.exitFullscreen = vi.fn(async () => void (element = null));
    await setFullscreen(true); // nobody listens yet
    const heard: boolean[] = [];
    onFullscreen((v) => heard.push(v));
    await setFullscreen(true);
    expect(await isFullscreen()).toBe(true);
    await setFullscreen(false);
    await setFullscreen(false);
    expect(await isFullscreen()).toBe(false);
    expect(heard).toEqual([true, false, false]);
    expect(root.requestFullscreen).toHaveBeenCalledTimes(1);
    expect(document.exitFullscreen).toHaveBeenCalledTimes(1);
  });

  it('downloads a text file and copies text', async () => {
    vi.useFakeTimers();
    const { saveTextFile, stamp } = await import('../../src/lib/files');
    const { copyText } = await import('../../src/lib/api');
    URL.createObjectURL = vi.fn(() => 'blob:x');
    URL.revokeObjectURL = vi.fn();
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockReturnValue();
    expect(await saveTextFile('a.txt', 'text', 't')).toBe('a.txt');
    expect(click).toHaveBeenCalled();
    vi.runAllTimers();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:x');
    vi.useRealTimers();
    expect(stamp(new Date(2026, 0, 2, 3, 4))).toBe('2026-01-02_0304');
    expect(stamp()).toMatch(/^\d{4}-\d\d-\d\d_\d{4}$/);
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    await copyText('hi');
    expect(writeText).toHaveBeenCalledWith('hi');
  });

  it('shows a picture of a site as it is', async () => {
    const { siteSrc, keptSrc, mediaSrc } = await import('../../src/lib/media');
    expect(keptSrc(null)).toBeNull();
    expect(keptSrc('https://pawchive.pw/a.jpg')).toBe('https://pawchive.pw/a.jpg');
    expect(siteSrc(null)).toBeNull();
    expect(siteSrc('https://pawchive.pw/a.jpg')).toBe('https://pawchive.pw/a.jpg');
    const file = { hash: 'h', demo: { src: 's', thumb: 't' } } as never;
    expect([mediaSrc(file), mediaSrc(file, true)]).toEqual(['s', 't']);
    expect([mediaSrc({} as never), mediaSrc({} as never, true)]).toEqual(['', '']);
  });
});

describe('inside the app', () => {
  const win = {
    isFullscreen: vi.fn(async () => true),
    setFullscreen: vi.fn(async () => undefined),
    minimize: vi.fn(async () => undefined),
    isMaximized: vi.fn(async () => true),
    onResized: vi.fn(async (heard: () => void) => {
      heard();
      return () => undefined;
    }),
  };
  const invoke = vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => 'answer');
  const opened = vi.fn(async (_options?: unknown): Promise<unknown> => 'C:\\x');
  const saved = vi.fn(async (_options?: unknown): Promise<unknown> => 'C:\\out.csv');
  const openPage = vi.fn(async (_url: string) => undefined);

  beforeEach(() => {
    vi.resetModules();
    Object.assign(window, { __TAURI_INTERNALS__: {} });
    vi.doMock('@tauri-apps/api/core', () => ({
      invoke,
      convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${path}`,
    }));
    vi.doMock('@tauri-apps/api/event', () => ({
      listen: async (_event: string, heard: (e: { payload: string }) => void) => {
        heard({ payload: 'p' });
        return () => undefined;
      },
    }));
    vi.doMock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => win }));
    vi.doMock('@tauri-apps/plugin-dialog', () => ({ open: opened, save: saved }));
    vi.doMock('@tauri-apps/plugin-opener', () => ({ openUrl: openPage }));
    for (const mock of [invoke, opened, saved, openPage]) mock.mockClear();
  });
  afterEach(() => {
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
    vi.resetModules();
  });

  it('calls and listens through Tauri', async () => {
    const lib = await import('../../src/lib/api');
    expect(await lib.call('x', { a: 1 })).toBe('answer');
    expect(invoke).toHaveBeenCalledWith('x', { a: 1 });
    const heard = vi.fn();
    await lib.on('e', heard);
    expect(heard).toHaveBeenCalledWith('p');
    await lib.openUrl('mailto:a@example.com');
    expect(openPage).toHaveBeenCalledWith('mailto:a@example.com');
  });

  it('asks the system for files and folders', async () => {
    const lib = await import('../../src/lib/api');
    expect(await lib.pickFolder('t', 'C:\\')).toBe('C:\\x');
    expect(await lib.pickFile('t', [])).toBe('C:\\x');
    opened.mockResolvedValue(null);
    expect(await lib.pickFolder('t')).toBeNull();
    expect(await lib.pickFile('t', [])).toBeNull();
    expect(await lib.pickFiles('t', [])).toEqual([]);
    opened.mockResolvedValue(['C:\\x', 'C:\\y']);
    expect(await lib.pickFiles('t', [])).toEqual(['C:\\x', 'C:\\y']);
    opened.mockResolvedValue('C:\\x');
  });

  it('writes and reads text files', async () => {
    const { openTextFile, saveTextFile } = await import('../../src/lib/files');
    expect(await saveTextFile('a.csv', 'text', 't')).toBe('C:\\out.csv');
    expect(saved.mock.lastCall![0]).toMatchObject({ filters: [{ name: 'CSV' }] });
    expect(invoke).toHaveBeenCalledWith('write_text_file', { path: 'C:\\out.csv', text: 'text' });
    await saveTextFile('a.odd', 'text', 't');
    expect(saved.mock.lastCall![0]).toMatchObject({ filters: [{ name: 'Text' }] });
    saved.mockResolvedValueOnce(null);
    expect(await saveTextFile('a.txt', 'text', 't')).toBeNull();
    // One that cannot be written is said.
    const { exportText } = await import('../../src/ui/state/save');
    const { toasts } = await import('../../src/ui/state/toasts.svelte');
    expect(await exportText('a.csv', 'text')).toBe('C:\\out.csv');
    invoke.mockRejectedValueOnce('the disk is full');
    expect(await exportText('a.csv', 'text')).toBeNull();
    expect(toasts.at(-1)).toMatchObject({ message: 'The disk is full.', kind: 'error' });
    expect(await openTextFile('t')).toBe('answer');
    opened.mockResolvedValueOnce(null);
    expect(await openTextFile('t', ['csv'])).toBeNull();
    invoke.mockRejectedValueOnce('too-large');
    await expect(openTextFile('t')).rejects.toThrow('too-large');
  });

  it('drives its window', async () => {
    const { watchMaximized, windowAction } = await import('../../src/lib/window');
    const { isFullscreen, setFullscreen } = await import('../../src/lib/fullscreen');
    await windowAction('minimize');
    expect(win.minimize).toHaveBeenCalled();
    const tell = vi.fn();
    const stopped = vi.fn();
    win.onResized.mockImplementationOnce(async (heard) => (heard(), stopped));
    const stop = watchMaximized(tell);
    await vi.waitFor(() => expect(tell).toHaveBeenCalledTimes(2));
    stop();
    await vi.waitFor(() => expect(stopped).toHaveBeenCalled());
    // A window that cannot be asked leaves the button as it is.
    win.isMaximized.mockRejectedValueOnce(new Error('gone'));
    watchMaximized(tell)();
    await vi.waitFor(() => expect(win.isMaximized).toHaveBeenCalledTimes(3));
    expect(tell).toHaveBeenCalledTimes(2);
    await setFullscreen(true);
    expect(win.setFullscreen).toHaveBeenCalledWith(true);
    expect(await isFullscreen()).toBe(true);
  });

  it('never points the window at a site', async () => {
    const { mediaSrc, siteSrc, keptSrc } = await import('../../src/lib/media');
    // Only what the app has saved of it.
    expect(keptSrc('https://pawchive.pw/a.jpg')).toBe(
      'http://pdl-site.localhost/?u=https%3A%2F%2Fpawchive.pw%2Fa.jpg&kept=1',
    );
    expect(siteSrc('https://pawchive.pw/a b.jpg?x=1&y=2')).toBe(
      'http://pdl-site.localhost/?u=https%3A%2F%2Fpawchive.pw%2Fa%20b.jpg%3Fx%3D1%26y%3D2',
    );
    expect(siteSrc('data:image/png;base64,x')).toBe('data:image/png;base64,x');
    const file = { hash: 'abc' } as never;
    expect(mediaSrc(file)).toBe('http://pdl-media.localhost/abc');
    expect(mediaSrc(file, true)).toBe('http://pdl-media.localhost/abc?thumb=1');
  });
});

it('uses the demo backend when nothing else is set', async () => {
  vi.resetModules();
  const lib = await import('../../src/lib/api');
  expect(await lib.call('list_jobs')).toContainEqual(
    expect.objectContaining({ title: 'Night Market Concept Set' }),
  );
});
