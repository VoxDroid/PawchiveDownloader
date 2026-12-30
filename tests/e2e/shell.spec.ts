import { expect, test, type Page } from './test';
import { answer, calls, emit, menu } from './demo';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const OTHER = 'https://pawchive.pw/fanbox/user/90210';
const home = (page: Page) =>
  page.getByRole('heading', { name: /^(Drop a link on me|What would you like to download\?)$/ });
const aster = (page: Page) => page.getByRole('heading', { name: 'Aster Vale' });
const batch = (page: Page) => page.getByRole('dialog').getByRole('textbox');
/** Makes a newer version known; the app looks for one 8 seconds after start. */
async function withUpdate(page: Page, address: string) {
  await answer(page, { check_updates: { patch: { latest: '9.0.0', available: true } } });
  await page.clock.install();
  await page.goto(address);
  await expect(page.locator('.layout')).toBeVisible();
  await page.clock.fastForward(9000);
}

test.describe('starting', () => {
  test('a failed start says why', async ({ page }) => {
    await answer(page, { app_info: { fail: 'permission denied' } });
    await page.goto('/');
    await expect(page.getByText('The folder does not take files.')).toBeVisible();
  });

  test('a link given to the app opens', async ({ page }) => {
    await answer(page, { app_info: { patch: { args: ['--x', CREATOR] } } });
    await page.goto('/');
    await expect(aster(page)).toBeVisible();
  });

  test('several links given to the app go to the batch', async ({ page }) => {
    await answer(page, { app_info: { patch: { args: [CREATOR, OTHER] } } });
    await page.goto('/');
    await expect(batch(page)).toHaveValue(`${CREATOR}\n${OTHER}`);
  });

  test('a crash and a damaged library are told, and shown on request', async ({ page }) => {
    await answer(page, {
      app_info: { patch: { lastCrash: 'C:\\crash.txt', damagedLibrary: 'C:\\library.db.damaged' } },
      ack_crash: { fail: 'busy' },
    });
    await page.goto('/');
    await page.getByRole('button', { name: 'Show report' }).click();
    await page.getByRole('button', { name: 'Show in folder' }).first().click();
    await expect
      .poll(async () => (await calls(page, 'reveal_path')).map((a) => a.path))
      .toEqual(['C:\\crash.txt', 'C:\\library.db.damaged']);
  });

  test('Android offers no way to a damaged library, which nothing can show', async ({ page }) => {
    await answer(page, {
      app_info: { patch: { damagedLibrary: '/data/library.db.damaged' } },
      storage_access: { value: true },
      link_access: { value: true },
    });
    await page.goto('/?platform=android');
    const told = page.locator('.toast', { hasText: 'library' });
    await expect(told).toBeVisible();
    await expect(told.getByRole('button', { name: 'Show in folder' })).toHaveCount(0);
  });
});

