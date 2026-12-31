import { expect, test, type Page } from './test';
import { answer, calls, emit, pick, usual } from './demo';
import { last, open, times, toast } from './pages';

const rows = (page: Page) => page.getByRole('article');
const row = (page: Page, title: string) => rows(page).filter({ hasText: title });
const linkField = (page: Page) => page.getByRole('textbox', { name: 'Post or creator link' });
const add = (page: Page) => page.getByRole('button', { name: 'Add to favorites' });
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const editor = (page: Page) => page.getByRole('dialog', { name: 'Edit favorite' });

const SITE = 'https://pawchive.pw';

test.beforeEach(async ({ page }) => {
  await open(page, '/#favorites', 'Favorites');
  await expect(rows(page).first()).toBeVisible();
});

test('creators and posts are listed with what is known about them', async ({ page }) => {
  await expect(rows(page)).toHaveCount(2);
  const aster = row(page, 'Landscapes, weekly process videos');
  await expect(aster).toContainText('Creator');
  await expect(aster).toContainText('downloaded yesterday');
  const brush = row(page, 'Brush Pack v3');
  await expect(brush).toContainText('Lumen Studio');
  await expect(brush).not.toContainText('downloaded');
});

test('the list is narrowed by kind and by words', async ({ page }) => {
  await page.getByRole('radio', { name: 'Posts' }).click();
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page)).toContainText('Brush Pack v3');
  await page.getByRole('radio', { name: 'Creators' }).click();
  await expect(rows(page)).toHaveCount(1);
  await page.getByRole('radio', { name: 'All' }).click();
  const search = page.getByRole('textbox', { name: 'Search', exact: true });
  await search.fill(' weekly ');
  await expect(rows(page)).toHaveCount(1);
  await search.fill('nothing like it');
  await expect(page.getByRole('heading', { name: 'Nothing matches your search' })).toBeVisible();
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(rows(page)).toHaveCount(2);
});

test('a favorite without a creator name is found by its title or note', async ({ page }) => {
  const nameless = {
    key: 'p:patreon:1:2',
    kind: 'post',
    service: 'patreon',
    creatorId: '1',
    postId: '2',
    title: 'Sketches',
    creatorName: null,
    note: 'for inking',
    addedAt: 0,
    lastDownloadedAt: null,
  };
  await answer(page, { list_favorites: { value: [nameless] } });
  await page.reload();
  const search = page.getByRole('textbox', { name: 'Search', exact: true });
  await search.fill('inking');
  await expect(rows(page)).toHaveCount(1);
  await search.fill('null');
  await expect(rows(page)).toHaveCount(0);
});

test('a link can be added though the list could not be read', async ({ page }) => {
  await answer(page, { list_favorites: { fail: 'timed out' } });
  await page.reload();
  await expect(page.locator('.empty')).toContainText('The server took too long to answer');
  await usual(page, 'list_favorites');
  await linkField(page).fill(`${SITE}/patreon/user/777001`);
  await add(page).click();
  await expect(toast(page, 'Added 1 favorite')).toBeVisible();
  await expect(rows(page)).toHaveCount(3);
});

test('links are bookmarked, each one once', async ({ page }) => {
  await expect(add(page)).toBeDisabled();
  await linkField(page).fill(
    [
      `${SITE}/patreon/user/777001`,
      `${SITE}/fanbox/user/90210/post/175580300`,
      `${SITE}/posts?q=cats`,
      `${SITE}/patreon/user/48151623`,
    ].join(' '),
  );
  await add(page).click();
  await expect(toast(page, 'Added 2 favorites')).toBeVisible();
  await expect(linkField(page)).toHaveValue('');
  const added = await calls(page, 'add_favorite');
  expect(added.map((a) => a.input)).toEqual([
    { service: 'patreon', creatorId: '777001', title: 'Lumen Studio' },
    expect.objectContaining({ service: 'fanbox', creatorId: '90210', postId: '175580300' }),
  ]);
  await expect(rows(page)).toHaveCount(4);
});

test('without an answer of the site nothing is added under a number', async ({ page }) => {
  await answer(page, { get_post: { fail: 'timed out' }, get_creator: { fail: 'HTTP 503' } });
  await linkField(page).fill(`${SITE}/patreon/user/31337 ${SITE}/patreon/user/31337/post/999`);
  await linkField(page).press('Enter');
  await expect(toast(page, '2 links could not be added. First problem:')).toBeVisible();
  expect(await times(page, 'add_favorite')).toBe(0);
});

