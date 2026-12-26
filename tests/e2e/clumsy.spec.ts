/**
 * What an impatient or clumsy hand does: keys and drops while something is
 * open, typing while an answer is on its way, leaving in the middle.
 */
import { expect, test, type Page } from './test';
import { answer, calls, late } from './demo';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const POST = `${CREATOR}/post/175580008`;
test.use({ permissions: ['clipboard-read', 'clipboard-write'] });
test.setTimeout(40_000);

const found = (name: string) => ({
  value: {
    creator: { id: '424242', service: 'fanbox', name, channels: null },
    watched: false,
    favorite: false,
  },
});
const go = async (page: Page, hash: string) => {
  await page.evaluate((h) => (location.hash = h), hash);
  await page.waitForTimeout(500);
};
const openLink = async (page: Page, url: string) => {
  const bar = page.getByRole('textbox', { name: /Paste a Pawchive/ });
  await bar.fill(url);
  await bar.press('Enter');
};
const batch = (page: Page) => page.getByRole('dialog', { name: 'Queue many links' });

test.beforeEach(async ({ page }) => {
  await page.route(/^https?:\/\/(?!localhost)/, (r) => r.abort());
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
});

test('a late answer leaves newly typed batch links alone', async ({ page }) => {
  await page.keyboard.press('Control+Shift+B');
  await batch(page).getByRole('textbox').fill(CREATOR);
  const release = await late(page, 'queue_links', { value: [{ jobId: 'a' }] });
  await batch(page)
    .getByRole('button', { name: /^Queue 1/ })
    .click();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+Shift+B');
  await batch(page).getByRole('textbox').fill('https://pawchive.pw/fanbox/user/90210');
  await release();
  await page.waitForTimeout(500);
  await expect(batch(page).getByRole('textbox')).toHaveValue(/90210/);
});

test('a batch link that failed stays in the box', async ({ page }) => {
  await answer(page, {
    queue_links: {
      value: [{ jobId: 'a' }, { url: 'https://pawchive.pw/fanbox/user/90210', error: 'not-found' }],
    },
  });
  await page.keyboard.press('Control+Shift+B');
  await batch(page).getByRole('textbox').fill(`${CREATOR}\nhttps://pawchive.pw/fanbox/user/90210`);
  await batch(page)
    .getByRole('button', { name: /^Queue 2/ })
    .click();
  await page.waitForTimeout(500);
  await page.keyboard.press('Control+Shift+B');
  await expect(batch(page).getByRole('textbox')).toHaveValue(/90210/);
});

test('"Load all" stops when the creator page is closed', async ({ page }) => {
  await openLink(page, CREATOR);
  await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
  await page.evaluate(() => {
    const { __demo: demo } = window as unknown as { __demo: { answers?: Record<string, unknown> } };
    (demo.answers ??= {}).get_creator_posts = {
      value: { posts: [], full: true, downloaded: [], seen: [] },
      get wait() {
        return new Promise((done) => setTimeout(done, 300));
      },
    };
  });
  await page.getByRole('button', { name: 'Load all', exact: true }).click();
  await page.waitForTimeout(500);
  await page.keyboard.press('Alt+ArrowLeft');
  // (One can have been on its way.)
  await expect(async () => {
    const before = (await calls(page, 'get_creator_posts')).length;
    await page.waitForTimeout(1500);
    expect((await calls(page, 'get_creator_posts')).length).toBe(before);
  }).toPass({ timeout: 12_000 });
});

test('a drop on a dialog leaves the dialog there', async ({ page }) => {
  await go(page, 'watchlist');
  await page.getByRole('article').first().hover();
  await page
    .getByRole('button', { name: /options/i })
    .first()
    .click();
  const dialog = page.getByRole('dialog');
  await page.waitForTimeout(500);
  const box = (await dialog.boundingBox())!;
  const cdp = await page.context().newCDPSession(page);
  const data = {
    items: [{ mimeType: 'text/uri-list', data: 'https://pawchive.pw/fanbox/user/90210' }],
    dragOperationsMask: 19,
  };
  for (const type of ['dragEnter', 'dragOver', 'dragOver', 'drop'] as const)
    await cdp.send('Input.dispatchDragEvent', {
      type,
      x: box.x + 30,
      y: box.y + 30,
      data,
    } as never);
  await page.waitForTimeout(900);
  await expect(dialog).toHaveCount(1);
});

test('Space presses the focused Close button of a viewer', async ({ page }) => {
  await openLink(page, POST);
  await page.locator('[role=option] img').first().dblclick();
  const viewer = page.locator('.lightbox');
  await viewer.locator('header button[aria-label="Close"]').focus();
  await page.keyboard.press('Space');
  await expect(viewer).toHaveCount(0);
});

