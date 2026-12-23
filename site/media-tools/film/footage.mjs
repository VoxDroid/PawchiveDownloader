// Records the film, one picture per frame, from the demo in headless Chromium.
//
//   node site/build.mjs
//   node site/media-tools/film/footage.mjs [OUT_DIR] [--dry] [--only a,b] [--demo DIR]
//
// Time in the page is faked and moved on by exactly 1/30 s between pictures,
// so motion is even however slow the computer is, and every run records the
// same film. The steps are in tour.mjs; the intro, the outro, the pointer and
// the frame around the small window are in stage.html.
//
// Writes OUT_DIR/NN-part.mkv (2880x1620, 30 fps, one file per part of the
// tour) and OUT_DIR/beats.json (where each part starts, the clicks and the
// moments that get a sound). --dry records nothing and saves pictures to
// OUT_DIR/stills instead. --only records just the named parts again. The demo
// is read from DIR (site/dist/demo); nothing is asked of the network.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import tour from './tour.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '../../..');
const require = createRequire(path.join(ROOT, 'package.json'));
const { chromium } = require('@playwright/test');

const args = process.argv.slice(2);
const flag = (name) => {
  const i = args.indexOf(name);
  return i < 0 ? null : args.splice(i, 2)[1];
};
const DEMO = path.resolve(flag('--demo') ?? path.join(ROOT, 'site/dist/demo'));
const ONLY = flag('--only')?.split(',') ?? null;
const DRY = args.includes('--dry') && args.splice(args.indexOf('--dry'), 1).length > 0;
const OUT = path.resolve(args[0] ?? path.join(ROOT, 'site/.media-work/film/footage'));
mkdirSync(path.join(OUT, 'stills'), { recursive: true });

const FPS = 30;
const SIZE = { width: 1440, height: 810 };
/** A name of its own, answered from the folders below. */
const ORIGIN = 'http://demo.film';
const TYPES = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.json': 'application/json',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.webp': 'image/webp',
  '.woff2': 'font/woff2',
};

/** What the stage is made of; everything else comes from the demo. */
const FILES = {
  '/__film/stage.html': path.join(HERE, 'stage.html'),
  '/__film/paw.png': path.join(ROOT, 'assets/icon-1024.png'),
  '/__film/bold.woff2': path.join(ROOT, 'public/fonts/JetBrainsMonoNerdFont-Bold.woff2'),
  '/__film/medium.woff2': path.join(ROOT, 'public/fonts/JetBrainsMonoNerdFont-Medium.woff2'),
};

function answer(route) {
  const { pathname } = new URL(route.request().url());
  const file = FILES[pathname] ?? path.join(DEMO, pathname === '/' ? 'index.html' : pathname);
  if (!existsSync(file)) return route.fulfill({ status: 404 });
  return route.fulfill({
    body: readFileSync(file),
    contentType: TYPES[path.extname(file)] ?? 'application/octet-stream',
  });
}

/** Runs in the stage and in the app before their own scripts. */
function inPage() {
  // The real clock, kept from before it is faked.
  window.__raf = window.requestAnimationFrame.bind(window);
  window.__later = window.setTimeout.bind(window);

  // The same "random" numbers on every run.
  let seed = 20261223;
  Math.random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;

  // Scrolling is animated by the recorder; the browser's own would run in real time.
  for (const proto of [Element.prototype, window]) {
    for (const name of ['scroll', 'scrollTo', 'scrollBy', 'scrollIntoView']) {
      const own = proto[name];
      if (!own) continue;
      proto[name] = function (...a) {
        if (a[0] && typeof a[0] === 'object') a[0] = { ...a[0], behavior: 'instant' };
        return own.apply(this, a);
      };
    }
  }

  // CSS and Web Animations are held still and set to the film's time.
  const born = new WeakMap();
  const done = new WeakSet();
  window.__sync = (now, step) => {
    for (const a of document.getAnimations()) {
      if (done.has(a)) continue;
      let at = born.get(a);
      if (at === undefined) {
        born.set(a, (at = now - step));
        a.pause();
      }
      const end = a.effect?.getComputedTiming().endTime;
      if (Number.isFinite(end) && (window.__snap || now - at >= end)) {
        done.add(a);
        try {
          a.finish();
        } catch {
          a.cancel();
        }
      } else a.currentTime = now - at;
    }
  };
  /** Waits until the browser has drawn, with its pictures decoded. */
  window.__settle = async () => {
    const waiting = [...document.images].filter(
      (i) => !i.complete && i.getBoundingClientRect().top < innerHeight,
    );
    await Promise.race([
      Promise.all(waiting.map((i) => i.decode().catch(() => undefined))),
      new Promise((r) => window.__later(r, 250)),
    ]);
    await new Promise((r) => window.__raf(() => window.__raf(r)));
  };

  if (window !== window.top) {
    localStorage.setItem('pdl.supportDismissed', '1');
    // The app's full screen is its window filling the screen; here the window
    // is the picture already, and a real full screen would change its size.
    let whole = null;
    Object.defineProperty(document, 'fullscreenElement', { get: () => whole });
    Element.prototype.requestFullscreen = async () => {
      whole = document.documentElement;
    };
    document.exitFullscreen = async () => {
      whole = null;
    };
    addEventListener('DOMContentLoaded', () => {
      const style = document.createElement('style');
      // A blinking caret would flicker: it keeps its own time.
      style.textContent = '*{caret-color:transparent!important}';
      document.head.append(style);
    });
  }
}

