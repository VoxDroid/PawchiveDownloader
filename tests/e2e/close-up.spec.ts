/**
 * What a close look at every page and size found: words on light pictures or cut
 * without a way to read them, and numbers that say something else than they are.
 */
import { test, expect, type Page } from './test';
import { answer, emit } from './demo';
import { open, times } from './pages';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const POST = `${CREATOR}/post/175580208`;

async function openLink(page: Page, url: string) {
  await page.locator('.linkbar input').fill(url);
  await page.locator('.linkbar input').press('Enter');
}

/** The first page, before anything is opened. */
async function begin(page: Page, address = '/') {
  await page.goto(address);
  await expect(page.locator('html[data-ready="1"]')).toHaveCount(1);
}

const tip = (page: Page) => page.locator('.tooltip.visible');

test.describe('the head of a creator', () => {
  for (const width of [900, 1060, 1240, 1920])
    test(`its words keep off the picture at ${width}`, async ({ page }) => {
      await page.setViewportSize({ width, height: 800 });
      await answer(page, {
        get_creator: {
          patch: { name: 'Moss and Marrow Studio', bannerUrl: 'https://a.example/b.png' },
        },
      });
      await begin(page, '/?layout=standard');
      await openLink(page, POST);
      await page.locator('.part.creator button').click();
      await expect(page.locator('.hero .banner')).toHaveCount(1);
      const room = await page.locator('.hero').evaluate((hero) => {
        const words = (el: Element) => {
          const range = document.createRange();
          range.selectNodeContents(el);
          return range.getBoundingClientRect();
        };
        const picture = hero.querySelector('.banner')!.getBoundingClientRect();
        const trail = document.querySelector('.trail')!.getBoundingClientRect();
        const last = hero.querySelector('.hero-actions')!.getBoundingClientRect();
        return {
          beside: picture.left - words(hero.querySelector('.who h2')!).right,
          below: picture.top - trail.bottom,
          end: hero.getBoundingClientRect().right - last.right,
        };
      });
      expect(room.beside).toBeGreaterThanOrEqual(0);
      expect(room.below).toBeGreaterThanOrEqual(0);
      expect(room.end).toBeLessThan(80);
    });
});

test('words that are cut off say themselves in full', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 700 });
  const title = 'A very long title of a download that goes on and on, far past the end of its line';
  const entry = {
    id: 'a',
    title,
    subtitle: '',
    creator: null,
    mode: 'individual',
    status: 'done',
    createdAt: 1,
    startedAt: 1,
    finishedAt: 2,
    postCount: 1,
    files: { done: 1, failed: 0, skipped: 0 },
    bytes: 1,
    folder: null,
    firstFile: null,
    refs: [],
    errors: [],
  };
  await answer(page, { list_history: { value: [entry] } });
  await open(page, '/#history', 'History');
  await page.getByText(title).first().hover();
  await expect(tip(page)).toHaveText(title);
  // What is whole needs none.
  await page.getByRole('heading', { level: 1 }).hover();
  await expect(tip(page)).toHaveCount(0);
});

test('so do words that are cut off after two lines', async ({ page }) => {
  // (A narrow window gives the titles of posts two lines.)
  await page.setViewportSize({ width: 420, height: 700 });
  await begin(page, '/?layout=standard');
  await openLink(page, CREATOR);
  const title = page.locator('.viewport .title').first();
  await expect(title).toBeVisible();
  const long = 'A title of a post with more words than two lines have room for '.repeat(4).trim();
  await title.evaluate((el, words) => (el.textContent = words), long);
  await title.hover();
  await expect(tip(page)).toHaveText(long);
});

test('a search says what it is, also without a result', async ({ page }) => {
  await answer(page, { get_recent_posts: { value: { posts: [], downloaded: [], total: 0 } } });
  await begin(page);
  await openLink(page, CREATOR);
  await expect(page.locator('.hero')).toBeVisible();
  await openLink(page, 'https://pawchive.pw/posts?q=zz');
  await expect(page.locator('section.listing')).toBeVisible();
  await expect(page.locator('.trail')).toContainText('Posts matching "zz"');
  await expect(page.getByRole('button', { name: 'Select all' })).toHaveCount(0);
});

