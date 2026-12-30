import { expect, test, type Page } from './test';
import { answer, calls, pick } from './demo';
import { contrast } from './pages';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const OTHER = 'https://pawchive.pw/fanbox/user/90210';
const POST = 'https://pawchive.pw/patreon/user/48151623/post/175580201';
const home = (page: Page) => page.getByRole('heading', { name: 'Drop a link on me' });
const field = (page: Page) => page.locator('.linkbar input');
/** The heading of what is open. */
const now = (page: Page) => page.locator('.view:not([hidden])').getByRole('heading').first();
const views = (page: Page) => page.locator('.view');
const dialog = (page: Page) => page.getByRole('dialog', { name: 'Queue many links' });

async function open(page: Page, text: string) {
  await field(page).fill(text);
  await field(page).press('Enter');
}

/**
 * Opens these one after the other. Only the newest link counts, so each waits
 * until the one before is open.
 */
async function openAll(page: Page, ...texts: string[]) {
  const before = await views(page).count();
  for (const [i, text] of texts.entries()) {
    await open(page, text);
    await expect(views(page)).toHaveCount(before + i + 1);
  }
}

/** Pastes on an element, as the system's paste would. */
const pasteOn = (page: Page, selector: string, text: string | null) =>
  page.evaluate(
    ([s, value]) => {
      const data = new DataTransfer();
      if (value !== null) data.setData('text', value as string);
      const event = new ClipboardEvent('paste', {
        bubbles: true,
        cancelable: true,
        clipboardData: value === null ? null : data,
      });
      return !document.querySelector(s as string)!.dispatchEvent(event);
    },
    [selector, text] as const,
  );

test.describe('the start of Browse', () => {
  test('it leads to every way of finding things', async ({ page }) => {
    await page.goto('/?layout=standard');
    const way = (name: string) => page.locator('.ways button').filter({ hasText: name });
    await way('Find creators').click();
    await expect(now(page)).toHaveText('Creators on all sites');
    await page.keyboard.press('Alt+ArrowLeft');
    await way('Recent posts').click();
    await expect(now(page)).toHaveText('Recent posts');
    await page.keyboard.press('Alt+ArrowLeft');
    await way('Many links at once').click();
    await expect(dialog(page)).toBeVisible();
  });

  test('fast mode is a click away', async ({ page }) => {
    await page.goto('/?layout=standard');
    const fast = page.locator('.fast').getByRole('switch', { name: 'Fast mode' });
    await expect(fast).not.toBeChecked();
    await page.locator('.fast label, .fast button').first().click();
    await expect(fast).toBeChecked();
    expect(await calls(page, 'update_settings')).toEqual([{ patch: { fastMode: true } }]);
  });

  test('what was opened lately is listed, opens again and can be cleared', async ({ page }) => {
    await page.goto('/?layout=standard');
    await open(page, CREATOR);
    await expect(now(page)).toHaveText('Aster Vale');
    await page.keyboard.press('Alt+ArrowLeft');
    await page
      .locator('.recent')
      .getByRole('button', { name: /Aster Vale/ })
      .click();
    await expect(now(page)).toHaveText('Aster Vale');
    await page.keyboard.press('Alt+ArrowLeft');
    await page.locator('.recent .clear').click();
    await expect(page.locator('.recent')).toHaveCount(0);
  });

  test('works without storage, and past broken notes', async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('pdl.recent', '{"not":"a list"}'));
    await page.goto('/?layout=standard');
    await expect(home(page)).toBeVisible();
    await expect(page.locator('.recent')).toHaveCount(0);
    await page.evaluate(() => localStorage.setItem('pdl.recent', '[broken'));
    await open(page, CREATOR);
    await expect(now(page)).toHaveText('Aster Vale');
    await page.keyboard.press('Alt+ArrowLeft');
    // The disk is full: the list stays as it is, nothing breaks.
    await page.evaluate(() => {
      for (const name of ['setItem', 'removeItem'] as const)
        Storage.prototype[name] = () => {
          throw new Error('full');
        };
    });
    await page.locator('.recent .clear').click();
    await expect(page.locator('.recent')).toHaveCount(0);
    await open(page, OTHER);
    await expect(now(page)).toHaveText('Moss and Marrow');
  });

  test('the small window has the same ways in', async ({ page }) => {
    await page.setViewportSize({ width: 420, height: 720 });
    await page.goto('/?layout=simple');
    const ways = page.locator('.ways button');
    await ways.filter({ hasText: 'Find creators' }).click();
    await expect(page.getByText('Creators on all sites')).toBeVisible();
    // The link field is at the start only, so its keys go there.
    await page.keyboard.press('Control+l');
    await expect(field(page)).toBeFocused();
    await ways.filter({ hasText: 'Recent posts' }).click();
    await expect(page.getByRole('option').first()).toBeVisible();
    await page.keyboard.press('Alt+ArrowLeft');
    await ways.filter({ hasText: 'Many links at once' }).click();
    await expect(dialog(page)).toBeVisible();
    await page.keyboard.press('Escape');
    await open(page, CREATOR);
    await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
    await page.keyboard.press('Control+l');
    await expect(page.locator('.recent')).toContainText('Aster Vale');
  });
});

