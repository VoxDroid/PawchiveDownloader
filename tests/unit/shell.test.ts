import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_SETTINGS, type Settings } from '../../src/lib/types';
import { PRESETS } from '../../src/lib/layout';

type Answers = Record<string, (args?: Record<string, unknown>) => unknown>;
const asked: Array<[string, unknown]> = [];
const heard = new Map<string, (payload: never) => void>();
const media = new Map<string, { matches: boolean; tell: (matches: boolean) => void }>();
let settings: Settings;
let platform = 'windows';
let answers: Answers = {};

const base: Answers = {
  get_settings: () => settings,
  update_settings: (a) => (settings = { ...settings, ...(a!.patch as Partial<Settings>) }),
  app_info: () => ({ platform, setupPending: false }),
  list_jobs: () => [],
  list_watch: () => [{ newPosts: [1, 2] }, { newPosts: [3] }],
  queue_status: () => ({ hold: null }),
};

/** The modules hold the state, so every test starts with fresh ones. */
async function start(more: Answers = {}) {
  vi.resetModules();
  answers = { ...base, ...more };
  const { setBackend: set } = await import('../../src/lib/api');
  set({
    invoke: async (command, args) => {
      asked.push([command, args]);
      return answers[command]?.(args) as never;
    },
    listen: async (event, handler) => {
      heard.set(event, handler as never);
      return () => undefined;
    },
  });
  const app = await import('../../src/ui/state/app.svelte');
  const layout = await import('../../src/ui/state/layout.svelte');
  await app.startApp();
  return { ...app, ...layout };
}
const askedFor = (command: string) => asked.filter(([c]) => c === command).map(([, a]) => a);

