import { expect, test, type Page } from './test';
import { answer } from './demo';
import { open, recordOpened } from './pages';

const update = (page: Page) => page.locator('section.update');
const about = (page: Page) => open(page, '/#about', 'Pawchive Downloader');
const release = (more: object) => ({
  check_updates: {
    patch: { url: 'https://ko-fi.com/izeno', sourceUrl: 'https://github.com/source', ...more },
  },
});

test('the version, system and kind of build are named', async ({ page }) => {
  await about(page);
  const meta = page.locator('.meta');
  await expect(meta).toContainText('Windows x86_64');
  await expect(meta).toContainText('Official build');
  await expect(meta).not.toContainText('Portable');
});

test('a build of one’s own says so', async ({ page }) => {
  await answer(page, { app_info: { patch: { channel: 'source' } } });
  await about(page);
  await expect(page.locator('.meta')).toContainText('Built from source');
});

for (const [platform, name] of [
  ['macos', 'macOS'],
  ['linux', 'Linux'],
  ['freebsd', 'freebsd'],
]) {
  test(`an official portable build on ${platform}`, async ({ page }) => {
    await answer(page, {
      app_info: { patch: { platform, channel: 'official', portable: true } },
    });
    await about(page);
    await expect(page.locator('.meta')).toContainText(`${name} x86_64`);
    await expect(page.locator('.meta')).toContainText('Official build, Portable');
  });
}

test('on Android it says so, with a bell for the tray', async ({ page }) => {
  await answer(page, { storage_access: { value: true } });
  await open(page, '/?platform=android#about', 'Pawchive Downloader');
  await expect(page.locator('.meta')).toContainText('Android');
  await expect(page.getByText('Keeps downloading in the background')).toBeVisible();
});

const checkNow = (page: Page) => update(page).getByRole('button', { name: 'Check now' });

test('a newer version can be bought or built', async ({ page }) => {
  const opened = await recordOpened(page);
  await answer(page, release({ available: true, latest: '9.9.9' }));
  await about(page);
  await checkNow(page).click();
  await expect(update(page)).toContainText('Version 9.9.9 is available');
  await update(page).getByRole('button', { name: 'Get it on Ko-fi' }).click();
  await update(page).getByRole('button', { name: 'Build it yourself' }).click();
  await expect.poll(opened).toEqual(['https://ko-fi.com/izeno', 'https://github.com/source']);
});

test('being up to date, or why it could not be checked', async ({ page }) => {
  await about(page);
  await expect(update(page)).toContainText('Look for a newer version.');
  await checkNow(page).click();
  await expect(update(page)).toContainText('You are up to date');
  await answer(page, release({ error: 'no-release' }));
  await checkNow(page).click();
  await expect(update(page)).toContainText('No version has been published yet.');
  await answer(page, release({ error: 'rate limited' }));
  await checkNow(page).click();
  await expect(update(page)).toContainText('Could not check for updates');
  await expect(update(page)).toContainText('rate limited');
  await answer(page, { check_updates: { fail: 'offline' } });
  await checkNow(page).click();
  await expect(update(page)).toContainText('Look for a newer version.');
});

test('links lead to the project, and help is a click away', async ({ page }) => {
  const opened = await recordOpened(page);
  await about(page);
  const links = page.locator('section.links');
  for (const name of ['Source code', 'Report a problem', 'Browser extension', 'KemonoDownloader']) {
    await links.getByRole('button', { name }).click();
  }
  await expect
    .poll(opened)
    .toEqual([
      'https://github.com/VoxDroid/PawchiveDownloader',
      'https://github.com/VoxDroid/PawchiveDownloader/issues/new/choose',
      'https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension',
      'https://github.com/VoxDroid/KemonoDownloader',
    ]);
  await links.getByRole('button', { name: 'Help' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Help' })).toBeVisible();
});

test('the project is supported on Ko-fi, or with a star', async ({ page }) => {
  const opened = await recordOpened(page);
  await about(page);
  const card = page.getByRole('region', { name: 'Enjoying Pawchive Downloader?' });
  await card.getByRole('link', { name: 'Support on Ko-fi' }).click();
  await card.getByRole('link', { name: 'Star on GitHub' }).click();
  await expect
    .poll(opened)
    .toEqual(['https://ko-fi.com/izeno', 'https://github.com/VoxDroid/PawchiveDownloader']);
});

test('what is new in the versions is a click away', async ({ page }) => {
  const opened = await recordOpened(page);
  await about(page);
  await page.getByRole('button', { name: 'What is new' }).click();
  await expect.poll(opened).toEqual(['https://github.com/VoxDroid/PawchiveDownloader/releases']);
});

test('what Kemono and Coomer are like today is said', async ({ page }) => {
  await about(page);
  await expect(page.getByRole('heading', { name: 'Kemono and Coomer today' })).toBeVisible();
  await expect(page.getByText('file servers often do not answer')).toBeVisible();
});

test('the licenses of the parts inside are a click away', async ({ page }) => {
  await about(page);
  await page.getByRole('button', { name: 'Licenses of the parts we use' }).click();
  const dialog = page.getByRole('dialog', { name: 'Licenses of the parts we use' });
  await expect(dialog).toContainText('Each keeps its own license.');
  await expect(dialog).toContainText('JetBrains Mono');
  await expect(dialog.locator('pre')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
});
