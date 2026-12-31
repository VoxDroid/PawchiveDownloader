import { expect, test, type Page } from './test';
import { answer, calls, emit, late, pick, usual, menu } from './demo';
import { clickTwice } from './pages';
import { DEFAULT_SETTINGS } from '../../src/lib/types';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const PNG =
  'data:image/svg+xml;utf8,<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 30"><rect width="40" height="30" fill="teal"/></svg>';
const GONE = 'data:image/png;base64,AAAA';

type Row = Record<string, unknown>;
const file = (index: number, category = 'image', patch: Row = {}): Row => ({
  index,
  role: 'attachment',
  name: `${category}-${index}.x`,
  ext: 'x',
  hash: `h${index}`,
  path: `/h${index}`,
  url: PNG,
  thumbnailUrl: PNG,
  previewOnly: false,
  category,
  ...patch,
});
const post = (id: string, title: string, day: string | null, files: Row[], patch: Row = {}) => ({
  id,
  service: 'patreon',
  creatorId: '48151623',
  title,
  contentHtml: '',
  published: day && `2026-11-${day}T08:00:00`,
  added: null,
  edited: null,
  tags: [],
  files,
  url: `${CREATOR}/post/${id}`,
  nextId: null,
  prevId: null,
  links: [],
  passwords: [],
  ...patch,
});
const POSTS = [
  post('501', 'Alpha', '05', [file(1), file(2, 'video', { thumbnailUrl: null })]),
  post('502', 'Bravo', '04', [file(1, 'archive', { thumbnailUrl: null })]),
  post('503', 'Charlie', '03', []),
  post('504', 'Delta', '02', [file(1, 'image', { previewOnly: true, url: null })]),
  post('505', '', null, [file(1, 'image', { thumbnailUrl: GONE }), file(2), file(3)]),
];
const page5 = (patch: Row = {}) => ({
  value: { posts: POSTS, downloaded: ['502'], seen: ['501'], full: false, ...patch },
});

type Answers = Parameters<typeof answer>[1];
async function show(page: Page, answers: Answers = {}, settings: Row = {}) {
  await page.clock.setFixedTime(new Date(2026, 10, 18, 12));
  await answer(page, {
    get_creator_posts: page5(),
    get_settings: { patch: { postView: 'list', detailsPanel: false, ...settings } },
    ...answers,
  });
  await page.goto('/');
  await page.locator('.linkbar input').fill(CREATOR);
  await page.locator('.linkbar input').press('Enter');
  await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
}

const row = (page: Page, title: string) => page.getByRole('option').filter({ hasText: title });
const toast = (page: Page, words: string | RegExp) =>
  page.locator('.toast').filter({ hasText: words });
const go = (page: Page) => page.locator('footer.bar .go button');
/** The filters over the posts fold away behind their button. */
const filters = (page: Page) =>
  page.locator('.toolbar').getByRole('button', { name: 'Filters' }).first();
/** The choices most people never need, unfolded. */
const more = (page: Page) =>
  page.locator('footer.bar').getByRole('button', { name: 'More options' }).click();
const chip = (page: Page, name: string) =>
  page.locator('.filters').getByRole('button', { name, exact: false });
const queued = async (page: Page) =>
  (await calls(page, 'create_job')).map((c) => c.request as Row & { options: Row });

/** Keeps the addresses opened outside the app. */
const catchOpened = (page: Page) =>
  page.addInitScript(() => {
    const w = window as unknown as { opened: string[] };
    w.opened = [];
    window.open = (url) => (w.opened.push(String(url)), null);
  });
const opened = (page: Page) =>
  page.evaluate(() => (window as unknown as { opened: string[] }).opened);

test.describe('a creator', () => {
  test('is watched, kept as a favorite and opened on the site', async ({ page }) => {
    await catchOpened(page);
    await show(page, { get_creator: { patch: { watched: false, favorite: false } } });
    const hero = page.locator('.hero-actions');
    await hero.getByRole('button', { name: 'Watch', exact: true }).click();
    // With new posts waiting, stopping asks first.
    await hero.getByRole('button', { name: 'Watching' }).click();
    const asked = page.getByRole('dialog');
    await asked.getByRole('button', { name: 'Remove' }).click();
    await expect(hero.getByRole('button', { name: 'Watch', exact: true })).toBeVisible();
    await hero.getByRole('button', { name: 'Add to favorites' }).click();
    await hero.getByRole('button', { name: 'Remove from favorites' }).click();
    // It has a note: that is asked about, too.
    await asked.getByRole('button', { name: 'Remove' }).click();
    await expect(hero.getByRole('button', { name: 'Add to favorites' })).toBeVisible();
    expect(await calls(page, 'remove_watch')).toHaveLength(1);
    expect(await calls(page, 'remove_favorites')).toEqual([{ keys: ['c:patreon:48151623'] }]);
    await hero.getByRole('button', { name: 'Open on pawchive.pw' }).click();
    expect(await opened(page)).toEqual([CREATOR]);

    // What fails changes nothing and says so.
    await answer(page, { add_watch: { fail: 'timed out' }, add_favorite: { fail: 'timed out' } });
    for (const name of ['Watch', 'Add to favorites']) {
      await hero.getByRole('button', { name, exact: true }).click();
      await page.locator('.toast.error .close').click();
      await expect(page.locator('.toast.error')).toHaveCount(0);
    }
    await expect(hero.getByRole('button', { name: 'Watch', exact: true })).toBeVisible();
    await expect(hero.getByRole('button', { name: 'Add to favorites' })).toBeVisible();
  });

  test('marks its posts anew on coming back and when a download ends', async ({ page }) => {
    const key = (id: string) => `patreon:48151623:${id}`;
    const marks = (downloaded: string[], seen: string[] = []) => ({
      value: { downloaded: downloaded.map(key), seen: seen.map(key), known: [] },
    });
    const ended = (id: string) => ({
      id,
      title: id,
      status: 'done',
      finishedAt: 1,
      stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0 },
      speed: 0,
      current: [],
    });
    const asked = () => calls(page, 'post_marks');
    const saved = (title: string) => row(page, title).locator('.badge.ok');
    const read = (title: string) => row(page, title).locator('.seen-dot');
    await show(page, { list_jobs: { value: [] }, post_marks: marks([]) });
    await expect(saved('Bravo')).toBeVisible();
    await expect(read('Charlie')).toHaveCount(0);

    // Back from a post: it was opened, and its files were saved meanwhile.
    await row(page, 'Charlie').dblclick();
    await expect(page.locator('article.post')).toBeVisible();
    await answer(page, { post_marks: marks(['503'], ['504']) });
    await page.keyboard.press('Alt+ArrowLeft');
    await expect(saved('Charlie')).toBeVisible();
    await expect(read('Charlie')).toBeVisible();
    await expect(read('Delta')).toBeVisible();
    await expect(read('Alpha')).toBeVisible();
    // A file that is gone takes the mark with it.
    await expect(saved('Bravo')).toHaveCount(0);
    expect((await asked()).at(-1)).toEqual({
      keys: ['501', '502', '503', '504', '505'].map(key),
      hashes: [],
    });

    // A download that ends while the list is on show.
    await answer(page, { post_marks: marks(['503', '504']) });
    await emit(page, 'jobs', [ended('a')]);
    await expect(saved('Delta')).toBeVisible();

    // While another page is open nothing is asked; coming back asks.
    await menu(page, 'downloads');
    await expect(page).toHaveTitle(/^Downloads/);
    const before = (await asked()).length;
    await answer(page, { post_marks: marks([]) });
    await emit(page, 'jobs', [ended('a'), ended('b')]);
    await menu(page, 'browse');
    await expect(saved('Delta')).toHaveCount(0);
    expect(await asked()).toHaveLength(before + 1);
    // Without an answer the marks stay as they are.
    await answer(page, { post_marks: marks(['501']) });
    await emit(page, 'jobs', [ended('c')]);
    await expect(saved('Alpha')).toBeVisible();
    await answer(page, { post_marks: { fail: 'gone' } });
    await emit(page, 'jobs', [ended('d')]);
    await expect.poll(async () => (await asked()).length).toBe(before + 3);
    await expect(saved('Alpha')).toBeVisible();

    // What hides the saved posts stays in reach when none is saved any more.
    await filters(page).click();
    const hide = chip(page, 'Hide downloaded posts');
    await hide.click();
    await expect(row(page, 'Alpha')).toHaveCount(0);
    await answer(page, { post_marks: marks([]) });
    await emit(page, 'jobs', [ended('e')]);
    await expect(row(page, 'Alpha')).toBeVisible();
    await hide.click();
    await expect(hide).toHaveCount(0);
  });

  test('has no marks to ask for without posts', async ({ page }) => {
    await show(page, {
      list_jobs: { value: [] },
      get_creator_posts: page5({ posts: [], downloaded: [] }),
    });
    await expect(page.getByText('No posts here')).toBeVisible();
    await menu(page, 'downloads');
    await menu(page, 'browse');
    await expect(page.getByText('No posts here')).toBeVisible();
    expect(await calls(page, 'post_marks')).toEqual([]);
  });

  test('leads to the accounts it has elsewhere', async ({ page }) => {
    await show(page);
    await page.locator('.link-chip').click();
    await expect(page.locator('.view:not([hidden]) .hero h2')).not.toHaveText('Aster Vale');
  });

  test('shows without its banner, dates, counts and other accounts', async ({ page }) => {
    await show(page, {
      get_creator: {
        patch: {
          creator: {
            id: '48151623',
            service: 'patreon',
            name: 'Aster Vale',
            publicId: null,
            url: CREATOR,
            iconUrl: GONE,
            bannerUrl: GONE,
            updated: null,
            postCount: null,
          },
        },
      },
      get_linked_accounts: { fail: 'gone' },
    });
    await expect(page.locator('.banner')).toHaveCSS('opacity', '0');
    await expect(page.locator('.hero')).not.toContainText('updated');
    await expect(page.locator('.linked')).toHaveCount(0);
  });

  test('says how many posts there are without a date of the last one', async ({ page }) => {
    await show(page, {
      get_creator: {
        patch: {
          creator: {
            id: '48151623',
            service: 'patreon',
            name: 'Aster Vale',
            publicId: null,
            url: CREATOR,
            iconUrl: GONE,
            bannerUrl: GONE,
            updated: null,
            postCount: 7,
          },
        },
      },
    });
    await expect(page.locator('.hero')).toContainText('7 posts');
  });

  test('that cannot be loaded can be tried again', async ({ page }) => {
    await answer(page, { get_creator: { fail: 'no connection' } });
    await page.goto('/');
    await page.locator('.linkbar input').fill(CREATOR);
    await page.locator('.linkbar input').press('Enter');
    await expect(page.getByText('Could not load this creator')).toBeVisible();
    await usual(page, 'get_creator');
    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
  });
});