test.describe('links from outside', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/?layout=standard');
    await expect(home(page)).toBeVisible();
  });

  test('links opened with the app', async ({ page }) => {
    await emit(page, 'open-links', `${CREATOR} ${OTHER}`);
    await expect(batch(page)).toHaveValue(`${CREATOR} ${OTHER}`);
    await page.keyboard.press('Escape');
    await emit(page, 'open-links', CREATOR);
    await expect(aster(page)).toBeVisible();
    // Android hands over nothing when what was shared has no link to open.
    await emit(page, 'open-links', '');
    await expect(page.getByText('That is not a link the app can open.')).toBeVisible();
    await expect(aster(page)).toBeVisible();
  });

  test('links copied elsewhere are offered', async ({ page }) => {
    await emit(page, 'clipboard-links', `${CREATOR}\n${OTHER}`);
    await page.locator('.toast button').first().click();
    await expect(batch(page)).toHaveValue(`${CREATOR}\n${OTHER}`);
    await page.keyboard.press('Escape');
    await emit(page, 'clipboard-links', CREATOR);
    await page.locator('.toast button').first().click();
    await expect(aster(page)).toBeVisible();
  });

  test('links and text files dropped on the window', async ({ page }) => {
    /** Drags over the window and drops: text, a file's content, or nothing. */
    const drop = (what: {
      text?: string;
      file?: string;
      type?: string;
      big?: boolean;
      nothing?: boolean;
    }) =>
      page.evaluate((w) => {
        const el = document.querySelector('.layout') as HTMLElement;
        const data = new DataTransfer();
        if (w.text !== undefined) data.setData('text/plain', w.text);
        if (w.file !== undefined) {
          const file = new File([w.file], 'links.txt', { type: w.type ?? 'text/plain' });
          if (w.big) Object.defineProperty(file, 'size', { value: 9e6 });
          data.items.add(file);
          if (w.big) Object.defineProperty(data, 'files', { value: [file] });
        }
        const init = { bubbles: true, cancelable: true, dataTransfer: w.nothing ? null : data };
        const taken = !el.dispatchEvent(new DragEvent('dragover', init));
        el.dispatchEvent(new DragEvent('drop', init));
        return taken;
      }, what);
    // (Taken either way: the web view would open what it is left with.)
    expect(await drop({ nothing: true })).toBe(true);
    expect(await drop({})).toBe(true);
    expect(await drop({ text: 'no links here' })).toBe(true);
    await expect(home(page)).toBeVisible();
    // Plain words are no link; an address of another site is said to be one.
    const unsupported = page.getByText('That is not a link the app can open.');
    await expect(unsupported).toHaveCount(0);
    await drop({ text: 'https://example.com/post/1' });
    await expect(unsupported).toBeVisible();
    await expect(home(page)).toBeVisible();
    // What has no links in it is a file to find the post of, and what a
    // picture says about itself is no link.
    const source = page.getByRole('region', { name: 'Where is this from?' });
    for (const file of [
      { file: 'nothing', type: 'application/zip' },
      { file: CREATOR, type: 'image/png' },
      { file: CREATOR, big: true },
      { file: 'x', type: 'image/png', text: 'https://example.com/cat.jpg' },
    ]) {
      expect(await drop(file)).toBe(true);
      await expect(source.getByText('In 2 posts on Pawchive')).toBeVisible();
      await page.goBack();
      await expect(home(page)).toBeVisible();
    }
    await drop({ file: `${CREATOR}\n${OTHER}` });
    await expect(batch(page)).toHaveValue(`${CREATOR}\n${OTHER}`);
    await page.keyboard.press('Escape');
    await drop({ text: CREATOR });
    await expect(aster(page)).toBeVisible();
    // A link straight to a file, on any server, opens as a shared link.
    await drop({ text: 'https://example.com/sets/pack.zip' });
    await expect(page.getByRole('heading', { name: 'Forest layers' })).toBeVisible();
  });

  test('the drop hint shows while something is over the window', async ({ page }) => {
    const drag = (type: string, related: boolean) =>
      page.evaluate(
        ([t, r]) => {
          const data = new DataTransfer();
          data.setData('text/uri-list', 'https://pawchive.pw');
          document.querySelector('.layout')?.dispatchEvent(
            new DragEvent(t as string, {
              bubbles: true,
              dataTransfer: data,
              relatedTarget: r ? document.body : null,
            }),
          );
        },
        [type, related] as const,
      );
    await drag('dragover', false);
    await expect(page.locator('.drop')).toBeVisible();
    await drag('dragleave', true);
    await expect(page.locator('.drop')).toBeVisible();
    await drag('dragleave', false);
    await expect(page.locator('.drop')).toHaveCount(0);
  });
});

