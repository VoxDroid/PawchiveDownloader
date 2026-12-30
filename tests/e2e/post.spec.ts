import { expect, test, type Page } from './test';
import { answer, calls, emit, late, menu, usual } from './demo';

const POST = 'https://pawchive.pw/patreon/user/48151623/post/175580008';
const PNG = 'https://n1.pawchive.pw/data/a.svg';
const SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 30"><rect width="40" height="30" fill="teal"/></svg>';

type File = Record<string, unknown>;
const file = (index: number, category: string, patch: File = {}): File => ({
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
const FILES = [
  file(1, 'image'),
  file(2, 'image'),
  file(3, 'video', { thumbnailUrl: null, url: 'data:video/mp4;base64,AAAA' }),
  file(4, 'archive', { thumbnailUrl: null, ext: '' }),
  file(5, 'image', { previewOnly: true, url: null }),
  file(6, 'image'),
];

/** A post as the site would send it. */
const post = (patch: object = {}, around: object = {}) => ({
  get_post: {
    value: {
      post: {
        id: '175580008',
        service: 'patreon',
        creatorId: '48151623',
        title: 'Test post',
        contentHtml: '<p>Hello there</p>',
        published: '2026-11-01T08:00:00',
        added: null,
        edited: null,
        tags: ['one', 'two'],
        files: FILES,
        url: POST,
        nextId: null,
        prevId: null,
        links: [],
        passwords: [],
        ...patch,
      },
      creator: null,
      known: ['h1'],
      favorite: false,
      // (As the app: what it has a way to download from.)
      downloadable: ((patch as { links?: string[] }).links ?? []).filter((l) =>
        /^https:.*(mega\.nz|db\.tt|drive\.google|\.zip$)/.test(l),
      ),
      ...around,
    },
  },
});

async function show(page: Page, answers: Parameters<typeof answer>[1] = post()) {
  await page.route(PNG, (route) => route.fulfill({ contentType: 'image/svg+xml', body: SVG }));
  await answer(page, answers);
  await page.goto('/?layout=standard');
  await page.locator('.linkbar input').fill(POST);
  await page.locator('.linkbar input').press('Enter');
}

const tile = (page: Page, name: string) => page.getByRole('option').filter({ hasText: name });
const picked = (page: Page, count: number) =>
  expect(page.getByText(`${count} of 6 selected`)).toBeVisible();
const toast = (page: Page, words: string) => page.locator('.toast').filter({ hasText: words });

/** Keeps what is copied, so a test can look at it. */
const catchCopies = (page: Page) =>
  page.addInitScript(() => {
    const w = window as unknown as { copied: string[] };
    w.copied = [];
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: async (text: string) => void w.copied.push(text) },
    });
  });
const copied = (page: Page) =>
  page.evaluate(() => (window as unknown as { copied: string[] }).copied);

/** Keeps the addresses opened outside the app. */
const catchOpened = (page: Page) =>
  page.addInitScript(() => {
    const w = window as unknown as { opened: string[] };
    w.opened = [];
    window.open = (url) => (w.opened.push(String(url)), null);
  });
const opened = (page: Page) =>
  page.evaluate(() => (window as unknown as { opened: string[] }).opened);

test('files are picked one by one, in a row, all or the others', async ({ page }) => {
  await show(page);
  await picked(page, 6);
  await page.getByRole('button', { name: 'Select none' }).click();
  await picked(page, 0);
  await tile(page, 'image-1').click();
  await tile(page, 'archive-4').click({ modifiers: ['Shift'] });
  await picked(page, 4);
  // The other way round, and off again.
  await tile(page, 'image-6').click();
  await tile(page, 'image-6').click();
  await tile(page, 'archive-4').click({ modifiers: ['Shift'] });
  await picked(page, 3);
  await page.getByRole('button', { name: 'Invert selection' }).click();
  await picked(page, 3);
  await page.getByRole('button', { name: 'Select all' }).click();
  await picked(page, 6);
  // The keys do the same on a tile.
  await tile(page, 'image-2').press('Space');
  await tile(page, 'video-3').press('Enter');
  await tile(page, 'video-3').press('x');
  await picked(page, 4);
});

