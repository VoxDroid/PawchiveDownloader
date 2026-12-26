// Takes the README screenshots from the interface running on its demo
// backend (sample data and drawn thumbnails, no real site content).
//
// Usage: pnpm screenshots   (starts `pnpm dev` itself if it is not running)
// Set PW_CHANNEL=msedge to use an installed Edge, SHOTS=android for the
// phone screenshots only (the Android layout, from `?platform=android`) or
// SHOTS=layouts for the layouts only.
import { spawn } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { chromium } from '@playwright/test';

const BASE = 'http://localhost:1420';
const OUT = 'docs/screenshots';
mkdirSync(OUT, { recursive: true });

async function up() {
  try {
    return (await fetch(BASE)).ok;
  } catch {
    return false;
  }
}

let server = null;
if (!(await up())) {
  server = spawn('pnpm', ['dev'], { shell: true, stdio: 'ignore' });
  for (let i = 0; i < 60 && !(await up()); i++) await new Promise((r) => setTimeout(r, 500));
}

const browser = await chromium.launch(
  process.env.PW_CHANNEL ? { channel: process.env.PW_CHANNEL } : {},
);
/** The Android app's layout on a phone (412 x 892, as a Pixel 7). */
async function phoneShots() {
  const phone = await browser.newPage({
    viewport: { width: 412, height: 892 },
    deviceScaleFactor: 2.625,
    isMobile: true,
    hasTouch: true,
  });
  const snap = async (name) => {
    await phone.waitForTimeout(700);
    await phone.screenshot({ path: `${OUT}/${name}.png` });
    console.log(`${OUT}/${name}.png`);
  };
  // The bottom bar; a count badge comes before a tab's name.
  const tab = (id) => phone.locator(`nav.tabs a[href="#${id}"]`).click();

  // Android's web view leaves an empty date field blank (the app writes
  // its name over it); desktop Chromium would show mm/dd/yyyy there.
  await phone.addInitScript(() => {
    addEventListener('DOMContentLoaded', () => {
      const style = document.createElement('style');
      style.textContent = 'input[type="date"]::-webkit-datetime-edit{color:transparent}';
      document.head.append(style);
    });
  });

  // First start: the language, then what Android must allow.
  await phone.goto(`${BASE}/?platform=android&setup=1`);
  await phone.getByRole('heading', { name: 'Welcome to Pawchive Downloader' }).waitFor();
  await phone.getByRole('button', { name: 'Next' }).click();
  await phone.getByRole('heading', { name: 'Allow what the app needs' }).waitFor();
  await snap('android-setup');

  await phone.getByRole('button', { name: 'Not now' }).click();
  await phone.getByRole('heading', { name: 'What would you like to download?' }).waitFor();
  await snap('android-browse');

  const bar = phone.getByRole('textbox', { name: /Paste a Pawchive/ });
  await bar.fill('https://pawchive.pw/patreon/user/48151623');
  await bar.press('Enter');
  await phone.getByText('50 of 214 loaded').first().waitFor();
  const rows = phone.getByRole('option');
  await rows.nth(1).click();
  await rows.nth(2).click();
  await phone.evaluate(() => document.querySelector('main')?.scrollTo(0, 0));
  await snap('android-creator');

  await tab('downloads');
  // The Ko-fi card would fill the first screen; the downloads are the point.
  await phone
    .getByRole('button', { name: "Don't show this again" })
    .click()
    .catch(() => undefined);
  await snap('android-downloads');

  await phone.getByRole('button', { name: /^More/ }).click();
  await phone.getByRole('dialog', { name: 'More' }).waitFor();
  await snap('android-more');
  await phone.getByRole('dialog', { name: 'More' }).getByRole('link', { name: 'Settings' }).click();
  await phone.getByRole('dialog', { name: 'More' }).waitFor({ state: 'hidden' });
  await snap('android-settings');

  await tab('library');
  await phone.locator('article.post .grid button').first().waitFor();
  await snap('android-library');
  await phone.close();
}

if (process.env.SHOTS === 'android') {
  await phoneShots();
  await browser.close();
  server?.kill();
  process.exit(0);
}