test.describe('its posts', () => {
  test('are filtered by title, number, files, date and what is downloaded', async ({ page }) => {
    await show(page);
    const posts = page.getByRole('option');
    await expect(posts).toHaveCount(5);
    await filters(page).click();
    const words = page.getByRole('textbox', { name: 'Filter by title or ID' });
    await words.fill('ALPH');
    await expect(posts).toHaveCount(1);
    await words.fill('503');
    await expect(posts).toHaveText([/Charlie/]);
    await words.fill('nothing like it');
    await expect(page.getByText('No posts match these filters')).toBeVisible();
    await go(page).click();
    await expect(toast(page, 'No posts match these filters')).toBeVisible();
    await words.fill('');
    await chip(page, 'Only posts with files').click();
    await expect(posts).toHaveCount(4);
    await chip(page, 'Hide downloaded posts').click();
    await expect(posts).toHaveCount(3);
    await expect(go(page)).toHaveText(/Download matching posts/);
    await go(page).click();
    await expect(toast(page, /Queued 3 posts|3 posts/)).toBeVisible();
    expect((await queued(page))[0]).toMatchObject({
      kind: 'creator',
      postIds: ['501', '504', '505'],
      since: null,
      until: null,
    });
  });

  test('are all downloaded, or only between two dates', async ({ page }) => {
    await show(page);
    await expect(go(page)).toHaveText(/Download all 214 posts/);
    await go(page).click();
    await expect.poll(async () => (await queued(page)).length).toBe(1);
    const [first] = await queued(page);
    expect(first).toMatchObject({ query: null, since: null, until: null });
    expect(first?.postIds).toBeUndefined();

    await filters(page).click();
    const day = async (label: string, name: string) => {
      await page.locator('.range').getByRole('button', { name: label }).click();
      await page.getByRole('dialog').getByRole('button', { name }).click();
    };
    await day('From', 'November 3, 2026');
    await expect(page.getByRole('option')).toHaveCount(4);
    await day('To', 'November 4, 2026');
    await expect(page.getByRole('option')).toHaveCount(3);
    await go(page).click();
    await expect.poll(async () => (await queued(page)).length).toBe(2);
    expect((await queued(page))[1]).toMatchObject({
      since: '2026-11-03T00:00:00',
      until: '2026-11-04T23:59:59',
    });
  });

  test('are picked one by one, in a row, or all', async ({ page }) => {
    await show(page);
    await row(page, 'Alpha').click();
    await row(page, 'Charlie').click({ modifiers: ['Shift'] });
    await expect(go(page)).toHaveText(/Download 3 posts/);
    await expect(page.locator('footer.bar .summary')).toHaveText('3 files');
    // Upwards, and off again.
    await row(page, 'Delta').click();
    await row(page, 'Bravo').click({ modifiers: ['Shift'] });
    await expect(go(page)).toHaveText(/Download 1 post\s*$/);
    // The last one clicked is filtered out: Shift is then a plain click.
    await row(page, 'Alpha').click();
    await row(page, 'Alpha').click();
    const words = page.getByRole('textbox', { name: 'Filter by title or ID' });
    await filters(page).click();
    await words.fill('delta');
    await expect(page.getByRole('option')).toHaveCount(1);
    await row(page, 'Delta').click({ modifiers: ['Shift'] });
    await words.fill('');
    await expect(go(page)).toHaveText(/Download 2 posts/);
    await page.getByRole('button', { name: 'Select all' }).click();
    await expect(go(page)).toHaveText(/Download 5 posts/);
    await page.getByRole('button', { name: 'Select none' }).click();
    await expect(go(page)).toHaveText(/Download all 214 posts/);
    await row(page, 'Bravo').click();
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ postIds: ['502'] }]);
    // Once queued nothing stays picked; what fails to queue does.
    await expect(go(page)).toHaveText(/Download all 214 posts/);
    await answer(page, { create_job: { fail: 'disk full' } });
    await row(page, 'Alpha').click();
    await go(page).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await expect(go(page)).toHaveText(/Download 1 post\s*$/);
  });

  test('stay picked through a search, and a search with nothing says so', async ({ page }) => {
    await show(page);
    await row(page, 'Alpha').click();
    const search = page.getByRole('textbox', { name: "Search this creator's posts" });
    await answer(page, { get_creator_posts: page5({ posts: [POSTS[1]] }) });
    await search.fill('bravo');
    await search.press('Enter');
    await expect(page.getByRole('option')).toHaveCount(1);
    await row(page, 'Bravo').click();
    await expect(go(page)).toHaveText(/Download 2 posts/);
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ postIds: ['501', '502'], query: null }]);
    // Everything the search finds, said as that.
    await go(page).click();
    await expect(toast(page, 'Queued the matching posts from Aster Vale')).toBeVisible();
    expect((await queued(page))[1]).toMatchObject({ query: 'bravo' });
    await answer(page, { get_creator_posts: page5({ posts: [] }) });
    await search.fill('zebra');
    await search.press('Enter');
    await expect(page.getByRole('option')).toHaveCount(0);
  });

  for (const view of ['list', 'table', 'grid'] as const) {
    test(`are picked and opened as a ${view} with the mouse and the keys`, async ({ page }) => {
      await show(page, {}, { postView: view });
      const at = (n: number) => page.getByRole('option').nth(n);
      await expect(page.getByRole('option')).toHaveCount(5);
      await at(0).focus();
      await page.keyboard.press('Space');
      await expect(at(0)).toHaveAttribute('aria-selected', 'true');
      await page.keyboard.press('x');
      await page.keyboard.press('Control+ArrowDown');
      await expect(at(0)).toBeFocused();
      const [next, back] = view === 'grid' ? ['ArrowRight', 'ArrowLeft'] : ['ArrowDown', 'ArrowUp'];
      await page.keyboard.press(next);
      await expect(at(1)).toBeFocused();
      await page.keyboard.press(back);
      await page.keyboard.press(back);
      await expect(at(0)).toBeFocused();

      // The button in it opens the post and does not pick it.
      const title = page.getByRole('heading', { level: 2 });
      const back2 = () => page.keyboard.press('Alt+ArrowLeft');
      const open = at(1).getByRole('button', { name: 'Open post' });
      await open.focus();
      await page.keyboard.press('ArrowDown');
      await page.keyboard.press('Enter');
      await expect(page.locator('.view:not([hidden]) article.post')).toBeVisible();
      await back2();
      await expect(at(1)).toHaveAttribute('aria-selected', 'false');
      await at(1).hover();
      await open.click();
      await expect(page.locator('.view:not([hidden]) article.post')).toBeVisible();
      await back2();
      await at(2).press('Enter');
      await expect(page.locator('.view:not([hidden]) article.post')).toBeVisible();
      await back2();
      await at(2).dblclick();
      await expect(page.locator('.view:not([hidden]) article.post')).toBeVisible();
      await expect(title.last()).toBeVisible();
    });
  }

  test('are sorted by the heads of the table, which a narrow window has no room for', async ({
    page,
  }) => {
    await show(page, {}, { postView: 'table' });
    const head = (name: RegExp) => page.locator('.head').getByRole('button', { name });
    const first = page.getByRole('option').first();
    await head(/^Files/).click();
    const once = await first.textContent();
    await head(/^Files, /).click();
    await expect(first).not.toHaveText(once as string);
    await head(/^Files, /).click();
    await expect(first).toContainText('Alpha');
    await head(/^Posted/).click();
    await expect(head(/^Posted, (ascending|descending)$/)).toBeVisible();
    await page.setViewportSize({ width: 420, height: 800 });
    await expect(page.locator('.head')).toHaveCount(0);
    await expect(page.getByRole('option').first()).toBeVisible();
  });

  test('says it is loading until the first posts are there', async ({ page }) => {
    await page.goto('/');
    const box = page.locator('.linkbar input');
    await expect(box).toBeVisible();
    const come = await late(page, 'get_creator_posts', page5({ posts: [] }));
    await box.fill(CREATOR);
    await box.press('Enter');
    const posts = page.locator('.posts');
    await expect(posts).toContainText('Loading');
    await expect(posts).not.toContainText('No posts here');
    await come();
    await expect(posts).toContainText('No posts here');
    await expect(posts).not.toContainText('Loading');
  });

  test('load page by page, all at once, and stop when told', async ({ page }) => {
    await show(page, { get_creator_posts: page5({ full: undefined }) });
    await expect(page.getByText('All 5 posts loaded')).toBeVisible();
    // The demo's own posts: more than one page.
    await usual(page, 'get_creator_posts');
    const search = page.getByRole('textbox', { name: "Search this creator's posts" });
    await search.press('Enter');
    const loaded = page.locator('.more .count');
    await expect(loaded).toHaveText('50 of 214 loaded');
    await filters(page).click();
    await page.getByRole('textbox', { name: 'Filter by title or ID' }).fill('fog');
    await expect(page.getByText('apply to the posts loaded so far')).toBeVisible();
    await page.getByRole('textbox', { name: 'Filter by title or ID' }).fill('');
    await page.getByRole('button', { name: 'Load 50 more' }).click();
    await expect(loaded).toHaveText('100 of 214 loaded');
    await answer(page, { get_creator_posts: page5({ full: true }) });
    await search.fill('fog');
    await search.press('Enter');
    await expect(loaded).toHaveText('5 posts loaded so far');
    await page.getByRole('button', { name: 'Load all' }).click();
    await expect(page.getByText('Loading posts, 5 so far')).toBeVisible();
    await page.getByRole('button', { name: 'Stop', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Load all' })).toBeVisible();
    // What was searched for is what is downloaded.
    await expect(go(page)).toHaveText(/Download matching posts/);
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ query: 'fog' }]);
    await page.getByRole('button', { name: 'Load 50 more' }).click();
    // The site stops answering: the posts there stay, and it says so.
    await answer(page, { get_creator_posts: { fail: 'timed out' } });
    await page.getByRole('button', { name: 'Load all' }).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await expect(loaded).toHaveText('5 posts loaded so far');
  });

  test('show even when the site sends one twice, and stay in sight when filtered', async ({
    page,
  }) => {
    const many = Array.from({ length: 120 }, (_, i) =>
      post(String(600 + (i === 1 ? 0 : i)), `Row ${i}`, '05', []),
    );
    await show(page, { get_creator_posts: page5({ posts: many }) });
    await expect(row(page, 'Row 1').first()).toBeVisible();
    const list = page.locator('main');
    await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
    await expect(row(page, 'Row 119')).toBeInViewport();
    await list.evaluate((el) => (el.scrollTop = 0));
    await filters(page).click();
    await page.getByRole('textbox', { name: 'Filter by title or ID' }).fill('Row 7');
    await expect(row(page, 'Row 79')).toBeVisible();
  });

  test('of the last search win over an answer that comes late', async ({ page }) => {
    await show(page);
    const search = page.getByRole('textbox', { name: "Search this creator's posts" });
    await search.fill('one');
    // Both before the first can answer.
    await page.evaluate(() => {
      const form = document.querySelector<HTMLFormElement>('form.search')!;
      form.requestSubmit();
      form.requestSubmit();
    });
    await expect(page.locator('.more .count')).toHaveCount(0);
    await expect(page.getByText('All 5 posts loaded')).toBeVisible();
    await answer(page, { get_creator_posts: { fail: 'timed out' } });
    await page.evaluate(() => {
      const form = document.querySelector<HTMLFormElement>('form.search')!;
      form.requestSubmit();
      form.requestSubmit();
    });
    await expect(page.locator('.toast.error')).toHaveCount(1);
  });

  test('fold their filters behind a button in a narrow window', async ({ page }) => {
    await page.setViewportSize({ width: 420, height: 800 });
    await show(page);
    const toggle = filters(page);
    await toggle.click();
    await chip(page, 'Only posts with files').click();
    await expect(toggle).toContainText('1');
    await page.locator('.range').getByRole('button', { name: 'From' }).click();
    await page.getByRole('dialog').getByRole('button', { name: 'November 3, 2026' }).click();
    await page.locator('.range').getByRole('button', { name: 'To' }).click();
    await page.getByRole('dialog').getByRole('button', { name: 'November 4, 2026' }).click();
    await expect(toggle).toContainText('2');
    await toggle.click();
    // The options of the bar fold too.
    const options = page.locator('footer.bar .toggle');
    await options.click();
    await expect(options).toHaveAttribute('aria-expanded', 'true');
    await options.click();
    await expect(options).toHaveAttribute('aria-expanded', 'false');
  });
});

