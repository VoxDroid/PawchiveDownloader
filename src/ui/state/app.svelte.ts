import {
  BCP47,
  formatBytes as fmtBytes,
  formatDate as fmtDate,
  formatDuration as fmtDuration,
  formatNumber as fmtNumber,
  formatRelative as fmtRelative,
  hasMessage,
  translate,
  type MessageKey,
  type Params,
} from '../../lib/i18n';
import { api, on } from '../../lib/api';
import { jobRefresher } from '../../lib/jobs';
import {
  DEFAULT_SETTINGS,
  LIGHT_THEMES,
  resolveLocale,
  type AppInfo,
  type JobSummary,
  type Locale,
  type Look,
  type LogEntry,
  type QueueStatus,
  type Settings,
  type UpdateInfo,
} from '../../lib/types';
import { isHandLook, LOOK_INFO } from '../looks/looks';

/**
 * Shared reactive state: settings (owned by the Rust side), the active
 * locale, the live job list and a few counters pushed by the backend.
 */
export const app = $state({
  settings: { ...DEFAULT_SETTINGS } as Settings,
  locale: 'en' as Locale,
  ready: false,
  jobs: [] as JobSummary[],
  watchNew: 0,
  watchChecking: false,
  /** Counts the changes the browser extension made to the watchlist or favorites. */
  listsChanged: 0,
  systemDark: true,
  /** Windows high contrast (forced colors) is on: hand-drawn looks step aside. */
  forcedColors: false,
  info: null as AppInfo | null,
  update: null as UpdateInfo | null,
  queue: {
    hold: null,
    whenDone: 'nothing',
    actionAt: null,
    awake: false,
    downSites: [],
  } as QueueStatus,
});

const refreshed = jobRefresher();

const logListeners = new Set<(entry: LogEntry) => void>();
const linkListeners = new Set<(text: string) => void>();

function applySettings(settings: Settings): void {
  app.settings = settings;
  app.locale = resolveLocale(settings.language, navigator.language);
}

let started: Promise<void> | null = null;

export function startApp(): Promise<void> {
  started ??= (async () => {
    const [settings, info, jobs, watch, queue] = await Promise.all([
      api.getSettings(),
      api.appInfo(),
      api.listJobs(),
      api.listWatch(),
      api.queueStatus(),
    ]);
    app.queue = queue;
    applySettings(settings);
    app.info = info;
    app.jobs = jobs;
    app.watchNew = watch.reduce((sum, e) => sum + e.newPosts.length, 0);
    const media = matchMedia('(prefers-color-scheme: dark)');
    app.systemDark = media.matches;
    media.addEventListener('change', (e) => (app.systemDark = e.matches));
    const forced = matchMedia('(forced-colors: active)');
    app.forcedColors = forced.matches;
    forced.addEventListener('change', (e) => (app.forcedColors = e.matches));
    await Promise.all([
      on<JobSummary[]>('jobs', (jobs) => {
        app.jobs = refreshed(app.jobs, jobs);
      }),
      on<Settings>('settings', applySettings),
      on<QueueStatus>('queue', (q) => {
        app.queue = q;
      }),
      on<{ newCount: number; checking: boolean }>('watch', (w) => {
        app.watchNew = w.newCount;
        app.watchChecking = w.checking;
      }),
      on('lists', () => {
        app.listsChanged += 1;
      }),
      on<LogEntry>('log', (entry) => {
        for (const listener of logListeners) listener(entry);
      }),
      on<string>('open-links', (text) => {
        for (const listener of linkListeners) listener(text);
      }),
      // A look the app took by itself while it was running.
      on<UpdateInfo>('update', (u) => {
        if (!u.error) app.update = u;
      }),
    ]);
    app.ready = true;
    if (info.platform === 'android') {
      document.documentElement.classList.add('android');
      // Links shared to the app or opened with it before the page listened.
      void api
        .takeOpenedLinks()
        .then((links) => {
          if (!links.length) return;
          for (const listener of linkListeners) listener(links.join('\n'));
        })
        .catch(() => undefined);
    }
    if (settings.checkUpdates) {
      // Quietly, a little after start; failures only show on the About page.
      setTimeout(() => {
        void api
          .checkUpdates()
          .then((u) => {
            app.update = u;
          })
          .catch(() => undefined);
      }, 8000);
    }
  })();
  return started;
}

export async function updateSettings(patch: Partial<Settings>): Promise<void> {
  const before = app.settings;
  applySettings({ ...app.settings, ...patch });
  try {
    applySettings(await api.updateSettings(patch));
  } catch (error) {
    // Not saved: show what is in effect, not the change that failed. (Others
    // made meanwhile stay.)
    const old = Object.keys(patch).map((k) => [k, before[k as keyof Settings]]);
    applySettings({ ...app.settings, ...Object.fromEntries(old) });
    throw error;
  }
}

export function replaceSettings(settings: Settings): void {
  applySettings(settings);
}

/**
 * Translation bound to the current UI language; reactive in templates. On
 * Android a `<key>.android` message, where there is one, replaces text that
 * speaks of the tray, the window, the keyboard or the computer. On a Mac
 * `<key>.macos` speaks of the menu bar, and Cmd is named instead of Ctrl.
 */
export function t(key: MessageKey | (string & {}), params?: Params): string {
  if (isAndroid() && hasMessage(`${key}.android`)) {
    return translate(app.locale, `${key}.android`, params);
  }
  if (!isMac()) return translate(app.locale, key, params);
  const own = hasMessage(`${key}.macos`) ? `${key}.macos` : key;
  // (German calls the Ctrl key Strg.)
  return translate(app.locale, own, params).replace(/(Ctrl|Strg)\+/g, '⌘');
}

/** Running on a Mac. */
export function isMac(): boolean {
  return app.info?.platform === 'macos';
}