/** The same creator in each layout; Standard is the `creator` picture. */
async function layoutShots() {
  const sizes = {
    simple: { width: 420, height: 720 },
    power: { width: 1280, height: 800 },
    gallery: { width: 1280, height: 800 },
  };
  for (const [name, viewport] of Object.entries(sizes)) {
    const view = await browser.newPage({ viewport, deviceScaleFactor: 1.5 });
    await view.goto(`${BASE}/?layout=${name}`);
    const bar = view.getByRole('textbox', { name: /Paste a Pawchive/ });
    await bar.fill('https://pawchive.pw/patreon/user/48151623');
    await bar.press('Enter');
    await view.getByText('50 of 214 loaded').first().waitFor();
    for (const i of [1, 2, 4]) await view.getByRole('option').nth(i).click();
    await view.evaluate(() => {
      for (const el of document.querySelectorAll('main, main *'))
        if (el.scrollTop) el.scrollTo(0, 0);
    });
    await view.mouse.move(0, 0);
    await view.waitForTimeout(900);
    await view.screenshot({ path: `${OUT}/layout-${name}.png` });
    console.log(`${OUT}/layout-${name}.png`);
    await view.close();
  }
}
if (process.env.SHOTS === 'layouts') {
  await layoutShots();
  await browser.close();
  server?.kill();
  process.exit(0);
}

// The welcome screen of a first start.
const welcome = await browser.newPage({
  viewport: { width: 1280, height: 800 },
  deviceScaleFactor: 1.5,
});
await welcome.goto(`${BASE}/?setup=1`);
await welcome.getByRole('heading', { name: 'Welcome to Pawchive Downloader' }).waitFor();
await welcome.waitForTimeout(700);
await welcome.screenshot({ path: `${OUT}/setup.png` });
console.log(`${OUT}/setup.png`);
await welcome.close();

const page = await browser.newPage({
  viewport: { width: 1280, height: 800 },
  deviceScaleFactor: 1.5,
});
await page.goto(`${BASE}/?layout=standard`);
await page.getByRole('heading', { name: 'Drop a link on me' }).waitFor();