test('the post picked last shows large beside the others', async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  await show(page, {}, { detailsPanel: true });
  const side = page.getByRole('complementary', { name: 'Details' });
  await expect(side).toContainText('Alpha');
  await expect(side).toContainText('Click the posts you want');
  await expect(side.locator('img')).toBeVisible();
  await row(page, 'Bravo').click();
  await expect(side).toContainText('Bravo');
  await expect(side).toContainText('1 post picked');
  await expect(side.locator('.picture svg')).toBeVisible();
  await row(page, 'Charlie').click();
  await expect(side).toContainText('0 files');
  // No title, no date, and a picture that is gone.
  await row(page, '3 files').click();
  await expect(side.locator('strong').first()).toHaveText('Untitled');
  await expect(side.locator('.picture svg')).toBeVisible();
  await side.getByRole('button', { name: 'Open post' }).click();
  await expect(page.locator('.view:not([hidden]) article.post')).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await filters(page).click();
  await page.getByRole('textbox', { name: 'Filter by title or ID' }).fill('nothing like it');
  await page.getByRole('button', { name: 'Select none' }).click();
  await expect(side).toBeVisible();
});

test.describe('the download bar', () => {
  test('sends the choices made in it', async ({ page }) => {
    await show(page);
    const bar = page.locator('footer.bar');
    await more(page);
    await bar.getByRole('radio', { name: 'ZIP archive' }).click();
    for (const name of ['Save post text', 'Skip files I already have', 'Outside links'])
      await bar.getByRole('checkbox', { name }).or(bar.getByText(name)).first().click();
    const folder = bar.locator('.folder').last();
    await pick(page, null);
    const before = await folder.textContent();
    await folder.click();
    await expect(folder).toHaveText(before as string);
    await pick(page, 'D:/a very long folder name/that does not fit/into the bar');
    await folder.click();
    await expect(folder).toContainText('...');
    await bar.getByRole('button', { name: 'File filters' }).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog).toContainText('Post rules apply');
    const add = async (name: string, word: string) => {
      await dialog.getByRole('textbox', { name }).fill(word);
      await dialog.getByRole('textbox', { name }).press('Enter');
    };
    await add('Only posts with', 'fog');
    // One word or all of them is a question for several words only.
    const match = dialog.getByRole('radiogroup', { name: 'How many of the words' });
    await expect(match).toHaveCount(0);
    await add('Only posts with', 'sea');
    await match.getByRole('radio', { name: 'All of them' }).click();
    await expect(dialog.getByPlaceholder('All of these words')).toBeVisible();
    await dialog.getByRole('button', { name: 'Apply' }).click();
    await expect(bar.locator('.word .count')).toHaveText('2');
    // Folded away, what differs from usual is still said.
    await bar.getByRole('button', { name: 'More options' }).click();
    await expect(bar.locator('.set')).toContainText('ZIP archive, ');
    await expect(bar.locator('.set')).toContainText('File filters');
    await expect(bar.locator('.set')).toContainText('...');
    await bar.getByRole('button', { name: 'More options' }).click();
    await go(page).click();
    await expect.poll(async () => (await queued(page)).length).toBe(1);
    const [{ options }] = (await queued(page)) as [{ options: Row }];
    expect(options).toMatchObject({
      mode: 'zip',
      downloadDir: 'D:/a very long folder name/that does not fit/into the bar',
      filter: { keywords: ['fog', 'sea'], allKeywords: true },
    });
    // Back to the rules of Settings.
    await bar.getByRole('button', { name: 'File filters' }).click();
    await dialog.getByRole('button', { name: 'Use the settings again' }).click();
    await dialog.getByRole('button', { name: 'Apply' }).click();
    await expect(bar.locator('.word .count')).toHaveCount(0);
  });

  test('a list of the file links is saved instead of the files', async ({ page }) => {
    await show(page);
    await more(page);
    const bar = page.locator('footer.bar');
    await expect(bar.getByText('Saves a text file with the address')).toHaveCount(0);
    await bar.getByRole('radio', { name: 'Link list' }).click();
    await expect(bar.getByText('Saves a text file with the address')).toBeVisible();
    await bar.getByRole('radio', { name: 'Comic book' }).click();
    await expect(bar.getByText('One comic book file (CBZ) for each post')).toBeVisible();
    await bar.getByRole('radio', { name: 'Link list' }).click();
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ options: { mode: 'links' } }]);
  });

  test('follows a default changed in Settings, and keeps the choices made', async ({ page }) => {
    await show(page);
    const bar = page.locator('footer.bar');
    await more(page);
    const settings = DEFAULT_SETTINGS;
    const box = (name: string) => bar.getByRole('checkbox', { name });
    const saveText = await box('Save post text').getAttribute('aria-checked');
    await emit(page, 'settings', {
      ...settings,
      downloadMode: 'thumbnails',
      saveContent: saveText === 'true' ? 'none' : 'txt',
      skipDownloaded: !settings.skipDownloaded,
      downloadOutsideLinks: !settings.downloadOutsideLinks,
      filter: { ...settings.filter, maxPosts: 5 },
    });
    await expect(bar.getByRole('radio', { name: 'Thumbnails' })).toBeChecked();
    await expect(box('Save post text')).not.toHaveAttribute('aria-checked', saveText as string);
    await expect(bar.locator('.word .count')).toHaveText('1');
    await box('Save post text').click();
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ options: { mode: 'thumbnails' } }]);
  });
});