test('what the site does not have is kept under its number', async ({ page }) => {
  await answer(page, {
    get_post: { fail: 'not-found' },
    get_creator: { fail: 'not-found' },
  });
  await linkField(page).fill(`${SITE}/patreon/user/31337 ${SITE}/patreon/user/31337/post/999`);
  await linkField(page).press('Enter');
  await expect(toast(page, 'Added 2 favorites')).toBeVisible();
  await expect(row(page, '999')).toContainText('31337');
  expect((await calls(page, 'add_favorite')).map((a) => a.input)).toEqual([
    { service: 'patreon', creatorId: '31337', title: '31337' },
    { service: 'patreon', creatorId: '31337', postId: '999', title: '999', creatorName: null },
  ]);
});

test('a link that is there already, or none at all, adds nothing', async ({ page }) => {
  await linkField(page).fill(`${SITE}/patreon/user/48151623`);
  await add(page).click();
  await expect(toast(page, 'Those are in your favorites already.')).toBeVisible();
  await expect(linkField(page)).toHaveValue('');
  await linkField(page).fill('https://example.com/nothing');
  await add(page).click();
  await expect(
    toast(page, 'No Pawchive, Kemono or Coomer post or creator links found.'),
  ).toBeVisible();
  await expect(linkField(page)).toHaveValue('https://example.com/nothing');
  expect(await times(page, 'add_favorite')).toBe(0);

  // Sending the form with nothing in it does nothing.
  await linkField(page).fill('  ');
  await page.locator('form.add').evaluate((form: HTMLFormElement) => form.requestSubmit());
  expect(await times(page, 'parse_links')).toBe(2);
});

test('a bookmark that cannot be saved says why', async ({ page }) => {
  await answer(page, { parse_links: { fail: 'the disk is full' } });
  await linkField(page).fill(`${SITE}/patreon/user/777001`);
  await add(page).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(add(page)).toBeEnabled();
});

test('one or several are downloaded', async ({ page }) => {
  await row(page, 'Brush Pack v3').getByRole('button', { name: 'Download' }).click();
  await expect(toast(page, 'Queued 1 download')).toBeVisible();
  expect(await last(page, 'queue_favorites')).toEqual({ keys: ['p:patreon:777001:175580042'] });

  await rows(page).nth(0).getByRole('checkbox').click();
  await rows(page).nth(1).getByRole('checkbox').click();
  await expect(page.getByText('2 selected')).toBeVisible();
  await rows(page).nth(1).getByRole('checkbox').click();
  await rows(page).nth(1).getByRole('checkbox').click();
  await button(page, 'Download selected').click();
  await expect(toast(page, 'Queued 2 downloads')).toBeVisible();
  await expect(page.getByText('2 selected')).toHaveCount(0);
  await toast(page, 'Queued 2 downloads').getByRole('button', { name: 'Downloads' }).click();
  await expect(page).toHaveURL(/#downloads$/);
});

test('many whole creators at once are asked about first', async ({ page }) => {
  const creators = Array.from({ length: 11 }, (_, i) => ({
    key: `c:patreon:${i}`,
    kind: 'creator',
    service: 'patreon',
    creatorId: String(i),
    postId: null,
    title: `Creator ${i}`,
    creatorName: null,
    thumbnailUrl: null,
    note: '',
    addedAt: 1,
  }));
  await answer(page, { list_favorites: { value: creators } });
  await emit(page, 'lists', null);
  await expect(rows(page)).toHaveCount(11);
  for (const box of await rows(page).getByRole('checkbox').all()) await box.click();
  await button(page, 'Download selected').click();
  const asked = page.getByRole('dialog', { name: 'A very large download' });
  await expect(asked).toContainText('11 whole creators');
  await asked.getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'queue_favorites')).toEqual([]);
});

test('a download that does not start keeps the selection', async ({ page }) => {
  await answer(page, { queue_favorites: { fail: 'the disk is full' } });
  await rows(page).nth(0).getByRole('checkbox').click();
  await button(page, 'Download selected').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(page.getByText('1 selected')).toBeVisible();
});

