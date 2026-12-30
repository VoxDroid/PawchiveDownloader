import { expect, test, type Page } from './test';
import { answer, calls, emit, menu, usual } from './demo';
import { clickTwice, contrast, last, open, saved, times, toast } from './pages';
import { LIGHT_THEMES } from '../../src/lib/types';

const rows = (page: Page) => page.getByRole('article');
const row = (page: Page, title: string) => rows(page).filter({ hasText: title });
const search = (page: Page) =>
  page.getByRole('searchbox', { name: 'Search by title, creator or folder' });
const clear = (page: Page) => page.getByRole('button', { name: 'Clear history', exact: true });
const dialog = (page: Page) => page.getByRole('dialog', { name: 'Clear the download history?' });

const entry = (id: string, more: object = {}) => ({
  id,
  title: id,
  subtitle: '',
  creator: { service: 'patreon', id: '48151623', name: 'Aster Vale' },
  mode: 'individual',
  status: 'done',
  createdAt: Date.now() - 100_000,
  startedAt: Date.now() - 100_000,
  finishedAt: Date.now() - 5_000,
  postCount: 1,
  files: { done: 1, failed: 0, skipped: 0 },
  bytes: 1_000_000,
  folder: `D:\\${id}`,
  firstFile: null,
  refs: [{ service: 'patreon', creatorId: '48151623', postId: '175580201' }],
  errors: [],
  ...more,
});

const PLAIN = [
  entry('whole', { title: 'Say "hi", all', firstFile: 'D:\\whole\\1.png' }),
  entry('broken', {
    title: '',
    status: 'failed',
    creator: null,
    startedAt: null,
    refs: [],
    folder: '',
    files: { done: 0, failed: 2, skipped: 3 },
    errors: ['a.png: HTTP 503'],
  }),
  entry('partly', { files: { done: 4, failed: 1, skipped: 0 } }),
  // Three days older: the history comes newest first.
  entry('stopped', {
    status: 'cancelled',
    refs: [],
    creator: null,
    finishedAt: Date.now() - 3 * 86_400_000,
  }),
];

test('each finished download says how it went', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  const whole = row(page, 'Say "hi", all');
  await expect(whole).toContainText('1 file');
  await expect(whole).toContainText('1m 35s');
  // That it went well goes without saying.
  await expect(whole.locator('.status')).toHaveCount(0);
  const broken = row(page, 'Untitled');
  await expect(broken).toContainText('2 failed');
  await expect(broken).toContainText('3 skipped');
  await expect(broken.locator('.status')).toHaveText('Failed');
  await broken.getByText('Show 1 error').click();
  await expect(broken.getByText(/^a\.png: The .*HTTP 503/)).toBeVisible();
  await expect(broken.getByRole('button', { name: 'Download again' })).toBeDisabled();
  await expect(broken.getByRole('button', { name: 'Open in Browse' })).toHaveCount(0);
  await expect(row(page, 'stopped').locator('.status')).toHaveText('Cancelled');
  await expect(row(page, 'partly').locator('.status')).toHaveText('Completed with errors');
  // Days are headings of their own.
  await expect(page.getByRole('heading', { level: 2 })).toHaveCount(2);
});

test('the list is searched and narrowed to complete or troubled ones', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  await expect(rows(page)).toHaveCount(4);
  await page.getByRole('radio', { name: 'Complete' }).click();
  await expect(rows(page)).toHaveCount(1);
  await page.getByRole('radio', { name: 'Issues' }).click();
  await expect(rows(page)).toHaveCount(3);
  await page.getByRole('radio', { name: 'All' }).click();
  await search(page).fill('  aster ');
  await expect(rows(page)).toHaveCount(2);
  await search(page).fill('nothing like it');
  await expect(page.getByRole('heading', { name: 'Nothing matches your search' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'CSV' })).toBeDisabled();
});

