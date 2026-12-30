import { expect, test, type Page } from './test';
import { answer, emit, late, menu, usual } from './demo';
import { last, open, saved, times, toast } from './pages';

const lines = (page: Page) => page.locator('.console .line');
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const search = (page: Page) => page.getByRole('searchbox', { name: 'Search logs' });
const level = (page: Page, name: string) =>
  page.locator('.chips').getByRole('button', { name: new RegExp(`^${name}`) });

const entry = (id: number, more: object = {}) => ({
  id,
  at: Date.UTC(2026, 0, 2, 3, 4, 5),
  level: 'info',
  message: `line ${id}`,
  detail: null,
  ...more,
});
const LINES = [
  entry(1, { level: 'debug', message: 'looking around' }),
  entry(2, { message: 'Started' }),
  entry(3, { level: 'error', message: 'Failed', detail: 'HTTP 503 from the node' }),
];

test.beforeEach(async ({ page }) => {
  await answer(page, { get_logs: { value: LINES } });
  await open(page, '/#logs', 'Logs');
  await expect(lines(page)).toHaveCount(2);
});

test('lines are shown by level and searched, details included', async ({ page }) => {
  await expect(level(page, 'Debug')).toContainText('1');
  await level(page, 'Debug').click();
  await expect(lines(page)).toHaveCount(3);
  await level(page, 'Errors').click();
  await expect(lines(page)).toHaveCount(2);
  await level(page, 'Errors').click();
  await search(page).fill('503');
  await expect(lines(page)).toHaveText(/error\s*Failed\s*HTTP 503 from the node/);
  await expect(lines(page)).toHaveAttribute('data-tip', 'HTTP 503 from the node');
  await search(page).fill('started');
  await expect(lines(page)).toHaveAttribute('data-tip', 'Started');
  await search(page).fill('nothing like it');
  await expect(page.getByRole('heading', { name: 'No log lines' })).toBeVisible();
  await expect(button(page, 'Copy')).toBeDisabled();
  await expect(button(page, 'Save')).toBeDisabled();
});

test('what is shown is copied or saved', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  const text =
    '2026-01-02 03:04:05 [INFO] Started\n2026-01-02 03:04:05 [ERROR] Failed\n    HTTP 503 from the node';
  await button(page, 'Copy').click();
  await expect(toast(page, 'Copied to clipboard')).toBeVisible();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied.replaceAll('\r\n', '\n')).toBe(text);
  const file = await saved(page, () => button(page, 'Save').click());
  expect(file.name).toMatch(/^pawchive-downloader-.*\.log$/);
  expect(file.text).toBe(`${text}\n`);
  await page.evaluate(() => {
    navigator.clipboard.writeText = () => Promise.reject(new Error('The clipboard is in use'));
  });
  await button(page, 'Copy').click();
  await expect(toast(page, 'The clipboard is in use')).toBeVisible();
});

/** Sends a run of new lines, as the core does while it works. */
const more = (page: Page, from: number, to: number) =>
  page.evaluate(
    ([rows]) => {
      const w = window as unknown as { __demo: { emit: (e: string, p: unknown) => void } };
      for (const row of rows!) w.__demo.emit('log', row);
    },
    [Array.from({ length: to - from }, (_, i) => entry(from + i))],
  );

test('new lines are added and followed', async ({ page }) => {
  const line = (n: number) => lines(page).filter({ hasText: `line ${n}` });
  await more(page, 10, 60);
  await expect(line(59)).toBeInViewport();
  // Without following, the view stays where it is.
  await page.getByRole('switch', { name: 'Follow new lines' }).click();
  await more(page, 60, 110);
  await expect(level(page, 'Info')).toContainText('101');
  await expect(line(59)).toBeInViewport();
  await page.getByRole('switch', { name: 'Follow new lines' }).click();
  await expect(line(109)).toBeInViewport();
});

test('how much is recorded is chosen here', async ({ page }) => {
  const record = page.getByRole('combobox', { name: 'Record' });
  await answer(page, { update_settings: { fail: 'the disk is full' } });
  await record.selectOption('error');
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(record).toHaveValue('info');
  await usual(page, 'update_settings');
  await record.selectOption('debug');
  await expect.poll(() => last(page, 'update_settings')).toEqual({ patch: { logLevel: 'debug' } });
  await expect(record).toHaveValue('debug');
});

test('the log is cleared', async ({ page }) => {
  await button(page, 'Clear').click();
  await expect(page.getByRole('heading', { name: 'No log lines' })).toBeVisible();
  expect(await times(page, 'clear_logs')).toBe(1);
  await expect(button(page, 'Clear')).toBeDisabled();
});

test('a log that cannot be read or cleared says why', async ({ page }) => {
  await answer(page, { clear_logs: { fail: 'the disk is full' } });
  await button(page, 'Clear').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(button(page, 'Clear')).toBeEnabled();
  await menu(page, 'help');
  await answer(page, { get_logs: { fail: 'timed out' } });
  await page.locator('nav a[href="#logs"]').click();
  await expect(page.getByText('The server took too long')).toBeVisible();
});

test('a line written while the log is read is there once', async ({ page }) => {
  await menu(page, 'help');
  const come = await late(page, 'get_logs', { value: [entry(20), entry(21)] });
  await page.locator('nav a[href="#logs"]').click();
  await expect(page.getByRole('heading', { level: 1, name: 'Logs' })).toBeVisible();
  await emit(page, 'log', entry(21));
  await emit(page, 'log', entry(22));
  await come();
  await expect(lines(page)).toHaveCount(3);
  await expect(lines(page).last()).toContainText('line 22');
});

test('leaving the page stops taking new lines', async ({ page }) => {
  await menu(page, 'help');
  await emit(page, 'log', entry(9, { message: 'while away' }));
  await answer(page, { get_logs: { value: [] } });
  await page.locator('nav a[href="#logs"]').click();
  await expect(page.getByRole('heading', { name: 'No log lines' })).toBeVisible();
});

test('the folder of the earlier logs opens', async ({ page }) => {
  const folder = () => page.getByRole('button', { name: 'Open log folder' });
  await open(page, '/#logs', 'Logs');
  // The demo writes no log file.
  await expect(folder()).toHaveCount(0);
  const logFile = 'C:\\Users\\you\\AppData\\Local\\app\\logs\\pawchive-downloader.log';
  await answer(page, { app_info: { patch: { logFile } } });
  await page.reload();
  await folder().click();
  expect(await last(page, 'open_path')).toEqual({
    path: 'C:\\Users\\you\\AppData\\Local\\app\\logs',
  });
  await answer(page, { open_path: { fail: 'missing' } });
  await folder().click();
  await expect(page.locator('.toast')).toBeVisible();
  // Android shows no such folder.
  await answer(page, { storage_access: { value: true } });
  await page.goto('/?platform=android#logs');
  await expect(page.getByRole('heading', { level: 1, name: 'Logs' })).toBeVisible();
  await expect(folder()).toHaveCount(0);
});