test.describe('the recent posts', () => {
  const list = (page: Page) => page.locator('section.listing');
  async function recent(page: Page, answers: Answers = {}) {
    await answer(page, answers);
    await page.goto('/');
    await page.locator('.linkbar input').fill('https://pawchive.pw/posts');
    await page.locator('.linkbar input').press('Enter');
  }

  test('say whose they are in the table, too', async ({ page }) => {
    await recent(page, { get_settings: { patch: { postView: 'table' } } });
    await expect(page.getByRole('option').first().locator('.by')).toHaveText('Aster Vale');
  });

  test('are searched, picked and downloaded together', async ({ page }) => {
    await recent(page, { get_settings: { patch: { postView: 'list' } } });
    await expect(list(page).getByRole('heading', { name: 'Recent posts' })).toBeVisible();
    await expect(go(page)).toBeDisabled();
    await more(page);
    await page.locator('footer.bar').getByRole('button', { name: 'File filters' }).click();
    await expect(page.getByRole('dialog')).toContainText('For this download only');
    await page.getByRole('dialog').getByRole('button', { name: 'Apply' }).click();
    const loaded = list(page).locator('.bar .mono-num');
    const first = await loaded.textContent();
    await list(page).getByRole('button', { name: 'Load 50 more' }).click();
    await expect(loaded).not.toHaveText(first!);
    await list(page).getByRole('button', { name: 'Select all' }).click();
    await list(page).getByRole('button', { name: 'Select none' }).click();
    await expect(go(page)).toBeDisabled();
    await page.getByRole('option').first().click();
    await go(page).click();
    await expect.poll(() => queued(page)).toMatchObject([{ kind: 'refs', refs: [{}] }]);
    await expect(go(page)).toBeDisabled();
    await answer(page, { create_job: { fail: 'disk full' } });
    await page.getByRole('option').first().click();
    await go(page).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await expect(go(page)).toBeEnabled();
    const search = list(page).getByRole('textbox', { name: 'Search all posts' });
    await search.fill(' fog ');
    await search.press('Enter');
    await expect(list(page).getByRole('heading')).toHaveText('Posts matching "fog"');
    await expect(page.locator('.linkbar input')).toHaveValue(/q=fog/);
    await search.fill('');
    await search.press('Enter');
    await expect(list(page).getByRole('heading')).toHaveText('Recent posts');
  });

  test('keep what was chosen for downloads through a search and another site', async ({ page }) => {
    await recent(page, { get_settings: { patch: { postView: 'list' } } });
    await expect(page.getByRole('option').first()).toBeVisible();
    await more(page);
    const bar = page.locator('footer.bar');
    const zip = bar.getByRole('radio', { name: 'ZIP' });
    await zip.click();
    await pick(page, 'D:/Elsewhere');
    await bar.locator('.folder').click();
    await bar.getByRole('checkbox', { name: 'Save post text' }).click();
    const search = list(page).getByRole('textbox', { name: 'Search all posts' });
    await search.fill('fog');
    await search.press('Enter');
    await expect(list(page).getByRole('heading')).toHaveText('Posts matching "fog"');
    await expect(zip).toBeChecked();
    // Also over a list that could not be loaded.
    await answer(page, { get_recent_posts: { fail: 'timed out' } });
    await list(page).getByRole('radio', { name: 'Kemono' }).click();
    await expect(page.getByText('Could not load the posts')).toBeVisible();
    await expect(go(page)).toBeDisabled();
    await usual(page, 'get_recent_posts');
    await page.getByRole('button', { name: 'Retry' }).click();
    await page.getByRole('option').first().click();
    await go(page).click();
    await expect
      .poll(() => queued(page))
      .toMatchObject([
        { options: { mode: 'zip', downloadDir: 'D:/Elsewhere', saveContent: 'none' } },
      ]);
  });

  test('are marked anew on coming back', async ({ page }) => {
    await recent(page, {
      get_settings: { patch: { postView: 'list' } },
      list_jobs: { value: [] },
      get_recent_posts: { value: { posts: POSTS, downloaded: [], names: {} } },
    });
    const alpha = row(page, 'Alpha');
    await expect(alpha.locator('.badge.ok')).toHaveCount(0);
    await alpha.dblclick();
    await expect(page.locator('article.post')).toBeVisible();
    await answer(page, {
      post_marks: { value: { downloaded: ['patreon:48151623:501'], seen: [], known: [] } },
    });
    await page.keyboard.press('Alt+ArrowLeft');
    await expect(alpha.locator('.badge.ok')).toBeVisible();
    // Opened from the list, so it has been seen, whatever became of it.
    await expect(alpha.locator('.seen-dot')).toBeVisible();
    // Without an answer the marks stay as they are.
    await answer(page, { post_marks: { fail: 'gone' } });
    await menu(page, 'downloads');
    await menu(page, 'browse');
    await expect.poll(async () => (await calls(page, 'post_marks')).length).toBe(2);
    await expect(alpha.locator('.badge.ok')).toBeVisible();
  });

  test('of a creator the app does not know have the number', async ({ page }) => {
    const unknown = { ...POSTS[0], creatorId: '999000' };
    await recent(page, {
      get_recent_posts: { value: { posts: [unknown], downloaded: [], names: {} } },
    });
    await expect(list(page)).toContainText('999000');
  });

  test('that a search finds are downloaded without picking them', async ({ page }) => {
    await recent(page, { get_settings: { patch: { postView: 'list' } } });
    const search = list(page).getByRole('textbox', { name: 'Search all posts' });
    await search.fill('fog');
    await search.press('Enter');
    const all = page.getByRole('button', { name: 'Download the results', exact: true });
    await all.click();
    const ask = page.getByRole('dialog');
    await expect(ask).toContainText('on Pawchive, by any creator');
    await expect(ask).toContainText(/The search finds \d+ posts in all/);
    await ask.getByRole('button', { name: 'Cancel' }).click();
    await expect(ask).toHaveCount(0);
    expect(await queued(page)).toEqual([]);

    // Few results: no more are offered than it takes.
    const answerWith = (more: object) =>
      answer(page, { get_recent_posts: { value: { posts: POSTS, downloaded: [], ...more } } });
    await answerWith({ total: 60, full: true });
    await list(page).getByRole('radio', { name: 'Coomer' }).click();
    const loaded = list(page).locator('.bar .mono-num');
    await expect(loaded).toHaveText(`${POSTS.length} of 60 loaded`);
    await all.click();
    await expect(ask.getByRole('radio')).toHaveText(['50', '100']);
    await ask.getByRole('button', { name: 'Cancel' }).click();
    await answerWith({ total: 60 });
    await list(page).getByRole('radio', { name: 'Pawchive' }).click();
    await expect(loaded).toHaveText(`${POSTS.length} of ${POSTS.length} loaded`);

    // Not every site says how many there are.
    await answerWith({ full: true });
    await list(page).getByRole('radio', { name: 'Kemono' }).click();
    await expect(loaded).toHaveText(`${POSTS.length} posts loaded so far`);
    await all.click();
    await expect(ask).toContainText('on Kemono, by any creator');
    await expect(ask).not.toContainText('in all');
    await ask.getByRole('radio', { name: '250' }).click();
    await ask.getByRole('button', { name: 'Download the first 250' }).click();
    await expect
      .poll(() => queued(page))
      .toMatchObject([{ kind: 'search', site: 'kemono', query: 'fog', limit: 250 }]);
    await expect(page.getByText('Queued the results for "fog"')).toBeVisible();
    // With some picked, it is about those.
    await page.getByRole('option').first().click();
    await expect(all).toHaveCount(0);
    await expect(go(page)).toHaveText('Download 1 post');
  });

  test('come from each site; a late answer of the one before is dropped', async ({ page }) => {
    await recent(page);
    await expect(page.getByRole('option').first()).toBeVisible();
    await page.evaluate(() => {
      const [, kemono, coomer] = document.querySelectorAll<HTMLElement>(
        'section.listing header [role="radio"]',
      );
      kemono!.click();
      coomer!.click();
    });
    await expect(list(page)).toContainText('across Coomer');
    await expect(page.getByRole('option').first()).toBeVisible();
    expect((await calls(page, 'get_recent_posts')).map((c) => c.site)).toEqual([
      'pawchive',
      'kemono',
      'coomer',
    ]);
    await answer(page, { get_recent_posts: { fail: 'timed out' } });
    await page.evaluate(() => {
      const [pawchive, kemono] = document.querySelectorAll<HTMLElement>(
        'section.listing header [role="radio"]',
      );
      pawchive!.click();
      kemono!.click();
    });
    await expect(page.getByText('Could not load the posts')).toBeVisible();
    await answer(page, { get_recent_posts: { value: { posts: POSTS, downloaded: ['501'] } } });
    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(page.getByRole('option').first()).toBeVisible();
    // A page that is not full is the last one.
    await expect(page.getByRole('button', { name: 'Load 50 more' })).toHaveCount(0);
  });

  test('can be narrowed, and then only those are picked or downloaded', async ({ page }) => {
    await recent(page, {
      get_settings: { patch: { postView: 'list' } },
      get_recent_posts: { value: { posts: POSTS, downloaded: ['502'], full: false } },
    });
    await expect(page.getByRole('option')).toHaveCount(POSTS.length);
    await list(page)
      .getByRole('button', { name: /^Filters/ })
      .click();
    await list(page).getByRole('button', { name: 'Only posts with files' }).click();
    await list(page)
      .getByRole('button', { name: /^Hide downloaded/ })
      .click();
    await expect(page.getByRole('option')).toHaveCount(3);
    await expect(list(page).locator('.bar > .mono-num')).toHaveText(`3 of ${POSTS.length} loaded`);
    await list(page).getByRole('textbox', { name: 'Filter by title or ID' }).fill('alp');
    await expect(page.getByRole('option')).toHaveCount(1);
    await page
      .locator('footer.bar')
      .getByRole('button', { name: 'Download matching posts' })
      .click();
    await expect
      .poll(() => queued(page))
      .toMatchObject([{ kind: 'refs', refs: [{ postId: '501' }] }]);
    await list(page).getByRole('textbox', { name: 'Filter by title or ID' }).fill('no such post');
    await expect(go(page)).toBeDisabled();
    await expect(list(page).getByText('No posts match')).toBeVisible();
    await list(page).getByRole('textbox', { name: 'Filter by title or ID' }).fill('');
    await list(page).getByRole('button', { name: 'Select all' }).click();
    await expect(go(page)).toHaveText('Download 3 posts');
  });

  test('that a search finds can all be loaded, and stopped on the way', async ({ page }) => {
    await recent(page, { get_settings: { patch: { postView: 'list' } } });
    await expect(page.getByRole('option').first()).toBeVisible();
    // The newest posts of a whole site have no end.
    await expect(list(page).getByRole('button', { name: 'Load all' })).toHaveCount(0);
    const full = (id: string) => ({
      value: { posts: [{ ...POSTS[0], id }], downloaded: [], full: true },
    });
    await answer(page, { get_recent_posts: full('901') });
    const search = list(page).getByRole('textbox', { name: 'Search all posts' });
    await search.fill('fog');
    await search.press('Enter');
    await list(page).getByRole('button', { name: 'Load all' }).click();
    const stop = list(page).getByRole('button', { name: 'Stop' });
    await expect(stop).toBeVisible();
    await stop.click();
    await expect(list(page).getByRole('button', { name: 'Load all' })).toBeEnabled();
    // A page that does not come ends it; the last page ends the list.
    await answer(page, { get_recent_posts: { fail: 'timed out' } });
    await list(page).getByRole('button', { name: 'Load all' }).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await expect(list(page).getByRole('button', { name: 'Load all' })).toBeEnabled();
    await answer(page, { get_recent_posts: { value: { posts: [], downloaded: [] } } });
    await list(page).getByRole('button', { name: 'Load all' }).click();
    await expect(list(page).getByRole('button', { name: 'Load all' })).toHaveCount(0);
  });

  test('stay when the next ones cannot be loaded, and it says so', async ({ page }) => {
    await recent(page);
    await expect(page.getByRole('option').first()).toBeVisible();
    await answer(page, { get_recent_posts: { fail: 'timed out' } });
    await page.getByRole('button', { name: 'Load 50 more' }).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await expect(page.getByRole('option').first()).toBeVisible();
    await expect(page.getByRole('button', { name: 'Load 50 more' })).toBeEnabled();
  });
});

