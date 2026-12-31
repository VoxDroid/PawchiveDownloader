import { expect, test, type Page } from './test';
import { answer, calls, emit, late, menu, pick, usual } from './demo';
import { clickTwice, last, open, saved, times, toast } from './pages';

const card = (page: Page, name: string) => page.getByRole('article').filter({ hasText: name });
const names = (page: Page) => page.getByRole('article').locator('.name');
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const linkField = (page: Page) => page.getByRole('textbox', { name: 'Creator link' });
const dialog = (page: Page) => page.getByRole('dialog', { name: /^Downloads from/ });
/** Asks for a creator to be dropped, and says yes. */
const drop = async (page: Page, name: string) => {
  await card(page, name).getByRole('button', { name: 'Remove' }).click();
  const asked = page.getByRole('dialog', { name: `Stop watching ${name}?` });
  await asked.getByRole('button', { name: 'Remove' }).click();
};
const LUMEN = 'https://pawchive.pw/patreon/user/777001';

const entry = (name: string, more: object = {}) => ({
  key: `patreon:${name}`,
  service: 'patreon',
  creatorId: name,
  name,
  addedAt: 0,
  lastCheckedAt: null,
  seenIds: [],
  newPosts: [],
  error: null,
  autoDownload: false,
  ...more,
});

test('the watched creators, the one with new posts first', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveText(['Aster Vale', 'Moss and Marrow']);
  await expect(card(page, 'Aster Vale')).toContainText('2 new');
  await expect(card(page, 'Aster Vale')).toContainText('checked 30 minutes ago');
  await expect(card(page, 'Moss and Marrow')).not.toContainText(/\d new/);
  await expect(page.getByText('Checked automatically: Every 6 hours')).toBeVisible();
});

test('a creator never checked, one with a problem, and names in order', async ({ page }) => {
  await answer(page, {
    list_watch: {
      value: [
        entry('Zed'),
        entry('Amber', { error: 'not-found' }),
        entry('Mid', { newPosts: [{ id: '42', title: '', published: null, files: 1 }] }),
      ],
    },
    get_settings: { patch: { watchIntervalMinutes: 0 } },
  });
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveText(['Mid', 'Amber', 'Zed']);
  await expect(card(page, 'Zed')).toContainText('not checked yet');
  await expect(card(page, 'Amber')).toContainText('The site does not have this page.');
  await expect(page.getByText('Automatic checks are off.')).toBeVisible();
  // A post without a title is named by its number.
  await page.getByRole('button', { name: 'Show new posts' }).click();
  await expect(card(page, 'Mid').getByRole('listitem').getByRole('link')).toHaveText('42');
});