test('the keys open pages, the link field, the batch and the menu', async ({ page }) => {
  await page.goto('/?layout=standard');
  await expect(home(page)).toBeVisible();
  const title = (name: string) => expect(page).toHaveTitle(new RegExp(`^${name} `));
  await page.keyboard.press('Control+2');
  await title('Downloads');
  await page.keyboard.press('Control+Alt+3');
  await page.keyboard.press('Control+0');
  await page.keyboard.press('3');
  await title('Downloads');
  await page.keyboard.press('Control+,');
  await title('Settings');
  await page.keyboard.press('Control+l');
  await title('Browse');
  await expect(page.locator('.linkbar input')).toBeFocused();
  await page.keyboard.press('Control+Shift+b');
  await expect(batch(page)).toHaveValue('');
  // What is open over a page has the keys.
  await page.keyboard.press('Control+l');
  await expect(batch(page)).toBeFocused();
  await page.keyboard.press('Control+2');
  await title('Browse');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+b');
  await expect(page.locator('.layout.collapsed')).toBeVisible();
  // Every page has a key or none, and says so when only its icon shows.
  await expect(page.locator('nav a[href="#settings"]')).toHaveAttribute('data-tip', /Ctrl\+,/);
  await page.locator('nav button.more').click();
  await expect(page.locator('nav a[href="#about"]')).toHaveAttribute('data-tip', 'About');
});

test('the menu keeps working where nothing can be remembered', async ({ page }) => {
  await page.addInitScript(() => {
    for (const name of ['getItem', 'setItem'] as const)
      Storage.prototype[name] = () => {
        throw new Error('no storage');
      };
  });
  await withUpdate(page, '/?layout=standard');
  const more = page.getByRole('button', { name: /^More/ });
  await expect(more).toHaveAttribute('aria-expanded', 'false');
  await expect(more.locator('.badge')).toBeVisible();
  await more.click();
  await expect(more).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('nav a[href="#about"] .badge')).toBeVisible();
  await page.getByRole('button', { name: 'Collapse sidebar' }).click();
  await page.getByRole('button', { name: 'Expand sidebar' }).click();
  await expect(page.locator('.layout.collapsed')).toHaveCount(0);
});

test('the menu of the small window closes in every way', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 720 });
  await page.goto('/?layout=simple');
  const menu = page.getByRole('navigation', { name: 'Pages' });
  const open = page.getByRole('button', { name: 'All pages' });
  await open.click();
  await expect(menu).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await open.click();
  await page.locator('.scrim').click({ position: { x: 200, y: 640 } });
  await expect(menu).toHaveCount(0);
  await page.locator('.foot .going').click();
  await expect(page).toHaveTitle(/^Downloads/);
  await page
    .locator('.foot')
    .getByRole('button', { name: /^Watchlist/ })
    .click();
  await expect(page).toHaveTitle(/^Watchlist/);
});

test.describe('on a phone', () => {
  test.use({ viewport: { width: 412, height: 892 } });
  const sheet = (page: Page) => page.getByRole('dialog', { name: 'More' });
  const more = (page: Page) => page.locator('nav.tabs button');
  const tab = (page: Page, id: string) => page.locator(`nav.tabs a[href="#${id}"]`);

  test.beforeEach(async ({ page }) => {
    await answer(page, { storage_access: { value: true } });
    await withUpdate(page, '/?platform=android');
    await expect(home(page)).toBeVisible();
  });

  test('the tabs and the More sheet reach every page', async ({ page }) => {
    await expect(more(page).locator('.dot')).toBeVisible();
    await tab(page, 'downloads').click();
    await expect(page).toHaveTitle(/^Downloads/);
    await more(page).click();
    await expect(sheet(page).locator('a[href="#about"] .badge')).toBeVisible();
    await sheet(page).getByRole('link', { name: 'About' }).click();
    await expect(page).toHaveTitle(/^About/);
    await expect(sheet(page)).toHaveCount(0);
    // The page that is open already: the sheet just closes.
    await more(page).click();
    await sheet(page).getByRole('link', { name: 'About' }).click();
    await expect(sheet(page)).toHaveCount(0);
    // A tab while the sheet is open.
    await more(page).click();
    await tab(page, 'library').click();
    await expect(page).toHaveTitle(/^Library/);
    // Back leaves the page, not a sheet that is closed.
    await page.goBack();
    await expect(page).toHaveTitle(/^About/);
  });

  test('the sheet closes with back, Escape, its button and beside it', async ({ page }) => {
    const ways = [
      () => page.goBack(),
      () => page.keyboard.press('Escape'),
      () => more(page).click(),
      () => page.locator('.scrim').click({ position: { x: 200, y: 60 } }),
    ];
    for (const close of ways) {
      await more(page).click();
      await expect(sheet(page)).toBeVisible();
      await close();
      await expect(sheet(page)).toHaveCount(0);
      await expect(page).toHaveTitle(/^Browse/);
    }
    // Its place in the history is gone already: it still closes.
    await more(page).click();
    await page.evaluate(() => history.replaceState(null, '', location.hash));
    await page.keyboard.press('Escape');
    await expect(sheet(page)).toHaveCount(0);
  });

  test('the tabs step aside for the keyboard', async ({ page }) => {
    await page.getByRole('textbox', { name: /Paste a Pawchive/ }).click();
    await page.setViewportSize({ width: 412, height: 500 });
    await expect(page.locator('nav.tabs.away')).toHaveCount(1);
    await page.setViewportSize({ width: 412, height: 892 });
    await expect(page.locator('nav.tabs.away')).toHaveCount(0);
    await page.setViewportSize({ width: 360, height: 700 });
    await expect(page.locator('.layout.tight')).toHaveCount(1);
  });

  test('a tablet has the side menu, and turning it to a phone brings the tabs', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1000, height: 700 });
    await expect(page.locator('nav.tabs')).toHaveCount(0);
    await expect(page.locator('nav a[href="#settings"]')).toBeVisible();
    await page.setViewportSize({ width: 412, height: 892 });
    await expect(page.locator('nav.tabs')).toBeVisible();
  });
});