test('the totals are shown, and what is listed is saved as CSV or JSON', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  await expect(page.locator('.stats')).toContainText('1,342');
  await expect(page.locator('.stats')).toContainText('3.81 MB');

  const csv = await saved(page, () => page.getByRole('button', { name: 'CSV' }).click());
  expect(csv.name).toMatch(/^pawchive-history-.*\.csv$/);
  const lines = csv.text.split('\r\n');
  expect(lines[0]).toContain('finished,title,creator,service,status');
  expect(lines[1]).toContain(
    ',"Say ""hi"", all",Aster Vale,patreon,done,individual,1,1,0,0,1000000,D:\\whole',
  );
  // No creator leaves both of its columns empty.
  expect(lines[2]).toContain(',,,,failed,individual,1,0,2,3,1000000,');
  expect(lines).toHaveLength(6);

  await page.getByRole('radio', { name: 'Complete' }).click();
  const json = await saved(page, () => page.getByRole('button', { name: 'JSON' }).click());
  expect(json.name).toMatch(/\.json$/);
  expect(JSON.parse(json.text)).toEqual([expect.objectContaining({ id: 'whole' })]);
});

test('a long history is shown a page at a time', async ({ page }) => {
  await answer(page, {
    list_history: { value: Array.from({ length: 70 }, (_, i) => entry(`n${i}`)) },
  });
  await open(page, '/#history', 'History');
  await expect(rows(page)).toHaveCount(60);
  await page.getByRole('button', { name: 'Show 10 more' }).click();
  await expect(rows(page)).toHaveCount(70);
  await expect(page.getByRole('button', { name: /Show \d+ more/ })).toHaveCount(0);
});

test('a download opens in Browse, by its creator or its post', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  await row(page, 'partly').getByRole('link', { name: 'Aster Vale' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/patreon/user/48151623');
  await page.goBack();
  await row(page, 'partly').getByRole('button', { name: 'Open in Browse' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/post/175580201');
});

test('a download is queued again, or says it cannot be', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  const again = row(page, 'partly').getByRole('button', { name: 'Download again' });
  await answer(page, { redownload: { value: null } });
  await again.click();
  const cannot = toast(page, 'This download cannot be repeated.');
  await expect(cannot).toBeVisible();
  // Messages leave by themselves: close it, so the next one is told apart.
  await cannot.getByRole('button', { name: 'Close' }).click();
  await expect(cannot).toHaveCount(0);
  await answer(page, { redownload: { fail: 'folder-unwritable: D:/x' } });
  await again.click();
  await expect(toast(page, 'The download folder cannot be written to')).toBeVisible();
  await expect(cannot).toHaveCount(0);
  await usual(page, 'redownload');
  await again.click();
  expect(await last(page, 'redownload')).toEqual({ id: 'partly' });
  await toast(page, 'Queued "partly" again').getByRole('button', { name: 'Downloads' }).click();
  await expect(page).toHaveURL(/#downloads$/);
});

const show = (page: Page, title: string) =>
  row(page, title).getByRole('button', { name: 'Show in folder' });
const gone = (page: Page) => toast(page, 'The files were moved or deleted.');

test('the file is shown in its folder, or the folder where there is no file', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  await show(page, 'Say "hi", all').click();
  await expect.poll(() => calls(page, 'reveal_path')).toEqual([{ path: 'D:\\whole\\1.png' }]);
  await show(page, 'partly').click();
  await expect.poll(async () => (await last(page, 'reveal_path'))?.path).toBe('D:\\partly');
  await expect(page.locator('.toast')).toHaveCount(0);
});

test('a download with nothing left on disk offers the downloads folder', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  await show(page, 'Untitled').click();
  await expect(gone(page)).toBeVisible();
  expect(await times(page, 'reveal_path')).toBe(0);
  await gone(page).getByRole('button', { name: 'Open downloads folder' }).click();
  await expect
    .poll(() => last(page, 'open_path'))
    .toEqual({ path: 'C:\\Users\\you\\Downloads\\Pawchive' });
});

test('a folder that is gone is said to be, even if nothing opens', async ({ page }) => {
  await answer(page, {
    list_history: { value: PLAIN },
    reveal_path: { value: false },
    open_path: { fail: 'no-app' },
  });
  await open(page, '/#history', 'History');
  await show(page, 'partly').click();
  await gone(page).getByRole('button', { name: 'Open downloads folder' }).click();
  await expect.poll(() => times(page, 'open_path')).toBe(1);
  await expect(gone(page)).toHaveCount(0);
  await answer(page, { reveal_path: { fail: 'missing' } });
  await show(page, 'partly').click();
  await expect(gone(page)).toBeVisible();
  await gone(page).getByRole('button', { name: 'Close' }).click();
  // Any other trouble says what it is, not that the files are gone.
  await answer(page, { reveal_path: { fail: 'not-in-storage' } });
  await show(page, 'partly').click();
  await expect(toast(page, 'or on a memory card.')).toBeVisible();
  await expect(gone(page)).toHaveCount(0);
});

test('one download is taken off the list, or kept when that fails', async ({ page }) => {
  await answer(page, { list_history: { value: PLAIN } });
  await open(page, '/#history', 'History');
  const button = row(page, 'partly').getByRole('button', { name: 'Remove' });
  // It asks first: the row counts in the Statistics, and cannot be put back.
  const asked = page.getByRole('dialog', { name: 'Remove this download from History?' });
  const remove = async () => {
    await button.click();
    await expect(asked).toContainText('taken out of the totals and charts');
    await asked.getByRole('button', { name: 'Remove' }).click();
  };
  await button.click();
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(asked).toHaveCount(0);
  expect(await calls(page, 'remove_history')).toEqual([]);
  await answer(page, { remove_history: { fail: 'the disk is full' } });
  await remove();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(rows(page)).toHaveCount(4);
  await usual(page, 'remove_history');
  await remove();
  await expect(rows(page)).toHaveCount(3);
  expect(await last(page, 'remove_history')).toEqual({ ids: ['partly'] });
});

test('the history is cleared after a question, with the files forgotten if ticked', async ({
  page,
}) => {
  await open(page, '/#history', 'History');
  await clear(page).click();
  await dialog(page).getByRole('button', { name: 'Cancel' }).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(await times(page, 'clear_history')).toBe(0);

  await clear(page).click();
  await dialog(page).getByRole('checkbox').click();
  await page.evaluate(() => localStorage.setItem('pdl.library.videos', '[["hash",300]]'));
  await answer(page, { list_history: { value: [] } });
  await clickTwice(dialog(page).getByRole('button', { name: 'Clear history' }));
  await expect(toast(page, 'History cleared')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'No history yet' })).toBeVisible();
  expect(await calls(page, 'clear_history')).toEqual([{ alsoKnownFiles: true }]);
  // With the files go the places videos were left at.
  expect(await page.evaluate(() => localStorage.getItem('pdl.library.videos'))).toBe('[]');
  await expect(dialog(page)).toHaveCount(0);
});