test('filters hide files, and Shift+click does not reach for a hidden one', async ({ page }) => {
  await show(page);
  await page.getByRole('button', { name: 'Select none' }).click();
  await tile(page, 'image-1').click();
  const chip = (name: string) => page.locator('.filters').getByRole('button', { name });
  await chip('Hide saved').click();
  await expect(page.getByRole('option')).toHaveCount(5);
  await tile(page, 'image-6').click({ modifiers: ['Shift'] });
  await picked(page, 2);
  await chip('Videos').click();
  await expect(page.getByRole('option')).toHaveCount(1);
  await chip('Images').click();
  await expect(page.getByRole('option')).toHaveCount(4);
  await chip('Videos').click();
  await chip('Images').click();
  await expect(page.getByRole('option')).toHaveCount(5);
});

test('a tile opens its picture with a double click, its button or the keys', async ({ page }) => {
  await catchOpened(page);
  await show(page);
  const viewer = page.getByRole('dialog');
  await tile(page, 'image-1').dblclick();
  await expect(viewer).toHaveAccessibleName('image-1.x');
  await page.keyboard.press('Escape');
  await tile(page, 'image-2').getByRole('button', { name: 'View' }).press('Enter');
  await expect(viewer).toHaveAccessibleName('image-2.x');
  await page.keyboard.press('Escape');
  await tile(page, 'video-3').hover();
  await tile(page, 'video-3').getByRole('button', { name: 'Play' }).click();
  await expect(viewer).toHaveAccessibleName('video-3.x');
  await page.keyboard.press('Escape');
  await tile(page, 'image-6').getByRole('link', { name: 'Open in a new tab' }).press('Enter');
  expect(await opened(page)).toEqual([PNG]);
  // None of that changed what is picked.
  await picked(page, 6);
  // A file without a picture has no viewer.
  await tile(page, 'archive-4').dblclick();
  await expect(viewer).toHaveCount(0);
});

test('files that are only previews say so, and what happens to them', async ({ page }) => {
  const relay = 'Its full version is fetched through a temporary link';
  await show(page);
  await expect(page.locator('.notice')).toContainText(relay);
  await expect(tile(page, 'image-5')).toContainText('Temporary');
  await answer(page, { get_settings: { patch: { previewOnly: 'thumbnail' } } });
  await show(page);
  await expect(page.locator('.notice')).not.toContainText(relay);
  await expect(tile(page, 'image-5')).toContainText('Preview');
});

test('outside links are copied, opened and downloaded', async ({ page }) => {
  await catchCopies(page);
  await catchOpened(page);
  const links = [
    'https://mega.nz/folder/a#k',
    'https://db.tt/x',
    'https://drive.google.com/file/d/a',
    'https://www.example.com/brushes.zip',
    'https://example.com/page',
    'ftp://example.com/a.zip',
    'not a link',
  ];
  const creator = { id: '48151623', service: 'patreon', name: 'Aster Vale', iconUrl: PNG };
  await show(page, post({ links, passwords: ['fox'], title: '' }, { creator }));
  await page.getByRole('radio', { name: '8 links' }).or(page.getByText('8 links')).first().click();
  const row = (text: string) => page.locator('.links li').filter({ hasText: text });
  await expect(page.getByRole('button', { name: "Download into the post's folder" })).toHaveCount(
    4,
  );
  await page.getByRole('button', { name: 'Copy all' }).click();
  await row('db.tt').getByRole('button', { name: 'Copy' }).click();
  await row('fox').getByRole('button', { name: 'Copy' }).click();
  await expect(row('/page')).toContainText('Needs a browser');
  await row('/page').getByRole('button', { name: 'Open in your browser' }).click();
  expect(await copied(page)).toEqual([[...links, '', 'fox'].join('\n'), links[1], 'fox']);
  expect(await opened(page)).toEqual(['https://example.com/page']);
  await row('mega.nz').getByRole('button', { name: "Download into the post's folder" }).click();
  await expect(toast(page, 'Queued the files behind the link')).toBeVisible();
  expect(await calls(page, 'create_job')).toMatchObject([
    {
      request: {
        title: '175580008',
        creator: { name: 'Aster Vale' },
        posts: [{ post: { links }, fileIndexes: [] }],
        options: { onlyLinks: [links[0]], downloadLinks: true, saveContent: 'none' },
      },
    },
  ]);
});

