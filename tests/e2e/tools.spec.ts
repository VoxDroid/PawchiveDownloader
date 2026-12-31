import { expect, test, type Page } from './test';
import { answer, calls, late, menu, pick, usual } from './demo';
import { clickTwice, last, open, times, toast } from './pages';

const DOWNLOADS = 'C:\\Users\\you\\Downloads\\Pawchive';

const tool = (page: Page) => page.locator('section.card').filter({ hasText: 'Organize' }).first();
const button = (page: Page, name: string | RegExp) =>
  tool(page).getByRole('button', { name, exact: typeof name === 'string' });
const creators = (page: Page) => tool(page).locator('ul.creators li');
const linkField = (page: Page) => tool(page).getByRole('textbox', { name: 'Creator link' });
const running = (page: Page) => tool(page).locator('.running');
const moves = (page: Page) => tool(page).locator('.move');
const tiles = (page: Page) => tool(page).locator('.stats .value');
const confirm = (page: Page) => page.getByRole('dialog');

const status = (phase: string, more: object = {}) => ({
  phase,
  done: 0,
  total: 0,
  current: '',
  error: null,
  report: null,
  undo: null,
  ...more,
});
const report = (more: object = {}) => ({
  moved: 2,
  failed: [],
  failedCount: 0,
  undo: false,
  remembered: { files: 0, posts: 0 },
  rememberOnly: false,
  ...more,
});
const move = (n: number, more: object = {}) => ({
  from: `D:\\old\\${n}.png`,
  to: `D:/new/post ${n}/${n}.png`,
  title: `Post ${n}`,
  creator: 'Aster Vale',
  companion: false,
  numbered: false,
  ...more,
});
const plan = (more: object = {}) => ({
  source: DOWNLOADS,
  target: DOWNLOADS,
  files: 2,
  moves: [move(1, { companion: true }), move(2, { numbered: true })],
  inPlace: 5,
  duplicates: 1,
  unknown: 0,
  unknownExamples: [],
  recognised: 7,
  newFiles: 0,
  newPosts: 0,
  creators: [],
  ...more,
});

const tools = (page: Page) => open(page, '/#tools', 'Tools');

/** The organizer as the core would report it, without doing anything. */
async function reports(page: Page, state: object, more: object = {}) {
  await answer(page, { organize_status: { value: state }, ...more });
  await tools(page);
}