test.describe('the creator search', () => {
  async function search(page: Page, words: string, answers: Answers = {}) {
    await answer(page, answers);
    await page.goto('/');
    await page.locator('.linkbar input').fill(words);
    await page.locator('.linkbar input').press('Enter');
  }
  const results = (page: Page) => page.locator('section.search');
  const hit = (patch: Row = {}) => ({
    id: '9',
    name: 'Someone',
    service: 'patreon',
    publicId: null,
    favorited: 1234,
    updated: null,
    url: CREATOR,
    iconUrl: PNG,
    ...patch,
  });

  test('finds creators, sorts them and opens one', async ({ page }) => {
    await search(page, 'aster');
    await expect(results(page).getByRole('heading')).toHaveText('Creators matching "aster"');
    await results(page).getByRole('combobox', { name: 'Order' }).selectOption('name');
    await results(page).getByRole('combobox', { name: 'Service' }).selectOption('patreon');
    await results(page).getByRole('button', { name: 'Fetch the creator list again' }).click();
    await expect
      .poll(async () => (await calls(page, 'search_creators')).filter((c) => c.refresh))
      .toMatchObject([{ site: 'pawchive' }, { site: 'kemono' }, { site: 'coomer' }]);
    await expect
      .poll(async () => (await calls(page, 'search_creators')).at(-1))
      .toMatchObject({ sort: 'name', service: 'patreon', ready: true });
    await results(page).getByRole('listitem').first().locator('button.row').click();
    await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
  });

  test('goes through the sites, with the services of each', async ({ page }) => {
    await search(page, 'aster');
    await results(page).getByRole('combobox', { name: 'Service' }).selectOption('patreon');
    await results(page).getByRole('radio', { name: 'Coomer' }).click();
    const services = results(page).getByRole('combobox', { name: 'Service' });
    await expect(services).toHaveValue('');
    await expect(services.locator('option')).toHaveText(['All', 'OnlyFans', 'Fansly', 'CandFans']);
  });

  test('names the site the creators are on', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: /^Find creators/ }).click();
    const heading = results(page).getByRole('heading');
    const hearts = results(page).getByRole('listitem').first().locator('.stat').first();
    await expect(heading).toHaveText('Creators on all sites');
    await results(page).getByRole('radio', { name: 'Pawchive' }).click();
    await expect(heading).toHaveText('Creators on Pawchive');
    await expect(hearts).toHaveAttribute('data-tip', 'Favorited by Pawchive users');
    const creators = [hit({ service: 'patreon@kemono' })];
    await answer(page, {
      search_creators: { value: { creators, total: 1, fetchedAt: null, size: 1 } },
    });
    await results(page).getByRole('radio', { name: 'Kemono' }).click();
    await expect(heading).toHaveText('Creators on Kemono');
    await expect(hearts).toHaveAttribute('data-tip', 'Favorited by Kemono users');
  });

  test('loads more of them, and names services it does not know', async ({ page }) => {
    const creators = [
      hit(),
      hit({ id: '10', service: 'newplace@kemono', publicId: 'some.one', updated: 1e12 }),
    ];
    const found = (value: object) => ({
      value: { creators, total: 5, fetchedAt: null, size: 10, ...value },
    });
    await search(page, 'some', { search_creators: found({}) });
    await expect(results(page)).toContainText('newplace / Kemono');
    await expect(results(page)).toContainText('some.one');
    await expect(results(page)).not.toContainText('list of');
    const more = results(page).getByRole('button', { name: 'Load more (3 left)' });
    await answer(page, { search_creators: { fail: 'timed out' } });
    await more.click();
    await expect(page.locator('.toast.error')).toBeVisible();
    // One shown already comes again: it is listed once.
    const next = [hit({ id: '10', service: 'newplace@kemono' }), hit({ id: '11', name: 'Else' })];
    await answer(page, { search_creators: found({ creators: next }) });
    await more.click();
    await expect(results(page).getByRole('listitem')).toHaveCount(3);
    expect((await calls(page, 'search_creators')).at(-1)).toMatchObject({ offset: 2, all: true });
    // Nothing new: there is no more, whatever was counted before.
    await answer(page, { search_creators: found({ creators: [] }) });
    await results(page).getByRole('button', { name: 'Load more (2 left)' }).click();
    await expect(results(page).getByRole('button', { name: /^Load more/ })).toHaveCount(0);
  });

  test('a page of more that comes late, after another search, is dropped', async ({ page }) => {
    const found = (name: string, total: number) => ({
      value: { creators: [hit({ name })], total, fetchedAt: null, size: 9 },
    });
    await search(page, 'some', { search_creators: found('First', 3) });
    const names = results(page).getByRole('listitem');
    await expect(names).toContainText(['First']);
    let come = await late(page, 'search_creators', found('Stray', 3));
    await results(page)
      .getByRole('button', { name: /^Load more/ })
      .click();
    await answer(page, { search_creators: found('Second', 3) });
    await results(page).getByRole('combobox', { name: 'Order' }).selectOption('name');
    await expect(names).toContainText(['Second']);
    await come();
    await expect(names).toHaveCount(1);
    come = await late(page, 'search_creators', { fail: 'timed out' });
    await results(page)
      .getByRole('button', { name: /^Load more/ })
      .click();
    await answer(page, { search_creators: found('Third', 1) });
    await results(page).getByRole('combobox', { name: 'Order' }).selectOption('relevance');
    await expect(names).toContainText(['Third']);
    await come();
    await expect(page.locator('.toast.error')).toHaveCount(0);
  });

  test('keeps the site picked, and names the lists it could not load', async ({ page }) => {
    await search(page, 'aster', {
      search_creators: {
        value: { creators: [hit()], total: 1, fetchedAt: 0, size: 1, failed: ['kemono', 'coomer'] },
      },
    });
    await expect(results(page).getByRole('status')).toContainText('Kemono, Coomer');
    await results(page).getByRole('radio', { name: 'Kemono' }).click();
    await expect
      .poll(async () => (await calls(page, 'search_creators')).at(-1))
      .toMatchObject({ site: 'kemono' });
    await page.reload();
    await page.locator('.linkbar input').fill('aster');
    await page.locator('.linkbar input').press('Enter');
    await expect(results(page).getByRole('radio', { name: 'Kemono' })).toBeChecked();
  });

  test('shows the results when the lists of the app cannot be read', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('.linkbar input')).toBeVisible();
    await answer(page, {
      list_watch: { fail: 'database is locked' },
      list_hidden: { fail: 'database is locked' },
    });
    await page.locator('.linkbar input').fill('aster');
    await page.locator('.linkbar input').press('Enter');
    await expect(results(page).getByRole('button', { name: 'Watch Aster Vale' })).toBeVisible();
  });

  test('a creator is watched, starred and hidden from the results', async ({ page }) => {
    await search(page, 'a');
    const rows = results(page).getByRole('listitem');
    await expect(rows.first()).toBeVisible();
    const count = await rows.count();
    const moss = rows.filter({ hasText: 'Moss and Marrow' });
    // A second press while the first is under way does nothing.
    await clickTwice(moss.getByRole('button', { name: 'Add Moss and Marrow to favorites' }));
    await expect(
      moss.getByRole('button', { name: 'Remove Moss and Marrow from favorites' }),
    ).toBeVisible();
    expect((await calls(page, 'add_favorite')).length).toBe(1);
    expect((await calls(page, 'add_favorite')).at(-1)).toMatchObject({
      input: { creatorId: '90210', title: 'Moss and Marrow' },
    });
    await moss.getByRole('button', { name: 'Remove Moss and Marrow from favorites' }).click();
    await expect(
      moss.getByRole('button', { name: 'Add Moss and Marrow to favorites' }),
    ).toBeVisible();
    // Watched already: it stops without a word, having nothing of its own.
    const quiet = rows.filter({ hasText: 'Aster Vale' });
    await quiet.getByRole('button', { name: 'Stop watching Aster Vale' }).click();
    await page
      .getByRole('dialog', { name: 'Stop watching Aster Vale?' })
      .getByRole('button', { name: 'Remove' })
      .click();
    await expect(quiet.getByRole('button', { name: 'Watch Aster Vale' })).toBeVisible();
    await clickTwice(quiet.getByRole('button', { name: 'Watch Aster Vale' }));
    await expect(quiet.getByRole('button', { name: 'Stop watching Aster Vale' })).toBeVisible();
    expect((await calls(page, 'add_watch')).length).toBe(1);
    await answer(page, { add_favorite: { fail: 'the disk is full' } });
    await moss.getByRole('button', { name: 'Add Moss and Marrow to favorites' }).click();
    await expect(page.locator('.toast.error')).toContainText('The disk is full.');
    await page.locator('.toast.error .close').click();
    await expect(page.locator('.toast.error')).toHaveCount(0);

    await moss.getByRole('button', { name: 'Hide Moss and Marrow from lists' }).click();
    await expect(rows).toHaveCount(count - 1);
    // Said, with a way back.
    const told = page.locator('.toast').filter({ hasText: 'is hidden from the lists' });
    await told.getByRole('button', { name: 'Undo' }).click();
    await expect(rows).toHaveCount(count);
    await answer(page, { hide_creator: { fail: 'the disk is full' } });
    await moss.getByRole('button', { name: 'Hide Moss and Marrow from lists' }).click();
    await expect(page.locator('.toast.error')).toContainText('The disk is full.');
    await expect(rows).toHaveCount(count);
  });

  /** Answers the search one way each time it is asked, the last way for good. */
  const inTurn = (page: Page, answers: Row[]) =>
    page.evaluate((list) => {
      type Held = { release: () => void; __demo: { answers: Row } };
      const w = window as unknown as Held;
      const wait = new Promise<void>((done) => (w.release = done));
      let at = 0;
      Object.defineProperty((w.__demo.answers ??= {}), 'search_creators', {
        configurable: true,
        enumerable: true,
        get: () => {
          const next = list[Math.min(at++, list.length - 1)]!;
          return next.held ? { ...next, wait } : next;
        },
      });
    }, answers);
  const release = (page: Page) =>
    page.evaluate(() => (window as unknown as { release: () => void }).release());
  const lists = (names: string[], pending: string[] = []) => ({
    value: {
      creators: names.map((name, i) => hit({ id: String(i + 1), name, iconUrl: null })),
      total: names.length + (names.length ? 3 : 0),
      fetchedAt: null,
      size: names.length,
      pending,
    },
  });
  const order = (page: Page) => results(page).getByRole('combobox', { name: 'Order' });
  const onTheWay = (page: Page) =>
    results(page).getByRole('status').filter({ hasText: 'creator list' });

  test('shows the lists that are there, and adds the others as they come', async ({ page }) => {
    await search(page, 'a');
    const items = results(page).getByRole('listitem');
    await expect(items.first()).toBeVisible();
    const first = lists(['First'], ['coomer']);
    // What is there, the fetch of the one that is not, and both together.
    await inTurn(page, [first, { ...first, held: true }, lists(['First', 'Second'])]);
    await order(page).selectOption('name');
    await expect(items).toContainText(['First']);
    await expect(onTheWay(page)).toBeVisible();
    await expect(results(page).getByRole('button', { name: /^Load more/ })).toHaveCount(0);
    await release(page);
    await expect(items).toContainText(['First', 'Second']);
    await expect(onTheWay(page)).toHaveCount(0);
    await expect(results(page).getByRole('button', { name: /^Load more/ })).toBeVisible();
  });

  test('waits for the other lists before saying there is no one', async ({ page }) => {
    await search(page, 'a');
    await expect(results(page).getByRole('listitem').first()).toBeVisible();
    const none = lists([], ['kemono', 'coomer']);
    const failed = { fail: 'timed out' };
    // Nothing here yet; one list fails at once, the other is slow to fail.
    await inTurn(page, [none, failed, { ...failed, held: true }, failed]);
    await order(page).selectOption('name');
    await expect(onTheWay(page)).toBeVisible();
    await expect(page.getByText('No creator by that name')).toHaveCount(0);
    await expect(page.getByText('The creator list could not be loaded')).toHaveCount(0);
    await release(page);
    await expect(page.getByText('The creator list could not be loaded')).toBeVisible();
    // Trying again asks every site again, though they just failed.
    await usual(page, 'search_creators');
    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(results(page).getByRole('listitem').first()).toBeVisible();
    const again = (await calls(page, 'search_creators')).filter((c) => c.refresh);
    expect(again).toMatchObject([{ site: 'pawchive' }, { site: 'kemono' }, { site: 'coomer' }]);
  });

  test('shows only the last answer, however late the one before comes', async ({ page }) => {
    await search(page, 'aster');
    const names = results(page).getByRole('listitem');
    await expect(names.first()).toContainText('Aster Vale');
    const order = results(page).getByRole('combobox', { name: 'Order' });
    const found = (name: string) => ({
      value: { creators: [hit({ name, iconUrl: null })], total: 1, fetchedAt: null, size: 1 },
    });
    let come = await late(page, 'search_creators', found('Too late'));
    await order.selectOption('name');
    // A name without letters has a sign in place of its initials.
    await answer(page, { search_creators: found('!!!') });
    await order.selectOption('relevance');
    await expect(names).toContainText('?');
    await come();
    await expect(names).toContainText('!!!');
    come = await late(page, 'search_creators', { fail: 'timed out' });
    await order.selectOption('name');
    await answer(page, { search_creators: found('Someone') });
    await order.selectOption('relevance');
    await expect(names).toContainText('Someone');
    await come();
    await expect(names).toContainText('Someone');
  });

  test('what comes for a search that was left is dropped', async ({ page }) => {
    await search(page, 'a');
    const items = results(page).getByRole('listitem');
    await expect(items.first()).toBeVisible();
    const slow = { ...lists(['Too late']), held: true };
    // Left while the list of a site was on the way.
    await inTurn(page, [lists(['First'], ['coomer']), slow, lists(['Second'])]);
    await order(page).selectOption('name');
    await expect(items).toContainText(['First']);
    await order(page).selectOption('updated');
    await expect(items).toContainText(['Second']);
    await release(page);
    await expect(onTheWay(page)).toHaveCount(0);
    await expect(items).toContainText(['Second']);
    // Left for another site.
    await inTurn(page, [slow, lists(['Third'])]);
    await results(page).getByRole('radio', { name: 'Kemono' }).click();
    await results(page).getByRole('radio', { name: 'Coomer' }).click();
    await expect(items).toContainText(['Third']);
    await release(page);
    await page.waitForTimeout(100);
    await expect(items).toContainText(['Third']);
  });

  test('a list that brings nothing or fails is not the last word', async ({ page }) => {
    await search(page, 'a');
    const items = results(page).getByRole('listitem');
    await expect(items.first()).toBeVisible();
    const two = ['kemono', 'coomer'];
    const held = { ...lists([]), held: true };
    // The one list there brings nothing while the other is on the way.
    const asked = async () => (await calls(page, 'search_creators')).length;
    const before = await asked();
    await inTurn(page, [lists([], two), lists([]), held, lists([]), lists(['Found'])]);
    await order(page).selectOption('name');
    // (What was asked, the two lists, and what there is after the first.)
    await expect.poll(asked).toBe(before + 4);
    await page.waitForTimeout(150);
    await expect(onTheWay(page)).toBeVisible();
    await expect(page.getByText('No creator by that name')).toHaveCount(0);
    await release(page);
    await expect(items).toContainText(['Found']);
    // The search after the first list fails, the one after the last does not.
    const failed = { fail: 'timed out' };
    await inTurn(page, [lists(['First'], two), lists([]), held, failed, lists(['First', 'Last'])]);
    await order(page).selectOption('updated');
    await expect(items).toContainText(['First']);
    await release(page);
    await expect(items).toContainText(['First', 'Last']);
  });

  test('says when there is no one, or when the list does not load', async ({ page }) => {
    await search(page, 'zzzzzz');
    await expect(page.getByText('No creator by that name')).toBeVisible();
    await search(page, 'aster', { search_creators: { fail: 'timed out' } });
    await expect(page.getByText('The creator list could not be loaded')).toBeVisible();
    // Two at once: only the last answer counts.
    await page.evaluate(() => {
      for (const radio of document.querySelectorAll<HTMLElement>('section.search [role="radio"]'))
        radio.click();
    });
    await expect(page.getByText('The creator list could not be loaded')).toBeVisible();
    await usual(page, 'search_creators');
    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(results(page).getByRole('listitem').first()).toBeVisible();
  });
});

