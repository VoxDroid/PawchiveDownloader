import { readFileSync } from 'node:fs';
import { expect, test, type Page } from './test';
import { LOCALES } from '../../src/lib/types';
import { answer, emit } from './demo';

const PAGES = [
  'browse',
  'downloads',
  'library',
  'watchlist',
  'history',
  'favorites',
  'stats',
  'tools',
  'tools/pdf',
  'logs',
  'help',
  'about',
  'settings',
];
/** The smallest window, the small one, and two sizes of the full one. */
const WINDOWS = [
  { layout: 'simple', width: 380, height: 560 },
  { layout: 'simple', width: 420, height: 720 },
  { layout: 'standard', width: 900, height: 640 },
  { layout: 'standard', width: 1240, height: 800 },
  { layout: 'power', width: 1240, height: 800 },
];
/** Phones, and how much larger their system makes every text. */
const PHONES = [
  { width: 360, height: 780, larger: 1 },
  { width: 320, height: 640, larger: 1 },
  { width: 360, height: 780, larger: 1.3 },
  { width: 360, height: 780, larger: 2 },
];

/** Words that end outside what shows them, without dots to tell so. */
const cut = (page: Page, part = '#app') =>
  page.evaluate((part) => {
    const found: string[] = [];
    const root = document.querySelector<HTMLElement>(part)!;
    // What can be pressed is in the window as a whole.
    for (const el of root.querySelectorAll('button, a, input, textarea, [role="switch"]')) {
      const box = el.getBoundingClientRect();
      const by = Math.max(box.right - innerWidth, -box.left);
      const main = document.querySelector('main');
      let up = el.parentElement;
      while (up && (up === main || !/auto|scroll/.test(getComputedStyle(up).overflowX)))
        up = up.parentElement;
      const seen = el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
      if (by > 1 && box.width > 2 && seen && !up && !el.closest('.sr-only'))
        found.push(`outside: ${el.textContent!.trim().slice(0, 40) || el.ariaLabel} (${by | 0}px)`);
    }
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const words = node.textContent!.trim();
      const el = node.parentElement!;
      if (!words || el.closest('.sr-only, option, [aria-hidden="true"], .tooltip')) continue;
      range.selectNodeContents(node);
      const box = range.getBoundingClientRect();
      if (!box.width || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true }))
        continue;
      for (let up: HTMLElement | null = el; up; up = up.parentElement) {
        const style = getComputedStyle(up);
        // What scrolls sideways, or tells with dots that there is more.
        if (
          /auto|scroll/.test(style.overflowX) &&
          up.scrollWidth > up.clientWidth + 1 &&
          up !== document.querySelector('main')
        )
          break;
        if (style.textOverflow === 'ellipsis' && style.overflowX !== 'visible') break;
        if (style.overflowX === 'visible' && up !== root) continue;
        const frame = up.getBoundingClientRect();
        // The app is as wide as its window, whatever a long word made of it.
        const right = Math.min(frame.right, innerWidth);
        const by = Math.max(box.right - right, Math.max(frame.left, 0) - box.left);
        if (by > 1) {
          found.push(`${words.slice(0, 40)} (${Math.round(by)}px, ${el.className || el.tagName})`);
          break;
        }
        // What is laid over the page, such as a dialog, is not cut by it.
        if (style.position === 'fixed') break;
      }
    }
    return [...new Set(found)];
  }, part);

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
/** What Browse opens: a creator, a post, the newest posts and a search. */
const OPENED = [CREATOR, `${CREATOR}/post/175580025`, 'https://pawchive.pw/posts', 'aster'];

async function openIn(page: Page, text: string) {
  await page.keyboard.press('Control+l');
  await page.locator('.linkbar input').fill(text);
  await page.locator('.linkbar input').press('Enter');
}