test.describe('the link field', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/?layout=standard');
    await expect(home(page)).toBeVisible();
  });

  test('says when an address is not one of the sites', async ({ page }) => {
    for (const wrong of ['https://example.com/a', 'www.example.com', 'x'.repeat(121)]) {
      await open(page, wrong);
      await expect(page.locator('.linkbar.invalid')).toBeVisible();
      await field(page).fill('');
      await expect(page.locator('.linkbar.invalid')).toHaveCount(0);
    }
    await expect(page.getByText('That is not a link the app can open.').first()).toBeVisible();
    await expect(home(page)).toBeVisible();
  });

  test('several links go to the batch, nothing opens nothing', async ({ page }) => {
    await open(page, `${CREATOR} ${OTHER}`);
    await expect(dialog(page).getByRole('textbox')).toHaveValue(`${CREATOR} ${OTHER}`);
    await page.keyboard.press('Escape');
    await open(page, CREATOR);
    await expect(now(page)).toHaveText('Aster Vale');
    await open(page, '  ');
    await expect(now(page)).toHaveText('Aster Vale');
  });

  test('takes words as a search even when the links cannot be read', async ({ page }) => {
    await answer(page, { parse_links: { fail: 'busy' } });
    await open(page, 'aster');
    await expect(now(page)).toContainText('"aster"');
  });

  test('only the last thing typed opens', async ({ page }) => {
    await field(page).fill(CREATOR);
    await page.evaluate((other) => {
      const form = document.querySelector<HTMLFormElement>('.linkbar')!;
      form.requestSubmit();
      const input = form.querySelector('input')!;
      input.value = other;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      form.requestSubmit();
    }, OTHER);
    await expect(now(page)).toHaveText('Moss and Marrow');
    await expect(views(page)).toHaveCount(1);
  });

  test('a pasted link opens at once, other text is just text', async ({ page }) => {
    expect(await pasteOn(page, '.linkbar input', 'some words')).toBe(false);
    expect(await pasteOn(page, '.linkbar input', null)).toBe(false);
    expect(await pasteOn(page, '.linkbar input', ` ${CREATOR} `)).toBe(true);
    await expect(now(page)).toHaveText('Aster Vale');
    // Anywhere on the page too, but not on another one.
    expect(await pasteOn(page, 'main', 'some words')).toBe(false);
    expect(await pasteOn(page, 'main', null)).toBe(false);
    expect(await pasteOn(page, 'main', OTHER)).toBe(true);
    await expect(now(page)).toHaveText('Moss and Marrow');
    await page.keyboard.press('Control+2');
    expect(await pasteOn(page, 'main', CREATOR)).toBe(false);
  });

  test('its Paste button reads the clipboard, or hands over to the keys', async ({
    page,
    context,
  }) => {
    const paste = page.getByRole('button', { name: 'Paste the link I copied', exact: true }).last();
    const clipboard = (text: string | null) =>
      page.evaluate((value) => {
        Object.defineProperty(navigator, 'clipboard', {
          configurable: true,
          value: {
            readText: () =>
              value === null ? Promise.reject(new Error('no')) : Promise.resolve(value),
          },
        });
      }, text);
    await context.clearPermissions();
    await clipboard(null);
    await paste.click();
    await expect(field(page)).toBeFocused();
    await clipboard('');
    await paste.click();
    await expect(home(page)).toBeVisible();
    // With a link in the field the large button opens it.
    await field(page).fill(POST);
    await page.locator('.hello').getByRole('button', { name: 'Open', exact: true }).click();
    await expect(home(page)).toHaveCount(0);
    await page.keyboard.press('Alt+ArrowLeft');
    await field(page).fill('');
    await clipboard(` ${CREATOR}\n`);
    await paste.click();
    await expect(now(page)).toHaveText('Aster Vale');
  });

  test("on Android the app reads the clipboard: a web view's pages may not", async ({ page }) => {
    await answer(page, {
      storage_access: { value: true },
      link_access: { value: true },
      copied_text: { value: ` ${CREATOR}\n` },
    });
    await page.goto('/?platform=android');
    await page.getByRole('button', { name: 'Paste the link I copied', exact: true }).last().click();
    await expect(now(page)).toHaveText('Aster Vale');
  });

  test('works from other pages', async ({ page }) => {
    await page.keyboard.press('Control+2');
    await open(page, CREATOR);
    await expect(page).toHaveTitle(/^Browse/);
    await expect(now(page)).toHaveText('Aster Vale');
    // The arrow at its start goes back.
    await page.locator('.linkbar').getByRole('button', { name: /^Back/ }).click();
    await expect(home(page)).toBeVisible();
  });
});