test('bookmarks are removed, one or those selected', async ({ page }) => {
  await linkField(page).fill(`${SITE}/patreon/user/777001`);
  await add(page).click();
  await expect(rows(page)).toHaveCount(3);
  await answer(page, { remove_favorites: { fail: 'the disk is full' } });
  await row(page, 'Brush Pack v3').getByRole('button', { name: 'Remove' }).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(rows(page)).toHaveCount(3);
  await usual(page, 'remove_favorites');

  await rows(page).nth(0).getByRole('checkbox').click();
  await rows(page).nth(1).getByRole('checkbox').click();
  // Removing another one leaves the selection alone.
  await row(page, 'Brush Pack v3').getByRole('button', { name: 'Remove' }).click();
  await expect(rows(page)).toHaveCount(2);
  await expect(page.getByText('2 selected')).toBeVisible();
  // What the filter hides is neither counted nor removed.
  const words = page.getByRole('searchbox').or(page.getByRole('textbox', { name: /^Search/ }));
  const title = await rows(page).nth(0).locator('.title, h3').first().innerText();
  await words.first().fill(title);
  await expect(page.getByText('1 selected')).toBeVisible();
  await words.first().fill('');
  await page.locator('.bulk').getByRole('button', { name: 'Remove' }).click();
  const asked = page.getByRole('dialog', { name: 'Remove 2 favorites?' });
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(rows(page)).toHaveCount(2);
  await page.locator('.bulk').getByRole('button', { name: 'Remove' }).click();
  await asked.getByRole('button', { name: 'Remove' }).click();
  await expect(toast(page, 'Removed from favorites').first()).toBeVisible();
  await expect(page.getByRole('heading', { name: 'No favorites yet' })).toBeVisible();
  await expect(page.getByText(/selected$/)).toHaveCount(0);
  await expect(button(page, 'Export')).toBeDisabled();
});

test('a title and a note are changed; a failed save keeps the edit open', async ({ page }) => {
  const edit = row(page, 'Brush Pack v3').getByRole('button', { name: 'Edit favorite' });
  await edit.click();
  await editor(page).getByRole('button', { name: 'Cancel' }).click();
  await expect(editor(page)).toHaveCount(0);
  expect(await times(page, 'update_favorite')).toBe(0);

  await edit.click();
  await editor(page).getByRole('textbox', { name: 'Title' }).fill('Brushes');
  await editor(page).getByPlaceholder('A note for yourself').fill('for inking');
  await answer(page, { update_favorite: { fail: 'the disk is full' } });
  await editor(page).getByRole('button', { name: 'Save' }).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(editor(page).getByRole('textbox', { name: 'Title' })).toHaveValue('Brushes');
  await usual(page, 'update_favorite');
  await editor(page).getByRole('button', { name: 'Save' }).click();
  await expect(editor(page)).toHaveCount(0);
  await expect(row(page, 'Brushes')).toContainText('for inking');
});

test('a bookmark opens in Browse, a post or a creator', async ({ page }) => {
  await row(page, 'Brush Pack v3').getByRole('button', { name: 'Brush Pack v3' }).click();
  await expect(page).toHaveURL(/#browse$/);
  await expect
    .poll(async () => (await last(page, 'parse_links'))?.text)
    .toContain('/user/777001/post/175580042');
  await page.goBack();
  await row(page, 'weekly process').getByRole('button', { name: 'Open in Browse' }).click();
  await expect(page).toHaveURL(/#browse$/);
});

test('the list is saved to a file', async ({ page }) => {
  await button(page, 'Export').click();
  expect(await times(page, 'export_favorites')).toBe(0);
  await pick(page, 'C:\\favorites.txt');
  await button(page, 'Export').click();
  await expect(toast(page, 'Saved 2 favorites')).toBeVisible();
  expect(await last(page, 'export_favorites')).toEqual({ path: 'C:\\favorites.txt' });
  await answer(page, { export_favorites: { fail: 'the disk is full' } });
  await button(page, 'Export').click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
});

test('a list is loaded from a file', async ({ page }) => {
  await button(page, 'Import').click();
  expect(await times(page, 'import_favorites')).toBe(0);
  await pick(page, 'C:\\favorites.txt');
  await button(page, 'Import').click();
  await expect(toast(page, 'Added 0 favorites')).toBeVisible();
  await answer(page, { import_favorites: { value: 4 } });
  await button(page, 'Import').click();
  await expect(toast(page, 'Added 4 favorites')).toBeVisible();
  expect(await last(page, 'import_favorites')).toEqual({ path: 'C:\\favorites.txt' });
  await answer(page, { import_favorites: { fail: 'not-text' } });
  await button(page, 'Import').click();
  await expect(toast(page, 'This file is not a text file')).toBeVisible();
});

test('a list that cannot be read says why, and is tried again', async ({ page }) => {
  await answer(page, { list_favorites: { fail: 'timed out' } });
  await page.reload();
  await expect(page.locator('.empty')).toContainText('The server took too long to answer');
  await expect(rows(page)).toHaveCount(0);
  await usual(page, 'list_favorites');
  await button(page, 'Retry').click();
  await expect(rows(page)).toHaveCount(2);
  // One that was read before stays on show.
  await answer(page, { list_favorites: { fail: 'timed out' } });
  await linkField(page).fill(`${SITE}/patreon/user/777001`);
  await add(page).click();
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(rows(page)).toHaveCount(2);
});

test('favorites the browser extension adds show at once', async ({ page }) => {
  const added = {
    key: 'p:patreon:1:2',
    kind: 'post',
    service: 'patreon',
    creatorId: '1',
    postId: '2',
    title: 'From the browser',
    creatorName: null,
    note: '',
    addedAt: 0,
    lastDownloadedAt: null,
  };
  await answer(page, { list_favorites: { value: [added] } });
  await emit(page, 'lists', null);
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page)).toContainText('From the browser');
});