async function shot(name) {
  // The menu as it comes, folded again.
  const more = page.locator('button.more[aria-expanded="true"]');
  if (await more.count()) await more.click();
  await page.mouse.move(0, 0);
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/${name}.png` });
  console.log(`${OUT}/${name}.png`);
}

async function open(url) {
  const bar = page.getByRole('textbox', { name: /Paste a Pawchive/ });
  await bar.fill(url);
  await bar.press('Enter');
}

async function nav(name) {
  const menu = page.getByRole('navigation').first();
  const link = menu.getByRole('link', { name: new RegExp(`^${name}(?![a-z])`) });
  // Most pages are folded away under More.
  if (!(await link.isVisible())) await menu.locator('button.more').click();
  await link.click();
}

await shot('browse');

await open('https://pawchive.pw/patreon/user/48151623');
await page.getByText('50 of 214 loaded').first().waitFor();
const rows = page.getByRole('option');
await rows.nth(1).click();
await rows.nth(2).click();
await rows.nth(4).click();
// The banner and the creator's name at the top, with the picked rows.
await page.evaluate(() => document.querySelector('main')?.scrollTo(0, 0));
await shot('creator');

await rows.first().dblclick();
await page.getByRole('listbox', { name: 'Files in this post' }).waitFor();
await shot('post');

await page.getByText(/^\d+ links$/).click();
await page.getByText('mega.nz').first().waitFor();
await shot('links');

await nav('Downloads');
await page
  .getByRole('article')
  .filter({ hasText: 'Spring Sketchbook' })
  .getByRole('button', { name: /Show \d+ items/ })
  .click();
await shot('downloads');

await page.keyboard.press('Control+b');
await page.waitForTimeout(400);
await shot('compact');
await page.keyboard.press('Control+b');
await page.waitForTimeout(300);

await nav('Watchlist');
await page
  .getByRole('button', { name: /Show new posts/ })
  .first()
  .click()
  .catch(() => undefined);
await shot('watchlist');

await nav('Favorites');
await shot('favorites');

await nav('History');
await shot('history');

await nav('Statistics');
await page.getByRole('button', { name: 'Check now' }).click();
await page.getByText(/files are missing/).waitFor();
await page.evaluate(() => document.querySelector('main')?.scrollTo(0, 0));
await shot('statistics');

// Organize downloaded files, with the plan shown before anything moves.
await nav('Tools');
await page.getByRole('button', { name: 'Find creators' }).click();
await page.getByRole('heading', { name: 'Creators in this folder' }).waitFor();
await page.getByRole('button', { name: 'Compare files' }).click();
await page.getByText('To move', { exact: true }).first().waitFor({ timeout: 30_000 });
await shot('tools');

// Make a PDF: one post open, a picture left out.
await nav('Library');
const spring = page.getByRole('article').filter({ hasText: 'Spring Sketchbook' });
await spring.getByRole('button', { name: 'Make a PDF' }).click();
await page.locator('.picture').nth(2).click();
await page.getByRole('switch', { name: 'Title pages' }).click();
await page.locator('.make').getByText('1 PDF file').waitFor();
await page.getByRole('heading', { level: 1, name: 'Make a PDF' }).scrollIntoViewIfNeeded();
await shot('pdf');

// Where is this from?: the posts a file was in.
await nav('Tools');
const source = page.getByRole('region', { name: 'Where is this from?' });
await source.locator('input[type=file]').setInputFiles({
  name: 'IMG_2041.png',
  mimeType: 'image/png',
  buffer: Buffer.alloc(3_460_000, 'png'),
});
await source.getByText('In 2 posts on Pawchive').waitFor();
await source.evaluate((el) => el.scrollIntoView({ block: 'start' }));
await shot('source');

await nav('Library');
await page.locator('article.post .grid button').first().waitFor();
await shot('library');

await page.locator('article.post .grid button').nth(1).click();
await page.getByRole('toolbar', { name: 'Zoom' }).waitFor();
await shot('library-viewer');
await page.keyboard.press('Escape');
await page.getByRole('dialog').waitFor({ state: 'hidden' });

await nav('Browse');
await open('aster');
await page.getByRole('heading', { name: /Creators matching/ }).waitFor();
await shot('search');

await nav('Settings');
await shot('settings');

// Pairing with the browser extension, with a connected browser.
const bridge = page.locator('#s-bridge');
const accept = bridge.getByRole('switch', { name: 'Accept downloads from the browser' });
if ((await accept.getAttribute('aria-checked')) !== 'true') await accept.click();
await bridge.locator('.browsers').waitFor();
await bridge.evaluate((el) => el.scrollIntoView({ block: 'center' }));
await shot('pairing');
await page.evaluate(() => document.querySelector('main')?.scrollTo(0, 0));

// The hand-drawn looks, each on a creator's page, and the picker itself.
const looks = {
  ink: 'Night ink',
  sketchbook: 'Sketchbook',
  riso: 'Riso print',
  blueprint: 'Blueprint',
  neon: 'Neon',
  sticker: 'Sticker pack',
};
// Waits for the "Saved" note of a changed setting to go away.
const noToast = () =>
  page
    .locator('.toast')
    .first()
    .waitFor({ state: 'detached', timeout: 8000 })
    .catch(() => undefined);
const pickLook = (name) =>
  page
    .locator('.looks button')
    .filter({ hasText: new RegExp(`^\\s*${name}\\s*$`) })
    .click();
for (const [id, name] of Object.entries(looks)) {
  await nav('Settings');
  await pickLook(name);
  if (id === 'sketchbook') {
    await noToast();
    await page.locator('.looks').evaluate((el) => el.scrollIntoView({ block: 'center' }));
    await shot('looks');
  }
  await nav('Browse');
  await open('https://pawchive.pw/patreon/user/48151623');
  await page.getByText('50 of 214 loaded').first().waitFor();
  // Browse keeps the picked rows, so pick only what is not picked yet.
  for (const i of [1, 2, 4]) {
    if ((await rows.nth(i).getAttribute('aria-selected')) !== 'true') await rows.nth(i).click();
  }
  await page.evaluate(() => document.querySelector('main')?.scrollTo(0, 0));
  await noToast();
  await shot(`look-${id}`);
}
await nav('Settings');
await pickLook('Standard');

await page.getByRole('button', { name: 'Light' }).click();
await nav('Browse');
await page.keyboard.press('Control+Shift+B');
await page
  .getByRole('dialog')
  .getByRole('textbox')
  .fill(
    'https://pawchive.pw/patreon/user/48151623\nhttps://pawchive.pw/fanbox/user/90210\nhttps://pawchive.pw/patreon/user/777001/post/175580042',
  );
await noToast();
await shot('batch-light');

await layoutShots();
await phoneShots();
await browser.close();
server?.kill();
process.exit(0);