test('the trail and the mouse go back and forth through what was opened', async ({ page }) => {
  await page.goto('/?layout=standard');
  await expect(home(page)).toBeVisible();
  const mouse = (button: number) =>
    page.evaluate((b) => {
      for (const type of ['mousedown', 'mouseup'])
        window.dispatchEvent(new MouseEvent(type, { button: b, cancelable: true }));
    }, button);
  // Nothing to go back or forward to yet.
  await mouse(3);
  await mouse(4);
  await page.keyboard.press('Alt+ArrowLeft');
  await page.keyboard.press('Alt+ArrowRight');
  await open(page, CREATOR);
  await expect(now(page)).toHaveText('Aster Vale');
  await open(page, OTHER);
  await expect(now(page)).toHaveText('Moss and Marrow');
  await open(page, POST);
  const crumbs = page.locator('.trail button.crumb:not(.home)');
  await expect(page.locator('.trail .step:not(.fold)')).toHaveCount(3);
  // The page that is open already stays.
  await open(page, POST);
  await expect(page.locator('.trail .step:not(.fold)')).toHaveCount(3);
  await mouse(3);
  await expect(now(page)).toHaveText('Moss and Marrow');
  await mouse(4);
  await expect(field(page)).toHaveValue(POST);
  // A page that is further back comes to the front as it was.
  await open(page, CREATOR);
  await expect(now(page)).toHaveText('Aster Vale');
  await expect(views(page)).toHaveCount(1);
  await openAll(page, OTHER, POST);
  await crumbs.filter({ hasText: 'Aster Vale' }).click();
  await expect(now(page)).toHaveText('Aster Vale');
  await page
    .locator('.trail')
    .getByRole('button', { name: /^Forward to Moss and Marrow/ })
    .click();
  await expect(now(page)).toHaveText('Moss and Marrow');
  // Behind an open dialog the keys belong to it.
  await page.keyboard.press('Control+Shift+b');
  await expect(dialog(page)).toBeVisible();
  await mouse(3);
  await page.keyboard.press('Alt+ArrowLeft');
  await page.keyboard.press('Escape');
  await expect(now(page)).toHaveText('Moss and Marrow');
});

test('recent posts come back with their search and site, and give way to their address', async ({
  page,
}) => {
  await page.goto('/?layout=standard');
  await open(page, 'https://pawchive.pw/posts');
  await expect(now(page)).toHaveText('Recent posts');
  const list = page.locator('.view:not([hidden]) section.listing');
  const search = list.getByRole('textbox', { name: 'Search all posts' });
  const kemono = list.getByRole('radio', { name: 'Kemono' });
  await kemono.click();
  await search.fill('sketch');
  await search.press('Enter');
  await expect(now(page)).toHaveText('Posts matching "sketch"');
  const searched = await field(page).inputValue();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(home(page)).toBeVisible();
  await page.keyboard.press('Alt+ArrowRight');
  await expect(now(page)).toHaveText('Posts matching "sketch"');
  await expect(kemono).toBeChecked();
  await expect(search).toHaveValue('sketch');
  await expect(field(page)).toHaveValue(searched);
  // The trail calls it by what it shows.
  await openAll(page, POST);
  await expect(page.locator('.trail button.crumb:not(.home)')).toHaveText(
    'Posts matching "sketch"',
  );
  await page.keyboard.press('Alt+ArrowLeft');
  // The plain address shows the posts without the search.
  await open(page, 'https://pawchive.pw/posts');
  await expect(now(page)).toHaveText('Recent posts');
  await expect(search).toHaveValue('');
  // With its search cleared, a page is the plain one too: the address of it
  // stays there, though one further back shows the same.
  await search.fill('fog');
  await search.press('Enter');
  await search.fill('');
  await search.press('Enter');
  await expect(now(page)).toHaveText('Recent posts');
  const pages = await views(page).count();
  await open(page, 'https://pawchive.pw/posts');
  await expect(views(page)).toHaveCount(pages);
});