test('new posts are listed and open in Browse', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const aster = card(page, 'Aster Vale');
  await aster.getByRole('button', { name: 'Show new posts' }).click();
  await expect(aster.getByRole('listitem')).toHaveCount(2);
  await aster.getByRole('button', { name: 'Hide new posts' }).click();
  await expect(aster.getByRole('listitem')).toHaveCount(0);
  await aster.getByRole('button', { name: 'Show new posts' }).click();
  await aster.getByRole('link', { name: 'Timelapse: Harbor at Dawn' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/user/48151623/post/175580218');
});

test('a creator opens in Browse from the name or the compass', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await card(page, 'Moss and Marrow').getByRole('link', { name: 'Moss and Marrow' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await page.goBack();
  await card(page, 'Aster Vale').getByRole('button', { name: 'Open in Browse' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/patreon/user/48151623');
});

test('a creator is watched from a pasted link', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const add = button(page, 'Watch');
  await expect(add).toBeDisabled();
  await linkField(page).press('Enter');
  expect(await times(page, 'parse_links')).toBe(0);

  await linkField(page).fill(LUMEN);
  await linkField(page).press('Enter');
  // A second Enter while the first one is still being looked up does nothing.
  await linkField(page).press('Enter');
  await expect(toast(page, 'Added 1 creator')).toBeVisible();
  await expect(card(page, 'Lumen Studio')).toBeVisible();
  await expect(linkField(page)).toHaveValue('');
  expect(await calls(page, 'add_watch')).toEqual([
    { service: 'patreon', creatorId: '777001', tag: null, name: 'Lumen Studio' },
  ]);

  // Followed already: it is not looked up or added again.
  const before = await times(page, 'get_creator');
  await linkField(page).fill(LUMEN);
  await add.click();
  await expect(toast(page, 'already watched')).toBeVisible();
  await expect(linkField(page)).toHaveValue(LUMEN);
  expect(await times(page, 'get_creator')).toBe(before);
});

test('a link to a tag follows that tag, next to the creator', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await linkField(page).fill(`${LUMEN}?tag=Fan%20Art ${LUMEN} ${LUMEN}?tag=fan+art`);
  await button(page, 'Watch').click();
  await expect(toast(page, 'Added 2 creators')).toBeVisible();
  await expect(names(page)).toHaveText([
    'Aster Vale',
    'Lumen Studio',
    /^Lumen Studio #fan art$/i,
    'Moss and Marrow',
  ]);
  const tagged = card(page, '#');
  await expect(tagged.locator('.name')).toHaveAttribute('href', /777001\?tag=fan/i);
  // The list goes out and comes back with the tag.
  const list = await saved(page, () => button(page, 'Export').click());
  expect(list.text).toMatch(/777001\?tag=fan%20art\n/i);
  await tagged.getByRole('button', { name: 'Download options' }).click();
  await expect(page.getByRole('dialog', { name: /Lumen Studio #fan art/i })).toBeVisible();
  await page.keyboard.press('Escape');
  await drop(page, 'Lumen Studio #fan art');
  await expect(tagged).toHaveCount(0);
  await expect(card(page, 'Lumen Studio')).toHaveCount(1);
});

test('a link to a Discord channel follows it by its name', async ({ page }) => {
  const channels = [{ id: '11', name: 'art' }];
  const creator = { id: '9', service: 'discord@kemono', name: 'Den', channels };
  await answer(page, { get_creator: { value: { creator, watched: false, favorite: false } } });
  await open(page, '/#watchlist', 'Watchlist');
  const server = 'https://kemono.cr/discord/server/9';
  await linkField(page).fill(`${server}/11 ${server}/12`);
  await button(page, 'Watch').click();
  await expect(toast(page, 'Added 2 creators')).toBeVisible();
  const tags = (await calls(page, 'add_watch')).map((c) => c.tag);
  expect(tags).toEqual(['art', '12']);
});

test('a creator that cannot be looked up is not watched under a number', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await answer(page, { get_creator: { fail: 'HTTP 503' } });
  await linkField(page).fill(`${LUMEN} https://pawchive.pw/patreon/user/31337/post/5`);
  await button(page, 'Watch').click();
  await expect(toast(page, '2 links could not be added. First problem:')).toBeVisible();
  await expect(toast(page, 'Added')).toHaveCount(0);
  await expect(page.getByRole('article')).toHaveCount(2);
  // The link stays, to be tried again.
  await usual(page, 'get_creator');
  await linkField(page).fill(LUMEN);
  await button(page, 'Watch').click();
  await expect(page.getByRole('article')).toHaveCount(3);
});

test('Enter that ends a word of an input method adds nothing', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await linkField(page).fill(LUMEN);
  const enter = { key: 'Enter', bubbles: true, isComposing: true };
  await linkField(page).dispatchEvent('keydown', enter);
  await page.waitForTimeout(200);
  expect(await times(page, 'parse_links')).toBe(0);
});

test('a link that cannot be read or saved adds nothing', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await answer(page, { add_watch: { fail: 'the disk is full' } });
  await linkField(page).fill(LUMEN);
  await button(page, 'Watch').click();
  await expect(toast(page, '1 link could not be added: The disk is full.')).toBeVisible();
  await usual(page, 'add_watch');
  await answer(page, { parse_links: { fail: 'broken' } });
  await button(page, 'Watch').click();
  await expect(toast(page, 'broken')).toBeVisible();
  await usual(page, 'parse_links');
  await linkField(page).fill('https://example.com/');
  await button(page, 'Watch').click();
  await expect(
    toast(page, 'That is not a Pawchive, Kemono or Coomer creator or post link'),
  ).toBeVisible();
  await expect(page.getByRole('article')).toHaveCount(2);
});

test('checking says what it found, or that it could not check', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await button(page, 'Check all now').click();
  await expect(toast(page, 'No new posts')).toBeVisible();
  expect(await last(page, 'check_watch')).toEqual({ keys: null });

  await answer(page, { check_watch: { value: { checked: 1, found: 3, failed: 0 } } });
  await card(page, 'Moss and Marrow').getByRole('button', { name: 'Check now' }).click();
  await expect(toast(page, 'Found 3 new posts')).toBeVisible();
  expect(await last(page, 'check_watch')).toEqual({ keys: ['fanbox:90210'] });

  await answer(page, { check_watch: { value: { checked: 2, found: 0, failed: 2 } } });
  await button(page, 'Check all now').click();
  await expect(toast(page, 'Could not check 2 creators.')).toBeVisible();

  await answer(page, { check_watch: { fail: 'timed out' } });
  await button(page, 'Check all now').click();
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(button(page, 'Check all now')).toBeEnabled();
});

test('a check that goes on, and waits for the network, says so', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const all = button(page, 'Check all now');
  await expect(all).toBeEnabled();
  await emit(page, 'watch', { newCount: 2, checking: true });
  await expect(all).toBeDisabled();
  const queue = { hold: null, whenDone: 'nothing', actionAt: null, awake: false, downSites: [] };
  const note = page.getByRole('status').filter({ hasText: 'No connection, waiting' });
  await expect(note).toHaveCount(0);
  await emit(page, 'queue', { ...queue, offline: true });
  await note.getByRole('button', { name: 'Tools' }).click();
  await expect(page).toHaveURL(/#tools$/);
  await emit(page, 'queue', { ...queue, offline: false });
  await expect(note).toHaveCount(0);
});

test('only one check runs at a time', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await clickTwice(button(page, 'Check all now'));
  await expect(toast(page, 'No new posts')).toBeVisible();
  expect(await times(page, 'check_watch')).toBe(1);
});