test('missing files are looked for in Statistics', async ({ page }) => {
  await tools(page);
  await button(page, 'Find creators').waitFor();
  await page.getByRole('button', { name: 'Open Statistics' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Statistics' })).toBeVisible();
});

const broughtAlong = (page: Page) =>
  page.locator('section.card').filter({ hasText: 'Files you brought along' });

async function android(page: Page, more: Parameters<typeof answer>[1] = {}) {
  await answer(page, { storage_access: { value: true }, ...more });
  await open(page, '/?platform=android#tools', 'Tools');
}

test('on Android files brought along are remembered, never moved', async ({ page }) => {
  await android(page);
  const card = broughtAlong(page);
  const press = (name: string) => card.getByRole('button', { name, exact: true }).click();
  await expect(card).toContainText('Nothing is moved or changed.');
  await expect(card.getByRole('button', { name: 'Change' })).toHaveCount(0);
  await expect(card).not.toContainText('Files go to');
  await press('Find creators');
  await press('Compare files');
  await expect(card.locator('.stats .value')).toHaveCount(3, { timeout: 15_000 });
  await expect(card).toContainText('files are not known to the app yet.');
  await expect(card).toContainText('48 posts will then count as downloaded.');
  await expect(card.locator('.move')).toHaveCount(0);
  await expect(card.getByRole('button', { name: /^Move/ })).toHaveCount(0);
  await press('Remember them');
  await expect(card.locator('.result .ok')).toHaveText(/^\s*Remembered \d+ files$/, {
    timeout: 15_000,
  });
  await expect(card).toContainText('48 posts now count as downloaded');
  await expect(card.getByRole('button', { name: 'Undo' })).toHaveCount(0);
  expect(await times(page, 'organize_remember')).toBe(1);
  expect(await times(page, 'organize_apply')).toBe(0);
  await press('Start over');
  await expect(card.getByRole('button', { name: 'Compare files' })).toBeEnabled();
});

test('on Android with nothing new there is nothing to remember', async ({ page }) => {
  await android(page, {
    organize_status: { value: status('ready') },
    organize_preview: { value: plan() },
  });
  const card = broughtAlong(page);
  await expect(
    card.getByRole('heading', { name: 'The app knows these files already' }),
  ).toBeVisible();
  await expect(card.getByRole('button', { name: /Remember|Move/ })).toHaveCount(0);
  await answer(page, { organize_preview: { value: plan({ recognised: 0 }) } });
  await answer(page, { organize_status: { value: status('idle') } });
  await card.getByRole('button', { name: 'Back' }).click();
  await answer(page, { organize_status: { value: status('ready') } });
  await page.reload();
  await expect(card.getByRole('heading', { name: 'No file was recognized' })).toBeVisible();
});

test('files can be remembered without being moved', async ({ page }) => {
  await reports(page, status('ready'), {
    organize_preview: { value: plan({ newFiles: 3, newPosts: 1 }) },
    organize_remember: { value: null },
  });
  await expect(tool(page)).toContainText('3 files are not known to the app yet.');
  await expect(tool(page)).toContainText('1 post will then count as downloaded.');
  await expect(button(page, /^Move 2 files$/)).toBeVisible();
  await answer(page, {
    organize_status: {
      value: status('done', {
        report: report({ moved: 0, rememberOnly: true, remembered: { files: 3, posts: 0 } }),
        // An older run can still be undone, but not from here.
        undo: { at: Date.now(), files: 2 },
      }),
    },
  });
  await button(page, 'Only remember them').click();
  await expect(tool(page).locator('.result .ok')).toHaveText(/^\s*Remembered 3 files$/);
  await expect(tool(page)).not.toContainText('count as downloaded');
  await expect(button(page, 'Undo')).toHaveCount(0);
  expect(await times(page, 'organize_remember')).toBe(1);
  expect(await times(page, 'organize_apply')).toBe(0);
});

test('with every file in place, unknown ones can still be remembered', async ({ page }) => {
  await reports(page, status('ready'), {
    organize_preview: { value: plan({ moves: [], newPosts: 2 }) },
    organize_remember: { fail: 'busy' },
  });
  await expect(
    tool(page).getByRole('heading', { name: 'Everything is already in place' }),
  ).toBeVisible();
  await expect(tool(page)).toContainText('2 posts will then count as downloaded.');
  await expect(tool(page)).not.toContainText('not known to the app yet');
  await button(page, 'Remember them').click();
  await expect(toast(page, 'The organizer is busy.')).toBeVisible();
});

test('a move says what else it remembered, and remembering shows its run', async ({ page }) => {
  await reports(page, status('done', { report: report({ remembered: { files: 4, posts: 1 } }) }));
  await expect(tool(page)).toContainText('Moved 2 files');
  await expect(tool(page)).toContainText('Remembered 4 files');
  await expect(tool(page)).toContainText('1 post now counts as downloaded');
  await answer(page, { organize_status: { value: status('remembering') } });
  await page.reload();
  await expect(running(page)).toContainText('Remembering files');
  await expect(running(page).getByRole('button', { name: 'Cancel' })).toHaveCount(0);
});

test('the creators found in the folder can be ticked and unticked', async ({ page }) => {
  await tools(page);
  await clickTwice(button(page, 'Find creators'));
  await expect(creators(page)).toHaveCount(3);
  expect(await calls(page, 'organize_find')).toEqual([{ source: null }]);
  await expect(creators(page).nth(0)).toContainText('742 files');
  await expect(creators(page).nth(0)).toContainText('patreon, Downloaded with this app');
  await expect(creators(page).nth(1)).toContainText('Found by folder name');
  await expect(tool(page)).toContainText('Folders not recognized: 5521_Old Name');
  for (const n of [0, 1, 2]) await creators(page).nth(n).getByRole('checkbox').click();
  await expect(button(page, 'Compare files')).toBeDisabled();
  await creators(page).nth(1).getByRole('checkbox').click();
  await expect(button(page, 'Compare files')).toBeEnabled();
  await button(page, 'Back').click();
  await expect(button(page, 'Find creators')).toBeVisible();
});

test('another folder can be searched, and the download folder again', async ({ page }) => {
  await tools(page);
  const folder = tool(page).locator('.folder .mono');
  await button(page, 'Change').click();
  await expect(folder).toHaveText(DOWNLOADS);
  await pick(page, 'D:\\Old art');
  await button(page, 'Change').click();
  await expect(folder).toHaveText('D:\\Old art');
  await button(page, 'Find creators').click();
  await expect(creators(page)).toHaveCount(3);
  expect(await last(page, 'organize_find')).toEqual({ source: 'D:\\Old art' });
  await button(page, 'Use the download folder').click();
  await expect(folder).toHaveText(DOWNLOADS);
  await expect(creators(page)).toHaveCount(0);
});

test('a folder that cannot be searched says why', async ({ page }) => {
  await tools(page);
  const cases: Array<[unknown, string]> = [
    ['folder-missing', 'This folder does not exist.'],
    [{ message: 'busy' }, 'The organizer is busy.'],
    ['no-creators', 'Tick at least one creator.'],
    ['nothing-to-undo', 'There is nothing to undo.'],
    ['no-plan', 'Compare the files again first.'],
    ['stale-plan', 'changed since the files were compared'],
    ['no-posts', 'These creators have no posts.'],
    ['downloads-running', 'Downloads are running.'],
    ['cancelled', 'Stopped before anything moved.'],
    ['the disk is full', 'The disk is full.'],
  ];
  for (const [error, said] of cases) {
    await answer(page, { organize_find: { fail: error } });
    await button(page, 'Find creators').click();
    await expect(toast(page, said)).toBeVisible();
    await toast(page, said).getByRole('button', { name: 'Close' }).click();
  }
});

test('a creator not recognized is added by their link', async ({ page }) => {
  await answer(page, {
    organize_find: { patch: { creators: [], unmatched: [] } },
  });
  await tools(page);
  await button(page, 'Find creators').click();
  await expect(tool(page)).toContainText('No creators were recognized in this folder.');
  await expect(tool(page)).not.toContainText('Folders not recognized');

  await linkField(page).press('Enter');
  expect(await times(page, 'parse_links')).toBe(0);
  await linkField(page).fill('https://pawchive.pw/patreon/user/1/post/2');
  await linkField(page).press('Enter');
  const refused = toast(page, "That is not a creator's link.");
  await expect(refused).toBeVisible();
  await refused.getByRole('button', { name: 'Close' }).click();
  await expect(refused).toHaveCount(0);
  await linkField(page).fill('nonsense');
  await button(page, 'Add').click();
  await expect(refused).toBeVisible();

  await linkField(page).fill('https://pawchive.pw/patreon/user/31337');
  await button(page, 'Add').click();
  await expect(creators(page)).toHaveCount(1);
  await expect(creators(page)).toContainText('31337');
  await expect(creators(page).locator('.meta')).toHaveText('patreon');
  await expect(creators(page).getByRole('checkbox')).toBeChecked();
  await expect(linkField(page)).toHaveValue('');

  // The same one again is ticked again, not listed twice.
  await creators(page).getByRole('checkbox').click();
  const before = await times(page, 'parse_links');
  await linkField(page).fill('https://pawchive.pw/patreon/user/31337');
  await linkField(page).press('Enter');
  await linkField(page).press('Enter');
  await expect(creators(page).getByRole('checkbox')).toBeChecked();
  await expect(creators(page)).toHaveCount(1);
  expect(await times(page, 'parse_links')).toBe(before + 1);

  await answer(page, { parse_links: { fail: 'the disk is full' } });
  await linkField(page).fill('https://pawchive.pw/patreon/user/5');
  await button(page, 'Add').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
});

/** All a run says on its way, however short a line stays. */
async function noted(page: Page) {
  type Noted = { noted: string };
  await page.evaluate(() => {
    const w = window as unknown as Noted;
    w.noted = '';
    const note = () => (w.noted += `${document.querySelector('.running')?.textContent ?? ''}\n`);
    const all = { childList: true, subtree: true, characterData: true };
    new MutationObserver(note).observe(document.body, all);
  });
  return () => page.evaluate(() => (window as unknown as Noted).noted);
}

test('files are compared, moved, moved back and started over', async ({ page }) => {
  // Three runs of the demo organizer, each a few seconds long.
  test.slow();
  const done = { timeout: 15_000 };
  await tools(page);
  const said = await noted(page);
  await button(page, 'Find creators').click();
  await clickTwice(button(page, 'Compare files'));
  await expect.poll(said).toContain('Reading the posts of');
  await expect.poll(said).toContain('Reading files');
  await expect(tiles(page)).not.toHaveCount(0);
  expect(await times(page, 'organize_scan')).toBe(1);
  await expect(tool(page)).toContainText(`Files go to ${DOWNLOADS}`);

  await tool(page)
    .getByRole('button', { name: /^Move \d+ files$/ })
    .click();
  await expect(confirm(page)).toContainText('Files are never overwritten');
  await expect(confirm(page)).toContainText('in their place already are remembered');
  await confirm(page).getByRole('button', { name: 'Cancel' }).click();
  expect(await times(page, 'organize_apply')).toBe(0);
  await tool(page)
    .getByRole('button', { name: /^Move \d+ files$/ })
    .click();
  await clickTwice(confirm(page).getByRole('button', { name: /^Move/ }));
  await expect.poll(said).toContain('Moving files');
  await expect(tool(page).locator('.result .ok')).toHaveText(/^\s*Moved \d+ files$/, done);
  expect(await times(page, 'organize_apply')).toBe(1);

  await button(page, 'Undo').click();
  await expect(confirm(page)).toContainText('back where they were?');
  await confirm(page).getByRole('button', { name: 'Undo' }).click();
  await expect.poll(said).toContain('Moving files back');
  await expect(tool(page).locator('.result .ok')).toHaveText(/^\s*Moved \d+ files back$/, done);
  await expect(button(page, 'Undo')).toHaveCount(0);
  // Starting over keeps the creators found, ready to compare again.
  await button(page, 'Start over').click();
  await expect(button(page, 'Compare files')).toBeEnabled();
  await expect(creators(page)).toHaveCount(3);
});

test('the plan lists each move, and can be filtered', async ({ page }) => {
  await reports(page, status('ready'), {
    organize_preview: {
      value: plan({
        unknown: 1,
        unknownExamples: ['notes.txt'],
        creators: [
          { service: 'patreon', id: '1', name: 'Aster Vale', posts: 3, error: null },
          { service: 'fanbox', id: '2', name: 'Moss', posts: 0, error: 'HTTP 503' },
        ],
      }),
    },
  });
  await expect(tiles(page)).toHaveText(['2', '5', '1', '1']);
  await expect(tool(page)).toContainText(
    'Could not read Moss: The server had a problem (HTTP 503)',
  );
  await expect(tool(page)).not.toContainText('Could not read Aster Vale');
  await expect(moves(page)).toHaveCount(2);
  await expect(moves(page).first().locator('.from .dir')).toHaveText('D:\\old\\');
  await expect(moves(page).first().locator('.from .file')).toHaveText('1.png');
  await expect(moves(page).first()).toContainText('Goes with its post');
  await expect(moves(page).nth(1)).toContainText('Name taken, numbered');

  const filter = tool(page).getByRole('textbox', { name: 'Filter files' });
  await filter.fill('old\\2');
  await expect(moves(page)).toHaveCount(1);
  await filter.fill('post 1/');
  await expect(moves(page)).toHaveCount(1);
  await filter.fill(' POST 2 ');
  await expect(moves(page)).toHaveCount(1);
  await filter.fill('nothing like it');
  await expect(tool(page).getByRole('heading', { name: 'No files match' })).toBeVisible();

  await tool(page).getByText('Show files not recognized').click();
  await expect(tool(page).getByText('notes.txt')).toBeVisible();

  // Back drops the plan and the filter with it.
  await answer(page, { organize_status: { value: status('idle') } });
  await button(page, 'Back').click();
  await expect(button(page, 'Find creators')).toBeVisible();
  expect(await times(page, 'organize_cancel')).toBe(1);
});

test('going back that fails says why and shows the plan again', async ({ page }) => {
  await reports(page, status('ready'), {
    organize_preview: { value: plan() },
    organize_cancel: { fail: 'the disk is full' },
  });
  await expect(moves(page)).toHaveCount(2);
  await button(page, 'Back').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(moves(page)).toHaveCount(2);
  expect(await times(page, 'organize_preview')).toBe(2);
});

test('going back while a link is being added leaves the start as it was', async ({ page }) => {
  await page.clock.install();
  await tools(page);
  await button(page, 'Find creators').click();
  await expect(creators(page)).toHaveCount(3);
  await linkField(page).fill('https://pawchive.pw/patreon/user/31337');
  // Held still, so the link is still being looked up when Back is pressed.
  await page.clock.pauseAt(Date.now() + 5000);
  await button(page, 'Add').click();
  await button(page, 'Back').click();
  await page.clock.runFor(500);
  await expect(button(page, 'Find creators')).toBeVisible();
  await expect(page.locator('.toast')).toHaveCount(0);
  // Looking again lists what the folder holds, without the late link.
  await button(page, 'Find creators').click();
  await page.clock.runFor(500);
  await expect(creators(page)).toHaveCount(3);
});

test('with every file in place there is nothing to move', async ({ page }) => {
  await reports(page, status('ready'), { organize_preview: { value: plan({ moves: [] }) } });
  await expect(
    tool(page).getByRole('heading', { name: 'Everything is already in place' }),
  ).toBeVisible();
  await expect(tool(page).getByRole('button', { name: /^Move \d/ })).toHaveCount(0);
});

test('files that could not be moved are named', async ({ page }) => {
  await reports(
    page,
    status('done', {
      report: report({ failed: [['D:\\a.png', 'in use']], failedCount: 3 }),
      undo: { at: Date.now(), files: 2 },
    }),
  );
  await expect(tool(page)).toContainText('Moved 2 files');
  await expect(tool(page)).toContainText('3 files could not be moved');
  await expect(tool(page).locator('.paths li')).toHaveText(/D:\\a\.png\s*in use/);
  await expect(tool(page)).toContainText('The first 1 are listed');
  await expect(button(page, 'Undo')).toBeVisible();
});

test('when all failed files are listed, no more are promised', async ({ page }) => {
  await reports(
    page,
    status('done', {
      report: report({ failed: [['D:\\a.png', 'in use']], failedCount: 1, undo: true }),
    }),
  );
  await expect(tool(page).locator('.paths li')).toHaveCount(1);
  await expect(tool(page)).not.toContainText('are listed');
});

test('the last run can be undone another day', async ({ page }) => {
  await reports(page, status('idle', { undo: { at: Date.UTC(2026, 4, 2), files: 1 } }));
  const undo = button(page, /^Undo the last run \(1 file, /);
  await undo.click();
  await expect(confirm(page)).toContainText('Move 1 file back where it was?');
  await confirm(page).getByRole('button', { name: 'Cancel' }).click();
  await expect(confirm(page)).toHaveCount(0);
  await undo.click();
  // The run was taken back elsewhere in the meantime.
  await answer(page, {
    organize_undo: { fail: 'nothing-to-undo' },
    organize_status: { value: status('idle') },
  });
  await confirm(page).getByRole('button', { name: 'Undo' }).click();
  await expect(toast(page, 'There is nothing to undo.')).toBeVisible();
  await expect(confirm(page)).toHaveCount(0);
  await expect(undo).toHaveCount(0);
});

test('a run that stopped or failed says so', async ({ page }) => {
  await reports(page, status('cancelled'));
  await expect(tool(page)).toContainText('Stopped before anything moved.');
  await answer(page, { organize_status: { value: status('failed', { error: 'no-posts' }) } });
  await tools(page);
  await page.reload();
  await expect(tool(page)).toContainText('These creators have no posts.');
  await expect(page.locator('.toast')).toHaveCount(0);
});

test('a run is followed, can be cancelled, and its failure is told', async ({ page }) => {
  await reports(page, status('posts', { current: 'Aster Vale' }));
  await expect(running(page)).toContainText('Reading the posts of Aster Vale');
  await expect(running(page)).not.toContainText(' of 0');
  await answer(page, {
    organize_status: {
      value: status('hashing', { done: 1200, total: 2000, current: 'Aster/1.png' }),
    },
  });
  await expect(running(page)).toContainText('1,200 of 2,000');
  await expect(running(page).locator('.current')).toHaveText('Aster/1.png');

  await answer(page, { organize_cancel: { fail: 'the disk is full' } });
  await button(page, 'Cancel').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await usual(page, 'organize_cancel');
  await button(page, 'Cancel').click();
  await expect.poll(() => times(page, 'organize_cancel')).toBe(2);

  // Nothing is offered to cancel once files are moving.
  await answer(page, { organize_status: { value: status('applying') } });
  await expect(running(page)).toContainText('Moving files');
  await expect(button(page, 'Cancel')).toHaveCount(0);

  await answer(page, { organize_status: { value: status('failed', { error: 'no-posts' }) } });
  await expect(toast(page, 'These creators have no posts.')).toBeVisible();
});

test('a status that cannot be read is asked for again while a run goes on', async ({ page }) => {
  await reports(page, status('posts', { current: 'Aster Vale' }));
  await expect(running(page)).toBeVisible();
  await answer(page, { organize_status: { fail: 'database is locked' } });
  await expect(toast(page, 'database is locked').first()).toBeVisible();
  await answer(page, { organize_status: { value: status('idle') } });
  await expect(button(page, 'Find creators')).toBeVisible();
});

test('a status that cannot be read at first leaves the start', async ({ page }) => {
  await answer(page, { organize_status: { fail: 'database is locked' } });
  await tools(page);
  await expect(toast(page, 'database is locked')).toBeVisible();
  await expect(button(page, 'Find creators')).toBeVisible();
});

test('a comparison that does not start, or a plan not dropped, says why', async ({ page }) => {
  await tools(page);
  await button(page, 'Find creators').click();
  await answer(page, { organize_scan: { fail: 'downloads-running' } });
  await button(page, 'Compare files').click();
  await expect(toast(page, 'Downloads are running.')).toBeVisible();
  await expect(button(page, 'Compare files')).toBeEnabled();

  await reports(page, status('done', { report: report() }), {
    organize_cancel: { fail: 'the disk is full' },
  });
  await page.reload();
  await button(page, 'Start over').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
});

test('leaving the page stops following the run', async ({ page }) => {
  await page.clock.install();
  await reports(page, status('posts', { current: 'Aster Vale' }));
  await expect(running(page)).toBeVisible();
  // Held still, and left between two looks: one has just been answered.
  await page.clock.pauseAt(Date.now() + 5000);
  const looks = await times(page, 'organize_status');
  for (let step = 0; step < 40 && (await times(page, 'organize_status')) === looks; step++) {
    await page.clock.runFor(50);
  }
  expect(await times(page, 'organize_status')).toBeGreaterThan(looks);
  await page.clock.runFor(100);
  await menu(page, 'help');
  await expect(page.getByRole('heading', { level: 1, name: 'Help' })).toBeVisible();
  const before = await times(page, 'organize_status');
  await page.clock.runFor(3000);
  expect(await times(page, 'organize_status')).toBe(before);
});

test('leaving the page while it looks at the run ends that, too', async ({ page }) => {
  await reports(page, status('posts', { current: 'Aster Vale' }));
  await expect(running(page)).toBeVisible();
  const come = await late(page, 'organize_status', { value: status('posts') });
  // Longer than it is between two looks: one of them is waiting now.
  await page.waitForTimeout(1000);
  await menu(page, 'help');
  await expect(page.getByRole('heading', { level: 1, name: 'Help' })).toBeVisible();
  await expect(running(page)).toHaveCount(0);
  await come();
  const before = await times(page, 'organize_status');
  await page.waitForTimeout(1200);
  expect(await times(page, 'organize_status')).toBe(before);
});

test.describe('reading the saved files', () => {
  const status = (patch: object) => ({
    phase: 'done',
    total: 9,
    done: 9,
    bytes: 1_000_000,
    healthy: 9,
    damaged: 0,
    damagedFiles: [],
    changed: 0,
    changedFiles: [],
    missing: 0,
    unread: 0,
    unreadFiles: [],
    ...patch,
  });
  const tool = (page: Page) => page.getByRole('region', { name: 'Are my files still healthy?' });
  const check = (page: Page) => tool(page).getByRole('button', { name: 'Check my files' });

  test('finds damaged and changed files, and downloads the damaged ones again', async ({
    page,
  }) => {
    await page.goto('/#tools');
    await check(page).click();
    await expect(tool(page).getByRole('progressbar')).toBeVisible();
    await expect(tool(page).getByText('2 damaged files')).toBeVisible({ timeout: 15_000 });
    await expect(tool(page).getByText('1 file was changed later')).toBeVisible();
    await expect(tool(page).getByText('2,214 of 2,214 files read')).toBeVisible();
    await tool(page).getByRole('button', { name: 'Show in folder' }).first().click();
    await expect.poll(async () => (await calls(page, 'reveal_path')).length).toBe(1);

    await tool(page).getByRole('button', { name: 'Download again' }).click();
    await expect(tool(page).getByText('2 damaged files')).toHaveCount(0);
    await tool(page).getByRole('button', { name: 'Open Statistics' }).click();
    await expect(page).toHaveURL(/#stats/);
    // What was found is still there on coming back.
    await page.goto('/#tools');
    await expect(tool(page).getByText('1 file was changed later')).toBeVisible();
  });

  test('can be stopped, and what failed is said', async ({ page }) => {
    await page.goto('/#tools');
    await check(page).click();
    await tool(page).getByRole('button', { name: 'Stop' }).click();
    await expect(tool(page).getByText(/Stopped after .* of 2,214 files/)).toBeVisible();
    await answer(page, { health_check: { fail: 'broken' } });
    await check(page).click();
    await expect(page.locator('.toast').filter({ hasText: 'broken' })).toBeVisible();
    await answer(page, { health_status: { fail: 'no answer' } });
    await check(page).click();
    await expect(page.locator('.toast').filter({ hasText: 'no answer' })).toBeVisible();
  });

  test('says that all is well, or that there is nothing yet', async ({ page }) => {
    await answer(page, { health_status: { value: status({}) } });
    await page.goto('/#tools');
    await expect(tool(page).getByText('All 9 files are as they were saved.')).toBeVisible();
    const none = { total: 0, done: 0, healthy: 0 };
    // Just begun: how many there are is not known yet.
    await answer(page, { health_status: { value: status({ ...none, phase: 'reading' }) } });
    await check(page).click();
    await expect(tool(page).getByRole('progressbar')).toHaveAttribute('aria-valuenow', '0');
    await answer(page, { health_status: { value: status(none) } });
    await expect(tool(page).getByText('There are no files to read yet.')).toBeVisible();
  });

  test('files that are in use are named, and stay as they are', async ({ page }) => {
    const found = status({
      healthy: 0,
      damaged: 5,
      damagedFiles: ['C:/a.png', 'C:/b.png'],
      unread: 1,
      unreadFiles: ['C:/c.png'],
    });
    await answer(page, {
      health_status: { value: found },
      health_repair: { value: { again: 0, left: 5 } },
      reveal_path: { fail: 'not there' },
    });
    await page.goto('/#tools');
    await expect(tool(page).getByText('and 3 more')).toBeVisible();
    await expect(tool(page).getByText('1 file could not be read')).toBeVisible();
    await tool(page).getByRole('button', { name: 'Show in folder' }).first().click();
    await expect(page.locator('.toast').filter({ hasText: 'not there' })).toBeVisible();
    await tool(page).getByRole('button', { name: 'Download again' }).click();
    await expect(page.locator('.toast').filter({ hasText: '5 files were left' })).toBeVisible();
    // What can be downloaded again leads to the downloads.
    await answer(page, { health_repair: { value: { again: 2, left: 0 } } });
    await tool(page).getByRole('button', { name: 'Download again' }).click();
    await page.locator('.toast').getByRole('button', { name: 'Downloads' }).click();
    await expect(page).toHaveTitle(/^Downloads/);
  });
});

test.describe('moving to another site', () => {
  const tool = (page: Page) => page.getByRole('region', { name: 'Move to another site' });
  const look = (page: Page) => tool(page).getByRole('button', { name: 'See who can move' });
  const toast = (page: Page, text: string) => page.locator('.toast').filter({ hasText: text });

  test('says who can move, and moves them when told to', async ({ page }) => {
    const found = { ready: ['Aster Vale', 'Cedar'], already: ['Birch'], missing: ['Dune', 'Elm'] };
    await answer(page, { move_creators: { value: found } });
    await page.goto('/#tools');
    await look(page).click();
    await expect(tool(page).getByText('2 creators can move')).toBeVisible();
    await expect(tool(page).getByText('Aster Vale, Cedar')).toBeVisible();
    await expect(tool(page).getByText('1 creator is on your lists for both sites')).toBeVisible();
    await expect(tool(page).getByText('2 creators are not on Pawchive and stay')).toBeVisible();
    await tool(page).getByRole('button', { name: 'Move to Pawchive' }).click();
    await expect(toast(page, '2 creators moved to Pawchive')).toBeVisible();
    await expect(tool(page).getByText('Aster Vale, Cedar')).toHaveCount(0);
    const way = { from: 'kemono', to: 'pawchive' };
    expect(await calls(page, 'move_creators')).toEqual([
      { ...way, apply: false },
      { ...way, apply: true },
    ]);
  });

  test('works the other way round, and says when there is nobody', async ({ page }) => {
    await page.goto('/#tools');
    await look(page).click();
    await expect(
      tool(page).getByText(
        'You follow no creators on Kemono and have none in your favorites there.',
      ),
    ).toBeVisible();
    await tool(page).getByText('Pawchive to Kemono').click();
    await expect(tool(page).getByText('no creators on Kemono')).toHaveCount(0);
    await look(page).click();
    await tool(page).getByRole('button', { name: 'Move to Kemono' }).click();
    await expect(toast(page, 'moved to Kemono')).toBeVisible();
    await answer(page, { move_creators: { fail: 'broken' } });
    await look(page).click();
    await expect(toast(page, 'broken')).toBeVisible();
  });

  test('an answer for the other direction is not shown', async ({ page }) => {
    await page.goto('/#tools');
    const value = { ready: ['Late'], already: [], missing: [] };
    const come = await late(page, 'move_creators', { value });
    await look(page).click();
    await tool(page).getByText('Pawchive to Kemono').click();
    await come();
    await expect(look(page)).toBeEnabled();
    await expect(tool(page).getByText('Late')).toHaveCount(0);
  });
});

test.describe('unpacking archives', () => {
  const box = (page: Page) => page.getByRole('region', { name: 'Unpack archives' });
  const rows = (page: Page) => box(page).locator('li');
  const row = (page: Page, name: string) => rows(page).filter({ hasText: name });
  const start = (page: Page) => box(page).getByRole('button', { name: /^Unpack \d+ archives?$/ });
  const press = (page: Page, name: string) =>
    box(page).getByRole('button', { name, exact: true }).click();
  const found = (id: number, name: string, more: object = {}) => ({
    id,
    name,
    path: `D:\\packs\\${name}`,
    size: 1_048_576,
    parts: 1,
    locked: false,
    damaged: false,
    unpacked: false,
    missing: null,
    step: 'listed',
    why: null,
    kept: false,
    ...more,
  });
  const state = (phase: string, archives: object[] = [], more: object = {}) => ({
    phase,
    archives,
    done: 0,
    total: 0,
    more: false,
    ...more,
  });

  test('the download folder is looked through and the chosen ones unpacked', async ({ page }) => {
    await open(page, '/#tools', 'Tools');
    await press(page, 'Look in the download folder');
    await expect(rows(page)).toHaveCount(5);
    expect(await last(page, 'unpack_find')).toEqual({ paths: [] });
    await expect(row(page, 'sketch-pack')).toContainText('3 parts');
    await expect(row(page, 'sketch-pack')).toContainText('Locked');
    await expect(row(page, 'brushes')).toContainText('brushes.7z.003 is missing');
    await expect(row(page, 'torn')).toContainText('Damaged');
    await expect(row(page, 'old-set')).toContainText('Unpacked before');
    // Nothing is chosen yet, and what cannot be unpacked cannot be chosen.
    await expect(start(page)).toBeDisabled();
    await expect(row(page, 'torn').getByRole('checkbox')).toHaveCount(0);
    await expect(row(page, 'brushes').getByRole('checkbox')).toHaveCount(0);
    await press(page, 'Select all ready ones');
    await expect(start(page)).toHaveText('Unpack 2 archives');
    await press(page, 'Select none');
    await expect(start(page)).toBeDisabled();
    await row(page, 'forest').getByRole('checkbox').click();
    await row(page, 'sketch-pack').getByRole('checkbox').press('Space');
    await row(page, 'old-set').getByRole('checkbox').click();
    await row(page, 'old-set').getByRole('checkbox').click();
    await box(page).getByLabel('Password for locked archives').fill('forest2026');
    await box(page).getByRole('checkbox', { name: 'Remember this password' }).click();
    await box(page).getByRole('radio', { name: 'Move to the Recycle Bin' }).click();
    await start(page).click();
    await expect(row(page, 'forest')).toContainText('Unpacked', { timeout: 10_000 });
    await expect(row(page, 'sketch-pack')).toContainText('Unpacked', { timeout: 10_000 });
    expect(await last(page, 'unpack_start')).toEqual({
      ids: [0, 1],
      password: 'forest2026',
      remember: true,
      recycle: true,
    });
    // Done, they are not chosen any more.
    await expect(start(page)).toBeDisabled();
  });

  test('a folder or files are chosen, and the run can be stopped', async ({ page }) => {
    await open(page, '/#tools', 'Tools');
    await pick(page, null);
    await press(page, 'Choose folder');
    await press(page, 'Choose files');
    expect(await times(page, 'unpack_find')).toBe(0);
    await pick(page, 'D:\\packs');
    await press(page, 'Choose folder');
    await expect.poll(() => last(page, 'unpack_find')).toEqual({ paths: ['D:\\packs'] });
    await pick(page, 'D:\\packs\\a.zip|D:\\packs\\b.zip');
    await press(page, 'Choose files');
    await expect
      .poll(() => last(page, 'unpack_find'))
      .toEqual({ paths: ['D:\\packs\\a.zip', 'D:\\packs\\b.zip'] });
    // Chosen files are ticked at once.
    await expect(start(page)).toHaveText('Unpack 2 archives');
    const running = state(
      'working',
      [
        found(0, 'a.zip', { step: 'unpacking' }),
        found(1, 'b.zip', { step: 'waiting' }),
        found(2, 'c.zip', { step: 'done', kept: true }),
        found(3, 'd.zip', { step: 'failed', why: 'noRoom' }),
        found(4, 'e.zip', { step: 'failed', why: 'missing', missing: 'e.z01' }),
      ],
      { done: 1, total: 4, more: true },
    );
    await answer(page, { unpack_start: { value: null }, unpack_status: { value: running } });
    await start(page).click();
    await expect(row(page, 'a.zip')).toContainText('Unpacking');
    await expect(row(page, 'a.zip').getByRole('progressbar')).toHaveAttribute(
      'aria-valuenow',
      '25',
    );
    await expect(row(page, 'b.zip')).toContainText('Waiting');
    await expect(row(page, 'c.zip')).toContainText('could not go to the Recycle Bin');
    await expect(row(page, 'd.zip')).toContainText('not enough room');
    await expect(row(page, 'e.zip')).toContainText('e.z01 is missing');
    await expect(box(page)).toContainText('There are more.');
    await expect(box(page).getByRole('button', { name: 'Select none' })).toHaveCount(0);
    await usual(page, 'unpack_status');
    await press(page, 'Stop');
    await expect.poll(() => times(page, 'unpack_stop')).toBe(1);
  });

  test('looking, finding nothing and failures are said', async ({ page }) => {
    await answer(page, { unpack_status: { value: state('looking') } });
    await open(page, '/#tools', 'Tools');
    await expect(box(page)).toContainText('Looking for archives');
    await expect(box(page).getByRole('button', { name: 'Choose folder' })).toBeDisabled();
    await answer(page, { unpack_status: { value: state('ready') } });
    await expect(box(page)).toContainText('No archives found.');
    await answer(page, { unpack_find: { fail: 'folder-missing' } });
    await press(page, 'Look in the download folder');
    await expect(toast(page, 'That folder cannot be reached.')).toBeVisible();
    await answer(page, { unpack_find: { fail: 'unpack-busy' } });
    await press(page, 'Look in the download folder');
    await expect(toast(page, 'Archives are being looked for')).toBeVisible();
  });

  test('a status that cannot be read is asked for again while it works', async ({ page }) => {
    const working = state('working', [found(0, 'a.zip', { step: 'unpacking' })]);
    await answer(page, { unpack_status: { value: working } });
    await open(page, '/#tools', 'Tools');
    await expect(row(page, 'a.zip')).toContainText('Unpacking');
    await answer(page, { unpack_status: { fail: 'the disk is full' } });
    await expect(toast(page, 'The disk is full.').first()).toBeVisible();
    await answer(page, {
      unpack_status: { value: state('ready', [found(0, 'a.zip', { step: 'done' })]) },
    });
    await expect(row(page, 'a.zip')).toContainText('Unpacked');
    // Leaving the page ends the following.
    await answer(page, { unpack_status: { value: working } });
    await press(page, 'Look in the download folder');
    await expect(row(page, 'a.zip')).toContainText('Unpacking');
    await menu(page, 'downloads');
    const asked = await times(page, 'unpack_status');
    await page.waitForTimeout(900);
    expect(await times(page, 'unpack_status')).toBeLessThanOrEqual(asked + 1);
  });

  test('leaving while the status is on its way ends it, too', async ({ page }) => {
    const working = state('working', [found(0, 'a.zip', { step: 'unpacking' })]);
    await answer(page, { unpack_status: { value: working } });
    await open(page, '/#tools', 'Tools');
    await expect(row(page, 'a.zip')).toContainText('Unpacking');
    const come = await late(page, 'unpack_status', { value: working });
    await page.waitForTimeout(600);
    await menu(page, 'downloads');
    const asked = await times(page, 'unpack_status');
    await come();
    await page.waitForTimeout(900);
    expect(await times(page, 'unpack_status')).toBe(asked);
  });

  test('on Android a folder is typed, and nothing goes to a Recycle Bin', async ({ page }) => {
    await answer(page, { storage_access: { value: true } });
    await open(page, '/?platform=android#tools', 'Tools');
    await expect(box(page).getByRole('button', { name: 'Choose files' })).toHaveCount(0);
    await press(page, 'Another folder');
    const dialog = page.getByRole('dialog', { name: 'Another folder' });
    const field = dialog.getByRole('textbox', { name: 'Another folder' });
    await field.fill('/storage/emulated/0/Packs');
    await field.press('Enter');
    await expect
      .poll(() => last(page, 'unpack_find'))
      .toEqual({ paths: ['/storage/emulated/0/Packs'] });
    await expect(rows(page)).toHaveCount(5);
    await expect(box(page).getByRole('radio')).toHaveCount(0);
    await press(page, 'Another folder');
    await field.fill('  ');
    await dialog.getByRole('button', { name: 'Choose folder' }).click();
    await press(page, 'Another folder');
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog).toHaveCount(0);
    expect(await times(page, 'unpack_find')).toBe(1);
  });
});