/** Words of titles and menus that go on in a second line. */
const broken = (page: Page) =>
  page.evaluate(() => {
    const found: string[] = [];
    const range = document.createRange();
    for (const el of document.querySelectorAll('h1 span, [data-fit], .tab-label')) {
      const node = el.firstChild;
      if (!(node instanceof Text) || !el.checkVisibility()) continue;
      for (const word of node.data.matchAll(/[\p{Script=Latin}\p{Script=Cyrillic}]+/gu)) {
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const lines = new Set([...range.getClientRects()].map((r) => Math.round(r.top)));
        if (lines.size > 1) found.push(`broken: ${word[0]}`);
      }
    }
    return found;
  });

/** Until the page has come in: on a busy computer that takes its time. */
const still = async (page: Page) => {
  await page.waitForTimeout(400);
  await page.waitForFunction(() =>
    document
      .getAnimations()
      .every((a) => a.playState !== 'running' || a.effect?.getTiming().iterations === Infinity),
  );
};

/** The demo's pictures, but as tall as the ones of the site can be. */
const tall = (page: Page) =>
  page.evaluate(() => {
    const style = document.createElement('style');
    style.textContent = '.thumb img { aspect-ratio: 1 / 4; }';
    document.head.append(style);
  });

for (const language of LOCALES) {
  test(`every word fits its window: ${language}`, async ({ page }) => {
    test.setTimeout(400_000);
    // Nothing running: then the foot of the small window has all its links.
    await answer(page, { list_jobs: { value: [] } });
    const wrong: string[] = [];
    for (const { layout, width, height } of WINDOWS) {
      const note = async (id: string) => {
        await still(page);
        for (const words of await cut(page)) wrong.push(`${layout} ${width} ${id}: ${words}`);
      };
      await page.setViewportSize({ width, height });
      await page.goto(`/?layout=${layout}&lang=${language}`);
      for (const id of PAGES) {
        await page.evaluate((hash) => (location.hash = hash), id);
        await note(id);
      }
      await tall(page);
      await page.evaluate(() => (location.hash = 'browse'));
      for (const link of OPENED) {
        await openIn(page, link);
        await note(link);
      }
    }
    expect(wrong).toEqual([]);
  });
}

/** As Android's text size does it: every text grows, and nothing else. */
async function enlarge(page: Page, by: number) {
  await page.evaluate((by) => {
    const all = [...document.querySelectorAll<HTMLElement>('#app, #app *')];
    // (What shrinks to its place follows the box it is in, and does so again.)
    const texts = all.filter((el) => el instanceof HTMLElement && !el.matches('[data-fit]'));
    for (const el of texts) {
      el.style.removeProperty('font-size');
      el.style.removeProperty('line-height');
    }
    const now = texts.map((el) => {
      const { fontSize, lineHeight } = getComputedStyle(el);
      return [parseFloat(fontSize), parseFloat(lineHeight)] as const;
    });
    texts.forEach((el, i) => {
      const [size, line] = now[i]!;
      el.style.setProperty('font-size', `${size * by}px`, 'important');
      if (line) el.style.setProperty('line-height', `${line * by}px`, 'important');
    });
  }, by);
  const { width, height } = page.viewportSize()!;
  await page.setViewportSize({ width: width - 2, height });
  await page.setViewportSize({ width, height });
  await page.waitForTimeout(100);
}

for (const language of LOCALES) {
  test(`every word fits a phone: ${language}`, async ({ page }) => {
    test.setTimeout(400_000);
    await answer(page, { storage_access: { value: true }, link_access: { value: true } });
    const wrong: string[] = [];
    for (const { width, height, larger } of PHONES) {
      const note = async (id: string) => {
        await still(page);
        if (larger > 1) await enlarge(page, larger);
        for (const words of [...(await cut(page)), ...(await broken(page))])
          wrong.push(`${width} x${larger} ${id}: ${words}`);
      };
      await page.setViewportSize({ width, height });
      await page.goto(`/?platform=android&lang=${language}`);
      for (const id of PAGES) {
        await page.evaluate((hash) => (location.hash = hash), id);
        await note(id);
      }
      await page.locator('nav.tabs button').last().click();
      await note('more');
      await page.keyboard.press('Escape');
      await page.evaluate(() => (location.hash = 'browse'));
      for (const link of OPENED) {
        await openIn(page, link);
        await note(link);
      }
    }
    expect(wrong).toEqual([]);
  });
}