test('going back at once drops the link that was just being opened', async ({ page }) => {
  await page.goto('/?layout=standard');
  await openAll(page, CREATOR, OTHER);
  await field(page).fill(POST);
  await field(page).evaluate((el) => {
    (el as HTMLInputElement).form!.requestSubmit();
    for (const type of ['mousedown', 'mouseup'])
      window.dispatchEvent(new MouseEvent(type, { button: 3, cancelable: true }));
  });
  await expect(now(page)).toHaveText('Aster Vale');
  await page.waitForTimeout(500);
  await expect(now(page)).toHaveText('Aster Vale');
});

test('pages without a name of their own are called by what they are', async ({ page }) => {
  await page.goto('/?layout=standard');
  await openAll(page, 'aster', CREATOR, POST);
  await expect(page.locator('.trail .fold button')).toHaveAttribute('aria-label', '"aster"');
  await page.locator('.trail button.crumb:not(.home)').first().click();
  await expect(now(page)).toContainText('"aster"');
  await page.keyboard.press('Alt+ArrowRight');
  await expect(now(page)).toHaveText('Aster Vale');
  await open(page, 'https://pawchive.pw/posts');
  await expect(now(page)).toHaveText('Recent posts');
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(page.locator('.trail').getByRole('button', { name: /^Forward to/ })).toHaveAttribute(
    'aria-label',
    /^Forward to Recent posts/,
  );
  await page.locator('.linkbar').getByRole('button', { name: 'Batch' }).click();
  await expect(dialog(page)).toBeVisible();
  // A search for nothing yet is the page to find creators on.
  await page.goto('/?layout=standard#library');
  await page.goto('/?layout=standard');
  await page.getByRole('button', { name: /^Find creators/ }).click();
  await open(page, CREATOR);
  await expect(page.locator('.trail')).toContainText('Find creators');
});

test('the address of a list of creators opens the search for that site', async ({ page }) => {
  await page.goto('/?layout=standard');
  await open(page, 'https://kemono.cr/artists?q=moss');
  const search = page.locator('section.search');
  await expect(search.getByRole('heading')).toHaveText('Creators matching "moss"');
  await expect(search.getByRole('radio', { name: 'Kemono' })).toBeChecked();
});

test.describe('the batch', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/?layout=standard');
    await expect(home(page)).toBeVisible();
    await page.keyboard.press('Control+Shift+b');
  });
  const text = (page: Page) => dialog(page).getByRole('textbox');
  const queue = (page: Page) => dialog(page).getByRole('button', { name: /^Queue/ });

  test('takes links from text files, one after the other', async ({ page }) => {
    const read = dialog(page).getByRole('button', { name: 'Import a text file' });
    await read.click();
    await expect(text(page)).toHaveValue('');
    await pick(page, 'C:\\links.txt');
    await answer(page, { read_text_file: { value: CREATOR } });
    await read.click();
    await expect(text(page)).toHaveValue(CREATOR);
    await answer(page, { read_text_file: { value: POST } });
    await read.click();
    await expect(text(page)).toHaveValue(`${CREATOR}\n${POST}`);
    await expect(dialog(page)).toContainText('1 creator');
    await expect(dialog(page)).toContainText('1 post');
    await answer(page, { read_text_file: { fail: 'too-large' } });
    await read.click();
    await expect(page.locator('.toast')).toBeVisible();
    expect(await calls(page, 'read_text_file')).toHaveLength(3);
  });

  test('says what was queued, what was there and what failed', async ({ page }) => {
    const result = (patch: object) => ({
      url: CREATOR,
      jobId: null,
      error: null,
      duplicate: false,
      ...patch,
    });
    const toast = (words: string | RegExp) => page.locator('.toast').filter({ hasText: words });
    await text(page).fill(CREATOR);
    // Nothing went in: the links stay.
    await answer(page, { queue_links: { value: [result({ error: 'no connection' })] } });
    await queue(page).click();
    await expect(toast('1 link could not be queued')).toBeVisible();
    await expect(text(page)).toHaveValue(CREATOR);
    await answer(page, { queue_links: { fail: 'timed out' } });
    await queue(page).click();
    await expect(page.locator('.toast')).toHaveCount(2);
    await expect(text(page)).toHaveValue(CREATOR);
    await answer(page, {
      queue_links: {
        value: [
          result({ jobId: 'a' }),
          result({ jobId: 'b', duplicate: true }),
          result({ error: 'not-found' }),
        ],
      },
    });
    await queue(page).click();
    // The one that failed stays, to be fixed or tried again.
    await expect(toast('This download is already in the queue.')).toBeVisible();
    await expect(text(page)).toHaveValue(CREATOR);
    await dialog(page).getByRole('button', { name: 'Cancel' }).click();
    await toast('Added 1 download to the queue').getByRole('button', { name: 'Downloads' }).click();
    await expect(page).toHaveTitle(/^Downloads/);
  });

  test('queues in the format picked, which says what it makes', async ({ page }) => {
    await text(page).fill(CREATOR);
    const format = (name: string) => dialog(page).getByRole('radio', { name });
    await format('Link list').click();
    const links = await dialog(page).locator('.mode-hint').innerText();
    await format('Comic book').click();
    await expect(dialog(page).locator('.mode-hint')).toContainText('CBZ');
    await expect(dialog(page).locator('.mode-hint')).not.toHaveText(links);
    await queue(page).click();
    await expect(dialog(page)).toHaveCount(0);
    expect((await calls(page, 'queue_links')).at(-1)).toMatchObject({ options: { mode: 'cbz' } });
  });

  test('finds no links in other text, nor when they cannot be read', async ({ page }) => {
    await text(page).fill('nothing here');
    await expect(dialog(page)).toContainText('No links found yet');
    await text(page).fill(CREATOR);
    await expect(queue(page)).toBeEnabled();
    await answer(page, { parse_links: { fail: 'busy' } });
    await text(page).fill(OTHER);
    await expect(dialog(page)).toContainText('No links found yet');
  });
});

