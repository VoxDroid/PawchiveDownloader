// Takes the website's pictures of the app, in every language, from the live
// demo (site/dist/demo). Nothing real is on them: the demo has made-up
// creators and drawn thumbnails.
//
//   node site/build.mjs
//   node site/media-tools/shots.mjs [locales...]
//
// ONLY=looks, layouts or phones takes one kind. The extension's picture
// (extension.webp) comes from its own repository; see README.md. Four languages are
// done at a time; JOBS=2 is easier on a small computer.
import { createServer } from 'node:http';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '../..');
const DEMO = join(ROOT, 'site/dist/demo');
const OUT = join(ROOT, 'site/media/shots');
const ALL = ['en', 'ja', 'ko', 'zh_CN', 'es', 'pt_BR', 'ru', 'de', 'fr'];
const LOOKS = ['standard', 'ink', 'sketchbook', 'riso', 'blueprint', 'neon', 'sticker'];
const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const only = process.env.ONLY ?? '';
const wants = (kind) => !only || only.split(',').includes(kind);

const TYPES = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.woff2': 'font/woff2',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
};
const server = createServer((req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname));
  try {
    const file = join(DEMO, path.endsWith('\\') || path.endsWith('/') ? 'index.html' : path);
    const body = readFileSync(file);
    res.writeHead(200, { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
const BASE = `http://127.0.0.1:${server.address().port}/`;

const browser = await chromium.launch();
const press = await browser.newPage();

/** Saves a picture as WebP; the browser itself does the packing. */
async function save(page, loc, name) {
  await page.mouse.move(0, 0);
  await page.waitForTimeout(700);
  const png = (await page.screenshot()).toString('base64');
  const webp = await press.evaluate(async (data) => {
    const blob = await (await fetch(`data:image/png;base64,${data}`)).blob();
    const bitmap = await createImageBitmap(blob);
    const canvas = document.createElement('canvas');
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext('2d').drawImage(bitmap, 0, 0);
    return canvas.toDataURL('image/webp', 0.86).split(',')[1];
  }, png);
  mkdirSync(join(OUT, loc), { recursive: true });
  writeFileSync(join(OUT, loc, `${name}.webp`), Buffer.from(webp, 'base64'));
  console.log(loc, name);
}

/** Opens the demo's creator and picks three posts. */
async function creator(page, words) {
  const bar = page.getByRole('textbox', { name: words['browse.placeholder'] });
  await bar.fill(CREATOR);
  await bar.press('Enter');
  const rows = page.getByRole('option');
  await rows.nth(6).waitFor();
  for (const i of [1, 2, 4]) await rows.nth(i).click();
  await page.evaluate(() => {
    document.activeElement?.blur();
    for (const el of document.querySelectorAll('main, main *')) if (el.scrollTop) el.scrollTo(0, 0);
  });
}

async function take(loc) {
  const words = JSON.parse(readFileSync(join(ROOT, `src/lib/i18n/locales/${loc}.json`), 'utf8'));
  const open = async (query, viewport, more = {}) => {
    const page = await browser.newPage({ viewport, deviceScaleFactor: 2, ...more });
    await page.goto(`${BASE}?lang=${loc}&${query}`);
    return page;
  };
  const wide = { width: 1440, height: 900 };

  if (wants('looks')) {
    for (const look of LOOKS) {
      const page = await open(`look=${look}`, wide);
      await creator(page, words);
      await save(page, loc, look === 'standard' ? 'hero' : `hero-${look}`);
      await page.close();
    }
  }

  if (wants('layouts')) {
    for (const [layout, size] of [
      ['simple', { width: 420, height: 720 }],
      ['power', wide],
      ['gallery', wide],
    ]) {
      const page = await open(`layout=${layout}`, size);
      await creator(page, words);
      await save(page, loc, `layout-${layout}`);
      await page.close();
    }
    const page = await open('look=standard#downloads', wide);
    await page.getByRole('article').first().waitFor();
    await save(page, loc, 'demo');
    await page.close();
  }

  if (wants('phones')) {
    const page = await open(
      'platform=android',
      { width: 390, height: 844 },
      { isMobile: true, hasTouch: true },
    );
    const tab = (id) => page.locator(`nav.tabs a[href="#${id}"]`).click();
    // The demo starts as a fresh install on a phone; past it is the start page.
    await page.getByRole('button', { name: words['setup.later'] }).click();
    await page.locator('.setup').waitFor({ state: 'detached' });
    await save(page, loc, 'phone-start');
    await creator(page, words);
    await save(page, loc, 'phone-creator');
    await tab('downloads');
    await page.getByRole('article').first().waitFor();
    await save(page, loc, 'phone-downloads');
    await tab('library');
    await page.locator('article.post .grid button').first().waitFor();
    await save(page, loc, 'phone-library');
    await page.close();
  }
}

const queue = process.argv.slice(2).length ? process.argv.slice(2) : [...ALL];
const failed = [];
await Promise.all(
  Array.from({ length: Number(process.env.JOBS ?? 4) }, async () => {
    for (let loc = queue.shift(); loc; loc = queue.shift()) {
      await take(loc).catch((e) => {
        failed.push(loc);
        console.error(loc, e.message);
      });
    }
  }),
);
await browser.close();
server.close();
if (failed.length) process.exitCode = 1;