test('a tag shows and downloads only the posts with it', async ({ page }) => {
  await show(page);
  const tagged = page.locator('.tagged');
  await expect(tagged).toHaveCount(0);
  await answer(page, { get_creator_posts: page5({ posts: [POSTS[1]] }) });
  const link = page.locator('.linkbar input');
  await link.fill(`${CREATOR}?tag=Fan%20Art`);
  await link.press('Enter');
  await expect(tagged).toContainText('Posts tagged #Fan Art');
  await expect(row(page, 'Bravo')).toBeVisible();
  const last = async () => (await calls(page, 'get_creator_posts')).at(-1);
  expect(await last()).toMatchObject({ tag: 'Fan Art', query: null });
  // What is shown is what is downloaded.
  const matching = go(page).filter({ hasText: 'Download matching posts' });
  await matching.click();
  await expect.poll(() => queued(page)).toMatchObject([{ tag: 'Fan Art', query: null }]);
  // It can be followed without the rest.
  await page.getByRole('button', { name: 'Watch this tag' }).click();
  await expect(toast(page, 'Aster Vale #Fan Art')).toBeVisible();
  expect((await calls(page, 'add_watch')).at(-1)).toMatchObject({ tag: 'Fan Art' });
  await page.getByRole('button', { name: 'Watching' }).filter({ visible: true }).click();
  await expect
    .poll(async () => (await calls(page, 'remove_watch')).at(-1))
    .toEqual({ keys: ['patreon:48151623?fan art'] });
  // All of them are one button away: the page opened before is still there.
  await tagged.getByRole('button', { name: 'Show all posts' }).click();
  await expect(tagged.filter({ visible: true })).toHaveCount(0);
  await expect(row(page, 'Alpha').filter({ visible: true })).toBeVisible();
  await expect(link).toHaveValue(CREATOR);
  // The start remembers the tag as a place of its own.
  await page.goto('/');
  await expect(page.getByText('Aster Vale #Fan Art')).toBeVisible();
});

