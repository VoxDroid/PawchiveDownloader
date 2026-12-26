import { expect, test, type Page } from './test';
import { answer, calls, late, usual } from './demo';
import { last, open, times, toast } from './pages';

const tool = (page: Page) => page.getByRole('region', { name: 'Where is this from?' });
const button = (page: Page, name: string) => tool(page).getByRole('button', { name, exact: true });
const posts = (page: Page) => tool(page).locator('li');
const nothing = { saved: null, site: null, posts: [], silent: [] };
/** The SHA-256 of "abc". */
const ABC = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';

const choose = (page: Page, name = 'cat.png', text = 'abc') =>
  tool(page)
    .locator('input[type=file]')
    .setInputFiles({ name, mimeType: 'image/png', buffer: Buffer.from(text) });

const tools = (page: Page, address = '/#tools') => open(page, address, 'Tools');

test('a file leads to the posts it is in, and only its fingerprint is sent', async ({ page }) => {
  await tools(page);
  // The button opens the system's file dialog.
  const dialog = page.waitForEvent('filechooser');
  await button(page, 'Choose a file').click();
  await (await dialog).setFiles([]);
  await expect(tool(page).locator('.file')).toHaveCount(0);

  await choose(page);
  await expect(tool(page).getByText('In 2 posts on Pawchive')).toBeVisible();
  expect(await last(page, 'find_file_source')).toEqual({ hash: ABC });
  await expect(tool(page).locator('.file')).toContainText('cat.png');
  await expect(posts(page)).toHaveCount(2);
  await expect(posts(page).first()).toContainText('Aster Vale · patreon');
  await button(page, 'Open post').first().click();
  await expect(page.getByRole('heading', { name: 'Lighthouse Keeper' })).toBeVisible();

  // It is still there on the way back, until it is cleared.
  await page.goBack();
  await expect(posts(page)).toHaveCount(2);
  await button(page, 'Clear').click();
  await expect(tool(page).locator('.file')).toHaveCount(0);
});

test('on a phone the size and the date are whole', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 780 });
  await answer(page, { storage_access: { value: true } });
  await tools(page, '/?platform=android#tools');
  await choose(page, 'a rather long name of a saved picture.png');
  await expect(posts(page)).toHaveCount(2);
  const size = (await tool(page).locator('.file .muted').boundingBox())!;
  expect(size.height).toBeLessThan(30);
  const line = posts(page).first().locator('.what .muted');
  await expect(line).toContainText('2026');
  expect(await line.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await tool(page).evaluate((e) => e.scrollIntoView());
});

test('a post with next to nothing in it is shown too', async ({ page }) => {
  await tools(page);
  const post = {
    id: '9',
    service: 'fansly@coomer',
    creatorId: '77',
    title: '',
    published: null,
    files: [],
    url: 'https://coomer.st/fansly/user/77/post/9',
  };
  await answer(page, {
    find_file_source: {
      value: { ...nothing, site: 'coomer', posts: [{ post, creatorName: null }] },
    },
  });
  await choose(page);
  await expect(tool(page).getByText('In 1 post on Coomer')).toBeVisible();
  await expect(posts(page)).toContainText('Untitled');
  await expect(posts(page)).toContainText('77 · fansly / Coomer');
});

test('a file the app downloaded is shown in its folder and opens its post', async ({ page }) => {
  await tools(page);
  const saved = {
    service: 'patreon',
    creatorId: '48151623',
    postId: '175580008',
    path: 'D:\\Pawchive\\cat.png',
    there: true,
  };
  await answer(page, {
    find_file_source: { value: { ...nothing, saved } },
    reveal_path: { fail: 'permission denied' },
  });
  await choose(page);
  await expect(tool(page).getByText('You downloaded this file with the app')).toBeVisible();
  await expect(tool(page)).toContainText(saved.path);
  await button(page, 'Show in folder').click();
  expect(await last(page, 'reveal_path')).toEqual({ path: saved.path });
  await expect(toast(page, /folder/)).toBeVisible();
  await usual(page, 'reveal_path');
  await button(page, 'Show in folder').click();
  await expect.poll(() => times(page, 'reveal_path')).toBe(2);

  // Deleted since: only the post is left.
  await answer(page, {
    find_file_source: { value: { ...nothing, saved: { ...saved, there: false } } },
  });
  await choose(page);
  await expect(button(page, 'Show in folder')).toHaveCount(0);
  await button(page, 'Open post').click();
  await expect(page).toHaveTitle(/^Browse /);
});