/** The add-on in the states with the most words and buttons. */
const ADDON = (state: object, more: object = {}) => [
  {
    id: 'ai-tags',
    version: 1,
    download: 0,
    installed: 381_000_000,
    license: 'Apache-2.0',
    source: 'huggingface.co',
    on: true,
    kept: true,
    work: null,
    ...state,
    ...more,
  },
];
const WORKING = ADDON(
  { state: 'ready' },
  { work: { done: 12_000, total: 48_000, failed: 3, waiting: 'downloads' } },
);
const ADDON_STATES: Array<[string, ReturnType<typeof ADDON>]> = [
  [
    'absent',
    ADDON({ state: 'absent' }, { download: 378_536_000, installed: 0, kept: false, on: false }),
  ],
  ['gone', ADDON({ state: 'paused', done: 1, total: 2, why: 'gone' }, { download: 1 })],
  ['unwritable', ADDON({ state: 'paused', done: 1, total: 2, why: 'cannotWrite' })],
  [
    'offline',
    ADDON({ state: 'fetching', done: 1, total: 2, offline: true }, { download: 1, kept: false }),
  ],
  ['working', WORKING],
  [
    'trouble',
    ADDON({ state: 'ready' }, { work: { done: 1, total: 2, failed: 0, waiting: 'trouble' } }),
  ],
  ['damaged', ADDON({ state: 'damaged', why: 'missing' })],
  ['stuck', ADDON({ state: 'removing', stuck: true })],
];
/** The windows of the computer, and the narrowest with letters twice the size. */
const WITH_ADDON = [
  ...WINDOWS.map((w) => ({ ...w, larger: 1 })),
  { layout: 'simple', width: 360, height: 780, larger: 1 },
  { layout: 'simple', width: 360, height: 780, larger: 2 },
];

for (const language of LOCALES) {
  test(`the add-on and its tags fit: ${language}`, async ({ page }) => {
    test.setTimeout(400_000);
    await answer(page, { list_jobs: { value: [] }, addons_list: { value: WORKING } });
    const wrong: string[] = [];
    for (const { layout, width, height, larger } of WITH_ADDON) {
      const note = async (id: string, part: string) => {
        await still(page);
        if (larger > 1) await enlarge(page, larger);
        for (const words of await cut(page, part))
          wrong.push(`${layout} ${width} x${larger} ${id}: ${words}`);
      };
      await page.setViewportSize({ width, height });
      await page.goto(`/?layout=${layout}&lang=${language}#settings`);
      await expect(page.locator('#s-addons [role="group"]')).toBeVisible();
      for (const [name, list] of ADDON_STATES) {
        await emit(page, 'addons', list);
        await note(name, '#s-addons');
      }
      // The question before removing.
      await emit(page, 'addons', WORKING);
      await page.locator('#s-addons .buttons button').last().click();
      await note('remove', '[role="dialog"]');
      await page.keyboard.press('Escape');
      // A tag's own name, which the search knows in every language. (Loaded
      // anew: the row of section names may still be moving.)
      await page.goto(`/?layout=${layout}&lang=${language}&again#library`);
      const words = readFileSync(`src/lib/i18n/locales/${language}.json`, 'utf8');
      const tag = (JSON.parse(words) as Record<string, string>)['aiTag.blue_hair']!;
      await page.locator('.toolbar .search input').fill(tag);
      const post = page.locator('article.post').first();
      await expect(post).toContainText(tag);
      await note('library', '.posts');
      await post
        .locator('.tile')
        .first()
        .evaluate((el: HTMLElement) => el.click());
      await expect(page.locator('.viewer .found')).toBeVisible();
      await note('viewer', '.viewer .found');
      await page.keyboard.press('Escape');
    }
    expect(wrong).toEqual([]);
  });
}