test('new posts are downloaded once, however often it is pressed', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await clickTwice(button(page, 'Download 2 new posts'));
  await expect(toast(page, 'Added 2 posts to the queue')).toBeVisible();
  expect(await calls(page, 'queue_watch_new')).toEqual([{ key: 'patreon:48151623', ids: null }]);
});

test('very many new posts are asked about first', async ({ page }) => {
  const newPosts = Array.from({ length: 600 }, (_, i) => ({
    id: String(i),
    title: `Post ${i}`,
    published: null,
    files: 1,
  }));
  await answer(page, { list_watch: { value: [entry('Busy', { newPosts })] } });
  await open(page, '/#watchlist', 'Watchlist');
  const download = button(page, 'Download 600 new posts');
  await clickTwice(download);
  const asked = page.getByRole('dialog', { name: 'A very large download' });
  await expect(asked).toContainText('600 posts');
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(download).toBeEnabled();
  expect(await calls(page, 'queue_watch_new')).toEqual([]);
  await download.click();
  await asked.getByRole('button', { name: 'Download' }).click();
  await expect.poll(() => calls(page, 'queue_watch_new')).toHaveLength(1);
});

test('a download that does not start says why, or nothing when nothing was queued', async ({
  page,
}) => {
  await open(page, '/#watchlist', 'Watchlist');
  await answer(page, { queue_watch_new: { value: null } });
  await button(page, 'Download 2 new posts').click();
  await expect.poll(() => times(page, 'list_watch')).toBeGreaterThan(1);
  await expect(page.locator('.toast')).toHaveCount(0);
  await answer(page, { queue_watch_new: { fail: 'the disk is full' } });
  await button(page, 'Download 2 new posts').click();
  await expect(toast(page, 'Could not start the download: The disk is full.')).toBeVisible();
  await expect(button(page, 'Download 2 new posts')).toBeEnabled();
});