test('a creator is watched from the list, and a starred post watches its creator', async ({
  page,
}) => {
  const aster = row(page, 'Landscapes, weekly process videos');
  // Followed already, with new posts: stopping asks first.
  await aster.getByRole('button', { name: 'Stop watching Aster Vale' }).click();
  const asked = page.getByRole('dialog', { name: 'Stop watching Aster Vale?' });
  await asked.getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'remove_watch')).toEqual([]);
  await aster.getByRole('button', { name: 'Stop watching Aster Vale' }).click();
  await asked.getByRole('button', { name: 'Remove' }).click();
  await expect(aster.getByRole('button', { name: 'Watch Aster Vale' })).toBeVisible();
  expect(await last(page, 'remove_watch')).toEqual({ keys: ['patreon:48151623'] });
  const brush = row(page, 'Brush Pack v3');
  await brush.getByRole('button', { name: 'Watch Lumen Studio' }).click();
  await expect(toast(page, 'Watching Lumen Studio')).toBeVisible();
  await expect(brush.getByRole('button', { name: 'Stop watching Lumen Studio' })).toBeVisible();
  // Nothing of its own yet: it goes without a question.
  await brush.getByRole('button', { name: 'Stop watching Lumen Studio' }).click();
  await expect(brush.getByRole('button', { name: 'Watch Lumen Studio' })).toBeVisible();
  await answer(page, { add_watch: { fail: 'the disk is full' } });
  await brush.getByRole('button', { name: 'Watch Lumen Studio' }).click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(brush.getByRole('button', { name: 'Watch Lumen Studio' })).toBeVisible();
});

for (const [found, name] of [
  [true, 'Lumen Studio'],
  [false, '777001'],
] as const) {
  const under = found ? 'the name' : 'its number, without an answer';
  test(`a starred post without its creator name is watched under ${under}`, async ({ page }) => {
    const nameless = {
      key: 'p:patreon:777001:2',
      kind: 'post',
      service: 'patreon',
      creatorId: '777001',
      postId: '2',
      title: 'Sketches',
      creatorName: null,
      note: '',
      addedAt: 0,
      lastDownloadedAt: null,
    };
    await answer(page, {
      list_favorites: { value: [nameless] },
      ...(found ? {} : { get_creator: { fail: 'timed out' } }),
    });
    await page.reload();
    await row(page, 'Sketches').getByRole('button', { name: 'Watch 777001' }).click();
    await expect(toast(page, `Watching ${name}`)).toBeVisible();
    expect(await last(page, 'add_watch')).toMatchObject({ name });
  });
}

test('a star on a tag keeps to the tag', async ({ page }) => {
  await linkField(page).fill(`${SITE}/patreon/user/777001?tag=ink`);
  await add(page).click();
  await expect(toast(page, 'Added 1 favorite')).toBeVisible();
  expect(await last(page, 'add_favorite')).toMatchObject({
    input: { creatorId: '777001', tag: 'ink' },
  });
  const tagged = row(page, 'Posts tagged #ink');
  await expect(tagged).toContainText('Lumen Studio');
  // Found by its tag, and watched as that tag.
  await page.getByRole('textbox', { name: 'Search', exact: true }).fill('ink');
  await expect(tagged).toBeVisible();
  await tagged.getByRole('button', { name: 'Watch Lumen Studio' }).click();
  expect(await last(page, 'add_watch')).toMatchObject({ tag: 'ink' });
  // The same link again is there already.
  await linkField(page).fill(`${SITE}/patreon/user/777001?tag=Ink`);
  await add(page).click();
  await expect(toast(page, 'already')).toBeVisible();
});

test('a star on a Discord channel keeps it by its name', async ({ page }) => {
  const channels = [{ id: '11', name: 'art' }];
  const creator = { id: '9', service: 'discord@kemono', name: 'Den', channels };
  await answer(page, { get_creator: { value: { creator, watched: false, favorite: false } } });
  await linkField(page).fill('https://kemono.cr/discord/server/9/11');
  await add(page).click();
  await expect(toast(page, 'Added 1 favorite')).toBeVisible();
  expect(await last(page, 'add_favorite')).toMatchObject({ input: { tag: 'art' } });
});
