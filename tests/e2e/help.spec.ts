import { expect, test, type Page } from './test';
import { answer } from './demo';
import { open, recordOpened } from './pages';

const topic = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const bodies = (page: Page) => page.locator('.topic .body');
const search = (page: Page) => page.getByRole('textbox', { name: /Search/ });

test('topics open and close, the first one open', async ({ page }) => {
  await open(page, '/#help', 'Help');
  await expect(page.getByRole('heading', { level: 2 })).toHaveText([
    'Basics',
    'Features',
    'Good to know',
  ]);
  const heads = page.locator('.topic .head');
  await expect(heads.first()).toHaveAttribute('aria-expanded', 'true');
  await expect(bodies(page)).toHaveCount(1);
  await heads.first().click();
  await expect(bodies(page)).toHaveCount(0);
  await heads.nth(1).click();
  await expect(heads.nth(1)).toHaveAttribute('aria-expanded', 'true');
  await expect(bodies(page).locator('p').first()).toBeVisible();
});

test('a search shows the matching topics opened up', async ({ page }) => {
  await open(page, '/#help', 'Help');
  await search(page).fill('  SHIFT+Click ');
  await expect(page.locator('.topic')).toHaveCount(1);
  await expect(bodies(page)).toContainText('select a range');
  await expect(page.getByRole('heading', { level: 2 })).toHaveText(['Basics']);
  // What the newer formats and tools do is explained, too.
  for (const [words, title] of [
    ['CBZ', 'Download formats'],
    ['Save what is gone', 'Older versions of a post'],
    ['(damaged)', 'Checking your saved files'],
  ] as const) {
    await search(page).fill(words);
    await expect(topic(page, title)).toBeVisible();
  }
  // Which locked links the app opens itself.
  await search(page).fill('Mega password own page');
  await expect(bodies(page)).toContainText(
    'Dropbox and other hosts ask on their own page, so open those links in your browser.',
  );
  await search(page).fill('nothing like it');
  await expect(page.getByRole('heading', { name: 'Nothing matches your search' })).toBeVisible();
  await expect(page.locator('.topic')).toHaveCount(0);
});

test('a problem is reported, or the logs looked at', async ({ page }) => {
  const opened = await recordOpened(page);
  await open(page, '/#help', 'Help');
  await topic(page, 'Report a problem').click();
  await expect
    .poll(opened)
    .toEqual(['https://github.com/VoxDroid/PawchiveDownloader/issues/new/choose']);
  await page.locator('header').getByRole('button', { name: 'Logs' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Logs' })).toBeVisible();
});

test('on Android, desktop features are not explained', async ({ page }) => {
  await open(page, '/#help', 'Help');
  const all = await page.locator('.topic').count();
  await answer(page, { storage_access: { value: true } });
  await open(page, '/?platform=android#help', 'Help');
  await expect(page.locator('.topic')).toHaveCount(all - 3);
  await expect(topic(page, 'Add-ons and AI tags')).toHaveCount(0);
  // Organizing is there as what Android does of it: remembering files.
  await expect(topic(page, 'Organizing files you already have')).toHaveCount(0);
  await topic(page, 'Files you brought along').click();
  await expect(bodies(page).last()).toContainText('Nothing is moved, renamed or changed.');
});

test('what to do about trouble leads to connection help', async ({ page }) => {
  await open(page, '/#help', 'Help');
  await page.getByRole('searchbox').or(page.locator('main input')).first().fill('proxy');
  await page.getByRole('button', { name: 'Check my connection' }).click();
  await expect(page).toHaveURL(/#settings\/network$/);
});