test('the end of the menu shows the download that runs, or just the cat', async ({ page }) => {
  await page.goto('/?layout=standard');
  await expect(home(page)).toBeVisible();
  const now = page.locator('nav .now');
  await expect(now).toHaveAccessibleName(/%$/);
  const jobs = await page.evaluate(
    () => (window as unknown as { __demo: { calls: [string, unknown][] } }).__demo.calls.length,
  );
  expect(jobs).toBeGreaterThan(0);
  await now.click();
  await expect(page).toHaveTitle(/^Downloads/);
  // The cat comes along to pages that have none.
  await expect(now.locator('.cat')).toBeVisible();
  await answer(page, { list_jobs: { value: [] } });
  await page.reload();
  await expect(now).toHaveAccessibleName('Downloads');
});

test('without animations nothing moves', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/?layout=power');
  await expect(home(page)).toBeVisible();
  for (const id of ['history', 'favorites', 'stats', 'tools', 'logs', 'help', 'browse']) {
    await menu(page, id);
    await expect(page.locator(`nav a[href="#${id}"]`)).toHaveAttribute('aria-current', 'page');
  }
});

test('Browse is where it was after a look at another page', async ({ page }) => {
  await page.goto('/?layout=standard');
  await page.locator('.linkbar input').fill(CREATOR);
  await page.locator('.linkbar input').press('Enter');
  await expect(aster(page)).toBeVisible();
  await page.setViewportSize({ width: 1000, height: 420 });
  const main = page.locator('main');
  await main.evaluate((el) => el.scrollTo(0, 60));
  const at = await main.evaluate((el) => el.scrollTop);
  await menu(page, 'help');
  await expect.poll(() => main.evaluate((el) => el.scrollTop)).toBe(0);
  await page.locator('nav a[href="#browse"]').click();
  await expect.poll(() => main.evaluate((el) => el.scrollTop)).toBe(at);
});