test('a Discord server opens like a creator, with its channels', async ({ page }) => {
  const SERVER = 'https://kemono.cr/discord/server/9';
  const message = (id: string, title: string, channel: string) =>
    post(id, title, '05', [file(1)], {
      service: 'discord@kemono',
      creatorId: '9',
      tags: [channel],
      url: `${SERVER}/${id.replace('-', '#')}`,
    });
  await show(page);
  const creator = {
    id: '9',
    service: 'discord@kemono',
    name: "Cat's den",
    publicId: null,
    url: SERVER,
    iconUrl: PNG,
    bannerUrl: PNG,
    updated: null,
    postCount: null,
    channels: [
      { id: '11', name: 'art' },
      { id: '12', name: 'sketches' },
    ],
  };
  await answer(page, {
    get_creator: { value: { creator, watched: false, favorite: false } },
    get_creator_posts: page5({ posts: [message('11-1000', 'Finished', 'art')], downloaded: [] }),
  });
  const link = page.locator('.linkbar input');
  const visit = async (url: string) => {
    await link.fill(url);
    await link.press('Enter');
  };
  const channel = page.getByRole('combobox', { name: 'Channel' }).filter({ visible: true });
  const watch = page.getByRole('button', { name: 'Watch this channel' }).filter({ visible: true });
  await visit(SERVER);
  await expect(channel).toHaveValue('');
  await expect(row(page, 'Finished')).toBeVisible();
  // New messages turn up in any channel: only one can be followed.
  await expect(page.getByRole('button', { name: /^Watch/ }).filter({ visible: true })).toHaveCount(
    0,
  );
  await channel.selectOption('sketches');
  await expect(link).toHaveValue(`${SERVER}?tag=sketches`);
  await expect(channel).toHaveValue('sketches');
  expect((await calls(page, 'get_creator_posts')).at(-1)).toMatchObject({ tag: 'sketches' });
  // Back on the server every channel is listed, the list says so, and the
  // same one opens again: with the system's list and with the drawn one.
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(channel).toHaveValue('');
  await channel.selectOption('sketches');
  await expect(link).toHaveValue(`${SERVER}?tag=sketches`);
  // (The address is there before the page: Back would leave the server.)
  await expect(channel).toHaveValue('sketches');
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(channel).toHaveValue('');
  await channel.click();
  await page.getByRole('listbox', { name: 'Channel' }).getByText('sketches').click();
  await expect(link).toHaveValue(`${SERVER}?tag=sketches`);
  await expect(channel).toHaveValue('sketches');
  await watch.click();
  await expect(toast(page, "Cat's den #sketches")).toBeVisible();
  expect((await calls(page, 'add_watch')).at(-1)).toMatchObject({ tag: 'sketches' });
  // A link has the channel's id: people see its name.
  await visit(`${SERVER}/11`);
  await expect(channel).toHaveValue('art');
  await go(page).filter({ visible: true }).filter({ hasText: 'Download' }).click();
  await expect.poll(() => queued(page)).toMatchObject([{ creatorId: '9', tag: 'art' }]);
});