/** Items of a download with everything an outside link can add to them. */
const LINKED = [
  { id: 'locked', status: 'failed', error: 'the link needs a password', link: 'https://mega.nz/' },
  {
    id: 'folder',
    status: 'failed',
    error: 'Google Drive did not show the folder: it is private or empty',
    files: { total: 500, done: 123, failed: 7 },
  },
  { id: 'browser', status: 'skipped', kind: 'browser', skipReason: 'browser' },
  { id: 'left', status: 'skipped', skipReason: 'left-out' },
  {
    id: 'packed',
    status: 'done',
    left: { path: 'Links/Mega/set.zip', why: 'wrongPassword' },
  },
  {
    id: 'parts',
    status: 'done',
    left: { path: 'Links/Mega/set.part1.rar', why: 'missing', part: 'set.part2.rar' },
  },
  { id: 'unpacking', status: 'done', unpacking: true, bytes: 40_000_000, totalBytes: 90_000_000 },
].map((more) => ({
  kind: 'link',
  label: `Mega: mega.nz/folder/${more.id}`,
  path: 'Links/Mega',
  target: null,
  bytes: 0,
  totalBytes: 0,
  attempts: 0,
  error: null,
  skipReason: null,
  fallback: false,
  building: false,
  service: 'link',
  creatorId: 'Mega',
  postId: '1',
  ...more,
}));

for (const language of LOCALES) {
  test(`shared links and their files fit: ${language}`, async ({ page }) => {
    test.setTimeout(400_000);
    const words = JSON.parse(
      readFileSync(`src/lib/i18n/locales/${language}.json`, 'utf8'),
    ) as Record<string, string>;
    const button = (key: string) => page.getByRole('button', { name: words[key]!, exact: true });
    const job = {
      id: 'links',
      title: 'Links',
      subtitle: '',
      creator: null,
      status: 'failed',
      mode: 'individual',
      createdAt: 0,
      startedAt: null,
      finishedAt: 0,
      postCount: 0,
      stats: {
        total: 4,
        done: 0,
        failed: 2,
        skipped: 2,
        browser: 1,
        packed: 2,
        cancelled: 0,
        active: 0,
        bytes: 0,
        totalBytes: 0,
        partial: 0,
      },
      scan: null,
      error: null,
      speed: 0,
      current: [],
      folder: 'Links',
    };
    await answer(page, { list_jobs: { value: [job] }, job_items: { value: LINKED } });
    const untried = { size: 1_048_576, state: 'not-tried', error: null, skipped: false };
    await answer(page, {
      item_files: { value: [{ id: 'n', name: 'set/forest-01.png', ...untried }] },
    });
    const wrong: string[] = [];
    await answer(page, { storage_access: { value: true }, link_access: { value: true } });
    const places = [
      ...WINDOWS.map((w) => ({ ...w, larger: 1, query: `layout=${w.layout}` })),
      ...PHONES.map((p) => ({ ...p, query: 'platform=android' })),
    ];
    for (const { query, width, height, larger } of places) {
      const note = async (id: string, part = 'main') => {
        await still(page);
        if (larger > 1) await enlarge(page, larger);
        for (const found of await cut(page, part))
          wrong.push(`${query} ${width} x${larger} ${id}: ${found}`);
      };
      await page.setViewportSize({ width, height });
      await page.goto(`/?${query}&lang=${language}`);
      await openIn(page, 'https://mega.nz/folder/demo#k');
      await expect(page.getByRole('checkbox').first()).toBeVisible();
      await note('share');
      await openIn(page, 'https://drive.google.com/drive/folders/1AbCdEfGhIjK');
      await expect(page.getByText(words['share.noSizes']!)).toBeVisible();
      await note('drive');
      await openIn(page, 'https://mega.nz/#P!demo');
      await expect(button('share.unlock')).toBeVisible();
      await note('locked');
      await openIn(page, `${CREATOR}/post/175580008`);
      await page.locator('.view:not([hidden]) .tabs [role="radio"]').nth(2).click();
      await note('links');
      await button('share.choose').first().click();
      await expect(page.getByRole('dialog').getByRole('checkbox').first()).toBeVisible();
      await note('choose', '[role="dialog"]');
      await page.keyboard.press('Escape');
      await page.evaluate(() => (location.hash = 'downloads'));
      await page.locator('.details-toggle button').last().click();
      await expect(page.locator('.details .item').first()).toBeVisible();
      await note('items');
      await button('downloads.files').click();
      await expect(page.getByRole('dialog').locator('.file').first()).toBeVisible();
      await note('files', '[role="dialog"]');
      await page.keyboard.press('Escape');
      // The first is the locked link's, the last the locked archive's.
      for (const which of ['first', 'last'] as const) {
        await button('downloads.enterPassword')[which]().click();
        await note(`password ${which}`, '[role="dialog"]');
        await page.keyboard.press('Escape');
      }
      // The archives found in the download folder.
      await page.evaluate(() => (location.hash = 'tools'));
      await button('unpack.downloads').click();
      await expect(page.getByRole('region', { name: words['unpack.title']! })).toContainText(
        'sketch-pack',
      );
      await button('unpack.selectAll').click();
      await note('unpack');
    }
    expect(wrong).toEqual([]);
  });
}