beforeEach(() => {
  settings = { ...DEFAULT_SETTINGS, checkUpdates: false };
  platform = 'windows';
  asked.length = 0;
  heard.clear();
  media.clear();
  localStorage.clear();
  document.documentElement.className = '';
  vi.stubGlobal('matchMedia', (query: string) => {
    const list = media.get(query) ?? { matches: false, tell: () => undefined };
    media.set(query, list);
    return {
      get matches() {
        return list.matches;
      },
      addEventListener: (_: string, f: (e: { matches: boolean }) => void) => {
        list.tell = (matches) => f({ matches });
      },
    };
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('starting the app', () => {
  it('reads everything once and keeps it current', async () => {
    const { app, startApp, onLog, onOpenLinks } = await start();
    await startApp();
    expect(askedFor('get_settings')).toHaveLength(1);
    expect(app.ready).toBe(true);
    expect(app.watchNew).toBe(3);
    const log = vi.fn();
    const links = vi.fn();
    const offs = [onLog(log), onOpenLinks(links)];
    const tell = (event: string, payload: unknown) => heard.get(event)!(payload as never);
    tell('jobs', [{ id: 'a' }]);
    tell('settings', { ...settings, language: 'de' });
    tell('queue', { hold: 'x' });
    tell('watch', { newCount: 9, checking: true });
    tell('lists', null);
    tell('lists', null);
    expect(app.listsChanged).toBe(2);
    tell('log', { message: 'm' });
    tell('open-links', 'https://pawchive.pw/a');
    expect(app.jobs).toHaveLength(1);
    expect(app.locale).toBe('de');
    expect(app.queue).toEqual({ hold: 'x' });
    expect([app.watchNew, app.watchChecking]).toEqual([9, true]);
    expect(log).toHaveBeenCalledWith({ message: 'm' });
    expect(links).toHaveBeenCalledWith('https://pawchive.pw/a');
    offs.forEach((off) => off());
    tell('log', {});
    tell('open-links', '');
    expect(log).toHaveBeenCalledTimes(1);
    expect(links).toHaveBeenCalledTimes(1);
    media.get('(prefers-color-scheme: dark)')!.tell(true);
    media.get('(forced-colors: active)')!.tell(true);
    expect([app.systemDark, app.forcedColors]).toEqual([true, true]);
  });

  it('looks for an update a little later, and a failure stays quiet', async () => {
    vi.useFakeTimers();
    settings.checkUpdates = true;
    const { app } = await start({ check_updates: () => ({ version: '9' }) });
    expect(app.update).toBeNull();
    await vi.advanceTimersByTimeAsync(8000);
    expect(app.update).toEqual({ version: '9' });
    const failing = await start({
      check_updates: () => {
        throw new Error('offline');
      },
    });
    await vi.advanceTimersByTimeAsync(8000);
    expect(failing.app.update).toBeNull();
  });

  it('hands over links Android opened it with', async () => {
    platform = 'android';
    for (const [links, times] of [
      [['a', 'b'], 1],
      [[], 0],
    ] as const) {
      let give: (links: readonly string[]) => void = () => undefined;
      const { onOpenLinks } = await start({
        take_opened_links: () => new Promise((resolve) => (give = resolve)),
      });
      const listener = vi.fn();
      onOpenLinks(listener);
      give(links);
      await new Promise((r) => setTimeout(r));
      expect(listener).toHaveBeenCalledTimes(times);
      if (times) expect(listener).toHaveBeenCalledWith('a\nb');
    }
    expect(document.documentElement).toHaveClass('android');
    await start({ take_opened_links: () => Promise.reject(new Error('no')) });
  });
});

describe('settings', () => {
  it('shows a change at once and takes it back when it is not saved', async () => {
    const { app, updateSettings, replaceSettings } = await start();
    await updateSettings({ theme: 'light' });
    expect(app.settings.theme).toBe('light');
    answers.update_settings = () => Promise.reject(new Error('disk'));
    const saving = updateSettings({ theme: 'midnight' });
    expect(app.settings.theme).toBe('midnight');
    await expect(saving).rejects.toThrow('disk');
    expect(app.settings.theme).toBe('light');
    replaceSettings({ ...settings, theme: 'mint' as never });
    expect(app.settings.theme).toBe('mint');
  });

  it('formats in the language of the interface', async () => {
    const { fmt } = await start();
    expect(fmt.bytes(1536)).toBe('1.50 KB');
    expect(fmt.number(1234)).toBe('1,234');
    expect(fmt.duration(61_000)).toBe('1m 1s');
    expect(fmt.relative(Date.now())).toBe('now');
    expect(fmt.date('2026-01-02')).toContain('2026');
    expect(fmt.day(Date.parse('2026-01-02T23:30:00Z'))).toBe('Jan 2, 2026');
  });

  it('has its own words for Android where they differ', async () => {
    const plain = (await start()).t('common.retry');
    platform = 'android';
    const { hasMessage } = await import('../../src/lib/i18n');
    const { t } = await start({ take_opened_links: () => [] });
    const en = (await import('../../src/lib/i18n/locales/en.json')).default as Record<
      string,
      string
    >;
    const key = Object.keys(en).find((k) => k.endsWith('.android') && !/\{/.test(en[k]!))!;
    expect(hasMessage(key)).toBe(true);
    expect(t(key.replace(/\.android$/, ''))).toBe(en[key]);
    expect(t('common.retry')).toBe(plain);
  });
});

describe('the theme', () => {
  it('follows the settings, the system and high contrast', async () => {
    const { app, themeAttributes, activeLook } = await start();
    app.settings.theme = 'system';
    app.systemDark = true;
    expect(themeAttributes().theme).toBe('midnight');
    app.systemDark = false;
    expect(themeAttributes().theme).toBe('light');
    app.settings.theme = 'ocean' as never;
    app.settings.accent = '#123456';
    expect(themeAttributes()).toMatchObject({
      theme: 'ocean',
      look: 'standard',
      accent: '#123456',
    });
    app.settings.look = 'sketchbook';
    expect(themeAttributes()).toMatchObject({ theme: 'light', look: 'sketchbook' });
    app.settings.look = 'blueprint';
    expect(themeAttributes().theme).toBe('midnight');
    app.forcedColors = true;
    expect(activeLook()).toBe('standard');
    expect(themeAttributes().theme).toBe('ocean');
  });

  it('calms down when asked, by the app or the system', async () => {
    const { app, themeAttributes } = await start();
    const motion = () => themeAttributes().motion;
    app.settings.reduceMotion = 'on';
    expect(motion()).toBe('reduced');
    app.settings.reduceMotion = 'off';
    expect(motion()).toBe('full');
    app.settings.reduceMotion = 'auto';
    expect(motion()).toBe('full');
    media.get('(prefers-reduced-motion: reduce)')!.matches = true;
    expect(motion()).toBe('reduced');
  });

  it('is written on the page, and on the bars of Android', async () => {
    platform = 'android';
    const { app, themeDocument } = await start({
      take_opened_links: () => [],
      set_system_bars: () => Promise.reject(new Error('old Android')),
    });
    const box = document.createElement('div');
    box.id = 'app';
    const { inEffect } = await import('./effect.svelte');
    const run = () => inEffect(themeDocument);
    run(); // no color known yet, and no #app
    expect(askedFor('set_system_bars')).toEqual([]);
    document.body.append(box);
    vi.stubGlobal('getComputedStyle', () => ({ getPropertyValue: () => ' #0c0e13' }));
    app.settings.blurPreviews = true;
    app.settings.postView = 'table';
    app.settings.theme = 'midnight';
    run();
    expect(box.dataset).toMatchObject({
      theme: 'midnight',
      look: 'standard',
      blur: 'on',
      dense: 'on',
    });
    app.settings.blurPreviews = false;
    app.settings.postView = 'list';
    app.settings.theme = 'light';
    run();
    expect(box.dataset).toMatchObject({ blur: 'off', dense: 'off' });
    await vi.waitFor(() => expect(askedFor('set_system_bars')).toHaveLength(2));
    expect(askedFor('set_system_bars')).toEqual([
      { dark: true, color: '#0c0e13' },
      { dark: false, color: '#0c0e13' },
    ]);
    box.remove();
  });
});

describe('layouts', () => {
  it('changes the window only between the small one and a full one', async () => {
    settings = { ...settings, ...PRESETS.simple };
    const { toggleSmall, usePreset, currentPreset, setLayout } = await start();
    await toggleSmall();
    expect(currentPreset()).toBe('standard');
    await usePreset('gallery');
    await toggleSmall();
    expect(currentPreset()).toBe('simple');
    await toggleSmall();
    expect(currentPreset()).toBe('gallery');
    await setLayout({ downloadList: true });
    expect(currentPreset()).toBeNull();
    expect(askedFor('fit_window')).toEqual([
      { small: false, animate: true },
      { small: true, animate: true },
      { small: false, animate: true },
    ]);
  });

  it('works without storage, and leaves the screen of Android alone', async () => {
    const broken = () => {
      throw new Error('blocked');
    };
    vi.stubGlobal('localStorage', { getItem: broken, setItem: broken });
    platform = 'android';
    settings = { ...settings, ...PRESETS.simple };
    const { toggleSmall, currentPreset } = await start({ take_opened_links: () => [] });
    await toggleSmall();
    expect(currentPreset()).toBe('standard');
    expect(askedFor('fit_window')).toEqual([]);
  });

  it('knows a phone, a narrow window and a tablet apart', async () => {
    settings = { ...settings, ...PRESETS.standard };
    const pc = await start();
    const state = (m: typeof pc) => [m.isPhone(), m.isCompact(), m.hasTitleBar()];
    expect(state(pc)).toEqual([false, false, true]);
    // Until Browse is there, going to its start does nothing.
    expect(pc.shell.browseHome()).toBeUndefined();
    pc.shell.narrow = true;
    expect(state(pc)).toEqual([false, true, true]);
    pc.shell.narrow = false;
    pc.app.settings.sideMenu = false;
    pc.shell.fullscreen = true;
    expect(state(pc)).toEqual([false, true, false]);
    platform = 'android';
    const phone = await start({ take_opened_links: () => [] });
    phone.app.settings.sideMenu = false;
    expect(state(phone)).toEqual([false, false, false]);
    phone.shell.narrow = true;
    expect(state(phone)).toEqual([true, false, false]);
    // Before the app has said where it runs, the web view tells.
    phone.app.info = null;
    expect(phone.hasTitleBar()).toBe(true);
    vi.stubGlobal('navigator', { userAgent: 'Mozilla/5.0 (Linux; Android 16)' });
    expect(phone.hasTitleBar()).toBe(false);
  });
});

describe('setup and permissions', () => {
  async function phone(more: Answers = {}, info: Record<string, unknown> = {}) {
    platform = 'android';
    const main = await start({
      take_opened_links: () => [],
      app_info: () => ({ platform, setupPending: false, ...info }),
      storage_access: () => false,
      link_access: () => false,
      ...more,
    });
    return {
      ...main,
      ...(await import('../../src/ui/state/setup.svelte')),
      ...(await import('../../src/ui/state/device.svelte')),
    };
  }

  it('starts a new computer with the language and the folder, once', async () => {
    await start({ app_info: () => ({ platform: 'windows', setupPending: true }) });
    const { finishSetup, needsSetup, setup, startSetup } =
      await import('../../src/ui/state/setup.svelte');
    expect(setup.ready).toBe(false);
    await startSetup();
    expect(setup.pages).toEqual(['language', 'folder']);
    expect(needsSetup()).toBe(true);
    answers.finish_setup = () => Promise.reject(new Error('disk'));
    await finishSetup();
    await finishSetup();
    expect(needsSetup()).toBe(false);
    expect(askedFor('finish_setup')).toHaveLength(1);
  });

  it('comes back on Android while files cannot be saved', async () => {
    const m = await phone({ request_storage_access: () => true });
    await m.startSetup();
    expect(m.setup.pages).toEqual(['permissions']);
    expect([m.device.storage, m.device.links, m.device.notifications]).toEqual([
      false,
      false,
      true,
    ]);
    expect(await m.allowStorage()).toBe(true);
    expect(await m.allowNotifications()).toBe(true);
    // Back from the system settings: asked again, and only then.
    answers.link_access = () => true;
    const see = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    const before = askedFor('link_access').length;
    document.dispatchEvent(new Event('visibilitychange'));
    expect(askedFor('link_access')).toHaveLength(before);
    see.mockReturnValue('visible');
    document.dispatchEvent(new Event('visibilitychange'));
    await vi.waitFor(() => expect(m.device.links).toBe(true));
    const fresh = await phone({}, { setupPending: true });
    await fresh.startSetup();
    expect(fresh.setup.pages).toEqual(['language', 'permissions']);
  });

  it('asks for nothing when Android cannot say, and does nothing on a computer', async () => {
    const no = () => Promise.reject(new Error('no'));
    const m = await phone({ storage_access: no, link_access: no });
    await m.startSetup();
    expect(m.setup.pages).toEqual([]);
    expect({ ...m.device }).toEqual({ storage: true, notifications: true, links: true });
    platform = 'windows';
    await start();
    const { refreshDevice } = await import('../../src/ui/state/device.svelte');
    asked.length = 0;
    await refreshDevice();
    expect(asked).toEqual([]);
  });

  it('opens the settings when Android no longer asks about notifications', async () => {
    Object.assign(window, { __TAURI_INTERNALS__: {} });
    let granted = async () => false;
    let answer = 'denied';
    let wait = 0;
    vi.doMock('@tauri-apps/plugin-notification', () => ({
      isPermissionGranted: () => granted(),
      requestPermission: async () => {
        await new Promise((r) => setTimeout(r, wait));
        return answer;
      },
    }));
    try {
      const m = await phone({ open_notification_settings: () => Promise.reject(new Error('x')) });
      await m.refreshDevice();
      expect(m.device.notifications).toBe(false);
      granted = () => Promise.reject(new Error('no'));
      await m.refreshDevice();
      expect(m.device.notifications).toBe(true);
      expect(await m.allowNotifications()).toBe(false);
      expect(askedFor('open_notification_settings')).toHaveLength(1);
      wait = 650; // the person read the question and said no
      expect(await m.allowNotifications()).toBe(false);
      expect(askedFor('open_notification_settings')).toHaveLength(1);
      wait = 0;
      answer = 'granted';
      expect(await m.allowNotifications()).toBe(true);
    } finally {
      Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
      vi.doUnmock('@tauri-apps/plugin-notification');
    }
  });
});

describe('small pieces', () => {
  it('leaves the bars alone on a computer, and copes with a page without #app', async () => {
    const { themeDocument, overallProgress } = await start();
    const { inEffect } = await import('./effect.svelte');
    inEffect(themeDocument);
    expect(document.documentElement.lang).toBe('en');
    expect(askedFor('set_system_bars')).toEqual([]);
    expect(overallProgress([])).toEqual({ active: 0, waiting: 0, ratio: 0, speed: 0 });
    // Jobs of an older version have no count of partly done files.
    const old = {
      status: 'running',
      speed: 1,
      stats: { total: 2, done: 1, failed: 0, skipped: 0 },
    };
    expect(overallProgress([old as never]).ratio).toBe(0.5);
  });

  it('goes to pages and back', async () => {
    vi.resetModules();
    history.replaceState(null, '', '#tools');
    const { browse, go, openLink, router } = await import('../../src/ui/state/router.svelte');
    expect(router.route).toBe('tools');
    go('settings', 'network');
    expect([location.hash, router.section]).toEqual(['#settings/network', 'network']);
    const length = history.length;
    go('settings', 'network');
    go('logs', '', true);
    expect(history.length).toBe(length);
    history.replaceState(null, '', '#settings/data');
    dispatchEvent(new PopStateEvent('popstate'));
    expect([router.route, router.section]).toEqual(['settings', 'data']);
    history.replaceState(null, '', '#nonsense');
    dispatchEvent(new PopStateEvent('popstate'));
    expect([router.route, router.section]).toEqual(['browse', '']);
    // Opened without a page in the address, the start is there already.
    history.replaceState(null, '', location.pathname);
    const start = history.length;
    go('browse');
    expect([location.hash, history.length]).toEqual(['', start]);
    openLink('https://pawchive.pw/x');
    expect({ ...browse }).toEqual({ input: 'https://pawchive.pw/x', nonce: 1 });
  });

  it('asks once at a time what to do without media servers', async () => {
    const { answerMediaDown, askMediaDown, mediaPrompt } =
      await import('../../src/ui/state/mediaPrompt.svelte');
    answerMediaDown('continue'); // nobody asked
    const first = askMediaDown('n1', 'pawchive');
    const second = askMediaDown('n2', 'kemono');
    expect(await first).toBe('cancel');
    expect({ ...mediaPrompt }).toEqual({ open: true, host: 'n2', site: 'kemono' });
    answerMediaDown('thumbnails');
    expect(await second).toBe('thumbnails');
    expect(mediaPrompt.open).toBe(false);
  });

  it('takes toasts away by itself, errors later', async () => {
    vi.useFakeTimers();
    const { dismissToast, toast, toasts } = await import('../../src/ui/state/toasts.svelte');
    toasts.splice(0);
    toast('a');
    toast('b', 'error');
    dismissToast(-1);
    vi.advanceTimersByTime(4000);
    expect(toasts.map((x) => x.message)).toEqual(['b']);
    vi.advanceTimersByTime(3000);
    expect(toasts).toHaveLength(0);
  });

  it('moves an element and brings it home', async () => {
    const { portal } = await import('../../src/ui/actions/portal');
    document.body.innerHTML = '<main><i></i><b></b></main><header></header>';
    const [main, bar, node] = ['main', 'header', 'i'].map((s) => document.querySelector(s)!);
    const action = portal(node as HTMLElement, bar as HTMLElement);
    expect(node!.parentElement).toBe(bar);
    action.update(null);
    expect(main!.firstElementChild).toBe(node);
    action.destroy();
    expect(main!.innerHTML).toBe('<b></b>');
  });

  it('springs past the end and settles', async () => {
    const { spring } = await import('../../src/ui/motion');
    expect(spring(0)).toBe(0);
    expect(Math.max(...[0.4, 0.5, 0.6, 0.7].map(spring))).toBeGreaterThan(1);
    expect(spring(1)).toBe(1);
  });

  it('shrinks labels together until they fit', async () => {
    const { fitText } = await import('../../src/ui/actions/fitText');
    const frames: Array<() => void> = [];
    vi.stubGlobal('requestAnimationFrame', (f: () => void) => frames.push(f));
    vi.stubGlobal('cancelAnimationFrame', () => undefined);
    const watching = { observe: vi.fn(), disconnect: vi.fn() };
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = watching.observe;
        disconnect = watching.disconnect;
      },
    );
    const bar = document.createElement('div');
    bar.innerHTML = '<span data-fit>One</span><span data-fit>Longer</span>';
    const labels = [...bar.querySelectorAll<HTMLElement>('[data-fit]')];
    let need = 70; // wide at full size, in a box of 60
    for (const l of labels) {
      Object.defineProperty(l, 'clientWidth', { value: 60 });
      l.getBoundingClientRect = () => ({ width: 60 }) as DOMRect;
    }
    let wide = 0.8; // the system's font, beside the app's own
    const size = () =>
      parseFloat(labels[0]!.style.fontSize || '1') * (bar.dataset.narrow === undefined ? 1 : wide);
    vi.spyOn(document, 'createRange').mockReturnValue({
      selectNodeContents: () => undefined,
      getBoundingClientRect: () => ({ width: need * size() }),
    } as never);
    const run = () => frames.splice(0).forEach((f) => f());
    const action = fitText(bar);
    run();
    expect(labels.map((l) => l.style.fontSize)).toEqual(['0.85em', '0.85em']);
    expect(bar.dataset.narrow).toBeUndefined();
    need = 90; // too small to read well: the narrow font first
    action.update();
    run();
    expect(labels.map((l) => l.style.fontSize)).toEqual(['0.8em', '0.8em']);
    expect(bar.dataset.narrow).toBe('');
    wide = 1.2; // of no help on this system
    action.update();
    run();
    expect(labels.map((l) => l.style.fontSize)).toEqual(['0.65em', '0.65em']);
    expect(bar.dataset.narrow).toBeUndefined();
    need = 50;
    action.update();
    run();
    expect(labels[0]!.style.fontSize).toBe('');
    need = 200; // hopeless
    action.update();
    run();
    expect(bar.dataset.narrow).toBe('');
    action.destroy();
    expect(watching.disconnect).toHaveBeenCalled();
    vi.stubGlobal('ResizeObserver', undefined);
    fitText(bar).destroy();
  });
});

describe('new versions, Macs and high contrast', () => {
  it('takes what the app found while it ran, and no failed look', async () => {
    const { app } = await start();
    heard.get('update')!({ latest: '9.0.0', available: true, error: null } as never);
    expect(app.update).toMatchObject({ latest: '9.0.0' });
    heard.get('update')!({ available: false, error: 'offline' } as never);
    expect(app.update).toMatchObject({ latest: '9.0.0' });
  });

  it('speaks of the menu bar and Cmd on a Mac, and of Ctrl elsewhere', async () => {
    const elsewhere = await start();
    expect(elsewhere.shortcut('B')).toBe('Ctrl+B');
    expect(elsewhere.t('settings.search')).toContain('Ctrl+F');
    platform = 'macos';
    const mac = await start();
    expect(mac.isMac()).toBe(true);
    expect(mac.shortcut('B')).toBe('⌘B');
    expect(mac.t('settings.search')).toContain('⌘F');
    expect(mac.t('settings.closeToTray')).toContain('menu bar');
    expect(mac.t('common.retry')).toBe(elsewhere.t('common.retry'));
    // German calls the key Strg.
    mac.app.locale = 'de';
    expect(mac.t('settings.search')).toContain('⌘F');
  });

  it('turns to black or white for high contrast, whatever look or theme', async () => {
    const { app, themeAttributes, activeLook } = await start();
    app.settings.highContrast = true;
    app.settings.look = 'sketchbook';
    expect(activeLook()).toBe('standard');
    app.settings.theme = 'ocean' as never;
    expect(themeAttributes()).toMatchObject({ theme: 'pitch', accent: '#ffd60a' });
    app.settings.theme = 'paper' as never;
    expect(themeAttributes()).toMatchObject({ theme: 'light', accent: '#0a2f8f' });
  });

  it('marks the page for high contrast', async () => {
    const { app, themeDocument } = await start();
    const { inEffect } = await import('./effect.svelte');
    app.settings.highContrast = true;
    inEffect(themeDocument);
    expect(document.documentElement.dataset.contrast).toBe('high');
    app.settings.highContrast = false;
    inEffect(themeDocument);
    expect(document.documentElement.dataset.contrast).toBe('normal');
  });
});

describe('the question before a very large download', () => {
  it('is described with every limit in every language', async () => {
    const { LARGE } = await import('../../src/ui/state/largeJob.svelte');
    const locales = import.meta.glob<{ default: Record<string, string> }>(
      '../../src/lib/i18n/locales/*.json',
      { eager: true },
    );
    const limits = [LARGE.files, LARGE.creators, LARGE.bytes / 1024 ** 3];
    expect(Object.keys(locales)).toHaveLength(15);
    for (const [file, { default: texts }] of Object.entries(locales)) {
      for (const limit of limits) {
        const alone = new RegExp(`(?<![0-9])${limit}(?![0-9])`);
        expect(texts['settings.confirmLargeHint'], file).toMatch(alone);
      }
      // The look for a newer version also comes while the app runs.
      expect(texts['settings.checkUpdatesHint'], file).toContain('12');
    }
  });

  it('is asked from any one large number on, and not when switched off', async () => {
    const { app } = await start();
    const { confirmLarge, answerLarge, isLarge, largeJob, LARGE } =
      await import('../../src/ui/state/largeJob.svelte');
    for (const [name, limit] of Object.entries(LARGE)) {
      expect(isLarge({ [name]: limit - 1 }), name).toBe(false);
      expect(isLarge({ [name]: limit }), name).toBe(true);
    }
    expect(isLarge({ posts: undefined })).toBe(false);
    await expect(confirmLarge({ files: 3 })).resolves.toBe(true);
    expect(largeJob.size).toBeNull();

    const first = confirmLarge({ files: 900 });
    // Another one takes its place: the first is not started behind the back.
    const second = confirmLarge({ posts: 900 });
    await expect(first).resolves.toBe(false);
    expect(largeJob.size).toEqual({ posts: 900 });
    answerLarge(true);
    await expect(second).resolves.toBe(true);
    expect(largeJob.size).toBeNull();
    answerLarge(false);

    app.settings.confirmLargeJobs = false;
    await expect(confirmLarge({ files: 900 })).resolves.toBe(true);
  });
});

describe('restoring a backup', () => {
  const inside = { watch: 1, favorites: 2, history: 3, files: 4, found: 0, posts: 0 };
  const picks = (path: string | null) =>
    Object.assign(window, { __demo: path === null ? {} : { pick: path } });
  const open = async (more: Answers = {}) => {
    await start({ peek_backup: () => inside, import_backup: () => inside, ...more });
    const state = await import('../../src/ui/state/restore.svelte');
    const { toasts } = await import('../../src/ui/state/toasts.svelte');
    return { ...state, said: () => toasts.map((t) => t.message) };
  };
  afterEach(() => void Reflect.deleteProperty(window, '__demo'));

  it('shows what is in the file and waits for a yes', async () => {
    const { askRestore, confirmRestore, restore } = await open();
    picks(null);
    await askRestore();
    expect(askedFor('peek_backup')).toEqual([]);
    picks('C:/backup.json');
    await askRestore();
    expect(restore.asked).toEqual({ path: 'C:/backup.json', inside });
    expect(askedFor('import_backup')).toEqual([]);
    await confirmRestore();
    expect(restore.asked).toBeNull();
    expect(askedFor('import_backup')).toEqual([{ path: 'C:/backup.json' }]);
    expect(restore.report).toEqual(inside);
    expect(restore.busy).toBe(false);
  });

  it('says why a file cannot be restored', async () => {
    for (const [why, words] of [
      ['not-a-backup', 'not a Pawchive Downloader backup'],
      ['too-large', 'too big to restore'],
      ['the disk is full', 'disk is full'],
    ] as const) {
      const { askRestore, restore, said } = await open({
        peek_backup: () => Promise.reject(why),
      });
      picks('C:/backup.json');
      await askRestore();
      expect(restore.asked).toBeNull();
      expect(said().join(), why).toContain(words);
    }
  });

  it('names the folder the backup brought on the first start', async () => {
    const moved = await open({
      import_backup: () => {
        settings = { ...settings, downloadDir: 'D:\\Pawchive' };
        return inside;
      },
    });
    picks('C:/backup.json');
    await moved.restoreFresh();
    expect(moved.said().join()).toContain('Downloads now go to D:\\Pawchive, as in the backup.');
  });

  it('takes a backup at once where there is nothing to replace', async () => {
    const fresh = await open({ import_backup: () => ({ ...inside, files: 0 }) });
    picks(null);
    await expect(fresh.restoreFresh()).resolves.toBe(false);
    picks('C:/backup.json');
    await expect(fresh.restoreFresh()).resolves.toBe(true);
    // No downloaded files to tell of, and the folder is the one shown.
    expect(fresh.restore.report).toBeNull();
    expect(fresh.said().join()).not.toContain('Downloads now go to');
    const failing = await open({ import_backup: () => Promise.reject('not-a-backup') });
    await expect(failing.restoreFresh()).resolves.toBe(false);
  });
});