test.describe('an app that cannot start', () => {
  const failed = (page: Page) => page.getByRole('heading', { name: 'The app could not start' });
  test.beforeEach(async ({ page }) => {
    await answer(page, { app_info: { fail: 'the settings could not be read' } });
    await page.goto('/');
    await expect(failed(page)).toBeVisible();
  });

  test('asks the page to load again', async ({ page }) => {
    // Held back: once a page loads again, the browser may forget what ran on
    // the one before, and the coverage with it.
    await page.evaluate(() => {
      const w = window as unknown as { asked?: string; navigation: EventTarget };
      w.navigation.addEventListener('navigate', (e) => {
        e.preventDefault();
        w.asked = (e as Event & { navigationType: string }).navigationType;
      });
    });
    await page.getByRole('button', { name: 'Try again' }).click();
    await expect
      .poll(() => page.evaluate(() => (window as { asked?: string }).asked))
      .toBe('reload');
  });

  test('says so again when it still cannot', async ({ page }) => {
    const again = page.waitForEvent('load');
    await page.getByRole('button', { name: 'Try again' }).click();
    await again;
    await expect(failed(page)).toBeVisible();
  });
});

test('the menu of the small window works with the keys, and Browse leads home', async ({
  page,
}) => {
  await page.goto('/?layout=simple');
  const button = page.getByRole('button', { name: 'All pages' });
  const menu = page.locator('nav.menu');
  const link = (name: string) => menu.getByRole('link', { name });
  await button.focus();
  await page.keyboard.press('Enter');
  await expect(link('Browse')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(link('Downloads')).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Tab');
  await expect(link('Browse')).toBeFocused();
  await page.keyboard.press('x');
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await expect(button).toBeFocused();

  // The page that is open already: the menu closes all the same.
  await button.click();
  await link('Library').click();
  await expect(menu).toHaveCount(0);
  await button.click();
  await link('Library').click();
  await expect(menu).toHaveCount(0);

  // Browse as it was left, and once more its start.
  await button.click();
  await link('Browse').click();
  await page.getByRole('button', { name: /^Find creators/ }).click();
  // The name is typed right there.
  const name = page.getByRole('textbox', { name: 'Creator name' });
  await name.fill('aster');
  await name.press('Enter');
  await expect(page.getByRole('heading', { name: 'Creators matching "aster"' })).toBeVisible();
  await button.click();
  await link('Library').click();
  await button.click();
  await link('Browse').click();
  await expect(name).toHaveValue('aster');
  await button.click();
  await link('Browse').click();
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
});

test('a newer version found while running is marked, also for screen readers', async ({ page }) => {
  await page.goto('/?layout=standard');
  const nav = page.locator('nav').first();
  await expect(nav.locator('.badge.ok')).toHaveCount(0);
  await emit(page, 'update', { latest: '9.0.0', available: true, error: null });
  await nav.getByRole('button', { name: 'More' }).click();
  await expect(
    nav.getByRole('link', { name: /About.*Version 9\.0\.0 is available/ }),
  ).toBeVisible();
});

test('a Mac names Cmd in the tips of the menu', async ({ page }) => {
  await page.goto('/?platform=macos&layout=standard');
  await expect(page.getByRole('button', { name: 'Collapse sidebar' })).toHaveAttribute(
    'data-tip',
    /⌘B/,
  );
});

test('with letters twice the size no word of the side menu is cut', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 700 });
  await answer(page, { storage_access: { value: true }, link_access: { value: true } });
  await page.goto('/?platform=android&lang=de');
  const nav = page.locator('.layout > nav');
  await expect(nav.locator('.label').first()).toBeVisible();
  const narrow = (await nav.boundingBox())!.width;
  // As Android's text size does it: every text grows, and nothing else.
  await page.evaluate(() => {
    for (const el of document.querySelectorAll<HTMLElement>(
      '.layout, .layout > nav :is(a, button)',
    ))
      el.style.setProperty('font-size', '30px', 'important');
  });
  await expect.poll(async () => (await nav.boundingBox())!.width).toBeGreaterThan(narrow);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const range = document.createRange();
        const menu = document.querySelector('.layout > nav')!.getBoundingClientRect();
        return [...document.querySelectorAll<HTMLElement>('.layout > nav .label')]
          .filter((label) => {
            range.selectNodeContents(label);
            const words = range.getBoundingClientRect();
            return words.width > 0 && words.right > menu.right + 0.5;
          })
          .map((label) => label.textContent);
      }),
    )
    .toEqual([]);
});