/** Two neighbors, and what of them lies over each other. */
const covered = (page: Page, one: string) =>
  page.evaluate((selector) => {
    const boxes = [...document.querySelectorAll(selector)]
      .filter((el) => el.checkVisibility())
      .map((el) => el.getBoundingClientRect());
    return boxes.some((a, i) =>
      boxes
        .slice(i + 1)
        .some(
          (b) =>
            Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 &&
            Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1,
        ),
    );
  }, one);

for (const { layout, width, height } of WINDOWS) {
  test(`a creator in the ${layout} layout at ${width}x${height}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.goto(`/?layout=${layout}`);
    await tall(page);
    await openIn(page, CREATOR);
    const first = page.getByRole('option').first();
    await expect(first).toBeVisible();
    await page.waitForTimeout(500);
    expect(await covered(page, '[role="option"]')).toBe(false);

    // The wheel over the posts reaches everything there is, to the last button.
    await first.hover();
    for (let i = 0; i < 25; i++) await page.mouse.wheel(0, 600);
    const more = page.getByRole('button', { name: /^Load (50 more|all)/ }).last();
    const all = page.getByText('All 9 posts loaded');
    await expect(more.or(all).first()).toBeInViewport({ ratio: 1 });
    // And the download button never leaves.
    await expect(page.getByRole('button', { name: /^Download all/ })).toBeInViewport({ ratio: 1 });
  });
}

test('the start has its button in sight, however low the window', async ({ page }) => {
  for (const [layout, width, height] of [
    ['simple', 420, 640],
    ['standard', 900, 700],
    ['standard', 900, 560],
    ['power', 1200, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(`/?layout=${layout}`);
    await expect(
      page.getByRole('button', { name: 'Paste the link I copied' }).last(),
    ).toBeInViewport({ ratio: 1 });
  }
});

test('any size on the way from the smallest window to a large one', async ({ page }) => {
  await page.goto('/?layout=standard');
  const wrong: string[] = [];
  for (let width = 380; width <= 1900; width += 40) {
    await page.setViewportSize({ width, height: 560 + ((width * 7) % 480) });
    await page.waitForTimeout(60);
    const wide = await page.evaluate(() => {
      const app = document.getElementById('app')!.getBoundingClientRect();
      const main = document.querySelector('main')!;
      return [
        // The app fills its window to the last pixel, and nothing is wider.
        app.width === innerWidth && app.height === innerHeight,
        document.documentElement.scrollWidth <= innerWidth,
        main.scrollWidth <= main.clientWidth,
      ];
    });
    if (wide.includes(false)) wrong.push(`${width}: ${wide}`);
  }
  expect(wrong).toEqual([]);
});
