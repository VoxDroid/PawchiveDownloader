import { expect, test, type Page } from './test';
import { answer, calls, dialogs, emit, inApp, usual } from './demo';
import { clickTwice, last, open, saved, times, toast } from './pages';

const DIR = 'C:\\Users\\you\\Downloads\\Pawchive';

const card = (page: Page, title: string) => page.getByRole('article').filter({ hasText: title });
const titles = (page: Page) => page.getByRole('article').locator('.title');
const button = (page: Page, name: string | RegExp) =>
  page.getByRole('button', { name, exact: typeof name === 'string' });
const show = (page: Page, title: string) =>
  card(page, title).getByRole('button', { name: /^Show \d+ items?$/ });
const items = (page: Page) => page.locator('.details .item');
const item = (page: Page, label: string) => items(page).filter({ hasText: label });
const stat = (page: Page, label: string) =>
  page.locator('.stat').filter({ hasText: label }).locator('.value');
const why = (page: Page) => page.getByRole('region', { name: 'What went wrong' });

const job = (id: string, status: string, stats: object = {}, more: object = {}) => ({
  id,
  title: id,
  subtitle: '',
  creator: null,
  status,
  mode: 'individual',
  createdAt: Date.now() - 60_000,
  startedAt: null,
  finishedAt: ['done', 'failed', 'cancelled'].includes(status) ? Date.now() - 3_600_000 : null,
  postCount: 1,
  stats: {
    total: 4,
    done: 1,
    failed: 0,
    skipped: 0,
    cancelled: 0,
    active: 0,
    bytes: 0,
    totalBytes: 0,
    partial: 0,
    ...stats,
  },
  scan: null,
  error: null,
  speed: 0,
  current: [],
  folder: DIR,
  ...more,
});

const file = (id: string, status: string, more: object = {}) => ({
  id,
  kind: 'file',
  label: `${id}.png`,
  path: `Pawchive/${id}.png`,
  target: null,
  status,
  bytes: 0,
  totalBytes: 0,
  attempts: 0,
  error: null,
  skipReason: null,
  fallback: false,
  building: false,
  service: 'patreon',
  creatorId: '48151623',
  postId: '7',
  ...more,
});

/** Opens Downloads with these jobs, which then stay as they are. */
async function queue(page: Page, jobs: object[], files?: object[]) {
  await page.addInitScript(() => {
    // The demo moves its own jobs along every quarter second.
    const every = window.setInterval.bind(window);
    window.setInterval = ((run: () => void, ms?: number) =>
      ms === 250 ? 0 : every(run, ms)) as typeof window.setInterval;
  });
  await answer(page, {
    list_jobs: { value: jobs },
    ...(files ? { job_items: { value: files } } : {}),
  });
  await open(page, '/#downloads', 'Downloads');
}