test('an unknown file, and sites that do not answer', async ({ page }) => {
  await tools(page);
  await answer(page, { find_file_source: { value: nothing } });
  await choose(page);
  await expect(tool(page).getByText('None of the sites know this file.')).toBeVisible();
  await expect(tool(page).getByText('Only exact copies can be found.')).toBeVisible();
  await expect(button(page, 'Retry')).toHaveCount(0);

  await answer(page, {
    find_file_source: { value: { ...nothing, silent: ['kemono', 'coomer'] } },
  });
  await choose(page);
  await expect(tool(page).getByText('No answer from Kemono, Coomer')).toBeVisible();
  await answer(page, { find_file_source: { fail: 'no connection' } });
  await button(page, 'Retry').click();
  await expect(tool(page).locator('.bad')).toBeVisible();
  await usual(page, 'find_file_source');
  await button(page, 'Retry').click();
  await expect(posts(page)).toHaveCount(2);
  const asked = await calls(page, 'find_file_source');
  expect(asked.map((c) => c.hash)).toEqual(Array(4).fill(ABC));
});

test('only the last file asked about counts', async ({ page }) => {
  await tools(page);
  const release = await late(page, 'find_file_source', { value: nothing });
  await choose(page, 'first.png');
  await expect(tool(page).getByText('Asking the sites...')).toBeVisible();
  await button(page, 'Cancel').click();
  await expect(tool(page).locator('.file')).toHaveCount(0);
  await release();
  // A late failure is not shown either.
  const fail = await late(page, 'find_file_source', { fail: 'timed out' });
  await choose(page, 'second.png');
  await expect(tool(page).getByText('Asking the sites...')).toBeVisible();
  await button(page, 'Cancel').click();
  await fail();
  await expect(tool(page).locator('.file')).toHaveCount(0);

  // The reading itself can be stopped, or fail.
  const drop = (broken: boolean) =>
    page.evaluate((fails) => {
      type Held = { go?: () => void };
      const file = new File([new Uint8Array(9e6)], 'long.mp4', { type: 'video/mp4' });
      const slice = file.slice.bind(file);
      const wait = new Promise<void>((done) => ((window as Held).go = done));
      file.slice = (from, to) => {
        const part = slice(from, to);
        const read = part.arrayBuffer.bind(part);
        part.arrayBuffer = async () => {
          if (from) await wait;
          if (from && fails) throw new Error('could not be read');
          return read();
        };
        return part;
      };
      const data = new DataTransfer();
      Object.defineProperty(data, 'files', { value: [file] });
      document
        .querySelector('.layout')!
        .dispatchEvent(new DragEvent('drop', { bubbles: true, dataTransfer: data }));
    }, broken);
  const go = () => page.evaluate(() => (window as { go?: () => void }).go!());
  const before = await times(page, 'find_file_source');
  for (const broken of [false, true]) {
    await drop(broken);
    await expect(tool(page).getByText('Reading the file...')).toBeVisible();
    await expect(tool(page).getByRole('progressbar')).toHaveAttribute('aria-valuenow', /^4[0-9]/);
    await button(page, 'Cancel').click();
    await go();
    await expect(tool(page).locator('.file')).toHaveCount(0);
  }
  await drop(true);
  await go();
  await expect(tool(page).getByText('could not be read')).toBeVisible();
  expect(await times(page, 'find_file_source')).toBe(before);
});

test('an empty file is not looked for: many posts have one', async ({ page }) => {
  await tools(page);
  await choose(page, 'nothing.txt', '');
  await expect(tool(page).getByText('This file is empty')).toBeVisible();
  expect(await times(page, 'find_file_source')).toBe(0);
  await choose(page);
  await expect(posts(page)).toHaveCount(2);
});