test('pages without a post are passed over, a few at a time', async ({ page }) => {
  await show(page);
  await answer(page, { get_creator_posts: page5({ posts: [], downloaded: [], full: true }) });
  const link = page.locator('.linkbar input');
  await link.fill(`${CREATOR}?tag=rare`);
  await link.press('Enter');
  const rare = async () =>
    (await calls(page, 'get_creator_posts')).filter((c) => c.tag === 'rare').map((c) => c.offset);
  await expect.poll(rare).toEqual([0, 50, 100, 150, 200]);
  await answer(page, { get_creator_posts: page5({ posts: [POSTS[1]], full: true }) });
  await page.getByRole('button', { name: 'Load 50 more' }).filter({ visible: true }).click();
  await expect(row(page, 'Bravo').filter({ visible: true })).toBeVisible();
  expect((await rare()).at(-1)).toBe(250);
});

/** The labels and fields of the filters that lie over each other. */
const overlapping = (page: Page) =>
  page.locator('.editor').evaluate((editor) => {
    const parts = [...editor.querySelectorAll('.label, input, select, button, .hint')].filter(
      (el) => el.checkVisibility() && !el.parentElement!.closest('button'),
    );
    const found: string[] = [];
    const name = (el: Element) => el.textContent!.trim() || el.getAttribute('aria-label');
    parts.forEach((one, i) => {
      const a = one.getBoundingClientRect();
      for (const other of parts.slice(i + 1)) {
        if (one.contains(other) || other.contains(one)) continue;
        const b = other.getBoundingClientRect();
        if (
          Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 &&
          Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1
        )
          found.push(`${name(one)} / ${name(other)}`);
      }
    });
    return { parts: parts.length, found };
  });

for (const size of [null, { width: 900, height: 600 }]) {
  const where = size ? `${size.width}x${size.height}` : 'the usual size';
  test(`nothing in the filters lies over something else at ${where}`, async ({ page }) => {
    if (size) await page.setViewportSize(size);
    await show(page);
    // (A small window names the button otherwise.)
    await page
      .locator('footer.bar')
      .getByRole('button', { name: /(More|Download) options/ })
      .click();
    await page.locator('footer.bar').getByRole('button', { name: 'File filters' }).click();
    const dialog = page.getByRole('dialog');
    const words = dialog.getByRole('textbox', { name: 'Only posts with' });
    for (const word of ['fog', 'sea']) {
      await words.fill(word);
      await words.press('Enter');
    }
    await expect(dialog.getByRole('radiogroup', { name: 'How many of the words' })).toBeVisible();
    // Once it has finished coming in.
    await page.waitForTimeout(500);
    const { parts, found } = await overlapping(page);
    expect(parts).toBeGreaterThan(12);
    expect(found).toEqual([]);
  });
}

test.describe('hidden creators', () => {
  const hidden = { service: 'patreon', creatorId: '48151623', name: 'Aster Vale', at: 1 };

  test('are hidden from their page, and listed in Settings to bring back', async ({ page }) => {
    await show(page);
    await page.getByRole('button', { name: 'Hide Aster Vale from lists' }).click();
    await expect(page.getByText('Hidden from the search and post lists.')).toBeVisible();
    await page.getByRole('button', { name: 'Show Aster Vale in lists again' }).click();
    await expect(page.getByText('Hidden from the search and post lists.')).toHaveCount(0);
    await page.getByRole('button', { name: 'Hide Aster Vale from lists' }).click();
    await expect(page.getByText('Hidden from the search and post lists.')).toBeVisible();
    await menu(page, 'settings');
    const section = page.locator('#s-hidden');
    await expect(section.getByRole('listitem')).toContainText('Aster Vale');
    await answer(page, { show_creator: { fail: 'the disk is full' } });
    await section.getByRole('button', { name: /^Show again/ }).click();
    await expect(page.locator('.toast.error')).toBeVisible();
    await usual(page, 'show_creator');
    await section.getByRole('button', { name: /^Show again/ }).click();
    await expect(section).toContainText('No creator is hidden.');
  });

  test('leave the button counting what it takes when a ticked one is hidden', async ({ page }) => {
    await answer(page, { get_settings: { patch: { postView: 'list' } } });
    await page.goto('/');
    await page.locator('.linkbar input').fill('https://pawchive.pw/posts');
    await page.locator('.linkbar input').press('Enter');
    await page.getByRole('option').first().click();
    await expect(go(page)).toBeEnabled();
    await page.getByRole('option').nth(1).dblclick();
    await page.getByRole('button', { name: /^Hide .* from lists/ }).click();
    await page.keyboard.press('Alt+ArrowLeft');
    await expect(page.locator('section.listing')).toContainText('of hidden creators are left out');
    await expect(go(page)).toBeDisabled();
  });

  test('have no posts in the lists, and none downloaded from them', async ({ page }) => {
    const other = { ...POSTS[0], id: '600', creatorId: '90210', service: 'fanbox', title: 'Echo' };
    await answer(page, {
      list_hidden: { value: [hidden] },
      get_recent_posts: { value: { posts: [...POSTS, other], downloaded: [], full: false } },
      get_settings: { patch: { postView: 'list' } },
    });
    await page.goto('/');
    await page.locator('.linkbar input').fill('https://pawchive.pw/posts?q=a');
    await page.locator('.linkbar input').press('Enter');
    const list = page.locator('section.listing');
    await expect(page.getByRole('option')).toHaveCount(1);
    await expect(list).toContainText('5 posts of hidden creators are left out');
    await list.getByRole('button', { name: 'Select all' }).click();
    await page
      .locator('footer.bar')
      .getByRole('button', { name: /^Download 1 post/ })
      .click();
    await expect.poll(() => queued(page)).toMatchObject([{ refs: [{ postId: '600' }] }]);
    // What the search finds is downloaded whoever made it, which it says.
    await page.getByRole('button', { name: 'Download the results', exact: true }).click();
    await expect(page.getByRole('dialog')).toContainText(
      'This also takes posts of creators you have hidden.',
    );
  });

  test('are not named as other accounts', async ({ page }) => {
    const moss = { service: 'fanbox', creatorId: '90210', name: 'Moss', at: 1 };
    await show(page, { list_hidden: { value: [moss] } });
    await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
    await expect(page.locator('.linked')).toHaveCount(0);
  });

  test('a star with a note is not removed without asking', async ({ page }) => {
    await show(page);
    await page.getByRole('button', { name: 'Remove from favorites' }).click();
    const asked = page.getByRole('dialog', { name: 'Remove 1 favorite?' });
    await asked.getByRole('button', { name: 'Cancel' }).click();
    expect(await calls(page, 'remove_favorites')).toEqual([]);
    await expect(page.getByRole('button', { name: 'Remove from favorites' })).toBeVisible();
    await page.getByRole('button', { name: 'Remove from favorites' }).click();
    await asked.getByRole('button', { name: 'Remove' }).click();
    await expect(page.getByRole('button', { name: 'Add to favorites' })).toBeVisible();
  });
});

test('a star on a tag page is of that tag', async ({ page }) => {
  await show(page);
  await page.locator('.linkbar input').fill(`${CREATOR}?tag=ink`);
  await page.locator('.linkbar input').press('Enter');
  await expect(page.locator('.tagged')).toBeVisible();
  const view = page.locator('.view:not([hidden])');
  await view.getByRole('button', { name: 'Add to favorites' }).click();
  await expect(view.getByRole('button', { name: 'Remove from favorites' })).toBeVisible();
  expect((await calls(page, 'add_favorite')).at(-1)).toMatchObject({ input: { tag: 'ink' } });
});
