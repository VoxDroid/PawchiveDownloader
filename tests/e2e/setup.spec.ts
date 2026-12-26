import { expect, test, type Page } from './test';
import { answer, pick, usual } from './demo';
import { last, times, toast } from './pages';

const heading = (page: Page, name: string) => page.getByRole('heading', { name, exact: true });
const step = (page: Page, title: string) =>
  page.locator('.setup').getByRole('listitem').filter({ hasText: title });
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

test.describe('a fresh install on a computer', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/?setup=1');
    await expect(heading(page, 'Welcome to Pawchive Downloader')).toBeVisible();
  });

  test('the system language is named, and a failed choice says why', async ({ page }) => {
    const system = page.getByRole('radio', { name: /Same as the system/ });
    await expect(system).toContainText('English');
    await expect(system).toBeChecked();
    await answer(page, { update_settings: { fail: 'the disk is full' } });
    await page.getByRole('radio', { name: 'Deutsch' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(system).toBeChecked();
  });

  test('the download folder can be changed before the app starts', async ({ page }) => {
    await button(page, 'Next').click();
    await expect(page.getByRole('img', { name: 'Step 2 of 2' })).toBeVisible();
    const folder = page.locator('.setup .path');
    await expect(folder).toHaveText('C:\\Users\\you\\Downloads\\Pawchive');
    await button(page, 'Change').click();
    expect(await times(page, 'ensure_dir')).toBe(0);

    await pick(page, 'C:\\Windows');
    await answer(page, { ensure_dir: { fail: 'folder-unwritable: denied' } });
    await button(page, 'Change').click();
    await expect(toast(page, 'The download folder cannot be written to.')).toBeVisible();
    expect(await times(page, 'update_settings')).toBe(0);

    await usual(page, 'ensure_dir');
    await pick(page, 'D:\\Art');
    await button(page, 'Change').click();
    await expect(folder).toHaveText('D:\\Art');
    expect(await last(page, 'update_settings')).toEqual({ patch: { downloadDir: 'D:\\Art' } });

    await button(page, 'Continue').click();
    await expect(heading(page, 'Drop a link on me')).toBeVisible();
    expect(await times(page, 'finish_setup')).toBe(1);
  });
});

test.describe('on Android', () => {
  test.use({ viewport: { width: 412, height: 892 } });

  test('a fresh install cannot go on without access to files, but can put it off', async ({
    page,
  }) => {
    await page.goto('/?platform=android&setup=1');
    await button(page, 'Next').click();
    await expect(heading(page, 'Allow what the app needs')).toBeVisible();
    await expect(button(page, 'Continue')).toBeDisabled();
    await expect(page.getByText('Allow access to files to continue.')).toBeVisible();
    await expect(step(page, 'Access to files')).toContainText('Required');
    await expect(step(page, 'Access to files')).toContainText(
      '/storage/emulated/0/Download/Pawchive',
    );
    await expect(step(page, 'Notifications from the app')).toContainText('Allowed');
    await button(page, 'Not now').click();
    await expect(heading(page, 'What would you like to download?')).toBeVisible();
    expect(await times(page, 'finish_setup')).toBe(1);
  });

  test('a permission refused or failing is told, and granted it lets on', async ({ page }) => {
    await page.goto('/?platform=android&setup=1');
    await button(page, 'Next').click();
    const files = step(page, 'Access to files');
    const allow = files.getByRole('button', { name: 'Allow' });
    await answer(page, { request_storage_access: { value: false } });
    await allow.click();
    await expect(toast(page, 'Access to files was not allowed.')).toBeVisible();
    await answer(page, { request_storage_access: { fail: 'no-app' } });
    await allow.click();
    await expect(toast(page, 'No app on this device can open this.')).toBeVisible();
    await usual(page, 'request_storage_access');
    await allow.click();
    await expect(files).toContainText('Allowed');
    await expect(button(page, 'Continue')).toBeEnabled();
    // Back to the language, and forward again.
    await button(page, 'Back').click();
    await expect(heading(page, 'Welcome to Pawchive Downloader')).toBeVisible();
    await button(page, 'Next').click();
    await button(page, 'Continue').click();
    await expect(heading(page, 'What would you like to download?')).toBeVisible();
  });

  test('missing access brings back only the permissions', async ({ page }) => {
    await page.goto('/?platform=android');
    await expect(heading(page, 'Allow what the app needs')).toBeVisible();
    await expect(page.getByRole('img', { name: /^Step/ })).toHaveCount(0);
    await expect(button(page, 'Back')).toHaveCount(0);

    const links = step(page, 'Open site links in the app');
    await expect(links).toContainText('Optional');
    await links.getByRole('button', { name: 'Open settings' }).click();
    await expect.poll(() => times(page, 'open_link_settings')).toBe(1);
    // Back from the system settings.
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(links).toContainText('Allowed');

    await button(page, 'Not now').click();
    await expect(heading(page, 'What would you like to download?')).toBeVisible();
    // Not a fresh install: there is nothing to finish.
    expect(await times(page, 'finish_setup')).toBe(0);
  });

  test('only one permission is asked for at a time', async ({ page }) => {
    await page.clock.install();
    await page.goto('/?platform=android');
    const allow = step(page, 'Access to files').getByRole('button', { name: 'Allow' });
    await expect(allow).toBeVisible();
    await page.clock.pauseAt(Date.now() + 60_000);
    await allow.click();
    await expect(allow).toHaveAttribute('aria-busy', 'true');
    // Pressed again meanwhile, it does nothing, and keeps the keyboard's place.
    await allow.press('Enter');
    await expect(allow).toBeFocused();
    await expect(
      step(page, 'Open site links').getByRole('button', { name: 'Open settings' }),
    ).toBeDisabled();
    await page.clock.runFor(100);
    await expect(step(page, 'Access to files')).toContainText('Allowed');
  });
});