test('downloads that only wait are not called running', async ({ page }) => {
  await page.addInitScript(() => {
    // The demo moves its own jobs along every quarter second.
    const every = window.setInterval.bind(window);
    window.setInterval = ((run: () => void, ms?: number) =>
      ms === 250 ? 0 : every(run, ms)) as typeof window.setInterval;
  });
  await begin(page);
  const job = (id: string, status: string) => ({
    id,
    title: id,
    subtitle: '',
    creator: null,
    status,
    mode: 'individual',
    createdAt: 1,
    startedAt: null,
    finishedAt: null,
    postCount: 1,
    stats: {
      total: 4,
      done: 0,
      failed: 0,
      skipped: 0,
      cancelled: 0,
      active: 0,
      bytes: 0,
      totalBytes: 9,
      partial: 0,
    },
    scan: null,
    error: null,
    speed: 0,
    current: [],
    folder: null,
  });
  await emit(page, 'jobs', [job('a', 'queued'), job('b', 'queued')]);
  await expect(page.locator('.now')).toContainText('2 waiting');
  await emit(page, 'jobs', [job('a', 'running'), job('b', 'queued')]);
  await expect(page.locator('.now')).toContainText('1 running');
});

test('a log that cannot be read says so on the page, and is read again', async ({ page }) => {
  await answer(page, { get_logs: { fail: 'timed out' } });
  await open(page, '/#logs', 'Logs');
  await expect(page.getByRole('heading', { name: 'Could not load this page' })).toBeVisible();
  await answer(page, { get_logs: { value: [] } });
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(page.getByRole('heading', { name: 'No log lines' })).toBeVisible();
  expect(await times(page, 'get_logs')).toBeGreaterThan(1);
});

test('the bar about waiting downloads is as wide as the page', async ({ page }) => {
  await page.setViewportSize({ width: 1240, height: 800 });
  await open(page, '/#downloads', 'Downloads');
  await emit(page, 'queue', {
    whenDone: 'nothing',
    actionAt: null,
    awake: false,
    downSites: [],
    hold: { kind: 'disk', free: 5e8, need: 1e9, folder: 'C:/a' },
  });
  const [bar, main] = await Promise.all([
    page.locator('.banner').boundingBox(),
    page.locator('main').boundingBox(),
  ]);
  expect(bar!.width).toBeGreaterThan(main!.width - 24);
});

test('what gets the keyboard comes out from under the download bar', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 600 });
  await begin(page, '/?layout=standard');
  await openLink(page, CREATOR);
  const more = page.getByRole('button', { name: /^Load \d+ more/ });
  await expect(more).toHaveCount(1);
  await page.locator('main').evaluate((el) => el.scrollTo(0, 0));
  await more.focus();
  const covered = await more.evaluate((el) => {
    const { left, top, width, height } = el.getBoundingClientRect();
    return !el.contains(document.elementFromPoint(left + width / 2, top + height / 2));
  });
  expect(covered).toBe(false);
});

test.describe('on a phone', () => {
  const phone = async (page: Page, width: number, height: number, lang = 'en', hash = '') => {
    await page.setViewportSize({ width, height });
    await answer(page, { storage_access: { value: true } });
    await begin(page, `/?layout=standard&platform=android&lang=${lang}${hash}`);
  };

  test('a message with a button keeps the room for its words', async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 740 });
    await answer(page, {
      storage_access: { value: true },
      app_info: { patch: { damagedLibrary: 'library.db.damaged-1' } },
    });
    await begin(page, '/?platform=android&lang=de');
    const toast = page.locator('.toast').first();
    await expect(toast).toBeVisible();
    const box = await toast.boundingBox();
    expect(box!.height).toBeLessThan(300);
    const words = await toast.locator('.message').boundingBox();
    expect(words!.width).toBeGreaterThan(165);
  });

  test('queueing many links fits the narrowest screen', async ({ page }) => {
    await phone(page, 320, 640, 'ru');
    await page.locator('.tabs, nav').first().waitFor();
    await page.keyboard.press('Control+Shift+B');
    const body = page.getByRole('dialog').locator('.body');
    await expect(body).toBeVisible();
    expect(await body.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  });

  test('a page cannot be pushed aside on a tablet', async ({ page }) => {
    await phone(page, 800, 1280);
    await openLink(page, CREATOR);
    await expect(page.locator('.hero')).toBeVisible();
    expect(await page.locator('main').evaluate((el) => getComputedStyle(el).overflowX)).toBe(
      'hidden',
    );
  });

  test('rows grow with the words of the system', async ({ page }) => {
    await phone(page, 360, 780);
    await openLink(page, CREATOR);
    const row = page.locator('.viewport .row').first();
    await expect(row).toBeVisible();
    const before = (await row.boundingBox())!.height;
    // As Android does it: every text is that much larger.
    await page.addStyleTag({ content: '.viewport > .ruler { font-size: 150px !important }' });
    await expect.poll(async () => (await row.boundingBox())!.height).toBe(before * 1.5);
  });

  test('what has to be allowed first is not under the button below', async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 740 });
    await answer(page, {
      storage_access: { value: false },
      get_settings: { patch: { setupPending: true } },
    });
    await begin(page, '/?platform=android&setup=1');
    await page.getByRole('button', { name: /Next|Continue/ }).click();
    const allow = page.getByRole('button', { name: 'Allow' }).first();
    await expect(allow).toBeVisible();
    await page.waitForTimeout(600);
    const seen = await allow.evaluate((el) => {
      const { left, top, width, height } = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(left + width / 2, top + height / 2));
    });
    expect(seen).toBe(true);
  });

  test('with the keyboard up, what is typed stays in sight', async ({ page }) => {
    await phone(page, 640, 360);
    await openLink(page, CREATOR);
    const field = page.getByPlaceholder("Search this creator's posts");
    await expect(field).toBeVisible();
    await page.setViewportSize({ width: 640, height: 170 });
    await field.focus();
    await page.waitForTimeout(300);
    const seen = await field.evaluate((el) => {
      const { left, top, width, height } = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(left + width / 2, top + height / 2));
    });
    expect(seen).toBe(true);
  });
});

