import { expect, test, type Page } from './test';
import { answer, calls, usual } from './demo';
import { last, open, times, toast } from './pages';

const tiles = (page: Page) => page.locator('main .page:not([hidden])');
const check = (page: Page) => page.getByRole('button', { name: 'Check now' });
const missing = (page: Page) => page.locator('ul.missing li');
const again = (page: Page) => page.getByRole('button', { name: 'Download them again' });
const forget = (page: Page) => page.getByRole('button', { name: 'Only forget them' });
const stats = (page: Page) => open(page, '/#stats', 'Statistics');

test('totals, months, creators and kinds of files', async ({ page }) => {
  await stats(page);
  await expect(tiles(page)).toContainText('2,214');
  await expect(tiles(page)).toContainText('17.1 GB');
  await expect(tiles(page)).toContainText(/Since \w/);
  const columns = page.locator('.chart .col');
  await expect(columns).toHaveCount(12);
  await expect(page.locator('.chart .tip')).toHaveCount(0);
  await columns.nth(1).hover();
  await expect(page.locator('.chart .tip')).toHaveText(/Jan 2026\s*381 MB, 48 files/);
  await page.mouse.move(0, 0);
  await expect(page.locator('.chart .tip')).toHaveCount(0);
  await page.getByText('Show as a table').click();
  await expect(page.getByRole('row')).toHaveCount(13);
  await expect(page.getByRole('row').nth(2)).toContainText('2026-01');
  await expect(page.locator('.kinds .kind')).toHaveText([
    'Images',
    'Videos',
    'Archives',
    'Documents',
    'Audio',
  ]);
  await expect(page.getByText('remembers 2,214 files')).toBeVisible();
});

test('empty months and kinds, and no first download', async ({ page }) => {
  await answer(page, {
    library_stats: {
      patch: {
        firstAt: null,
        months: [
          { month: '2026-01', files: 0, bytes: 0 },
          { month: '2026-02', files: 1, bytes: 10 },
        ],
        categories: { image: 1, video: 0 },
        topCreators: [],
      },
    },
  });
  await stats(page);
  await expect(tiles(page)).not.toContainText('Since');
  await expect(page.locator('.chart .bar.zero')).toHaveCount(1);
  await expect(page.locator('.kinds li')).toHaveCount(1);
});

test('with nothing downloaded yet there is nothing to chart', async ({ page }) => {
  await answer(page, { library_stats: { patch: { downloads: 0 } } });
  await stats(page);
  await expect(page.getByRole('heading', { name: 'Nothing downloaded yet' })).toBeVisible();
  await expect(page.locator('.chart')).toHaveCount(0);
  await expect(check(page)).toBeVisible();
});

test('a creator from the list opens in Browse', async ({ page }) => {
  await stats(page);
  await page.getByRole('button', { name: /Moss and Marrow/ }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/fanbox/user/90210');
});

test('statistics that cannot be read offer to try again', async ({ page }) => {
  await answer(page, { library_stats: { fail: 'database is locked' } });
  await stats(page);
  await expect(page.getByRole('heading', { name: 'Could not load this page' })).toBeVisible();
  await usual(page, 'library_stats');
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(tiles(page)).toContainText('17.1 GB');
});

test('a check that finds everything says so', async ({ page }) => {
  await stats(page);
  await answer(page, { check_library: { value: { checked: 7, missingFiles: 0, posts: [] } } });
  await check(page).click();
  await expect(page.getByText('All 7 files are where they were saved.')).toBeVisible();
});

test('a check that fails says why', async ({ page }) => {
  await stats(page);
  await answer(page, { check_library: { fail: 'the disk is full' } });
  await check(page).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(check(page)).toBeEnabled();
});

test('missing files are listed and downloaded again', async ({ page }) => {
  await stats(page);
  await check(page).click();
  await expect(page.getByText('3 files are missing, in 2 posts.')).toBeVisible();
  await expect(missing(page)).toHaveCount(2);
  await missing(page).first().getByRole('button').click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/patreon/user/48151623/post/175580017');

  await page.goBack();
  await check(page).click();
  await again(page).click();
  const done = toast(page, 'The missing files were queued');
  await expect(done).toBeVisible();
  await expect(missing(page)).toHaveCount(0);
  expect((await last(page, 'repair_library'))?.redownload).toBe(true);
  expect(await times(page, 'library_stats')).toBeGreaterThan(1);
  await done.getByRole('button', { name: 'Downloads' }).click();
  await expect(page).toHaveURL(/#downloads$/);
});

test('very many missing files are asked about before they are fetched again', async ({ page }) => {
  const posts = [{ post: 'patreon:1:1', hashes: ['a'], example: 'D:/Art/1.png', count: 900 }];
  await answer(page, { check_library: { value: { checked: 900, missingFiles: 900, posts } } });
  await stats(page);
  await check(page).click();
  await again(page).click();
  const asked = page.getByRole('dialog', { name: 'A very large download' });
  await expect(asked).toContainText('900 files');
  await asked.getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'repair_library')).toEqual([]);
  await again(page).click();
  await asked.getByRole('button', { name: 'Download' }).click();
  await expect.poll(() => calls(page, 'repair_library')).toHaveLength(1);
});