test('a dragged link is caught everywhere in the window', async ({ page }) => {
  await page.keyboard.press('Control+Shift+B');
  await batch(page).waitFor();
  const left = await page.evaluate(() =>
    ['header.bar', '.scrim', '[role="dialog"]'].filter((selector) => {
      const data = new DataTransfer();
      data.setData('text/uri-list', 'https://pawchive.pw/patreon/user/1');
      const event = new DragEvent('dragover', {
        bubbles: true,
        cancelable: true,
        dataTransfer: data,
      });
      document.querySelector(selector)!.dispatchEvent(event);
      return !event.defaultPrevented;
    }),
  );
  expect(left, 'places where the browser would open the link').toEqual([]);
});

test('watchlist keeps what is typed during a lookup', async ({ page }) => {
  await go(page, 'watchlist');
  const box = page.locator('main .add input');
  const release = await late(page, 'get_creator', found('Slow'));
  await box.fill('https://pawchive.pw/fanbox/user/424242');
  await box.press('Enter');
  await page.waitForTimeout(200);
  await box.fill('https://pawchive.pw/patreon/user/555555');
  await release();
  await page.waitForTimeout(700);
  await expect(box).toHaveValue(/555555/);
});

test('favorites keep what is typed during a lookup', async ({ page }) => {
  await go(page, 'favorites');
  const box = page.getByPlaceholder(/Paste post or creator links/);
  const release = await late(page, 'get_creator', found('Slow'));
  await box.fill('https://pawchive.pw/fanbox/user/424242');
  await box.press('Enter');
  await page.waitForTimeout(200);
  await box.fill('https://pawchive.pw/patreon/user/555555');
  await release();
  await page.waitForTimeout(700);
  await expect(box).toHaveValue(/555555/);
});

test('Make a PDF keeps the picks over a look at another page', async ({ page }) => {
  await go(page, 'tools/pdf');
  const tick = page
    .locator('.posts .post input[type=checkbox], .posts .post [role=checkbox]')
    .first();
  await tick.click();
  const before = await page.locator('.sum strong').innerText();
  await go(page, 'library');
  await go(page, 'tools/pdf');
  await expect(page.locator('.sum strong')).toHaveText(before);
});

test('Statistics writes numbers as the app language does', async ({ page }) => {
  await page.goto('/?lang=de');
  await page.locator('h1, h2').first().waitFor();
  await go(page, 'stats');
  const shown = page.locator('main .page:visible').last();
  await expect(shown).toContainText('Dateien');
  await expect(shown).not.toContainText('2,214', { timeout: 3000 });
});

test('a typed folder template is kept when a shortcut leaves the page', async ({ page }) => {
  await go(page, 'settings');
  const box = page.locator('.template input').first();
  await box.scrollIntoViewIfNeeded();
  await box.click();
  await box.fill('{creator}/{title}-zzz');
  await page.keyboard.press('Control+1');
  await page.waitForTimeout(700);
  expect((await calls(page, 'update_settings')).length).toBe(1);
});

test('Ctrl+V does nothing behind a dialog', async ({ page }) => {
  await openLink(page, POST);
  await page.getByRole('listbox', { name: 'Files in this post' }).waitFor();
  await page.keyboard.press('Control+Shift+B');
  await batch(page).getByRole('button', { name: 'Cancel' }).focus();
  await page.evaluate(() => navigator.clipboard.writeText('https://pawchive.pw/fanbox/user/90210'));
  await page.keyboard.press('Control+v');
  await page.waitForTimeout(900);
  await expect(page.getByRole('textbox', { name: /Paste a Pawchive/ })).toHaveValue(/175580008/);
});

test('a pasted file is not opened in place of the app, text goes in fields', async ({ page }) => {
  const caught = (selector: string, kind: string) =>
    page.evaluate(
      ([selector, kind]) => {
        const data = new DataTransfer();
        if (kind === 'file') data.items.add(new File(['x'], 'x.txt'));
        else data.setData('text/plain', 'word');
        const event = new DragEvent('drop', {
          bubbles: true,
          cancelable: true,
          dataTransfer: data,
        });
        document.querySelector(selector!)!.dispatchEvent(event);
        return event.defaultPrevented;
      },
      [selector, kind],
    );
  await page.keyboard.press('Control+Shift+B');
  await batch(page).waitFor();
  expect(await caught('[role="dialog"] textarea', 'file')).toBe(true);
  expect(await caught('[role="dialog"] textarea', 'text')).toBe(false);
  expect(await caught('.scrim', 'text')).toBe(true);
});