test('the pairing code is whole in the small window', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 640 });
  await answer(page, { get_settings: { patch: { bridgeEnabled: true } } });
  await begin(page, '/?layout=simple#settings/bridge');
  await page.getByRole('button', { name: /^Pair/ }).click();
  const digits = page.locator('.digit');
  await expect(digits).toHaveCount(6);
  const card = (await page.locator('.pairing').boundingBox())!;
  for (const part of [digits.last(), page.locator('.pairing button').last()]) {
    const box = (await part.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(card.x + card.width);
  }
  expect(card.x + card.width).toBeLessThanOrEqual(420);
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test('a tap on cut words says them in full, and one on a button only presses it', async ({
    page,
  }) => {
    await begin(page, '/#logs');
    const line = page.locator('.console .line').first();
    const words = (await line.locator('.msg').innerText()).trim();
    await line.locator('.msg').tap();
    await expect(tip(page)).toContainText(words);
    await page.getByRole('heading', { name: 'Logs' }).tap();
    await expect(tip(page)).toHaveCount(0);
    await page.locator('.toolbar button').first().tap();
    await page.waitForTimeout(600);
    await expect(tip(page)).toHaveCount(0);
  });

  test('the title of a running download has the whole width', async ({ page }) => {
    await begin(page, '/#downloads');
    const head = page.locator('.job:not(.finished) .head').first();
    // (All at once: the page may still be sliding in.)
    const [whole, title, buttons] = await head.evaluate((el) =>
      [el, el.querySelector('.titles')!, el.querySelector('.actions')!].map((e) => {
        const { width, top, right, bottom } = e.getBoundingClientRect();
        return { width, top, right, bottom };
      }),
    );
    expect(title!.width).toBeCloseTo(whole!.width, 0);
    expect(buttons!.top).toBeGreaterThanOrEqual(title!.bottom);
    expect(buttons!.right).toBeCloseTo(whole!.right, 0);
  });

  test('each step of the setup starts at its top', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 420 });
    await page.goto('/?platform=android&setup=1');
    const setup = page.locator('.setup');
    const next = page.getByRole('button', { name: 'Next', exact: true });
    await next.scrollIntoViewIfNeeded();
    await setup.evaluate((el) => (el.scrollTop = 300));
    await next.tap();
    await expect(page.getByRole('heading', { name: 'Allow what the app needs' })).toBeVisible();
    expect(await setup.evaluate((el) => el.scrollTop)).toBe(0);
  });
});

test.describe('while the app starts', () => {
  test.use({ viewport: { width: 412, height: 866 } });
  const PHONE = 'Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 Chrome/140 Mobile';

  for (const [where, bars] of [
    ['a phone', 0],
    ['a computer', 1],
  ] as const)
    test(`${where} has ${bars} title bars of a window`, async ({ page }) => {
      // The core takes its time to say what it runs on: the web view tells.
      await page.addInitScript(
        (agent) => {
          const w = window as unknown as { __demo: object };
          const wait = new Promise(() => undefined);
          w.__demo = { answers: { app_info: { patch: {}, wait } } };
          if (agent) Object.defineProperty(navigator, 'userAgent', { value: agent });
        },
        bars ? null : PHONE,
      );
      await page.goto('/');
      await expect(page.locator('#app[data-theme]')).toHaveCount(1);
      await page.waitForTimeout(300);
      await expect(page.getByRole('button', { name: 'Minimize' })).toHaveCount(bars);
    });
});