test('missing files are only forgotten, fifty of them listed at most', async ({ page }) => {
  const posts = Array.from({ length: 60 }, (_, i) => ({
    post: `patreon:1:${i}`,
    hashes: ['a'],
    example: `D:/Art/${i}.png`,
    count: 1,
  }));
  await answer(page, { check_library: { value: { checked: 60, missingFiles: 60, posts } } });
  await stats(page);
  await check(page).click();
  await expect(missing(page)).toHaveCount(50);
  // Forgetting asks first.
  await forget(page).click();
  const asked = page.getByRole('dialog', { name: 'Forget 60 missing files?' });
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(asked).toHaveCount(0);
  expect(await calls(page, 'repair_library')).toEqual([]);
  await forget(page).click();
  await asked.getByRole('button', { name: 'Only forget them' }).click();
  const done = toast(page, 'The missing files were forgotten');
  await expect(done).toBeVisible();
  await expect(done.getByRole('button', { name: 'Downloads' })).toHaveCount(0);
  const [sent] = await calls(page, 'repair_library');
  expect(sent).toMatchObject({ redownload: false });
  expect(sent?.posts).toHaveLength(60);
});

test('a repair that fails keeps the list', async ({ page }) => {
  await stats(page);
  await check(page).click();
  await answer(page, { repair_library: { fail: 'the disk is full' } });
  await forget(page).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Only forget them' }).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(missing(page)).toHaveCount(2);
  await expect(again(page)).toBeEnabled();
  // The files turned up again: the list is out of date.
  await answer(page, { repair_library: { fail: 'files-back' } });
  await again(page).click();
  await expect(toast(page, 'The files are there again. Nothing was forgotten.')).toBeVisible();
  await expect(missing(page)).toHaveCount(0);
});

test('a folder that cannot be reached is named, and both choices ask first', async ({ page }) => {
  const posts = [{ post: 'patreon:1:2', hashes: ['a'], example: 'E:/Art/a.png', count: 1 }];
  const check7 = { checked: 7, missingFiles: 1, posts, unreachable: ['E:/Art'] };
  await answer(page, { check_library: { value: check7 } });
  await stats(page);
  await check(page).click();
  await expect(page.getByRole('alert')).toContainText('Cannot reach E:/Art');
  await again(page).click();
  const asked = page.getByRole('dialog', { name: 'Download them again?' });
  await expect(asked).toContainText('Cannot reach E:/Art');
  await expect(asked).toContainText('may well still be there');
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(asked).toHaveCount(0);
  await forget(page).click();
  const gone = page.getByRole('dialog', { name: 'Forget 1 missing file?' });
  await expect(gone).toContainText('Cannot reach E:/Art');
  await page.keyboard.press('Escape');
  await expect(gone).toHaveCount(0);
  expect(await calls(page, 'repair_library')).toEqual([]);
  await again(page).click();
  await asked.getByRole('button', { name: 'Download them again' }).click();
  await expect(toast(page, 'The missing files were queued')).toBeVisible();
  expect((await last(page, 'repair_library'))?.redownload).toBe(true);
});