test.describe('queueing', () => {
  const KEMONO = 'https://kemono.cr/patreon/user/48151623';
  const all = (page: Page) => page.getByRole('button', { name: /^Download all/ });

  test('a site whose files are down is asked about first', async ({ page }) => {
    await page.goto('/?layout=standard');
    const list = [
      {
        id: '1',
        service: 'patreon',
        creatorId: '48151623',
        title: 'Test post',
        published: null,
        tags: [],
        files: [
          {
            index: 1,
            name: 'a.png',
            ext: 'png',
            url: 'https://n1.kemono.cr/data/a.png',
            category: 'image',
          },
        ],
        url: `${KEMONO}/post/1`,
      },
    ];
    await answer(page, {
      get_creator_posts: { value: { posts: list, downloaded: [], full: false } },
      check_media: { value: { reachable: false, host: 'n1.kemono.cr' } },
    });
    await open(page, KEMONO);
    const ask = page.getByRole('dialog', { name: /^Kemono cannot send full files/ });
    await all(page).click();
    await expect(ask).toContainText('n1.kemono.cr');
    await page.keyboard.press('Escape');
    await expect(ask).toHaveCount(0);
    expect(await calls(page, 'create_job')).toEqual([]);
    await all(page).click();
    await ask.locator('footer button, .actions button').last().click();
    await expect.poll(async () => (await calls(page, 'create_job')).length).toBe(1);
    expect(await calls(page, 'create_job')).toMatchObject([
      { request: { options: { mode: 'thumbnails' } } },
    ]);
    await all(page).click();
    await ask.locator('footer button, .actions button').nth(1).click();
    await expect.poll(async () => (await calls(page, 'create_job')).length).toBe(2);
    // Once it answers, it is not asked again for a while.
    await answer(page, { check_media: { fail: 'timed out' } });
    await all(page).click();
    await expect.poll(async () => (await calls(page, 'create_job')).length).toBe(3);
    const asked = (await calls(page, 'check_media')).length;
    await all(page).click();
    await expect.poll(async () => (await calls(page, 'create_job')).length).toBe(4);
    expect(await calls(page, 'check_media')).toHaveLength(asked);
  });

  test('posts without files, or with an address that is none, need no asking', async ({ page }) => {
    const list = ['', 'nowhere'].map((url, i) => ({
      id: String(i),
      service: 'patreon',
      creatorId: '48151623',
      title: `Post ${i}`,
      published: null,
      tags: [],
      files: url ? [{ index: 1, name: 'a.png', ext: 'png', url, category: 'image' }] : [],
      url: `${KEMONO}/post/${i}`,
    }));
    await page.goto('/?layout=standard');
    await answer(page, {
      get_creator_posts: { value: { posts: list, downloaded: [], full: false } },
    });
    await open(page, KEMONO);
    for (const name of ['Post 0', 'Post 1']) {
      await page.getByRole('option').filter({ hasText: name }).click();
      await page.getByRole('button', { name: 'Download 1 post' }).click();
      await expect(all(page)).toBeVisible();
    }
    expect(await calls(page, 'create_job')).toHaveLength(2);
    expect(await calls(page, 'check_media')).toEqual([]);
  });

  test('a failed start says why, a second one is not queued twice', async ({ page }) => {
    await page.goto('/?layout=standard');
    await open(page, CREATOR);
    await answer(page, { create_job: { fail: 'permission denied' } });
    await all(page).click();
    await expect(page.locator('.toast')).toContainText('The folder does not take files.');
    await answer(page, { create_job: { value: { jobId: 'x', duplicate: true } } });
    await all(page).click();
    await page
      .locator('.toast')
      .filter({ hasText: 'already in the queue' })
      .getByRole('button', { name: 'Downloads' })
      .click();
    await expect(page).toHaveTitle(/^Downloads/);
  });
});