test('new posts are marked as seen, new ones downloaded by themselves, and a creator dropped', async ({
  page,
}) => {
  await open(page, '/#watchlist', 'Watchlist');
  const aster = card(page, 'Aster Vale');
  const auto = aster.getByRole('switch', { name: 'Download new posts automatically' });
  await auto.click();
  await expect
    .poll(() => calls(page, 'set_watch_auto'))
    .toEqual([{ key: 'patreon:48151623', on: true }]);
  await expect(auto).toBeChecked();
  await aster.getByRole('button', { name: 'Mark as seen' }).click();
  await expect(aster).not.toContainText('2 new');
  await aster.getByRole('button', { name: 'Remove' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'remove_watch')).toEqual([]);
  await drop(page, 'Aster Vale');
  await expect(toast(page, 'Stopped watching Aster Vale')).toBeVisible();
  await expect(names(page)).toHaveText(['Moss and Marrow']);
  await drop(page, 'Moss and Marrow');
  await expect(page.getByRole('heading', { name: 'Not watching anyone yet' })).toBeVisible();
  await expect(button(page, 'Check all now')).toBeDisabled();
  await expect(button(page, 'Export')).toBeDisabled();
});

test('a change that cannot be saved says why and shows what is kept', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const aster = card(page, 'Aster Vale');
  await answer(page, {
    set_watch_auto: { fail: 'the disk is full' },
    mark_watch_seen: { fail: 'permission denied' },
    remove_watch: { fail: 'timed out' },
  });
  const auto = aster.getByRole('switch', { name: 'Download new posts automatically' });
  await auto.click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(auto).not.toBeChecked();
  await aster.getByRole('button', { name: 'Mark as seen' }).click();
  await expect(toast(page, 'The folder does not take files.')).toBeVisible();
  await drop(page, 'Aster Vale');
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(aster).toContainText('2 new');
});

test('the list is saved as links', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const file = await saved(page, () => button(page, 'Export').click());
  expect(file.name).toMatch(/^pawchive-watchlist-.*\.txt$/);
  expect(file.text).toBe(
    'https://pawchive.pw/patreon/user/48151623\nhttps://pawchive.pw/fanbox/user/90210\n',
  );
});

test('a list of links is imported', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const button_ = button(page, 'Import');
  // The dialog closed without a file.
  await button_.click();
  await expect(button_).toBeEnabled();
  expect(await times(page, 'read_text_file')).toBe(0);

  await pick(page, 'C:\\list.txt');
  await answer(page, { read_text_file: { fail: 'not-text' } });
  await button_.click();
  await expect(toast(page, 'This file is not a text file')).toBeVisible();
  expect(await times(page, 'parse_links')).toBe(0);

  await answer(page, {
    read_text_file: {
      value: `${LUMEN}\nhttps://pawchive.pw/patreon/user/48151623\nhttps://pawchive.pw/posts?q=cat\nhttps://example.com`,
    },
  });
  await clickTwice(button_);
  await expect(toast(page, 'Added 1 creator')).toBeVisible();
  await expect(card(page, 'Lumen Studio')).toBeVisible();
  expect(await times(page, 'read_text_file')).toBe(2);

  await button_.click();
  await expect(toast(page, 'Added 0 creators')).toBeVisible();

  // Links that cannot be looked up are named, and no "0 added" beside that.
  await toast(page, 'Added 0 creators').getByRole('button').click();
  await answer(page, {
    read_text_file: { value: 'https://pawchive.pw/patreon/user/5' },
    get_creator: { fail: 'timed out' },
  });
  await button_.click();
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(toast(page, 'Added 0 creators')).toHaveCount(0);
});

test('all are not checked while one is', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const done = await late(page, 'check_watch', { value: { checked: 1, found: 0, failed: 0 } });
  await card(page, 'Moss and Marrow').getByRole('button', { name: 'Check now' }).click();
  await button(page, 'Check all now').click();
  expect(await times(page, 'check_watch')).toBe(1);
  await done();
  await expect(toast(page, 'No new posts')).toBeVisible();
});