test('a link is downloaded from a post whose creator is unknown', async ({ page }) => {
  await catchCopies(page);
  await show(page, post({ links: ['https://mega.nz/folder/a#k'] }));
  await page.getByText('1 link', { exact: true }).first().click();
  await page.getByRole('button', { name: 'Copy all' }).click();
  expect(await copied(page)).toEqual(['https://mega.nz/folder/a#k']);
  await page.getByRole('button', { name: "Download into the post's folder" }).click();
  await expect
    .poll(() => calls(page, 'create_job'))
    .toMatchObject([{ request: { title: 'Test post', creator: null } }]);
});

test('the text is shown and copied; a post without files or text says so', async ({ page }) => {
  await catchCopies(page);
  await show(page);
  await page.getByText('Text', { exact: true }).first().click();
  await expect(page.locator('pre.text')).toHaveText('Hello there');
  await page.getByRole('button', { name: 'Copy', exact: true }).click();
  expect(await copied(page)).toEqual(['Hello there']);

  await show(
    page,
    post({
      files: [],
      contentHtml: '',
      tags: [],
      published: null,
      links: undefined,
      passwords: undefined,
    }),
  );
  await expect(page.getByText('This post has no files')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Save post text only' })).toBeDisabled();
  await page.getByText('Text', { exact: true }).first().click();
  await expect(page.getByText('This post has no text')).toBeVisible();
});

test('only the text is saved when no file is picked', async ({ page }) => {
  await show(page, post({ title: '' }));
  await page.getByRole('button', { name: 'Select none' }).click();
  await page.getByRole('button', { name: 'Save post text only' }).click();
  await expect(toast(page, 'Added the post to the queue')).toBeVisible();
  expect(await calls(page, 'create_job')).toMatchObject([
    { request: { title: '175580008', posts: [{ fileIndexes: [] }] } },
  ]);
});

test('the star adds and removes the post, and says when it cannot', async ({ page }) => {
  await show(page, post({ title: '' }));
  const add = page.getByRole('button', { name: 'Add to favorites' });
  const remove = page.getByRole('button', { name: 'Remove from favorites' });
  await add.click();
  await expect(remove).toBeVisible();
  expect(await calls(page, 'add_favorite')).toEqual([
    {
      input: {
        service: 'patreon',
        creatorId: '48151623',
        postId: '175580008',
        title: '175580008',
        creatorName: '48151623',
      },
    },
  ]);
  await remove.click();
  await expect(add).toBeVisible();
  expect(await calls(page, 'remove_favorites')).toEqual([
    { keys: ['p:patreon:48151623:175580008'] },
  ]);
  await answer(page, { add_favorite: { fail: 'timed out' } });
  await add.click();
  await expect(page.locator('.toast')).toHaveCount(3);
  await expect(add).toBeVisible();
});

test('the post leads to the ones around it, its creator and the site', async ({ page }) => {
  await catchOpened(page);
  await show(page, post({ prevId: '900', nextId: '800' }));
  await page.getByRole('button', { name: 'Open on pawchive.pw' }).click();
  expect(await opened(page)).toEqual([POST]);
  // Quick clicks: the answer that comes late does not replace the last one.
  await page.getByRole('button', { name: 'Newer post' }).click();
  await expect.poll(async () => (await calls(page, 'get_post')).at(-1)?.postId).toBe('900');
  await page.getByRole('button', { name: 'Older post' }).click();
  await expect.poll(async () => (await calls(page, 'get_post')).at(-1)?.postId).toBe('800');
  const creator = page.getByRole('heading', { name: 'Aster Vale' });
  await page.locator('.view:not([hidden]) .part.creator button').click();
  await expect(creator).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await page.locator('.view:not([hidden]) .avatar-btn').click();
  await expect(creator).toBeVisible();
});

test('a post that cannot be loaded can be tried again', async ({ page }) => {
  await show(page, { get_post: { fail: 'no connection' } });
  await expect(page.getByText('Could not load this post')).toBeVisible();
  await answer(page, post());
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(page.getByRole('heading', { name: 'Test post' })).toBeVisible();
});

test('the files picked are downloaded, and nothing is said when there are none', async ({
  page,
}) => {
  await show(page);
  await page.getByRole('button', { name: 'Select none' }).click();
  await tile(page, 'archive-4').click();
  await tile(page, 'image-1').click();
  await page.locator('footer.bar .go button').click();
  await expect(toast(page, '2 files')).toBeVisible();
  expect(await calls(page, 'create_job')).toMatchObject([
    { request: { creator: { name: '48151623' }, posts: [{ fileIndexes: [1, 4] }] } },
  ]);
});

test('a picture that is gone leaves its kind in its place', async ({ page }) => {
  const gone = 'data:image/png;base64,AAAA';
  await show(page, post({ files: [file(1, 'image', { thumbnailUrl: gone, url: gone })] }));
  await expect(tile(page, 'image-1').locator('.placeholder')).toBeVisible();
  await tile(page, 'image-1').dblclick();
  await expect(page.getByText('This image could not be loaded')).toBeVisible();
});

test.describe('the viewer', () => {
  const viewer = (page: Page) => page.getByRole('dialog');

  test('has the whole screen on demand, and follows fingers', async ({ page }) => {
    const swipe = (on: string, dx: number, dy: number) =>
      page
        .locator(on)
        .last()
        .evaluate(
          (el, [x, y]) => {
            for (const [type, clientX, clientY] of [
              ['pointerdown', 300, 200],
              ['pointerup', 300 + x, 200 + y],
            ] as const)
              el.dispatchEvent(
                new PointerEvent(type, {
                  pointerId: 1,
                  pointerType: 'touch',
                  clientX,
                  clientY,
                  bubbles: true,
                }),
              );
          },
          [dx, dy] as const,
        );
    await show(page);
    await tile(page, 'image-2').dblclick();
    await expect(viewer(page).locator('.zoom img')).toBeVisible();
    await page.keyboard.press('f');
    await expect(viewer(page)).toHaveClass(/full/);
    await swipe('.zoom', 0, 0);
    await expect(viewer(page).locator('header')).toBeHidden();
    await page.keyboard.press('Tab');
    await expect(viewer(page).locator('header')).toBeVisible();
    await swipe('.zoom', -120, 0);
    await expect(viewer(page)).toHaveAccessibleName('video-3.x');
    const video = viewer(page).locator('video');
    await expect(viewer(page)).toContainText('could not be');
    await video.dispatchEvent('loadeddata');
    await expect(video).toBeVisible();
    await swipe('.viewing video', 120, 0);
    await expect(viewer(page)).toHaveAccessibleName('image-2.x');
    await expect(viewer(page).locator('.zoom img')).toBeVisible();
    await swipe('.zoom', 0, 160);
    await expect(viewer(page)).toHaveCount(0);
  });

  test('moves with its buttons and keys, and picks files', async ({ page }) => {
    await catchOpened(page);
    await show(page);
    await tile(page, 'image-1').dblclick();
    await expect(viewer(page).locator('.count')).toHaveText('1 / 5');
    for (const [key, name] of [
      ['ArrowRight', 'image-2.x'],
      ['ArrowLeft', 'image-1.x'],
      ['ArrowLeft', 'image-6.x'],
      ['Control+ArrowRight', 'image-6.x'],
      ['x', 'image-6.x'],
    ] as const) {
      await page.keyboard.press(key);
      await expect(viewer(page)).toHaveAccessibleName(name);
    }
    const pick = viewer(page).locator('.pick');
    await expect(pick).toHaveText(/Selected/);
    await page.keyboard.press('Space');
    await expect(pick).toHaveText(/Select$/);
    await pick.click();
    await expect(pick).toHaveText(/Selected/);
    await viewer(page).getByRole('button', { name: 'Next' }).click();
    await expect(viewer(page)).toHaveAccessibleName('image-1.x');
    await viewer(page).getByRole('button', { name: 'Previous' }).click();
    await viewer(page).getByRole('button', { name: 'Open in a new tab' }).click();
    expect(await opened(page)).toEqual([PNG]);
    // Only a preview: the picture opens as that.
    await page.keyboard.press('ArrowLeft');
    await expect(viewer(page)).toHaveAccessibleName('image-5.x');
    await viewer(page).getByRole('button', { name: 'Open in a new tab' }).click();
    expect(await opened(page)).toHaveLength(2);
  });

  test('keeps Tab inside, and gives the focus back when it closes', async ({ page }) => {
    await show(page);
    const view = tile(page, 'image-2').getByRole('button', { name: 'View' });
    await view.press('Enter');
    const at = () => page.evaluate(() => document.activeElement?.getAttribute('aria-label'));
    await expect(viewer(page)).toBeFocused();
    await page.keyboard.press('Shift+Tab');
    const last = await at();
    await page.keyboard.press('Tab');
    // Round to the first of its buttons, which is not the one all over it.
    await expect(viewer(page).locator('header button').first()).toBeFocused();
    await page.keyboard.press('Shift+Tab');
    expect(await at()).toBe(last);
    await page.keyboard.press('Escape');
    await expect(viewer(page)).toHaveCount(0);
    await expect(view).toBeFocused();
    // Beside the picture, its button and Back close it too.
    await view.press('Enter');
    await viewer(page).locator('header').getByRole('button', { name: 'Close' }).click();
    await expect(viewer(page)).toHaveCount(0);
    await view.press('Enter');
    await viewer(page)
      .locator('.scrim')
      .click({ position: { x: 5, y: 300 } });
    await expect(viewer(page)).toHaveCount(0);
    await view.press('Enter');
    await page.goBack();
    await expect(viewer(page)).toHaveCount(0);
    await expect(page.getByRole('heading', { name: 'Test post' })).toBeVisible();
  });

  test('shows the preview when the full picture or video does not come', async ({ page }) => {
    const gone = 'data:image/png;base64,AAAA';
    await show(
      page,
      post({
        files: [
          file(1, 'image', { url: gone }),
          file(2, 'video', { url: 'data:video/mp4;base64,AAAA' }),
        ],
      }),
    );
    await tile(page, 'image-1').dblclick();
    await expect(viewer(page)).toContainText('The full image is not available right now');
    await page.keyboard.press('ArrowRight');
    await expect(viewer(page)).toContainText('This video could not be played');
    await page.keyboard.press('ArrowLeft');
    await expect(viewer(page).getByRole('toolbar')).toBeVisible();
    // A viewer on a page out of sight leaves the keys alone.
    await page.evaluate(() => {
      location.hash = '#downloads';
    });
    for (const key of ['Escape', '+']) await page.keyboard.press(key);
    await expect(page).toHaveTitle(/^Downloads/);
  });

  test('says when a picture that was there goes, and plays a video that comes', async ({
    page,
  }) => {
    await show(page);
    await tile(page, 'image-1').dblclick();
    await expect(viewer(page).getByRole('toolbar')).toBeVisible();
    await viewer(page).locator('.zoom img').dispatchEvent('error');
    await expect(viewer(page)).toContainText('The full image is not available right now');
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowRight');
    const video = viewer(page).locator('video');
    // The one here is broken: it comes only as far as the test says.
    await expect(viewer(page)).toContainText('This video could not be played', {
      timeout: 30_000,
    });
    await video.dispatchEvent('loadeddata');
    await expect(video).not.toHaveClass(/gone/);
  });

  test('a picture that arrives late has no say in the one after it', async ({ page }) => {
    const held: (() => void)[] = [];
    const slow = (name: string) => `https://n1.pawchive.pw/data/slow-${name}.svg`;
    await page.route('**/slow-*.svg', async (route) => {
      await new Promise<void>((done) => held.push(done));
      await route.fulfill({ contentType: 'image/svg+xml', body: SVG });
    });
    await show(
      page,
      post({
        files: [
          file(1, 'image', { url: slow('full'), thumbnailUrl: slow('preview') }),
          file(2, 'video', { thumbnailUrl: null, url: 'data:video/mp4;base64,AAAA' }),
        ],
      }),
    );
    await tile(page, 'image-1').dblclick();
    await expect.poll(() => held.length).toBeGreaterThan(1);
    await page.keyboard.press('ArrowRight');
    await expect(viewer(page)).toContainText('This video could not be played');
    const arrived = Promise.all(
      ['full', 'preview'].map((name) =>
        page.waitForEvent('requestfinished', (r) => r.url() === slow(name)),
      ),
    );
    for (const go of held) go();
    await arrived;
    await page.waitForTimeout(300);
    await expect(viewer(page)).toContainText('This video could not be played');
    await expect(viewer(page).locator('video')).toHaveClass(/gone/);
  });

  test('has its buttons under the picture on a phone', async ({ page }) => {
    await page.setViewportSize({ width: 420, height: 800 });
    await show(page);
    await tile(page, 'image-1').dblclick();
    await viewer(page).locator('.pager .page').last().click();
    await expect(viewer(page)).toHaveAccessibleName('image-2.x');
    await viewer(page).locator('.pager .page').first().click();
    await expect(viewer(page)).toHaveAccessibleName('image-1.x');
  });

  test('has no arrows for a single picture', async ({ page }) => {
    await show(page, post({ files: [file(1, 'image')] }));
    await tile(page, 'image-1').dblclick();
    await expect(viewer(page)).toBeVisible();
    await expect(viewer(page).getByRole('button', { name: 'Next' })).toHaveCount(0);
  });
});

test('a post says how many tags it has, and shows them all', async ({ page }) => {
  await show(page, post({ tags: Array.from({ length: 15 }, (_, n) => `tag${n}`) }));
  await expect(page.getByRole('button', { name: /^#tag/ })).toHaveCount(12);
  await page.getByRole('button', { name: '3 more tags' }).click();
  await expect(page.getByRole('button', { name: /^#tag/ })).toHaveCount(15);
});

test('a tag of the post opens the posts of its creator with it', async ({ page }) => {
  await show(page);
  await page.getByRole('button', { name: '#two' }).click();
  await expect(page.locator('.tagged')).toContainText('Posts tagged #two');
  expect((await calls(page, 'get_creator_posts')).at(-1)).toMatchObject({ tag: 'two' });
});

const OLD_FILE = file(9, 'image', { name: 'draft.png' });
const older = (id: string, patch: object) => ({
  id,
  known: ['h9'],
  post: {
    ...post().get_post.value.post,
    title: 'Test post',
    published: '2026-10-20T10:00:00',
    ...patch,
  },
});
const openOlder = (page: Page) => page.getByRole('radio', { name: 'Older versions' }).click();

test('an older version shows what is gone, new and written differently', async ({ page }) => {
  const long = (end: string) =>
    ['a', 'b', 'c', 'd', 'e', 'f', end].map((line) => `<p>${line}</p>`).join('');
  const gone = [
    OLD_FILE,
    file(10, 'document', { name: 'notes.pdf', thumbnailUrl: null, hash: null }),
    file(11, 'image', { name: 'small.png', previewOnly: true, thumbnailUrl: 'data:,' }),
    file(12, 'video', { name: 'clip.mp4', thumbnailUrl: null, url: 'data:video/mp4;base64,AAAA' }),
  ];
  await show(page, {
    ...post({ contentHtml: long('new end') }, { mayHaveOlder: true }),
    get_older_posts: {
      value: [
        older('2', { title: 'First title', contentHtml: long('old end'), files: gone }),
        older('1', { contentHtml: long('new end'), files: FILES, published: null }),
      ],
    },
  });
  await openOlder(page);
  const view = page.locator('article.post');
  // What is picked of today's post is not downloaded from here.
  await expect(page.getByRole('button', { name: 'Download 6 files' })).toHaveCount(0);
  await expect(view.getByText('First title')).toBeVisible();
  await expect(view.getByText('Only in the older version 4')).toBeVisible();
  await expect(view.getByText('New since then 6')).toBeVisible();
  await expect(view.getByText('old end')).toBeVisible();
  await expect(view.locator('.line.new').getByText('new end')).toBeVisible();
  // What did not change is left out, but for the lines beside it.
  await expect(view.locator('.line.cut')).toHaveCount(1);
  await expect(view.locator('.line.same')).toHaveText(['e', 'f']);

  // The pictures open in the viewer, where nothing is picked.
  await expect(view.getByRole('button', { name: 'View notes.pdf' })).toBeDisabled();
  await view.getByRole('button', { name: 'View draft.png' }).click();
  const viewer = page.getByRole('dialog', { name: 'draft.png' });
  await expect(viewer).toContainText('1 / 8');
  await expect(viewer.getByRole('button', { name: 'Select' })).toHaveCount(0);
  await page.keyboard.press('Space');
  await page.keyboard.press('Escape');
  await expect(viewer).toHaveCount(0);

  await page.getByRole('button', { name: 'Save what is gone' }).click();
  await expect(toast(page, 'Added the post to the queue')).toBeVisible();
  const [job] = await calls(page, 'create_job');
  expect(job).toMatchObject({
    request: {
      posts: [{ post: { id: '175580008' }, fileIndexes: [] }],
      options: { mode: 'individual', saveOlder: true },
    },
  });

  // Another version, in which all is the same.
  await page.getByRole('combobox', { name: "Compare today's post with" }).selectOption('1');
  await expect(view.getByText('Nothing changed')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Save what is gone' })).toHaveCount(0);
});

test('older versions can be missing or fail to load', async ({ page }) => {
  await show(page, {
    ...post({}, { mayHaveOlder: true }),
    get_older_posts: { fail: 'offline' },
  });
  await openOlder(page);
  await expect(page.getByText('Could not load the older versions')).toBeVisible();
  await answer(page, { get_older_posts: { value: [] } });
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(page.getByText('No older versions')).toBeVisible();
});

test('a single older version is named, also without a date', async ({ page }) => {
  await show(page, {
    ...post({ title: '' }, { mayHaveOlder: true }),
    get_older_posts: { value: [older('77', { published: null, files: [] })] },
  });
  await openOlder(page);
  await expect(page.getByText('What changed since 77')).toBeVisible();
  await page.getByRole('button', { name: 'Save what is gone' }).click();
  await expect(toast(page, 'Added the post to the queue')).toBeVisible();
});

test('an older version is only offered for what it had', async ({ page }) => {
  await show(page, {
    ...post({ contentHtml: 'One<br>Two' }, { mayHaveOlder: true }),
    get_older_posts: { value: [older('5', { contentHtml: 'One<br>Zero', files: [] })] },
  });
  await openOlder(page);
  await expect(page.getByRole('button', { name: 'Save what is gone' })).toBeVisible();
});

test('keys go to the dialog over a picture', async ({ page }) => {
  await show(page);
  await tile(page, 'image-1').dblclick();
  const viewer = page.getByRole('dialog', { name: 'image-1.x' });
  await expect(viewer).toBeVisible();
  await emit(
    page,
    'open-links',
    'https://pawchive.pw/patreon/user/1 https://kemono.cr/patreon/user/2',
  );
  const batch = page.getByRole('dialog', { name: 'Queue many links' });
  await batch.getByRole('textbox').press('ArrowRight');
  await expect(viewer).toBeVisible();
});

test('a post that was never edited has no older versions to look at', async ({ page }) => {
  await show(page);
  await picked(page, 6);
  await expect(page.getByRole('radio', { name: 'Older versions' })).toHaveCount(0);
});

test('marks its files anew when a download ends and on coming back', async ({ page }) => {
  const marks = (...known: string[]) => ({ value: { downloaded: [], seen: [], known } });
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
  const saved = (name: string) => tile(page, name).locator('.tag.ok');
  const files = [...FILES.slice(0, 2), file(3, 'image', { hash: null })];
  await show(page, { ...post({ files }), list_jobs: { value: [] }, post_marks: marks('h2') });
  await expect(saved('image-1')).toBeVisible();
  await expect(saved('image-2')).toHaveCount(0);
  await emit(page, 'jobs', [ended('a')]);
  await expect(saved('image-2')).toBeVisible();
  await expect(saved('image-1')).toHaveCount(0);
  expect((await asked()).at(-1)).toEqual({ keys: [], hashes: ['h1', 'h2'] });

  // Hiding the saved ones stays in reach when none is saved any more.
  const hide = page.locator('.filters').getByRole('button', { name: 'Hide saved' });
  await hide.click();
  await expect(page.getByRole('option')).toHaveCount(2);
  await answer(page, { post_marks: marks() });
  await emit(page, 'jobs', [ended('b')]);
  await expect(page.getByRole('option')).toHaveCount(3);
  await hide.click();
  await expect(hide).toHaveCount(0);

  // Another page of the app and back; without an answer they stay.
  await answer(page, { post_marks: marks('h1') });
  await menu(page, 'downloads');
  await menu(page, 'browse');
  await expect(saved('image-1')).toBeVisible();
  await answer(page, { post_marks: { fail: 'gone' } });
  await emit(page, 'jobs', [ended('c')]);
  await expect.poll(async () => (await asked()).length).toBe(4);
  await expect(saved('image-1')).toBeVisible();
  // And the next answer counts again.
  await answer(page, { post_marks: marks('h1', 'h2') });
  await emit(page, 'jobs', [ended('d')]);
  await expect(saved('image-2')).toBeVisible();
  await expect(saved('image-1')).toBeVisible();
});

test('a post without files, or still on its way, has no marks to ask for', async ({ page }) => {
  const ended = { id: 'a', title: 'a', status: 'done', finishedAt: 1, stats: {}, current: [] };
  await show(page, { ...post({ files: [] }), list_jobs: { value: [] } });
  await expect(page.getByText('This post has no files')).toBeVisible();
  await emit(page, 'jobs', [ended]);
  const come = await late(page, 'get_post', post().get_post);
  await page.locator('.linkbar input').fill(POST.replace('175580008', '175580009'));
  await page.locator('.linkbar input').press('Enter');
  await menu(page, 'downloads');
  await menu(page, 'browse');
  await come();
  await expect(page.getByRole('option')).toHaveCount(6);
  expect(await calls(page, 'post_marks')).toEqual([]);
});

test('the files behind a link are picked before they are downloaded', async ({ page }) => {
  const link = 'https://mega.nz/folder/a#k';
  await show(page, post({ links: [link], passwords: ['fox'] }));
  await page.getByText('2 links', { exact: true }).first().click();
  const chooser = page.getByRole('dialog', { name: 'Choose files' });
  const choose = page.getByRole('button', { name: 'Choose files' });
  await choose.click();
  await expect(chooser.getByText('4 of 5 selected')).toBeVisible();
  const listed = (await calls(page, 'list_link')).at(-1);
  expect(listed).toMatchObject({ url: link, password: null, passwords: ['fox'] });
  await chooser.getByRole('button', { name: 'Cancel' }).click();
  await expect(chooser).toHaveCount(0);
  // Closed, the listing of this picker is ended.
  await expect
    .poll(async () => (await calls(page, 'cancel_listing')).at(-1))
    .toEqual({ id: listed!.id });
  expect(await calls(page, 'create_job')).toEqual([]);
  await choose.click();
  await chooser.getByRole('checkbox', { name: /cover/ }).click();
  await chooser.getByRole('button', { name: 'Download 3 files' }).click();
  await expect(chooser).toHaveCount(0);
  expect((await calls(page, 'create_job')).at(-1)).toMatchObject({
    request: { options: { onlyLinks: [link], linkFiles: ['f1', 'f2', 'f4'] } },
  });
});

test('a locked link of a post is opened before it is downloaded', async ({ page }) => {
  const link = 'https://mega.nz/#P!demo';
  await show(page, post({ links: [link], passwords: ['forest2026'] }));
  await page.getByText('2 links', { exact: true }).first().click();
  // One of the post's passwords opens it.
  await page.getByRole('button', { name: "Download into the post's folder" }).click();
  const chooser = page.getByRole('dialog', { name: 'Choose files' });
  await expect(chooser.getByText('4 of 5 selected')).toBeVisible();
  // Already queued: the dialog stays.
  await answer(page, { create_job: { value: { jobId: 'j', duplicate: true } } });
  await chooser.getByRole('button', { name: 'Download 4 files' }).click();
  await expect(toast(page, 'This download is already in the queue.')).toBeVisible();
  await expect(chooser).toBeVisible();
  await usual(page, 'create_job');
  await chooser.getByRole('button', { name: 'Download 4 files' }).click();
  await expect(chooser).toHaveCount(0);
  expect((await calls(page, 'create_job')).at(-1)).toMatchObject({
    request: { options: { onlyLinks: [link], openedLink: 'https://mega.nz/folder/demo#k' } },
  });
});

test('the creator of a post can be watched, starred and hidden from there', async ({ page }) => {
  await show(page);
  // Watched and starred already in the demo's lists.
  await page.getByRole('button', { name: 'Stop watching 48151623' }).click();
  await page
    .getByRole('dialog', { name: 'Stop watching 48151623?' })
    .getByRole('button', { name: 'Remove' })
    .click();
  await page.getByRole('button', { name: 'Watch 48151623' }).click();
  await expect(page.getByRole('button', { name: 'Stop watching 48151623' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Remove 48151623 from favorites' })).toBeVisible();
  await page.getByRole('button', { name: 'Hide 48151623 from lists' }).click();
  await page.getByRole('button', { name: 'Show 48151623 in lists again' }).click();
  await expect(page.getByRole('button', { name: 'Hide 48151623 from lists' })).toBeVisible();
});