test('on a phone the dots of the trail step back past the last two pages', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 800 });
  await page.goto('/?platform=android');
  await page.getByRole('button', { name: 'Not now' }).click();
  await openAll(page, CREATOR, OTHER, POST);
  await page.locator('.trail .fold button').click();
  await expect(now(page)).toHaveText('Aster Vale');
});

test("Android's Back goes through the opened pages, then to where one came from", async ({
  page,
}) => {
  await page.setViewportSize({ width: 420, height: 800 });
  await page.goto('/?platform=android#downloads');
  await page.getByRole('button', { name: 'Not now' }).click();
  const tab = (name: string) => page.locator('nav').getByRole('link', { name }).last().click();
  // What MainActivity does with the button.
  const back = () =>
    page.evaluate(() => {
      if (window.pdlBack?.() !== true) history.back();
    });
  const start = page.getByRole('heading', { name: 'What would you like to download?' });
  const viewer = page.getByRole('dialog');
  await tab('Browse');
  await expect(start).toBeVisible();
  await openAll(page, CREATOR, OTHER, POST);
  // An open picture comes first, the page under it stays.
  await page.getByRole('button', { name: 'View', exact: true }).first().click();
  await expect(viewer).toBeVisible();
  await back();
  await expect(viewer).toHaveCount(0);
  await expect(field(page)).toHaveValue(POST);
  await back();
  await expect(now(page)).toHaveText('Moss and Marrow');
  // Another tab and back: still there, and no Back is spent on nothing.
  await tab('Library');
  await expect(page).toHaveTitle(/^Library/);
  await back();
  await expect(now(page)).toHaveText('Moss and Marrow');
  await back();
  await expect(field(page)).toHaveValue(CREATOR);
  // The arrow of the page itself takes the entry along.
  await open(page, OTHER);
  await expect(now(page)).toHaveText('Moss and Marrow');
  await page.locator('.linkbar').getByRole('button', { name: /^Back/ }).click();
  await expect(field(page)).toHaveValue(CREATOR);
  await back();
  await expect(start).toBeVisible();
  await back();
  await expect(page).toHaveTitle(/^Downloads/);
});

test('the start is not opened twice: Back leaves the app there', async ({ page }) => {
  await page.goto('/?platform=android');
  await page.getByRole('button', { name: 'Not now' }).click();
  const before = await page.evaluate(() => history.length);
  await page.locator('nav').getByRole('link', { name: 'Browse' }).last().click();
  await open(page, CREATOR);
  await expect(now(page)).toHaveText('Aster Vale');
  expect(await page.evaluate(() => [window.pdlBack!(), window.pdlBack!()])).toEqual([true, false]);
  expect(await page.evaluate(() => history.length)).toBe(before);
});

test('a paste and a key with nothing in focus count too', async ({ page }) => {
  await page.goto('/');
  await open(page, CREATOR);
  await expect(now(page)).toHaveText('Aster Vale');
  const wrong: string[] = [];
  page.on('pageerror', (e) => wrong.push(e.message));
  // Some web views send them to the document itself.
  await page.evaluate(() => {
    const init = { key: 'a', ctrlKey: true, bubbles: true, cancelable: true };
    document.dispatchEvent(new KeyboardEvent('keydown', init));
  });
  await expect(page.getByText(/^\d+ posts? picked/).first()).toBeVisible();
  await page.evaluate((text) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData('text', text);
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true }));
  }, POST);
  await expect(now(page)).toHaveText('Spring Sketchbook: Forest Studies');
  expect(wrong).toEqual([]);
});

test("a phone's paste and queue buttons can be seen on every page", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await answer(page, { storage_access: { value: true }, link_access: { value: true } });
  await page.goto('/?platform=android');
  const bar = page.locator('.linkbar');
  const field = bar.locator('input');
  for (const address of [
    'https://pawchive.pw/patreon/user/48151623',
    'https://pawchive.pw/patreon/user/48151623/post/175580208',
    'https://pawchive.pw/posts',
    'aster',
  ]) {
    await field.fill(address);
    await field.press('Enter');
    for (const name of ['Paste', 'Batch']) {
      const button = bar.getByRole('button', { name, exact: true });
      await expect(button).toBeVisible();
      // What is drawn in it: an icon or words with a size of their own.
      const drawn = button.locator('svg:visible, .label:visible').first();
      await expect(drawn, `${name} on ${address}`).toBeVisible();
      const box = (await drawn.boundingBox())!;
      expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(12);
      await expect.poll(() => contrast(drawn), `${name} on ${address}`).toBeGreaterThanOrEqual(3);
    }
  }
});