test('without the tick, clearing the history forgets nothing of the files', async ({ page }) => {
  await open(page, '/#history', 'History');
  await page.evaluate(() => localStorage.setItem('pdl.library.videos', '[["hash",300]]'));
  await clear(page).click();
  await answer(page, { list_history: { value: [] } });
  await dialog(page).getByRole('button', { name: 'Clear history' }).click();
  await expect(toast(page, 'History cleared')).toBeVisible();
  expect(await calls(page, 'clear_history')).toEqual([{ alsoKnownFiles: false }]);
  expect(await page.evaluate(() => localStorage.getItem('pdl.library.videos'))).toContain('300');
});

test('a history that cannot be cleared says why', async ({ page }) => {
  await open(page, '/#history', 'History');
  await answer(page, { clear_history: { fail: 'the disk is full' } });
  await page.evaluate(() => localStorage.setItem('pdl.library.videos', '[["hash",300]]'));
  await clear(page).click();
  await dialog(page).getByRole('button', { name: 'Clear history' }).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(toast(page, 'History cleared')).toHaveCount(0);
  await expect(rows(page)).toHaveCount(8);
  expect(await last(page, 'clear_history')).toEqual({ alsoKnownFiles: false });
  expect(await page.evaluate(() => localStorage.getItem('pdl.library.videos'))).toContain('300');
});

test('with nothing listed or remembered there is nothing to clear', async ({ page }) => {
  await answer(page, {
    list_history: { value: [] },
    library_counts: { patch: { files: 0, history: 0 } },
  });
  await open(page, '/#history', 'History');
  await expect(page.getByRole('heading', { name: 'No history yet' })).toBeVisible();
  await expect(clear(page)).toBeDisabled();
});