test('one creator can be checked while all are', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const done = await late(page, 'check_watch', { value: { checked: 1, found: 0, failed: 0 } });
  await button(page, 'Check all now').click();
  await card(page, 'Moss and Marrow').getByRole('button', { name: 'Check now' }).click();
  await expect.poll(() => times(page, 'check_watch')).toBe(2);
  await done();
  await expect(toast(page, 'No new posts').first()).toBeVisible();
});

test('a list that cannot be read at first offers to try again', async ({ page }) => {
  // The app reads the list once at start too: fail only the page's own read.
  await open(page, '/#help', 'Help');
  await answer(page, { list_watch: { fail: 'database is locked' } });
  await page.locator('nav a[href="#watchlist"]').click();
  await expect(page.getByRole('heading', { name: 'Could not load this page' })).toBeVisible();
  await usual(page, 'list_watch');
  await button(page, 'Retry').click();
  await expect(names(page)).toHaveCount(2);
});

test('a creator can be followed though the list could not be read', async ({ page }) => {
  await open(page, '/#help', 'Help');
  await answer(page, { list_watch: { fail: 'database is locked' } });
  await page.locator('nav a[href="#watchlist"]').click();
  await expect(page.getByRole('heading', { name: 'Could not load this page' })).toBeVisible();
  await usual(page, 'list_watch');
  await linkField(page).fill(LUMEN);
  await button(page, 'Watch').click();
  await expect(toast(page, 'Added 1 creator')).toBeVisible();
  await expect(names(page)).toHaveCount(3);
});

test('new posts found elsewhere show at once; a failed re-read keeps the list', async ({
  page,
}) => {
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveCount(2);
  await answer(page, { list_watch: { fail: 'timed out' } });
  await emit(page, 'watch', { newCount: 5, checking: false });
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(names(page)).toHaveCount(2);
});

test('the list says it is loading', async ({ page }) => {
  await page.clock.install();
  await open(page, '/#help', 'Help');
  await page.clock.pauseAt(Date.now() + 5000);
  await page.locator('nav a[href="#watchlist"]').click();
  await expect(page.getByText('Loading...')).toBeVisible();
  await page.clock.runFor(200);
  await expect(names(page)).toHaveCount(2);
});