test.describe('a shared link pasted by itself', () => {
  const SHARE = 'https://mega.nz/folder/demo#k';
  const view = (page: Page) => page.locator('.view:not([hidden])');
  const chosen = (page: Page, count: number) =>
    expect(view(page).getByText(`${count} of 5 selected`)).toBeVisible();
  const download = (page: Page) => view(page).getByRole('button', { name: /^Download \d/ });
  const last = async (page: Page) => (await calls(page, 'create_job')).at(-1);

  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      const w = window as unknown as { opened: string[] };
      w.opened = [];
      window.open = (url) => (w.opened.push(String(url)), null);
    });
    await page.goto('/?layout=standard');
  });

  test('shows its files with sizes, to pick and download', async ({ page }) => {
    await open(page, SHARE);
    await expect(now(page)).toHaveText('Forest layers');
    // What the filters leave out is not ticked, and says so.
    await chosen(page, 4);
    const layers = view(page).getByRole('checkbox', { name: /forest-layers/ });
    await expect(layers).not.toBeChecked();
    await expect(view(page).getByText('Left out by your filters')).toBeVisible();
    await expect(view(page).getByText('89.6 MB')).toBeVisible();
    await download(page).click();
    await expect(page.locator('.toast')).toContainText('Queued the files behind the link');
    expect(await last(page)).toEqual({
      request: {
        kind: 'link',
        url: SHARE,
        title: 'Forest layers',
        options: { skipDownloaded: true },
      },
    });
    // Picked by hand, the choice goes along, and where to save it.
    await layers.press('Space');
    await chosen(page, 5);
    await view(page).getByRole('checkbox', { name: /notes/ }).click();
    await pick(page, 'D:\\Sets');
    await view(page).getByRole('button', { name: 'Save this download somewhere else' }).click();
    await expect(view(page).getByRole('button', { name: 'D:\\Sets' })).toBeVisible();
    // A folder dialog closed without a choice keeps the one there is.
    await pick(page, '');
    await view(page).getByRole('button', { name: 'D:\\Sets' }).click();
    await download(page).click();
    await expect
      .poll(() => last(page))
      .toMatchObject({
        request: {
          options: { linkFiles: ['f0', 'f1', 'f2', 'f3'], downloadDir: 'D:\\Sets' },
        },
      });
    await view(page).getByRole('button', { name: 'Select none' }).click();
    await chosen(page, 0);
    await expect(download(page)).toBeDisabled();
    await view(page).getByRole('button', { name: 'Select all' }).click();
    await chosen(page, 5);
    await view(page).getByRole('button', { name: 'Open in your browser' }).click();
    expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toEqual([
      SHARE,
    ]);
  });

  test('says what could not be listed, and what was not', async ({ page }) => {
    const listing = (patch: object) => ({
      list_link: {
        value: {
          host: 'Dropbox',
          title: null,
          files: [],
          cut: false,
          zipped: false,
          opened: null,
          ...patch,
        },
      },
    });
    await answer(page, { list_link: { fail: 'link-gone' } });
    await open(page, SHARE);
    await expect(view(page)).toContainText('Could not list the files');
    await expect(view(page)).toContainText('The file or folder is gone or private.');
    await answer(page, listing({}));
    await view(page).getByRole('button', { name: 'Retry' }).click();
    await expect(view(page)).toContainText('There is nothing to download here');
    await expect(now(page)).toHaveText('Shared link');
    const files = [{ id: 'a', name: '', size: null, wanted: true }];
    await answer(page, listing({ files, cut: true, zipped: true }));
    await open(page, 'https://drive.google.com/drive/folders/1AbCdEfGhIjK');
    await expect(view(page)).toContainText('Not all files could be listed');
    await expect(view(page)).toContainText('Dropbox sends a folder as one ZIP');
    await expect(view(page).getByRole('checkbox')).toHaveAccessibleName(
      'Name known when it downloads',
    );
    // Without a title and sizes nothing is made up.
    await download(page).click();
    await expect.poll(() => last(page)).toMatchObject({ request: { title: null } });
    await expect(view(page)).not.toContainText('Google Drive does not say');
    await answer(page, listing({ host: 'Google Drive', files }));
    await open(page, 'https://drive.google.com/drive/folders/2AbCdEfGhIjK');
    await expect(view(page)).toContainText('Google Drive does not say how large its files are');
  });

  test('a locked link asks for its password', async ({ page }) => {
    await open(page, 'https://mega.nz/#P!demo');
    await expect(view(page)).toContainText('This link is locked with a password.');
    const unlock = view(page).getByRole('button', { name: 'Unlock' });
    const password = view(page).getByLabel('Password', { exact: true });
    await expect(unlock).toBeDisabled();
    await password.press('Enter');
    await password.fill('wrong');
    await unlock.click();
    await expect(view(page).getByRole('alert')).toHaveText('That password does not open the link.');
    await password.fill('forest2026');
    await password.press('Enter');
    await chosen(page, 4);
    await download(page).click();
    await expect
      .poll(() => last(page))
      .toMatchObject({ request: { options: { openedLink: SHARE } } });
    // The password itself goes with the question only.
    expect(JSON.stringify(await calls(page, 'create_job'))).not.toContain('forest2026');
  });

  test('is opened by a paste, and counted among many', async ({ page }) => {
    await expect(home(page)).toBeVisible();
    expect(await pasteOn(page, 'main', `look: ${SHARE}`)).toBe(true);
    await expect(now(page)).toHaveText('Forest layers');
    await page.keyboard.press('Alt+ArrowLeft');
    expect(await pasteOn(page, '.linkbar input', SHARE)).toBe(true);
    await expect(now(page)).toHaveText('Forest layers');
    await open(page, `${CREATOR} ${SHARE}`);
    await expect(dialog(page)).toContainText('1 shared link');
    await expect(dialog(page).getByRole('button', { name: 'Queue 2 links' })).toBeEnabled();
  });
});