const ease = (t) => (t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);

async function main() {
  if (!existsSync(path.join(DEMO, 'index.html')))
    throw new Error(`No demo in ${DEMO}: run node site/build.mjs, or name it with --demo.`);
  const browser = await chromium.launch({
    args: [
      '--force-color-profile=srgb',
      '--disable-lcd-antialiasing',
      '--font-render-hinting=none',
    ],
  });
  const context = await browser.newContext({ viewport: SIZE, deviceScaleFactor: 2 });
  // The last route given is tried first: the demo, and nothing else.
  await context.route('**/*', (route) => route.abort());
  await context.route(`${ORIGIN}/**`, answer);
  await context.addInitScript(inPage);
  const start = new Date('2026-12-20T10:00:00Z').getTime();
  await context.clock.install({ time: start });
  await context.clock.pauseAt(start + 1000);
  const page = await context.newPage();
  const problems = [];
  page.on('pageerror', (e) => problems.push(e.message));
  page.on('console', (m) => m.type() === 'error' && problems.push(m.text()));
  const cdp = await context.newCDPSession(page);
  const src = '/?lang=en&look=standard&layout=simple';
  await page.goto(`${ORIGIN}/__film/stage.html?app=${encodeURIComponent(src)}`);
  const app = page.frameLocator('#app');

  let clock = 0; // the page's time since the start, ms
  let ticks = 0; // pictures made, recorded or not
  let frames = 0; // pictures of the film
  const beats = { fps: FPS, segments: [], clicks: [], sounds: [] };
  let part = null;
  let encoder = null;
  let stills = 0;

  async function tick() {
    ticks += 1;
    const t = Math.round((ticks * 1000) / FPS);
    const step = t - clock;
    clock = t;
    await context.clock.runFor(step);
    const all = page.frames();
    await Promise.all(all.map((f) => f.evaluate(([n, s]) => window.__sync?.(n, s), [t, step])));
    await Promise.all(all.map((f) => f.evaluate(() => window.__settle?.())));
  }

  async function shot() {
    const { data } = await cdp.send('Page.captureScreenshot', {
      format: 'png',
      optimizeForSpeed: true,
    });
    return Buffer.from(data, 'base64');
  }

  async function closePart() {
    if (!part) return;
    part.frames = frames - part.start;
    if (encoder) {
      encoder.stdin.end();
      const [code] = await once(encoder, 'close');
      if (code) throw new Error(`ffmpeg stopped with ${code} on ${part.file}`);
      encoder = null;
    }
    part = null;
  }

  const f = {
    app,
    page,

    /** One picture of the film. */
    async frame() {
      await tick();
      frames += 1;
      if (!encoder) return;
      if (!encoder.stdin.write(await shot())) await once(encoder.stdin, 'drain');
    },

    async wait(seconds) {
      for (let i = Math.round(seconds * FPS); i > 0; i--) await f.frame();
    },

    /** Seconds of film so far. */
    now: () => frames / FPS,

    async beat(id) {
      await closePart();
      const n = String(beats.segments.length + 1).padStart(2, '0');
      part = { id, file: `${n}-${id}.mkv`, start: frames };
      beats.segments.push(part);
      console.log(`${(frames / FPS).toFixed(2).padStart(6)} ${id}`);
      if (DRY || (ONLY && !ONLY.includes(id))) return;
      encoder = spawn(
        'ffmpeg',
        [
          ...['-y', '-loglevel', 'error', '-f', 'image2pipe', '-framerate', `${FPS}`],
          ...['-c:v', 'png', '-i', '-'],
          ...['-vf', 'scale=out_color_matrix=bt709:out_range=tv,format=yuv444p'],
          ...['-c:v', 'libx264', '-preset', 'veryfast', '-crf', '9'],
          ...['-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709'],
          path.join(OUT, part.file),
        ],
        { stdio: ['pipe', 'inherit', 'inherit'] },
      );
    },

    /** A picture to look at, only with --dry. */
    async still(name) {
      if (!DRY) return;
      stills += 1;
      const file = `${String(stills).padStart(2, '0')}-${name}.png`;
      writeFileSync(path.join(OUT, 'stills', file), await shot());
    },

    sound(name) {
      beats.sounds.push({ name, at: frames });
    },

    /** While on, the app's own animations are over at once. */
    snap: (on) => app.locator(':root').evaluate((_, x) => (window.__snap = x), on),

    /** Runs a function of stage.html's `film`. */
    stage: (name, ...a) => page.evaluate(([n, x]) => window.film[n](...x), [name, a]),

    async until(locator, seconds = 8) {
      for (let i = 0; i < seconds * FPS; i++) {
        if (await locator.isVisible()) return locator;
        await f.frame();
      }
      throw new Error(`not shown: ${locator}`);
    },

    at: { x: 1000, y: 620 },

    async glide(to, seconds) {
      const from = { ...f.at };
      const dx = to.x - from.x;
      const dy = to.y - from.y;
      const far = Math.hypot(dx, dy);
      const n = Math.round((seconds ?? Math.min(0.85, 0.33 + far / 1700)) * FPS);
      // A slight arc, as a hand moves.
      const bend = Math.min(40, far * 0.09) * (dx > 0 ? -1 : 1);
      for (let i = 1; i <= n; i++) {
        const k = ease(i / n);
        const arc = Math.sin(Math.PI * k) * bend;
        f.at = {
          x: from.x + dx * k + (far ? (-dy / far) * arc : 0),
          y: from.y + dy * k + (far ? (dx / far) * arc : 0),
        };
        await page.mouse.move(f.at.x, f.at.y);
        await f.stage('pointer', f.at.x, f.at.y);
        await f.frame();
      }
    },

    /** Where to point on an element: `x` and `y` are parts of its size. */
    async spot(locator, { x = 0.5, y = 0.5 } = {}) {
      await f.until(locator);
      const box = await locator.boundingBox();
      return { x: box.x + box.width * x, y: box.y + box.height * y };
    },

    async move(locator, how = {}) {
      await f.glide(await f.spot(locator, how), how.seconds);
    },

    async click(locator, how = {}) {
      await f.move(locator, how);
      await f.wait(how.before ?? 0.1);
      await f.press();
      await f.wait(how.after ?? 0.5);
    },

    /** Presses the button where the pointer is. */
    async press() {
      await page.mouse.down();
      await f.stage('mark', f.at.x, f.at.y);
      beats.clicks.push(frames);
      await f.wait(0.1);
      await page.mouse.up();
    },

    async type(text) {
      for (const [i, c] of [...text].entries()) {
        await page.keyboard.type(c);
        // Two letters a picture and one, by turns.
        if (i % 3 !== 0) await f.frame();
      }
    },

    async key(name) {
      await page.keyboard.press(name);
      await f.frame();
    },

    /** Scrolls the nearest scrolling box of an element by `by` pixels. */
    async scroll(locator, by, seconds = 1) {
      const box = await locator.evaluateHandle((el) => {
        while (
          el.parentElement &&
          !(
            el.scrollHeight > el.clientHeight + 4 &&
            /auto|scroll/.test(getComputedStyle(el).overflowY)
          )
        )
          el = el.parentElement;
        return el;
      });
      const from = await box.evaluate((el) => el.scrollTop);
      const n = Math.round(seconds * FPS);
      for (let i = 1; i <= n; i++) {
        await box.evaluate((el, top) => (el.scrollTop = top), from + by * ease(i / n));
        await f.frame();
      }
    },

    /** Scrolls until an element is `top` pixels below the top of the page. */
    async bring(locator, top, seconds = 1) {
      const by = await locator.evaluate((el, t) => el.getBoundingClientRect().top - t, top);
      await f.scroll(locator, by, seconds);
    },
  };

  // The app comes up before the film starts.
  const home = app.getByRole('heading', { name: 'Drop a link on me' });
  for (let i = 0; i < 300 && !(await home.isVisible()); i++) await tick();
  for (let i = 0; i < 45; i++) await tick();
  await page.evaluate(() => document.fonts.ready);
  await f.app.locator('body').evaluate(() => document.fonts.ready);

  await tour(f);
  await closePart();
  await browser.close();

  beats.frames = frames;
  if (ONLY) {
    const old = path.join(OUT, 'beats.json');
    if (existsSync(old) && JSON.parse(readFileSync(old)).frames !== frames)
      console.warn('The tour changed length: record every part again, not --only.');
  }
  writeFileSync(path.join(OUT, 'beats.json'), JSON.stringify(beats, null, 1) + '\n');
  console.log(`${(frames / FPS).toFixed(2)} s, ${frames} frames`);
  if (problems.length) console.log('page errors:\n' + [...new Set(problems)].join('\n'));
}

await main();