test.describe('download options for one creator', () => {
  const options = (page: Page, name: string) =>
    card(page, name).getByRole('button', { name: 'Download options' });

  test('a folder, format and filters of its own are saved', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await expect(options(page, 'Aster Vale')).not.toHaveAttribute('aria-pressed');
    await options(page, 'Aster Vale').click();
    await expect(dialog(page)).toHaveAccessibleName('Downloads from Aster Vale');
    const folder = dialog(page).locator('.pick');
    await expect(folder).toHaveText('Same as Settings');
    await folder.click();
    await expect(folder).toHaveText('Same as Settings');
    await pick(page, 'D:\\Aster');
    await folder.click();
    await expect(folder).toHaveText('D:\\Aster');
    await dialog(page).getByRole('button', { name: 'Use Settings' }).click();
    await expect(folder).toHaveText('Same as Settings');
    await folder.click();
    await dialog(page).getByRole('radio', { name: 'ZIP' }).click();
    await dialog(page).getByRole('switch', { name: 'Own filters for this creator' }).click();
    const words = dialog(page).getByRole('textbox', { name: 'Only posts with' });
    await words.fill('sketch');
    await words.press('Enter');
    // Settings changing underneath does not wipe what is being edited.
    await emit(page, 'settings', {});
    await expect(folder).toHaveText('D:\\Aster');
    await dialog(page).getByRole('button', { name: 'Save' }).click();
    await expect(toast(page, 'Options saved')).toBeVisible();
    await expect(dialog(page)).toHaveCount(0);
    expect(await last(page, 'set_watch_options')).toEqual({
      key: 'patreon:48151623',
      options: {
        downloadDir: 'D:\\Aster',
        mode: 'zip',
        filter: expect.objectContaining({ keywords: ['sketch'] }),
        categories: null,
      },
    });
    await expect(options(page, 'Aster Vale')).toHaveAttribute('aria-pressed', 'true');

    // Opened again, it shows what was saved.
    await options(page, 'Aster Vale').click();
    await expect(dialog(page).locator('.pick')).toHaveText('D:\\Aster');
    await expect(dialog(page).getByRole('radio', { name: 'ZIP' })).toBeChecked();
    await expect(dialog(page).getByText('sketch')).toBeVisible();
  });

  test('nothing chosen keeps to the settings', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await options(page, 'Moss and Marrow').click();
    await dialog(page).getByRole('button', { name: 'Save' }).click();
    await expect(dialog(page)).toHaveCount(0);
    expect(await last(page, 'set_watch_options')).toEqual({
      key: 'fanbox:90210',
      options: { downloadDir: null, mode: null, filter: null, categories: null },
    });
  });

  test('a creator can be kept to some kinds of files', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await options(page, 'Aster Vale').click();
    const kind = (name: string) =>
      dialog(page).getByRole('group', { name: 'Only these kinds of files' }).getByRole('button', {
        name,
      });
    await kind('Videos').click();
    await kind('Images').click();
    await kind('Archives').click();
    await kind('Archives').click();
    await expect(kind('Videos')).toHaveAttribute('aria-pressed', 'true');
    await dialog(page).getByRole('button', { name: 'Save' }).click();
    await expect(dialog(page)).toHaveCount(0);
    expect(await last(page, 'set_watch_options')).toMatchObject({
      options: { categories: ['image', 'video'] },
    });
    await options(page, 'Aster Vale').click();
    await expect(kind('Images')).toHaveAttribute('aria-pressed', 'true');
    await expect(kind('Audio')).toHaveAttribute('aria-pressed', 'false');
  });

  test('posts from a day on are taken as new again', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await options(page, 'Aster Vale').click();
    const look = dialog(page).getByRole('button', { name: 'Look' });
    await expect(look).toBeDisabled();
    await dialog(page).getByRole('button', { name: 'From this day' }).click();
    await page.getByRole('button', { name: 'Today' }).click();
    await answer(page, { check_watch_since: { value: { found: 3, more: true } } });
    const read = await times(page, 'list_watch');
    await look.click();
    await expect(toast(page, '3 posts are new again')).toBeVisible();
    await expect(toast(page, 'There are more posts since that day.')).toBeVisible();
    expect(await last(page, 'check_watch_since')).toMatchObject({ key: 'patreon:48151623' });
    await expect.poll(() => times(page, 'list_watch')).toBeGreaterThan(read);
    await answer(page, { check_watch_since: { value: { found: 0, more: false } } });
    await look.click();
    await expect(toast(page, '0 posts are new again')).toBeVisible();
    await answer(page, { check_watch_since: { fail: 'timed out' } });
    await look.click();
    await expect(toast(page, 'The server took too long to answer')).toBeVisible();
    await expect(look).toBeEnabled();
  });

  test('closing saves nothing and forgets the edits', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await options(page, 'Aster Vale').click();
    await dialog(page).getByRole('radio', { name: 'ZIP' }).click();
    await dialog(page).getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog(page)).toHaveCount(0);
    expect(await times(page, 'set_watch_options')).toBe(0);
    await options(page, 'Aster Vale').click();
    await expect(dialog(page).getByRole('radio', { name: 'Settings' })).toBeChecked();
  });

  test('options that cannot be saved stay open', async ({ page }) => {
    await answer(page, { set_watch_options: { fail: 'the disk is full' } });
    await open(page, '/#watchlist', 'Watchlist');
    await options(page, 'Aster Vale').click();
    await dialog(page).getByRole('button', { name: 'Save' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(dialog(page)).toBeVisible();
    await expect(dialog(page).getByRole('button', { name: 'Save' })).toBeEnabled();
  });

  test('on Android only a folder set elsewhere shows, to be dropped', async ({ page }) => {
    await answer(page, {
      storage_access: { value: true },
      list_watch: {
        value: [entry('Restored', { options: { downloadDir: '/sdcard/Old' } }), entry('Plain')],
      },
    });
    await open(page, '/?platform=android#watchlist', 'Watchlist');
    await options(page, 'Plain').click();
    await expect(dialog(page)).toBeVisible();
    await expect(dialog(page).locator('.pick')).toHaveCount(0);
    await dialog(page).getByRole('button', { name: 'Cancel' }).click();
    await options(page, 'Restored').click();
    await expect(dialog(page).locator('.pick')).toBeDisabled();
    await expect(dialog(page).locator('.pick')).toHaveText('/sdcard/Old');
    await dialog(page).getByRole('button', { name: 'Use Settings' }).click();
    await expect(dialog(page).locator('.pick')).toHaveCount(0);
  });
});