/** A shortcut with Ctrl, or Cmd on a Mac: `Ctrl+B`, `⌘B`. */
export function shortcut(key: string): string {
  return isMac() ? `⌘${key}` : `Ctrl+${key}`;
}

/** "5 minutes ago" goes on while it is looked at. */
let beat = $state(0);
setInterval(() => (beat += 1), 15_000);

export const fmt = {
  bytes: (n: number) => fmtBytes(n, app.locale),
  number: (n: number) => fmtNumber(n, app.locale),
  duration: (ms: number) => fmtDuration(ms, app.locale),
  relative: (at: number) => {
    void beat;
    return fmtRelative(at, app.locale);
  },
  /** The day of a time the site gave: the same one everywhere. */
  day: (at: number) => fmtDate(new Date(at).toISOString(), app.locale),
  date: (value: string | number | null, withTime = false) => fmtDate(value, app.locale, withTime),
};

// ------------------------------------------------------------------ theme

/**
 * The look in use: the chosen one, or Standard while high contrast is on (the
 * system's or the app's own), since a hand-drawn look paints its own colors
 * that high contrast can't replace.
 */
export function activeLook(): Look {
  return app.forcedColors || app.settings.highContrast ? 'standard' : app.settings.look;
}

/**
 * What a theme uses in place of the default purple, so that its menu and
 * title bar belong to it. A color picked by hand is used as it is.
 */
const THEME_ACCENT: Partial<Record<string, string>> = {
  paper: '#a8743a',
  mint: '#1f9a76',
  plum: '#b45cf0',
  forest: '#2fae78',
  ember: '#d9582c',
  ocean: '#2f8fe0',
  cherry: '#e0416e',
};

export function themeAccent(theme: string, accent: string): string {
  return (accent === DEFAULT_SETTINGS.accent && THEME_ACCENT[theme]) || accent;
}

export function themeAttributes(): {
  theme: string;
  look: string;
  accent: string;
  motion: string;
} {
  const s = app.settings;
  // A hand-drawn look brings its own colors over the dark or the light theme.
  const chosen = activeLook();
  const look = isHandLook(chosen) ? LOOK_INFO[chosen] : null;
  let theme: string = look
    ? look.dark
      ? 'midnight'
      : 'light'
    : s.theme === 'system'
      ? app.systemDark
        ? 'midnight'
        : 'light'
      : s.theme;
  // High contrast is black or white, whichever the chosen theme is nearer to.
  const light = LIGHT_THEMES.includes(theme);
  if (s.highContrast) theme = light ? 'light' : 'pitch';
  const reduce =
    s.reduceMotion === 'on' ||
    (s.reduceMotion === 'auto' && matchMedia('(prefers-reduced-motion: reduce)').matches);
  return {
    theme,
    look: look ? chosen : 'standard',
    accent: s.highContrast
      ? light
        ? '#0a2f8f'
        : '#ffd60a'
      : (look?.accent ?? themeAccent(theme, s.accent)),
    motion: reduce ? 'reduced' : 'full',
  };
}

/** Themes <html> and #app, and sets the page language. */
export function themeDocument(): void {
  $effect(() => {
    const attrs = themeAttributes();
    for (const el of [document.documentElement, document.getElementById('app')]) {
      if (!el) continue;
      el.dataset.theme = attrs.theme;
      el.dataset.look = attrs.look;
      el.dataset.motion = attrs.motion;
      // The table is for those who want much in view: everything closer.
      el.dataset.dense = app.settings.postView === 'table' ? 'on' : 'off';
      el.dataset.blur = app.settings.blurPreviews ? 'on' : 'off';
      el.dataset.contrast = app.settings.highContrast ? 'high' : 'normal';
      el.style.setProperty('--accent', attrs.accent);
    }
    document.documentElement.lang = BCP47[app.locale].split('-u-')[0]!;
    document.documentElement.classList.toggle('android', isAndroid());
    // Android draws the status and navigation bars over the page's color.
    if (isAndroid()) {
      const color = getComputedStyle(document.documentElement).getPropertyValue('--bg').trim();
      if (/^#[0-9a-f]{6}$/i.test(color)) {
        void api.setSystemBars(!LIGHT_THEMES.includes(attrs.theme), color).catch(() => undefined);
      }
    }
  });
}

/** Running on Android (a phone or a tablet). */
export function isAndroid(): boolean {
  return app.info?.platform === 'android';
}

export function onLog(listener: (entry: LogEntry) => void): () => void {
  logListeners.add(listener);
  return () => logListeners.delete(listener);
}

/** Links handed over by a second launch or the command line. */
export function onOpenLinks(listener: (text: string) => void): () => void {
  linkListeners.add(listener);
  return () => linkListeners.delete(listener);
}

// ------------------------------------------------------------------ jobs

export function isFinished(job: JobSummary): boolean {
  return job.status === 'done' || job.status === 'failed' || job.status === 'cancelled';
}

/** How much of a download is there: the files so far and parts of the running ones. */
export function filesDone({ stats: s }: JobSummary): number {
  return s.done + s.failed + s.skipped + (s.partial ?? 0);
}

export function overallProgress(jobs: readonly JobSummary[]): {
  active: number;
  /** Those that wait for their turn. */
  waiting: number;
  ratio: number;
  speed: number;
} {
  const running = jobs.filter(
    (j) => j.status === 'running' || j.status === 'queued' || j.status === 'resolving',
  );
  let done = 0;
  let total = 0;
  let speed = 0;
  for (const job of running) {
    done += filesDone(job);
    total += job.stats.total;
    speed += job.speed;
  }
  const waiting = running.filter((j) => j.status === 'queued').length;
  return { active: running.length, waiting, ratio: total ? done / total : 0, speed };
}