test.describe('a very large download', () => {
  const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
  const asked = (page: Page) => page.getByRole('dialog', { name: 'A very large download' });

  test('of a whole creator is asked about, with its number of posts', async ({ page }) => {
    const creator = {
      id: '48151623',
      service: 'patreon',
      name: 'Aster Vale',
      publicId: null,
      url: CREATOR,
      iconUrl: '',
      bannerUrl: '',
      updated: null,
      postCount: 900,
    };
    await answer(page, { get_creator: { value: { creator, watched: false, favorite: false } } });
    await page.goto('/?layout=standard');
    await page.locator('.linkbar input').fill(CREATOR);
    await page.locator('.linkbar input').press('Enter');
    const all = page.getByRole('button', { name: /^Download all/ });
    await all.click();
    await expect(asked(page)).toContainText('This would download 900 posts.');
    await expect(asked(page)).toContainText('only while it downloads');
    await asked(page).getByRole('button', { name: 'Cancel' }).click();
    await expect(asked(page)).toHaveCount(0);
    expect(await calls(page, 'create_job')).toEqual([]);
    await all.click();
    await asked(page).getByRole('button', { name: 'Download' }).click();
    await expect.poll(() => calls(page, 'create_job')).toHaveLength(1);
  });

  test('of a shared folder is asked about, with its size', async ({ page }) => {
    const files = [{ id: 'a', name: 'all.zip', size: 6 * 1024 ** 3, wanted: true }];
    const share = { host: 'Mega', title: 'All', files, cut: false, zipped: false, opened: null };
    await answer(page, { list_link: { value: share } });
    await page.goto('/?layout=standard');
    await page.locator('.linkbar input').fill('https://mega.nz/folder/demo#k');
    await page.locator('.linkbar input').press('Enter');
    await page.getByRole('button', { name: 'Download 1 file' }).click();
    await expect(asked(page)).toContainText('6.00 GB');
    await asked(page).getByRole('button', { name: 'Cancel' }).click();
    expect(await calls(page, 'create_job')).toEqual([]);
  });

  test('of many creators at once is asked about', async ({ page }) => {
    await page.goto('/?layout=standard');
    await page.keyboard.press('Control+Shift+b');
    const batch = page.getByRole('dialog', { name: 'Queue many links' });
    const links = Array.from({ length: 12 }, (_, i) => `https://pawchive.pw/patreon/user/${i + 1}`);
    await batch.getByRole('textbox').fill(links.join('\n'));
    const queue = batch.getByRole('button', { name: /^Queue 12/ });
    await queue.click();
    await expect(asked(page)).toContainText('12 whole creators');
    await asked(page).getByRole('button', { name: 'Cancel' }).click();
    expect(await calls(page, 'queue_links')).toEqual([]);
    await queue.click();
    await asked(page).getByRole('button', { name: 'Download' }).click();
    await expect.poll(() => calls(page, 'queue_links')).toHaveLength(1);
  });
});