test('a long list can be searched, and kept to what is new', async ({ page }) => {
  const many = Array.from({ length: 9 }, (_, i) => entry(`Creator ${i + 1}`));
  many[4] = entry('Creator 5', {
    newPosts: [{ id: '42', title: 'New', published: null, files: 1 }],
  });
  await answer(page, { list_watch: { value: many } });
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveCount(9);
  const search = page.getByRole('textbox', { name: 'Search your watchlist' });
  const found = search.or(page.getByRole('searchbox', { name: 'Search your watchlist' }));
  await found.fill('creator 3');
  await expect(names(page)).toHaveText(['Creator 3']);
  await found.fill('nobody');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await found.fill('');
  await page.getByRole('button', { name: /Only with new posts/ }).click();
  await expect(names(page)).toHaveText(['Creator 5']);
});

test('a long channel name is whole on a narrow phone', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 780 });
  const channel = 'work-in-progress-sketches-and-early-access-for-supporters';
  const watched = entry("Cat's den", { service: 'discord@kemono', tag: channel });
  await answer(page, {
    storage_access: { value: true },
    list_watch: { value: [watched] },
  });
  await open(page, '/?platform=android#watchlist', 'Watchlist');
  const name = names(page);
  await expect(name).toHaveText(`Cat's den #${channel}`);
  const whole = () =>
    name.evaluate((el) => {
      const words = document.createRange();
      words.selectNodeContents(el);
      const box = el.getBoundingClientRect();
      return {
        cut: el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1,
        outside: [...words.getClientRects()].some((r) => r.right > Math.min(box.right, 360) + 1),
      };
    });
  await expect.poll(whole).toEqual({ cut: false, outside: false });
});

test('what the browser extension changes shows at once', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveCount(2);
  // (Nothing new came with it, so the count of new posts says nothing.)
  await answer(page, { list_watch: { value: [entry('Zed')] } });
  await emit(page, 'lists', null);
  await expect(names(page)).toHaveText(['Zed']);
});

test('a very long list is drawn in batches as its end comes into view', async ({ page }) => {
  const many = Array.from({ length: 130 }, (_, i) =>
    entry(`Creator ${String(i + 1).padStart(3, '0')}`),
  );
  await answer(page, { list_watch: { value: many } });
  await open(page, '/#watchlist', 'Watchlist');
  await expect(names(page)).toHaveCount(50);
  await page.getByRole('button', { name: 'Show more (80 left)' }).press('Enter');
  await expect(names(page)).toHaveCount(100);
  await page.getByRole('button', { name: /^Show more/ }).scrollIntoViewIfNeeded();
  await expect(names(page)).toHaveCount(130);
  await expect(page.getByRole('button', { name: /^Show more/ })).toHaveCount(0);
  // Every creator is found by name, drawn or not.
  await page.reload();
  await answer(page, { list_watch: { value: many } });
  await menu(page, 'help');
  await menu(page, 'watchlist');
  const search = page.getByRole('searchbox', { name: 'Search your watchlist' });
  await search.fill('creator 129');
  await expect(names(page)).toHaveText(['Creator 129']);
});