test.describe('the queue', () => {
  test.beforeEach(async ({ page }) => {
    await open(page, '/#downloads', 'Downloads');
    await expect(titles(page).first()).toBeVisible();
  });

  test('all downloads are paused and resumed together', async ({ page }) => {
    await button(page, 'Pause all').click();
    await expect(button(page, 'Resume all')).toBeVisible();
    await expect(page.locator('.page > header')).not.toContainText('/s');
    await button(page, 'Resume all').click();
    await expect(button(page, 'Resume all')).toHaveCount(0);
    expect((await calls(page, 'jobs_action_all')).map((a) => a.action)).toEqual([
      'pause',
      'resume',
    ]);
  });

  test('a command for all that fails says why', async ({ page }) => {
    await answer(page, { jobs_action_all: { fail: 'the disk is full' } });
    await button(page, 'Retry 2 failed').click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    expect(await last(page, 'jobs_action_all')).toEqual({ action: 'retry' });
  });

  test('finished downloads are cleared once, or stay when that fails', async ({ page }) => {
    const clear = button(page, 'Clear finished');
    await answer(page, { clear_finished: { fail: 'the disk is full' } });
    await clear.click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(card(page, 'Night Market')).toBeVisible();
    await usual(page, 'clear_finished');
    await clickTwice(clear);
    await expect(card(page, 'Night Market')).toHaveCount(0);
    expect(await times(page, 'clear_finished')).toBe(2);
    await expect(clear).toHaveCount(0);
  });

  test('what happens when the downloads are done is chosen', async ({ page }) => {
    const when = page.getByRole('combobox', { name: 'When done' });
    // The one that fails goes first: the demo reads its answer late.
    await answer(page, { set_when_done: { fail: 'permission denied' } });
    await when.selectOption('shutdown');
    await expect(toast(page, 'The folder does not take files.')).toBeVisible();
    await usual(page, 'set_when_done');
    await when.selectOption('sleep');
    await expect.poll(() => last(page, 'set_when_done')).toEqual({ action: 'sleep' });
  });

  test('a Linux that cannot sleep or shut down does not offer it', async ({ page }) => {
    const when = page.getByRole('combobox', { name: 'When done' });
    await expect(when.locator('option')).toHaveCount(4);
    await answer(page, { app_info: { patch: { powerControl: false } } });
    await page.reload();
    await expect(when.locator('option')).toHaveText(['Do nothing', 'Quit the app']);
  });

  test('the list shows all, the active or the finished ones', async ({ page }) => {
    await page.getByRole('radio', { name: 'Active' }).click();
    await expect(card(page, 'Night Market')).toHaveCount(0);
    await expect(page.getByRole('article')).toHaveCount(2);
    await page.getByRole('radio', { name: 'Finished' }).click();
    await expect(page.getByRole('article')).toHaveCount(3);
    // The newest of the finished ones is first.
    await expect(titles(page).first()).toHaveText(/Ink Studies|Wallpapers|Night Market/);
    await expect(card(page, 'Night Market')).toContainText('2 hours ago');
  });

  test('a download is moved in the queue', async ({ page }) => {
    const sketch = card(page, 'Spring Sketchbook');
    await answer(page, { job_action: { fail: 'the disk is full' } });
    await sketch.getByRole('button', { name: 'Move up' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await usual(page, 'job_action');
    await sketch.getByRole('button', { name: 'Move down' }).click();
    await sketch.getByRole('button', { name: 'Move up' }).click();
    await sketch.getByRole('button', { name: 'Move to the top' }).click();
    await expect
      .poll(() => calls(page, 'job_action'))
      .toEqual([
        { jobId: 'j1', action: 'up' },
        { jobId: 'j1', action: 'down' },
        { jobId: 'j1', action: 'up' },
        { jobId: 'j1', action: 'top' },
      ]);
  });

  test('its folder opens, or says it is gone', async ({ page }) => {
    const folder = card(page, 'Night Market').getByRole('button', { name: 'Open folder' });
    await answer(page, { open_path: { fail: 'missing' } });
    await folder.click();
    await expect(toast(page, 'The files were moved or deleted.')).toBeVisible();
    // Anything else says what it is: the files may well be there.
    await answer(page, { open_path: { fail: 'not-in-storage' } });
    await folder.click();
    await expect(toast(page, 'or on a memory card.')).toBeVisible();
    await usual(page, 'open_path');
    // Not being able to create it does not stop the attempt to open it.
    await answer(page, { ensure_dir: { fail: 'permission denied' } });
    await folder.click();
    await expect
      .poll(() => calls(page, 'open_path'))
      .toEqual([{ path: DIR }, { path: DIR }, { path: DIR }]);
  });
});

test('the folder opens while a download runs and once it is over', async ({ page }) => {
  const list = [job('Runs', 'running'), job('Over', 'cancelled')];
  await answer(page, { list_jobs: { value: list } });
  await open(page, '/#downloads', 'Downloads');
  for (const [n, title] of ['Runs', 'Over'].entries()) {
    await card(page, title).getByRole('button', { name: 'Open folder' }).click();
    await expect.poll(() => times(page, 'open_path')).toBe(n + 1);
  }
});

test('a list of a thousand downloads stays quick and shows more when asked', async ({ page }) => {
  const many = Array.from({ length: 1000 }, (_, n) => job(`Job ${n}`, 'queued'));
  await answer(page, { list_jobs: { value: many } });
  await open(page, '/#downloads', 'Downloads');
  await expect(titles(page)).toHaveCount(60);
  await button(page, /940/).click();
  await expect(titles(page)).toHaveCount(160);
  // A change in one of them shows, the others are not drawn again.
  await page
    .getByRole('article')
    .nth(1)
    .evaluate((el) => (el.dataset.kept = 'yes'));
  await emit(page, 'jobs', [{ ...many[0]!, title: 'First' }, ...many.slice(1)]);
  await expect(titles(page).first()).toHaveText('First');
  await expect(page.locator('[data-kept]')).toHaveCount(1);
});

test.describe('a download', () => {
  const act = (page: Page, title: string, name: string) =>
    card(page, title).getByRole('button', { name, exact: true }).click();

  test('is paused, resumed, cancelled, tried again and removed', async ({ page }) => {
    await queue(page, [
      job('Runs', 'running'),
      job('Waits', 'paused'),
      job('Failed', 'failed', { done: 0, failed: 2 }),
      job('Stopped', 'cancelled', { cancelled: 3 }),
    ]);
    await answer(page, { job_action: { value: null } });
    await act(page, 'Runs', 'Pause');
    await act(page, 'Runs', 'Cancel');
    await act(page, 'Waits', 'Resume');
    await act(page, 'Failed', 'Retry');
    await act(page, 'Stopped', 'Retry');
    await act(page, 'Stopped', 'Remove');
    await expect
      .poll(async () => (await calls(page, 'job_action')).map((a) => `${a.jobId} ${a.action}`))
      .toEqual([
        'Runs pause',
        'Runs cancel',
        'Waits resume',
        'Failed retry',
        'Stopped retry',
        'Stopped remove',
      ]);
    await answer(page, { job_action: { fail: 'the disk is full' } });
    await act(page, 'Runs', 'Pause');
    await expect(toast(page, 'The disk is full.')).toBeVisible();
  });

  test('says how it goes, and why it ended', async ({ page }) => {
    await queue(page, [
      job('First', 'resolving', { total: 0, done: 0 }, { scan: { pages: 3, posts: 120 } }),
      job(
        'Both',
        'resolving',
        { active: 1 },
        { scan: { pages: 4, posts: 200 }, speed: 2048, subtitle: 'Aster Vale', mode: 'zip' },
      ),
      job(
        'Ends soon',
        'running',
        { done: 3, active: 1, bytes: 1024, totalBytes: 3072, partial: undefined },
        { speed: 1024, current: ['a.png', 'b.png'] },
      ),
      job('', 'queued', { done: 0 }),
      job('Pages', 'done', {}, { mode: 'cbz' }),
      job('Addresses', 'done', {}, { mode: 'links' }),
      job('Mixed', 'failed', { failed: 1, done: 3 }, { error: 'timed out' }),
      job('Broken', 'failed', { failed: 4, done: 0 }),
      job('Empty', 'done', { total: 0, done: 0 }, { error: 'nothing-found' }),
      job('Stopped', 'cancelled', { total: 0, done: 0 }, { lookupLeft: true }),
    ]);
    // Stopped before it found anything: a retry goes on looking.
    await expect(card(page, 'Stopped').getByRole('button', { name: 'Retry' })).toBeVisible();
    await expect(card(page, 'Empty').getByRole('button', { name: 'Retry' })).toHaveCount(0);
    await expect(card(page, 'First')).toContainText('Page 3, 120 posts found');
    await expect(card(page, 'Both')).toContainText('still looking up posts, 200 so far');
    await expect(card(page, 'Both')).toContainText(/Aster Vale\s*\/\s*ZIP/);
    await expect(card(page, 'Pages')).toContainText(/\/\s*CBZ/);
    await expect(card(page, 'Addresses')).toContainText(/\/\s*Link list/);
    await expect(card(page, 'Ends soon')).toContainText('left');
    await expect(card(page, 'Ends soon')).toContainText(/a\.png\s*\+1/);
    await expect(card(page, 'Untitled')).toContainText('Queued');
    await expect(card(page, 'Mixed')).toContainText('Completed with errors');
    await expect(card(page, 'Mixed')).toContainText('The server took too long to answer');
    await expect(card(page, 'Broken')).toContainText('4 failed');
    await expect(card(page, 'Empty')).toContainText('No posts matched');
  });

  test('shows that something goes on while nobody knows how much', async ({ page }) => {
    await queue(page, [job('Waits', 'resolving', { total: 0 })]);
    const fill = card(page, 'Waits').locator('.progress .fill');
    const at = async () => (await fill.boundingBox())!.x;
    const first = await at();
    await expect.poll(at).not.toBe(first);
  });

  test('says how long ago it ended while it is looked at', async ({ page }) => {
    await page.clock.install();
    await queue(page, [job('Over', 'done', { done: 1 }, { finishedAt: Date.now() })]);
    const before = await card(page, 'Over').textContent();
    await page.clock.fastForward(5 * 60_000);
    await expect(card(page, 'Over')).toContainText('5 minutes ago');
    expect(before).not.toContain('5 minutes ago');
  });

  test('with files that were there says so, and fetches them again if asked', async ({ page }) => {
    await queue(page, [
      job('All there', 'done', { done: 0, skipped: 4, already: 4 }),
      job('Some there', 'done', { done: 1, skipped: 3, already: 2 }),
      job('Some gone', 'done', { done: 0, skipped: 5, already: 2 }),
    ]);
    // What the site has no more is not in the folder.
    await expect(card(page, 'Some gone')).not.toContainText('Nothing new');
    await expect(card(page, 'Some gone')).toContainText('3 skipped');
    await expect(card(page, 'All there')).toContainText('Nothing new: all 4 files');
    await expect(card(page, 'Some there')).toContainText('2 already downloaded');
    await expect(card(page, 'Some there')).toContainText('1 skipped');
    await act(page, 'All there', 'Download again');
    expect(await last(page, 'job_action')).toEqual({ jobId: 'All there', action: 'redownload' });

    // A very large one is asked about, with its size, which is known by now.
    const big = { total: 900, done: 0, skipped: 900, already: 900, totalBytes: 3 * 1024 ** 3 };
    // (The list is read anew after an action: it has to have it, too.)
    await answer(page, { list_jobs: { value: [job('Huge', 'done', big)] } });
    await emit(page, 'jobs', [job('Huge', 'done', big)]);
    const asked = page.getByRole('dialog', { name: 'A very large download' });
    const before = await times(page, 'job_action');
    await act(page, 'Huge', 'Download again');
    await expect(asked).toContainText('900 files');
    await expect(asked).toContainText('About 3.00 GB altogether.');
    await asked.getByRole('button', { name: 'Cancel' }).click();
    await expect(asked).toHaveCount(0);
    expect(await times(page, 'job_action')).toBe(before);
  });

  test('opens its files with its title, and its page in Browse', async ({ page }) => {
    const browseUrl = 'https://pawchive.pw/patreon/user/48151623';
    await queue(page, [job('Aster', 'done', {}, { browseUrl })], [file('one', 'done')]);
    await act(page, 'Aster', 'Aster');
    await expect(items(page)).toHaveCount(1);
    await act(page, 'Aster', 'Open in Browse');
    await expect(page).toHaveTitle(/^Browse/);
    await expect(page.locator('.linkbar input')).toHaveValue(browseUrl);
  });
});

test.describe('the bar above the pages', () => {
  const bar = (page: Page) => page.locator('.banner');
  const status = (more: object) => ({
    hold: null,
    whenDone: 'nothing',
    actionAt: null,
    awake: false,
    downSites: [],
    ...more,
  });

  test('counts down to what happens when done, and calls it off', async ({ page }) => {
    await queue(page, [job('Done', 'done')]);
    await expect(bar(page)).toHaveCount(0);
    await emit(page, 'queue', status({ whenDone: 'sleep', actionAt: Date.now() + 60_000 }));
    await expect(bar(page)).toContainText(/The computer sleeps in (60|5\d) s\./);
    const first = await bar(page).textContent();
    await expect(bar(page)).not.toHaveText(first!);
    // Another action chosen meanwhile is the one that is announced.
    await emit(page, 'queue', status({ whenDone: 'quit', actionAt: Date.now() - 1000 }));
    await expect(bar(page)).toContainText('The app quits in 0 s.');
    await bar(page).getByRole('button', { name: 'Cancel' }).click();
    await expect(bar(page)).toHaveCount(0);
    expect(await times(page, 'cancel_when_done')).toBe(1);
  });

  test('says why downloads wait, and leads to where that is changed', async ({ page }) => {
    await queue(page, [job('Waits', 'queued')]);
    const opensAt = new Date(2026, 0, 2, 22, 30).getTime();
    await emit(page, 'queue', status({ hold: { kind: 'schedule', opensAt } }));
    await expect(bar(page)).toContainText(/opens at 10:30\sPM/);
    await bar(page).getByRole('button', { name: 'Change' }).click();
    await expect(page).toHaveURL(/#settings\/downloads$/);
    await emit(page, 'queue', status({ hold: { kind: 'organizing' } }));
    await expect(bar(page)).toContainText('while files are being organized');
    await bar(page).getByRole('button', { name: 'Tools' }).click();
    await expect(page).toHaveTitle(/^Tools/);
    const disk = { kind: 'disk', free: 1024 ** 3, need: 5 * 1024 ** 3, folder: DIR };
    await emit(page, 'queue', status({ hold: disk }));
    await expect(bar(page)).toContainText(/only 1\.00 GB free .* \(keeping 5\.00 GB\)/);
    // With other drives free, only what goes to this one waits.
    await emit(page, 'queue', status({ hold: { ...disk, others: true } }));
    await expect(bar(page)).toContainText(`Downloads to ${DIR} wait`);
    await expect(bar(page)).toContainText('Others go on.');
    await bar(page).getByRole('button', { name: 'Change' }).click();
    await expect(page).toHaveURL(/#settings\/downloads$/);
    // Nothing waits: nothing to say.
    await emit(page, 'jobs', []);
    await expect(bar(page)).toHaveCount(0);
  });
});

test('an empty queue leads to Browse', async ({ page }) => {
  await queue(page, []);
  await expect(page.getByRole('heading', { name: 'The queue is empty' })).toBeVisible();
  await expect(button(page, 'Clear finished')).toHaveCount(0);
  await expect(button(page, 'Pause all')).toHaveCount(0);
  await expect(stat(page, 'Progress')).toHaveCount(0);
  await button(page, 'Go to Browse').click();
  await expect(page).toHaveURL(/#browse$/);
});

test('live downloads keep their order above the finished ones', async ({ page }) => {
  await queue(page, [
    job('older', 'done', {}, { createdAt: 1000 }),
    job('first', 'queued'),
    job('newer', 'cancelled', {}, { createdAt: 2000 }),
    job('second', 'paused'),
  ]);
  await expect(titles(page)).toHaveText(['first', 'second', 'newer', 'older']);
  await expect(stat(page, 'Active')).toHaveText('1');
  await expect(stat(page, 'Progress')).toHaveText('25%');
  await expect(stat(page, 'Finished')).toHaveText('2');
  await expect(button(page, 'Resume all')).toBeVisible();
});

test('with one download live there is nothing to reorder', async ({ page }) => {
  await queue(page, [job('only', 'resolving')]);
  await expect(button(page, 'Pause all')).toBeVisible();
  await expect(button(page, 'Move up')).toHaveCount(0);
});

test('the failed files of every download are saved to one list', async ({ page }) => {
  await queue(
    page,
    [
      job('one', 'failed', { failed: 1 }),
      job('other', 'failed', { failed: 1 }),
      job('fine', 'done'),
    ],
    [file('a', 'done'), file('b', 'failed', { error: 'HTTP 404' }), file('c', 'failed')],
  );
  const list = await saved(page, () => clickTwice(button(page, 'Export failed')));
  expect(list.name).toMatch(/^pawchive-failed-.*\.txt$/);
  const post = 'https://pawchive.pw/patreon/user/48151623/post/7';
  const lines = `${post}\tb.png\tHTTP 404\n${post}\tc.png\t\n`;
  expect(list.text).toBe(lines + lines);
  await expect(toast(page, 'Saved 4 failed files to the list')).toBeVisible();
  expect(await times(page, 'job_items')).toBe(2);
});

test('closing the save dialog saves no list of failed files', async ({ page }) => {
  await inApp(page);
  await queue(page, [job('odd', 'failed', { failed: 1 })], [file('b', 'failed')]);
  await clickTwice(button(page, 'Export failed'));
  await expect.poll(() => dialogs(page)).toHaveLength(1);
  await expect(button(page, 'Export failed')).toBeEnabled();
  await expect(page.locator('.toast')).toHaveCount(0);
  expect(await times(page, 'write_text_file')).toBe(0);
});

test('nothing is saved when no file is listed as failed, and a failure is told', async ({
  page,
}) => {
  await queue(page, [job('odd', 'failed', { failed: 1 })], [file('a', 'done')]);
  await button(page, 'Export failed').click();
  await expect.poll(() => times(page, 'job_items')).toBe(1);
  await expect(button(page, 'Export failed')).toBeEnabled();
  await expect(page.locator('.toast')).toHaveCount(0);
  await answer(page, { job_items: { fail: 'database is locked' } });
  await button(page, 'Export failed').click();
  await expect(toast(page, 'database is locked')).toBeVisible();
});

test.describe('the files of a download', () => {
  const FILES = [
    file('saved', 'done', { target: 'D:\\saved.png', bytes: 2_000_000, fallback: true }),
    file('lost', 'done'),
    file('moving', 'active', { bytes: 1_048_576, totalBytes: 2_097_152 }),
    file('starting', 'active', { building: true, bytes: 1_048_576 }),
    file('waiting', 'pending'),
    file('broken', 'failed', { error: 'HTTP 404' }),
    file('stopped', 'cancelled'),
    file('had', 'skipped', { skipReason: 'duplicate' }),
  ];

  test.beforeEach(async ({ page }) => {
    await queue(page, [job('mixed', 'paused', { total: 8, failed: 1 })], FILES);
    await show(page, 'mixed').click();
    await expect(items(page)).toHaveCount(8);
  });

  test('each says how it stands', async ({ page }) => {
    await expect(item(page, 'saved.png')).toContainText('1.91 MB');
    await expect(item(page, 'saved.png')).toContainText('Preview');
    await expect(item(page, 'moving.png')).toContainText('1.00 MB / 2.00 MB');
    await expect(item(page, 'moving.png').locator('.item-bar')).toBeVisible();
    await expect(item(page, 'starting.png')).toContainText('Building archive');
    await expect(item(page, 'starting.png').locator('.item-bar')).toHaveCount(0);
    await expect(item(page, 'broken.png')).toContainText('Not on the server (HTTP 404)');
    await expect(item(page, 'had.png')).toContainText('Already downloaded');
    await expect(item(page, 'waiting.png').getByRole('button')).toHaveCount(0);
  });

  test('only the failed ones can be shown', async ({ page }) => {
    await page.getByRole('radio', { name: 'Failed only' }).click();
    await expect(items(page)).toHaveCount(1);
  });

  test('a saved file is shown in its folder, or said to be gone', async ({ page }) => {
    const reveal = (label: string) =>
      item(page, label).getByRole('button', { name: 'Show in folder' });
    const gone = toast(page, 'That file is no longer where it was saved.');
    await reveal('lost.png').click();
    expect(await times(page, 'reveal_path')).toBe(0);
    // Found: nothing to say, also not once the next answers are there.
    await reveal('saved.png').click();
    await expect.poll(() => times(page, 'reveal_path')).toBe(1);
    for (const answered of [{ value: false }, { fail: 'missing' }]) {
      await answer(page, { reveal_path: answered });
      await reveal('saved.png').click();
      await expect(gone).toBeVisible();
      await gone.getByRole('button', { name: 'Close' }).click();
      await expect(gone).toHaveCount(0);
    }
    // A file that cannot be shown is not said to be gone.
    await answer(page, { reveal_path: { fail: 'no-app' } });
    await reveal('saved.png').click();
    await expect(toast(page, 'No app on this device can open this.')).toBeVisible();
    await expect(gone).toHaveCount(0);
    await toast(page, 'No app on this device').getByRole('button', { name: 'Close' }).click();
    expect(await calls(page, 'reveal_path')).toEqual(Array(4).fill({ path: 'D:\\saved.png' }));
    await expect(page.locator('.toast')).toHaveCount(0);
  });

  test('a file that failed is tried again', async ({ page }) => {
    await answer(page, { retry_item: { fail: 'the disk is full' } });
    await item(page, 'stopped.png').getByRole('button', { name: 'Retry' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await usual(page, 'retry_item');
    await item(page, 'broken.png').getByRole('button', { name: 'Retry' }).click();
    await expect.poll(async () => (await last(page, 'retry_item'))?.itemId).toBe('broken');
    expect((await last(page, 'retry_item'))?.jobId).toBe('mixed');
  });

  test('they are put away again', async ({ page }) => {
    await button(page, 'Hide items').click();
    await expect(items(page)).toHaveCount(0);
    await card(page, 'mixed').getByRole('button', { name: 'mixed', exact: true }).click();
    await expect(items(page)).toHaveCount(8);
  });
});

test('a download without files says there is nothing to show', async ({ page }) => {
  await queue(page, [job('bare', 'done', { total: 0 })], []);
  await show(page, 'bare').click();
  await expect(page.getByText('Nothing to show')).toBeVisible();
});

test('files that cannot be read say why and can be asked for again', async ({ page }) => {
  await queue(page, [job('locked', 'done')], [file('a', 'done')]);
  await answer(page, { job_items: { fail: 'database is locked' } });
  await show(page, 'locked').click();
  await expect(page.locator('.load-error')).toContainText('database is locked');
  await usual(page, 'job_items');
  await answer(page, { job_items: { value: [file('a', 'done')] } });
  await page.locator('.load-error').getByRole('button', { name: 'Retry' }).click();
  await expect(items(page)).toHaveCount(1);
});

test('a running download’s files are followed until it ends', async ({ page }) => {
  await page.clock.install();
  const running = job('live', 'running');
  await queue(page, [running], [file('a', 'active')]);
  await show(page, 'live').click();
  await expect(items(page)).toHaveClass(/active/);

  await answer(page, { job_items: { value: [file('a', 'active'), file('b', 'pending')] } });
  await page.clock.runFor(800);
  await expect(items(page)).toHaveCount(2);
  // A read that fails now keeps what is shown.
  await answer(page, { job_items: { fail: 'database is locked' } });
  await page.clock.runFor(800);
  await expect(items(page)).toHaveCount(2);
  await expect(page.locator('.load-error')).toHaveCount(0);

  await answer(page, { job_items: { value: [file('a', 'done'), file('b', 'done')] } });
  await emit(page, 'jobs', [job('live', 'done')]);
  await expect(items(page).nth(1)).toHaveClass(/done/);
  const read = await times(page, 'job_items');
  await page.clock.runFor(3000);
  expect(await times(page, 'job_items')).toBe(read);
});

test('files that arrive after their download was closed are dropped', async ({ page }) => {
  await page.clock.install();
  await queue(page, [job('gone', 'done')], [file('a', 'done')]);
  // Held still, so the files are still on their way when it is closed.
  await page.clock.pauseAt(Date.now() + 5000);
  await show(page, 'gone').click();
  await expect(page.getByText('Loading...')).toBeVisible();
  await button(page, 'Hide items').click();
  await page.clock.runFor(500);
  await expect(page.locator('.details')).toHaveCount(0);
  // Opened again, it asks anew instead of showing what came too late.
  await show(page, 'gone').click();
  await expect(page.getByText('Loading...')).toBeVisible();
  await page.clock.runFor(500);
  await expect(items(page)).toHaveCount(1);
});

test('the files of the one opened last are shown', async ({ page }) => {
  await queue(page, [job('alpha', 'done'), job('beta', 'done')], [file('a', 'done')]);
  await show(page, 'alpha').click();
  await show(page, 'beta').click();
  await expect(page.locator('.details')).toHaveCount(1);
  await expect(card(page, 'alpha').getByRole('button', { name: /^Show/ })).toBeVisible();
  await expect(card(page, 'beta').getByRole('button', { name: 'Hide items' })).toBeVisible();
  await expect(items(page)).toHaveCount(1);
});

test.describe('why files failed', () => {
  const failed = (...errors: string[]) =>
    errors.map((error, i) => file(`f${i}`, 'failed', { error }));

  async function openWith(page: Page, errors: string[]) {
    await queue(page, [job('bad', 'failed', { failed: errors.length })], failed(...errors));
    await show(page, 'bad').click();
    await expect(why(page)).toBeVisible();
  }

  test('each reason is counted and said with what helps', async ({ page }) => {
    await openWith(page, [
      'HTTP 404',
      'HTTP 404',
      'HTTP 403',
      'HTTP 503',
      'the file does not match its checksum',
    ]);
    const reasons = why(page).getByRole('listitem');
    await expect(reasons).toHaveCount(4);
    await expect(reasons.first()).toHaveText(
      /2\s*No longer on the server\.\s*Trying again will not bring it back\./,
    );
    await why(page).getByRole('button', { name: 'Retry' }).click();
    await expect.poll(() => last(page, 'job_action')).toEqual({ jobId: 'bad', action: 'retry' });
  });

  test('nothing to retry when the files cannot come back', async ({ page }) => {
    await openWith(page, ['HTTP 410', 'the key in the Mega link does not open its files']);
    await expect(why(page)).toContainText('The key in this Mega link does not open its files.');
    await expect(why(page).getByRole('button')).toHaveCount(0);
  });

  test('a file only a browser gets says so', async ({ page }) => {
    await openWith(page, ['the host gives this file only to a browser']);
    await expect(why(page)).toContainText('Try the link in your browser.');
    await expect(why(page).getByRole('button')).toHaveCount(0);
  });

  test('a used-up Mega limit explains itself', async ({ page }) => {
    await openWith(page, ["Mega's free transfer quota is used up"]);
    await expect(why(page)).toContainText('free transfer limit is used up');
    await expect(why(page).getByRole('button', { name: 'Retry' })).toBeVisible();
  });

  test('an unknown reason is shown with the way to the logs', async ({ page }) => {
    await openWith(page, ['the node said no']);
    await expect(why(page)).toContainText('the node said no');
    await expect(why(page)).toContainText('the logs say more');
    await why(page).getByRole('button', { name: 'Logs' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Logs' })).toBeVisible();
  });

  test('a failure without a message is still a problem', async ({ page }) => {
    await openWith(page, ['']);
    await expect(why(page)).toContainText('An unknown problem');
  });

  test('a broken connection leads to connection help', async ({ page }) => {
    await openWith(page, ['connection dropped']);
    await why(page).getByRole('button', { name: 'Connection help' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
    await expect(page.locator('#s-network')).toBeInViewport();
  });

  test('a full disk leads to the download folder', async ({ page }) => {
    await openWith(page, ['the disk is full']);
    await why(page).getByRole('button', { name: 'Choose a folder' }).click();
    await expect(page.locator('#s-downloads')).toBeInViewport();
    await expect(page).toHaveURL(/#settings\/downloads$/);
  });

  test('a download without failures explains nothing', async ({ page }) => {
    await queue(page, [job('good', 'done')], [file('a', 'done')]);
    await show(page, 'good').click();
    await expect(items(page)).toHaveCount(1);
    await expect(why(page)).toHaveCount(0);
  });
});

test.describe('thanks after a big download', () => {
  const thanks = (page: Page) => page.locator('.support');
  const big = [job('huge', 'done', { total: 80, done: 80 }), job('small', 'done')];

  test('is shown once dismissed never again', async ({ page }) => {
    await queue(page, big);
    await expect(thanks(page)).toContainText('Files saved: 80.');
    await thanks(page).getByRole('button', { name: "Don't show this again" }).click();
    await expect(thanks(page)).toHaveCount(0);
    await page.reload();
    await expect(titles(page)).toHaveCount(2);
    await expect.poll(() => times(page, 'library_counts')).toBeGreaterThan(0);
    await expect(thanks(page)).toHaveCount(0);
  });

  test('is kept to people who have used the app a while', async ({ page }) => {
    await answer(page, { library_counts: { patch: { history: 2 } } });
    await queue(page, big);
    await expect.poll(() => times(page, 'library_counts')).toBeGreaterThan(0);
    await expect(thanks(page)).toHaveCount(0);
  });

  test('is left out when the history cannot be counted', async ({ page }) => {
    await answer(page, { library_counts: { fail: 'database is locked' } });
    await queue(page, big);
    await expect.poll(() => times(page, 'library_counts')).toBeGreaterThan(0);
    await expect(thanks(page)).toHaveCount(0);
  });

  test('works where nothing can be remembered', async ({ page }) => {
    await page.addInitScript(() => {
      const refuse = () => {
        throw new Error('blocked');
      };
      const real = Storage.prototype.getItem;
      Storage.prototype.getItem = function (key: string) {
        return key === 'pdl.supportDismissed' ? refuse() : real.call(this, key);
      };
      Storage.prototype.setItem = refuse;
    });
    await queue(page, big);
    await thanks(page).getByRole('button', { name: "Don't show this again" }).click();
    await expect(thanks(page)).toHaveCount(0);
  });
});

test('on Android there is nothing to do when done', async ({ page }) => {
  await answer(page, { storage_access: { value: true } });
  await open(page, '/?platform=android#downloads', 'Downloads');
  await expect(page.getByRole('combobox', { name: 'When done' })).toHaveCount(0);
});

test.describe('outside links of a download', () => {
  const locked = file('locked', 'failed', {
    kind: 'link',
    label: 'Mega: mega.nz/',
    service: 'link',
    link: 'https://mega.nz/#P!demo',
    error: 'the link needs a password',
  });
  const folder = file('folder', 'failed', {
    kind: 'link',
    label: 'Mega: mega.nz/folder/a',
    error: 'HTTP 404',
    files: { total: 5, done: 2, failed: 1 },
  });
  const all = file('all', 'done', {
    kind: 'link',
    label: 'Pixeldrain: pixeldrain.com/l/a',
    files: { total: 2, done: 2, failed: 0 },
  });
  const browser = file('browser', 'skipped', {
    kind: 'browser',
    label: 'gofile.io/d/a',
    skipReason: 'browser',
    link: 'https://gofile.io/d/a',
  });
  // A direct link that turned out to be a web page.
  const webPage = file('web', 'skipped', {
    kind: 'link',
    label: 'Direct: example.org/File:Cat.jpg',
    skipReason: 'browser',
    link: 'https://example.org/wiki/File:Cat.jpg',
  });
  // One that failed without a word says nothing of a password.
  const silent = file('silent', 'failed', {
    kind: 'link',
    label: 'Mega: mega.nz/file/s',
    error: null,
  });
  const files = (page: Page) => page.getByRole('dialog', { name: 'Files' });
  const row = (page: Page, name: string) => files(page).locator('.file').filter({ hasText: name });
  const password = (page: Page) => page.getByRole('dialog', { name: 'Enter password' });

  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      const w = window as unknown as { opened: string[] };
      w.opened = [];
      window.open = (url) => (w.opened.push(String(url)), null);
    });
    await queue(
      page,
      [job('links', 'failed', { total: 4, failed: 2, skipped: 1, browser: 1 })],
      [locked, folder, all, browser, webPage, silent],
    );
  });

  test('say how many need a browser, and open them there', async ({ page }) => {
    await expect(card(page, 'links')).toContainText('1 link needs a browser');
    await expect(card(page, 'links')).not.toContainText('1 skipped');
    await show(page, 'links').click();
    await expect(item(page, 'gofile.io')).toContainText('Needs a web browser');
    await expect(
      item(page, 'mega.nz/file/s').getByRole('button', { name: 'Enter password' }),
    ).toHaveCount(0);
    await item(page, 'gofile.io').getByRole('button', { name: 'Open in your browser' }).click();
    expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toEqual([
      'https://gofile.io/d/a',
    ]);
    await item(page, 'File:Cat').getByRole('button', { name: 'Open in your browser' }).click();
    expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toContain(
      'https://example.org/wiki/File:Cat.jpg',
    );
    await expect(item(page, 'mega.nz/folder')).toContainText('2 of 5 files');
    await expect(item(page, 'pixeldrain')).toContainText('2 of 2 files');
    await expect(item(page, 'locked with a password')).toHaveCount(1);
  });

  test('list their files, each to skip or retry', async ({ page }) => {
    await show(page, 'links').click();
    const list = [
      ['done', false],
      ['active', false],
      ['waiting', false],
      ['left-out', false],
      ['left-out', true],
      ['saved', false],
      ['exists', false],
      ['failed', false],
      ['not-tried', false],
    ].map(([state, skipped], i) => ({
      id: `f${i}`,
      name: `${state}-${i}.png`,
      size: i ? 1_048_576 : null,
      state,
      error: state === 'failed' ? 'HTTP 404' : null,
      skipped,
    }));
    await answer(page, { item_files: { value: list } });
    await item(page, 'mega.nz/folder').getByRole('button', { name: 'Files' }).click();
    for (const [name, words] of [
      ['done-0', 'Done'],
      ['active-1', 'Downloading'],
      ['waiting-2', 'Waiting'],
      ['left-out-3', 'Left out'],
      ['saved-5', 'Already downloaded'],
      ['exists-6', 'A file with this name already exists'],
      ['failed-7', 'Not on the server (HTTP 404)'],
      ['not-tried-8', 'Not downloaded'],
    ])
      await expect(row(page, name!)).toContainText(words!);
    await expect(row(page, 'done-0').getByRole('button')).toHaveCount(0);
    await expect(row(page, 'left-out-3').getByRole('button')).toHaveCount(0);
    await expect(row(page, 'not-tried-8').getByRole('button')).toHaveCount(2);
    await row(page, 'active-1').getByRole('button', { name: 'Skip this file' }).click();
    await expect
      .poll(() => last(page, 'skip_file'))
      .toEqual({ jobId: 'links', itemId: 'folder', fileId: 'f1' });
    await row(page, 'left-out-4').getByRole('button', { name: 'Retry' }).click();
    await expect.poll(async () => (await last(page, 'retry_file'))?.fileId).toBe('f4');
    await answer(page, { retry_file: { fail: 'the disk is full' } });
    await row(page, 'failed-7').getByRole('button', { name: 'Retry' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    // A list that cannot be read for a moment stays as it was.
    await answer(page, { item_files: { fail: 'busy' } });
    await page.waitForTimeout(900);
    await expect(row(page, 'done-0')).toBeVisible();
    await files(page).getByRole('button', { name: 'Close' }).click();
    await expect(files(page)).toHaveCount(0);
    await answer(page, { item_files: { value: [] } });
    await item(page, 'pixeldrain').getByRole('button', { name: 'Files' }).click();
    await expect(files(page)).toContainText('Loading');
  });

  test('a locked one is opened with a typed password', async ({ page }) => {
    await show(page, 'links').click();
    const ask = item(page, 'locked with').getByRole('button', { name: 'Enter password' });
    await ask.click();
    const field = password(page).getByLabel('Password', { exact: true });
    const unlock = password(page).getByRole('button', { name: 'Unlock' });
    await expect(field).toBeFocused();
    await unlock.click();
    expect(await times(page, 'unlock_item')).toBe(0);
    await field.fill('wrong');
    await unlock.click();
    await expect(password(page).getByRole('alert')).toHaveText(
      'That password does not open the link.',
    );
    await field.fill('forest2026');
    await field.press('Enter');
    await expect(password(page)).toHaveCount(0);
    expect(await last(page, 'unlock_item')).toEqual({
      jobId: 'links',
      itemId: 'locked',
      password: 'forest2026',
    });
    // Asked again, the field is empty; closed, nothing is sent.
    await ask.click();
    await expect(field).toHaveValue('');
    await password(page).getByRole('button', { name: 'Cancel' }).click();
    await expect(password(page)).toHaveCount(0);
    expect(await times(page, 'unlock_item')).toBe(2);
  });

  test('a link by itself is listed by its address when it failed', async ({ page }) => {
    const list = await saved(page, () => button(page, 'Export failed').click());
    expect(list.text).toContain('https://mega.nz/#P!demo\tMega: mega.nz/\t');
    expect(list.text).toContain('https://pawchive.pw/patreon/user/48151623/post/7\t');
  });
});

test.describe('archives that are still packed', () => {
  const left = (why: string, part?: string) => ({ path: `${DIR}\\${why}.zip`, why, part });
  const locked = file('locked', 'done', { left: left('locked') });
  const wrong = file('wrong', 'done', { left: left('wrongPassword') });
  const missing = file('missing', 'done', { left: left('missing', 'set.part2.rar') });
  const stopped = file('stopped', 'done', { left: left('stopped') });
  const running = file('running', 'done', { unpacking: true, bytes: 40, totalBytes: 100 });
  const password = (page: Page) => page.getByRole('dialog', { name: 'Enter password' });
  const all = [locked, wrong, missing, stopped, running];

  test.beforeEach(async ({ page }) => {
    await queue(page, [job('set', 'done', { total: 5, done: 5, packed: 4 })], all);
    await show(page, 'set').click();
  });

  test('say why, and are unpacked with a password or again', async ({ page }) => {
    await expect(card(page, 'set')).toContainText('4 archives not unpacked');
    await expect(item(page, 'locked')).toContainText('Archive locked: it needs a password');
    await expect(item(page, 'wrong')).toContainText('That password did not open the archive');
    await expect(item(page, 'missing')).toContainText('Not unpacked: set.part2.rar is missing');
    await expect(item(page, 'stopped')).toContainText('Unpacking was stopped');

    await item(page, 'locked').getByRole('button', { name: 'Enter password' }).click();
    const field = password(page).getByLabel('Password', { exact: true });
    await expect(field).toBeFocused();
    await field.fill('kitty');
    await password(page).getByRole('checkbox', { name: 'Remember this password' }).click();
    await password(page).getByRole('button', { name: 'Unpack' }).click();
    await expect(password(page)).toHaveCount(0);
    expect(await last(page, 'unpack_item')).toEqual({
      jobId: 'set',
      itemId: 'locked',
      password: 'kitty',
      remember: true,
    });
    // One that did not open it can be typed again, unticked.
    await item(page, 'wrong').getByRole('button', { name: 'Enter password' }).click();
    await field.fill('other');
    await field.press('Enter');
    await expect.poll(async () => (await last(page, 'unpack_item'))?.remember).toBe(false);

    await item(page, 'missing').getByRole('button', { name: 'Unpack again' }).click();
    await expect
      .poll(() => last(page, 'unpack_item'))
      .toEqual({ jobId: 'set', itemId: 'missing', password: null, remember: false });
    await answer(page, { unpack_item: { fail: 'not-found' } });
    await item(page, 'stopped').getByRole('button', { name: 'Unpack again' }).click();
    await expect(toast(page, 'The site does not have this page.')).toBeVisible();
    await item(page, 'locked').getByRole('button', { name: 'Enter password' }).click();
    await field.fill('kitty');
    await field.press('Enter');
    await expect(password(page).getByRole('alert')).toContainText('does not have this page');
  });

  test('show how far they are, and can be stopped', async ({ page }) => {
    await expect(item(page, 'running')).toContainText('Unpacking');
    await expect(item(page, 'running')).toContainText('40 B / 100 B');
    // It is followed, although the download is over.
    const before = await times(page, 'job_items');
    await expect.poll(() => times(page, 'job_items')).toBeGreaterThan(before + 1);
    await item(page, 'running').getByRole('button', { name: 'Stop unpacking' }).click();
    await expect
      .poll(() => last(page, 'stop_unpacking'))
      .toEqual({ jobId: 'set', itemId: 'running' });
    await answer(page, { stop_unpacking: { fail: 'the disk is full' } });
    await item(page, 'running').getByRole('button', { name: 'Stop unpacking' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
  });
});