test('recording that was switched off is said, and switched on from here', async ({ page }) => {
  await answer(page, { get_settings: { patch: { recordHistory: false } } });
  await open(page, '/#history', 'History');
  const on = page.getByRole('button', { name: 'Turn on' });
  await answer(page, { update_settings: { fail: 'the disk is full' } });
  await on.click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await usual(page, 'update_settings');
  await on.click();
  await expect(page.getByText('History recording is turned off.')).toHaveCount(0);
  expect(await last(page, 'update_settings')).toEqual({ patch: { recordHistory: true } });
});

test('a history that cannot be read at first offers to try again', async ({ page }) => {
  await answer(page, { list_history: { fail: 'database is locked' } });
  await open(page, '/#history', 'History');
  await expect(page.getByRole('heading', { name: 'Could not load this page' })).toBeVisible();
  await usual(page, 'list_history');
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(rows(page)).toHaveCount(8);
});

test('a download that finishes is added; a failed re-read keeps the list', async ({ page }) => {
  await page.clock.install();
  await open(page, '/#history', 'History');
  await expect(rows(page)).toHaveCount(8);
  const before = await times(page, 'list_history');
  await answer(page, { list_history: { fail: 'timed out' } });
  const job = await page.evaluate(() => ({ id: 'x', finishedAt: Date.now() }));
  const jobs = Array.from({ length: 9 }, (_, i) => ({
    ...job,
    id: `x${i}`,
    title: 'x',
    status: 'done',
    kind: 'posts',
    stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0, bytes: 1 },
    current: [],
  }));
  await emit(page, 'jobs', jobs);
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(rows(page)).toHaveCount(8);
  expect(await times(page, 'list_history')).toBe(before + 1);
});

test('the list says it is loading', async ({ page }) => {
  await page.clock.install();
  await open(page, '/#help', 'Help');
  await page.clock.pauseAt(Date.now() + 5000);
  await menu(page, 'history');
  await expect(page.getByText('Loading...')).toBeVisible();
  await page.clock.runFor(200);
  await expect(rows(page)).toHaveCount(8);
});

for (const theme of LIGHT_THEMES) {
  test(`"Clear history" can be read in the ${theme} theme`, async ({ page }) => {
    await answer(page, { get_settings: { patch: { theme } } });
    await open(page, '/#history', 'History');
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const asks = clear(page);
    await expect.poll(() => contrast(asks)).toBeGreaterThanOrEqual(4.5);
    await asks.hover();
    await page.waitForTimeout(400);
    expect(await contrast(asks.locator('.label'))).toBeGreaterThanOrEqual(4.5);
    await asks.click();
    const does = dialog(page).getByRole('button', { name: 'Clear history' });
    // Once the dialog has finished coming in.
    await page.waitForTimeout(500);
    expect(await contrast(does.locator('.label'))).toBeGreaterThanOrEqual(4.5);
  });
}

test('a download without a name is asked about as such', async ({ page }) => {
  await answer(page, { list_history: { value: [{ ...PLAIN[0]!, title: '' }] } });
  await open(page, '/#history', 'History');
  await page.getByRole('button', { name: 'Remove' }).click();
  const asked = page.getByRole('dialog', { name: 'Remove this download from History?' });
  await expect(asked).toContainText('Untitled');
  await page.keyboard.press('Escape');
  await expect(asked).toHaveCount(0);
});

test('downloading a very large one again is asked about, with its size', async ({ page }) => {
  const big = entry('huge', {
    postCount: 3,
    files: { done: 700, failed: 2, skipped: 0 },
    bytes: 2 * 1024 ** 3,
  });
  await answer(page, { list_history: { value: [big] } });
  await open(page, '/#history', 'History');
  const again = page.getByRole('button', { name: 'Download again' });
  const asked = page.getByRole('dialog', { name: 'A very large download' });
  await again.click();
  await expect(asked).toContainText('702 files');
  await expect(asked).toContainText('About 2.00 GB altogether.');
  await asked.getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'redownload')).toEqual([]);
  await again.click();
  await asked.getByRole('button', { name: 'Download' }).click();
  await expect.poll(() => calls(page, 'redownload')).toEqual([{ id: 'huge' }]);
});