test.describe('everything new at once', () => {
  // (The dialog's button says the same, also while it fades.)
  const bar = (page: Page, name: string) => page.locator('.all-new').getByRole('button', { name });
  const all = (page: Page) => bar(page, 'Download all new');
  const seen = (page: Page) => bar(page, 'Mark all seen');
  const asked = (page: Page, name: string) => page.getByRole('dialog', { name });

  test('is downloaded or marked as seen, after asking', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await expect(page.getByText('2 new posts', { exact: true })).toBeVisible();
    await all(page).click();
    const download = asked(page, 'Download 2 new posts?');
    await expect(download).toContainText('From 1 creator.');
    await download.getByRole('button', { name: 'Cancel' }).click();
    expect(await times(page, 'queue_watch_all')).toBe(0);
    await all(page).click();
    await download.getByRole('button', { name: 'Download all new' }).click();
    await expect(toast(page, 'Added 2 posts to the queue')).toBeVisible();
    expect(await last(page, 'queue_watch_all')).toEqual({
      seen: { 'patreon:48151623': ['175580201', '175580218'] },
    });
    await seen(page).click();
    const mark = asked(page, 'Mark 2 new posts as seen?');
    await expect(mark).toContainText('Nothing is downloaded or deleted.');
    await mark.getByRole('button', { name: 'Mark all seen' }).click();
    await expect(seen(page)).toHaveCount(0);
    await expect(card(page, 'Aster Vale')).not.toContainText('2 new');
  });

  test('says when it cannot be done, or nothing was left to queue', async ({ page }) => {
    await open(page, '/#watchlist', 'Watchlist');
    await answer(page, { queue_watch_all: { value: 0 } });
    await all(page).click();
    await asked(page, 'Download 2 new posts?')
      .getByRole('button', { name: /^Download/ })
      .click();
    await expect.poll(() => times(page, 'queue_watch_all')).toBe(1);
    await expect(page.locator('.toast')).toHaveCount(0);
    await answer(page, { mark_watch_seen_all: { fail: 'the disk is full' } });
    await seen(page).click();
    await asked(page, 'Mark 2 new posts as seen?').getByRole('button', { name: /^Mark/ }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(seen(page)).toBeEnabled();
  });
});

test('single new posts are picked to download or to mark as seen', async ({ page }) => {
  await open(page, '/#watchlist', 'Watchlist');
  const aster = card(page, 'Aster Vale');
  await aster.getByRole('button', { name: 'Show new posts' }).click();
  const harbor = aster.getByRole('checkbox', { name: 'Select Timelapse: Harbor at Dawn' });
  const download = aster.getByRole('button', { name: /^Download \d+ posts?$/ });
  const mark = aster.getByRole('button', { name: 'Mark selected as seen' });
  await expect(download).toBeDisabled();
  await expect(mark).toBeDisabled();
  await aster.getByRole('button', { name: 'Select all' }).click();
  await expect(download).toHaveText('Download 2 posts');
  await aster.getByRole('button', { name: 'Select none' }).click();
  await harbor.press(' ');
  await harbor.press(' ');
  await harbor.click();
  await answer(page, { queue_watch_new: { fail: 'the disk is full' } });
  await download.click();
  await expect(toast(page, 'Could not start the download: The disk is full.')).toBeVisible();
  await answer(page, { queue_watch_new: { value: null } });
  await download.click();
  await expect.poll(() => times(page, 'queue_watch_new')).toBe(2);
  await usual(page, 'queue_watch_new');
  await harbor.click();
  await download.click();
  await expect(toast(page, 'Added 1 post to the queue')).toBeVisible();
  expect(await last(page, 'queue_watch_new')).toEqual({
    key: 'patreon:48151623',
    ids: ['175580218'],
  });
  await harbor.click();
  await answer(page, { mark_watch_seen: { fail: 'permission denied' } });
  await mark.click();
  await expect(toast(page, 'The folder does not take files.')).toBeVisible();
  await usual(page, 'mark_watch_seen');
  await mark.click();
  await expect(aster.getByRole('listitem')).toHaveCount(1);
  await expect
    .poll(() => last(page, 'mark_watch_seen'))
    .toEqual({
      key: 'patreon:48151623',
      ids: ['175580218'],
    });
});

test('a clicked notification about new posts opens the watchlist', async ({ page }) => {
  await open(page, '/#help', 'Help');
  await emit(page, 'open-watch', null);
  await expect(page).toHaveURL(/#watchlist$/);
});
