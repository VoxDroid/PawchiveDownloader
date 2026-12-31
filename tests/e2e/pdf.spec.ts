import { expect, test, type Page } from './test';
import { answer, late, pick, usual } from './demo';
import { last, open, times, toast } from './pages';

const pdf = (page: Page) => open(page, '/#tools/pdf', 'Make a PDF');
const make = (page: Page) => page.getByRole('button', { name: 'Make PDF', exact: true });
const bar = (page: Page) => page.locator('.make');
const pictures = (page: Page) => page.locator('.picture');
const box = (page: Page, name: string) => page.getByRole('checkbox', { name, exact: true });
const choice = (page: Page, name: string) => page.getByRole('radio', { name, exact: true });
/** The pictures asked for, by their numbers in the demo's first post. */
const asked = async (page: Page) =>
  (await last(page, 'pdf_make'))!.request as {
    folder: string | null;
    paper: string;
    smaller: boolean;
    split: number | null;
    documents: Array<{
      name: string;
      chapters: Array<{ title: string; cover?: string; files: string[] }>;
    }>;
  };
const number = (hash: string) => parseInt(hash.replace(/a+$/, '') || '0', 16);

const status = (phase: string, more: object = {}) => ({
  phase,
  total: 9,
  done: 9,
  folder: 'D:/PDF',
  made: [],
  madeCount: 0,
  bytes: 0,
  leftOut: 0,
  leftOutFiles: [],
  error: null,
  ...more,
});
const says = (page: Page, phase: string, more: object = {}) =>
  answer(page, { pdf_status: { value: status(phase, more) } });

test('a post of the library becomes a PDF, with the pictures and order chosen', async ({
  page,
}) => {
  await open(page, '/#library', 'Library');
  const post = page.getByRole('article').filter({ hasText: 'Spring Sketchbook' });
  await post.getByRole('button', { name: 'Make a PDF' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Make a PDF' })).toBeVisible();
  await expect(page.getByText('1 of 2 posts')).toBeVisible();
  await expect(pictures(page)).toHaveCount(9);

  await pictures(page).nth(2).click();
  await expect(pictures(page).nth(2)).toHaveAttribute('aria-pressed', 'false');
  await expect(page.getByText('8 of 9 pictures')).toBeVisible();
  await page.getByRole('button', { name: 'Move later' }).first().click();
  await page.getByRole('button', { name: 'Move earlier' }).nth(3).click();
  await page.getByRole('switch', { name: 'Title pages' }).click();
  await expect(bar(page)).toContainText('1 PDF file');
  await expect(bar(page)).toContainText('9 pages');
  await make(page).click();
  await expect(bar(page).getByText('1 PDF made')).toBeVisible();

  const { documents, folder, paper, split } = await asked(page);
  expect([folder, paper, split, documents.length]).toEqual([null, 'picture', null, 1]);
  const [chapter] = documents[0]!.chapters;
  expect(documents[0]!.name).toBe('Aster Vale - Spring Sketchbook: Forest Studies');
  expect(chapter!.files.map(number)).toEqual([1, 0, 3, 4, 5, 6, 7, 8]);
  // A picture of a page (PNG).
  expect(chapter!.cover).toMatch(/^iVBOR/);

  await bar(page).getByRole('button', { name: 'Show in folder' }).click();
  expect(await last(page, 'reveal_path')).toMatchObject({
    path: expect.stringContaining('Forest Studies.pdf'),
  });
  await answer(page, { reveal_path: { fail: 'not-found' } });
  await bar(page).getByRole('button', { name: 'Show in folder' }).click();
  await expect(toast(page, /./).last()).toBeVisible();
  await bar(page).getByRole('button', { name: 'Close' }).click();
  await expect(bar(page).getByText('1 PDF made')).toHaveCount(0);

  await page.getByRole('button', { name: 'All tools' }).click();
  // What was picked is still picked.
  await page.getByRole('button', { name: 'Choose pictures' }).click();
  await expect(page.getByText('1 of 2 posts')).toBeVisible();
});

test('a picture is dragged to its place', async ({ page }) => {
  await open(page, '/#library', 'Library');
  const post = page.getByRole('article').filter({ hasText: 'Spring Sketchbook' });
  await post.getByRole('button', { name: 'Make a PDF' }).click();
  await expect(pictures(page)).toHaveCount(9);
  // (Once the list has unfolded.)
  await page.waitForTimeout(400);
  const name = (i: number) => page.locator('.sheet').nth(i).getAttribute('aria-label');
  const at = async (i: number) => {
    const spot = (await pictures(page).nth(i).boundingBox())!;
    return [spot.x + 30, spot.y + 30] as const;
  };
  await page.mouse.move(...(await at(0)));
  await page.mouse.down();
  await page.mouse.move(...(await at(1)), { steps: 4 });
  await page.mouse.move(...(await at(2)), { steps: 4 });
  await page.mouse.up();
  expect([await name(0), await name(1), await name(2)]).toEqual([
    '02_page.png',
    '03_page.png',
    '01_page.png',
  ]);
  // The other way, and there and back again.
  await page.mouse.move(...(await at(2)));
  await page.mouse.down();
  await page.mouse.move(...(await at(1)), { steps: 4 });
  await page.mouse.move(...(await at(0)), { steps: 4 });
  await page.mouse.move(...(await at(1)), { steps: 4 });
  await page.mouse.move(...(await at(2)), { steps: 4 });
  await page.mouse.up();
  expect(await name(2)).toBe('01_page.png');
  // Letting go does not leave it out, and passing over others does nothing.
  await expect(pictures(page).nth(2)).toHaveAttribute('aria-pressed', 'true');
  // (Nor in a browser that sends a click after the move, which this one does
  // not.)
  await page.evaluate(() => {
    const sheets = [...document.querySelectorAll('.sheet')];
    const held = sheets[2]!.querySelector('.picture')!;
    const mouse = { pointerType: 'mouse', bubbles: true };
    held.dispatchEvent(new PointerEvent('pointerdown', mouse));
    sheets[1]!.dispatchEvent(new PointerEvent('pointerenter', mouse));
    sheets[2]!.dispatchEvent(new PointerEvent('pointerenter', mouse));
    held.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  });
  await expect(pictures(page).nth(2)).toHaveAttribute('aria-pressed', 'true');
  await page.mouse.move(...(await at(0)), { steps: 4 });
  expect(await name(2)).toBe('01_page.png');
  // The other button of the mouse does not hold it, nor does another post.
  await page.mouse.down({ button: 'right' });
  await page.mouse.move(...(await at(1)), { steps: 4 });
  await page.mouse.up({ button: 'right' });
  expect(await name(0)).toBe('02_page.png');
  await page.getByRole('button', { name: 'Show pictures' }).click();
  await page.waitForTimeout(400);
  await page.mouse.move(...(await at(5)));
  await page.mouse.down();
  await page.mouse.move(...(await at(6)), { steps: 6 });
  await page.mouse.up();
  expect(await name(5)).toBe('06_page.png');
});

test('everything of a creator goes in one PDF, as wanted', async ({ page }) => {
  await open(page, '/#library', 'Library');
  await page.getByRole('button', { name: /^Aster Vale/ }).click();
  await page.locator('.current').getByRole('button', { name: 'Make a PDF' }).click();
  await expect(page.getByText('2 of 2 posts')).toBeVisible();
  await choice(page, 'All in one').click();
  await choice(page, 'A4').click();
  await expect(page.getByText('for printing')).toBeVisible();
  await choice(page, 'Smaller file').click();
  await expect(bar(page)).toContainText('up to about');
  await page.getByRole('combobox', { name: 'Order of posts' }).selectOption('newest');
  await page.getByRole('combobox', { name: 'Split long PDFs' }).selectOption('100');
  await page.getByRole('button', { name: 'Change' }).click();
  await expect(page.getByText('Pawchive\\PDF')).toBeVisible();
  await pick(page, 'D:\\Comics');
  await page.getByRole('button', { name: 'Change' }).click();
  await expect(page.getByText('D:\\Comics')).toBeVisible();
  await make(page).click();
  await expect(bar(page).getByText('1 PDF made')).toBeVisible();
  const request = await asked(page);
  expect(request).toMatchObject({ folder: 'D:\\Comics', paper: 'a4', smaller: true, split: 100 });
  expect(request.documents.map((d) => [d.name, d.chapters.map((c) => c.title)])).toEqual([
    ['Aster Vale', ['Spring Sketchbook: Forest Studies', 'Monthly Wallpapers - November']],
  ]);

  // The next time it looks the same.
  await page.reload();
  await expect(choice(page, 'All in one')).toHaveAttribute('aria-checked', 'true');
  await expect(choice(page, 'Smaller file')).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByText('D:\\Comics')).toBeVisible();
});

test('posts are found and picked', async ({ page }) => {
  await pdf(page);
  await box(page, 'All posts').click();
  await expect(page.getByText('0 of 2 posts')).toBeVisible();
  await expect(make(page)).toBeDisabled();
  await page.getByRole('textbox', { name: 'Search posts' }).fill('wall NOV');
  await expect(page.locator('ul.posts > li')).toHaveCount(1);
  await box(page, 'All posts').click();
  await page.getByRole('textbox', { name: 'Search posts' }).fill('nothing');
  await expect(box(page, 'All posts')).toHaveCount(0);
  await page.getByRole('textbox', { name: 'Search posts' }).fill('');
  await expect(page.getByText('1 of 2 posts')).toBeVisible();
  await box(page, 'Spring Sketchbook: Forest Studies').click();
  await expect(page.getByText('2 of 2 posts')).toBeVisible();
  // The name unfolds a post as well.
  await page.getByRole('button', { name: /^Monthly Wallpapers/ }).click();
  await expect(pictures(page)).toHaveCount(6);
  await page.getByRole('button', { name: 'Hide pictures' }).click();
  await expect(pictures(page)).toHaveCount(0);
  await page.getByRole('combobox', { name: 'Creator' }).selectOption({ label: 'Lumen Studio' });
  await expect(page.getByText('1 of 1 posts')).toBeVisible();
});

/** A library with this many posts of one creator. */
const library = (posts: number, size = 1000) => ({
  images: posts,
  videos: 0,
  bytes: posts * size,
  missing: 0,
  creators: [
    {
      key: 'patreon:7',
      service: 'patreon',
      site: 'pawchive',
      creatorId: '7',
      name: 'Aster',
      posts,
      images: posts,
      videos: 0,
      bytes: posts * size,
      at: 1,
    },
  ],
  posts: Array.from({ length: posts }, (_, i) => ({
    key: `patreon:7:${i}`,
    creatorKey: 'patreon:7',
    service: 'patreon',
    site: 'pawchive',
    creatorId: '7',
    postId: String(i),
    title: `Post ${i}`,
    creatorName: 'Aster',
    folder: '/x',
    at: i,
    posted: null,
    files: [{ hash: `${i}`, name: `${i}.png`, kind: 'image', size, path: `/x/${i}.png`, at: i }],
  })),
});

test('a long list comes in parts, and a huge PDF can be split', async ({ page }) => {
  await answer(page, { library_media: { value: library(90, 9_000_000) } });
  await pdf(page);
  const rows = page.locator('ul.posts > li');
  await expect(rows).toHaveCount(40);
  await page.getByRole('button', { name: 'Show more' }).click();
  await expect(rows).toHaveCount(80);
  await expect(bar(page)).toContainText('90 PDF files');
  await choice(page, 'All in one').click();
  await expect(bar(page)).toContainText('very large');
  await bar(page).getByRole('button', { name: 'Every 200 pages' }).click();
  await expect(bar(page).getByText('very large')).toHaveCount(0);
  await expect(page.getByRole('combobox', { name: 'Split long PDFs' })).toHaveValue('200');
});

test('posts whose day is not known go by number, or by when they were saved', async ({ page }) => {
  // Downloaded newest first, as a creator is.
  const three = library(3);
  three.posts.forEach((p) => (p.at = 9 - p.at));
  const names = page.locator('ul.posts strong');
  await answer(page, { library_media: { value: three } });
  await pdf(page);
  await expect(names).toHaveText(['Post 0', 'Post 1', 'Post 2']);
  three.posts.forEach((p) => (p.postId = `a${p.postId}`));
  await answer(page, { library_media: { value: three } });
  await page.reload();
  await expect(names).toHaveText(['Post 2', 'Post 1', 'Post 0']);
});

test('without pictures, or without an answer, it says so', async ({ page }) => {
  await answer(page, { library_media: { fail: 'broken' } });
  await pdf(page);
  await expect(page.getByText('broken')).toBeVisible();
  await answer(page, { library_media: { value: { ...library(0), creators: [] } } });
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(page.getByText('No pictures yet')).toBeVisible();
  await page.locator('main').getByRole('button', { name: 'Browse' }).click();
  await expect(page).toHaveURL(/#browse$/);
});

test('the work can be followed, stopped and left', async ({ page }) => {
  await pdf(page);
  // Just begun, it is not known how many there are.
  await says(page, 'making', { done: 0, total: 0 });
  await make(page).click();
  await expect(bar(page).getByRole('progressbar')).toHaveAttribute('aria-valuenow', '0');
  await says(page, 'making', { done: 3 });
  await expect(bar(page).getByText('3 of 9 pictures')).toBeVisible();
  // It is still there after a look elsewhere; a look that fails is repeated.
  await page.getByRole('button', { name: 'All tools' }).click();
  await page.goBack();
  await answer(page, { pdf_status: { fail: 'lost' } });
  await expect(toast(page, 'lost').first()).toBeVisible();
  await says(page, 'making', { done: 5 });
  await expect(bar(page).getByText('5 of 9 pictures')).toBeVisible();
  await says(page, 'stopped', {
    made: [{ path: 'D:/PDF/One.pdf', pages: 1, bytes: 5 }],
    madeCount: 1,
  });
  await expect(bar(page).getByText('What was finished is kept')).toBeVisible();
  await expect(bar(page).getByText('One.pdf')).toBeVisible();

  await usual(page, 'pdf_status');
  await make(page).click();
  await bar(page).getByRole('button', { name: 'Stop' }).click();
  expect(await times(page, 'pdf_stop')).toBe(1);
  await expect(make(page)).toBeVisible();
  // Left while the answer is on its way: nobody asks again.
  const come = await late(page, 'pdf_status', { value: status('making') });
  await make(page).click();
  await page.getByRole('button', { name: 'All tools' }).click();
  await come();
  const before = await times(page, 'pdf_status');
  await page.waitForTimeout(900);
  expect(await times(page, 'pdf_status')).toBe(before);
});

test('says what went wrong', async ({ page }) => {
  await pdf(page);
  await answer(page, { pdf_make: { fail: 'folder-unwritable: x' } });
  await make(page).click();
  await expect(toast(page, /folder/).first()).toBeVisible();
  await usual(page, 'pdf_make');

  await says(page, 'failed', { error: 'the disk is full' });
  await make(page).click();
  await expect(bar(page).getByText('could not be made')).toBeVisible();
  await expect(bar(page).getByText(/full/i)).toBeVisible();

  await says(page, 'done', { leftOut: 2, leftOutFiles: ['D:/x/a.avif', 'D:/x/b.avif'] });
  await make(page).click();
  await expect(bar(page).getByText('None of these pictures')).toBeVisible();
  await expect(bar(page).getByText('2 pictures left out')).toBeVisible();
  await expect(bar(page).getByText('b.avif')).toBeVisible();

  const made = [{ path: 'D:\\PDF\\One.pdf', pages: 4, bytes: 5000 }];
  await says(page, 'done', { made, madeCount: 3, leftOut: 2, leftOutFiles: ['x'] });
  await make(page).click();
  await expect(bar(page).getByText('and 2 more')).toBeVisible();
  await expect(bar(page).getByText('and 1 more')).toBeVisible();
});

test('on a phone it says where the PDF is, and the button stays in view', async ({ page }) => {
  await answer(page, { storage_access: { value: true } });
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, '/?platform=android#tools/pdf', 'Make a PDF');
  await expect(make(page)).toBeInViewport({ ratio: 1 });
  await page.getByRole('button', { name: 'Show pictures' }).first().click();
  await expect(page.getByText('Tap a picture')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Change' })).toHaveCount(0);
  await make(page).click();
  await expect(bar(page).getByText('Saved in')).toBeVisible();
  await expect(bar(page).getByRole('button', { name: 'Show in folder' })).toHaveCount(0);
  await expect(make(page)).toBeInViewport({ ratio: 1 });
});

test('title pages take any title', async ({ page }) => {
  // (What was chosen last time cannot be read, or not all of it.)
  const keep = (text: string) =>
    page.addInitScript((text) => localStorage.setItem('pdl.pdf', text), text);
  await keep('{');
  await pdf(page);
  await expect(choice(page, 'Picture')).toHaveAttribute('aria-checked', 'true');
  await keep(JSON.stringify({ paper: 'A9', titles: true, together: true, split: '5' }));
  const some = library(3);
  some.posts[0]!.title = `${'長い題名'.repeat(80)} and some words after it`;
  some.posts[1]!.title = ' ';
  await answer(page, { library_media: { value: some } });
  await page.reload();
  await expect(choice(page, 'Picture')).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByRole('switch', { name: 'Title pages' })).toBeChecked();
  await make(page).click();
  await expect.poll(async () => (await times(page, 'pdf_make')) > 0).toBe(true);
  const covers = (await asked(page)).documents.map((d) => d.chapters.map((c) => c.cover));
  expect(covers[0]).toHaveLength(3);
  expect(new Set(covers[0]).size).toBe(3);
  // All in one, of a single post: it has the name of the post.
  await box(page, 'All posts').click();
  await box(page, 'Post 2').click();
  await make(page).click();
  await expect
    .poll(async () => (await asked(page)).documents.map((d) => d.name))
    .toEqual(['Aster - Post 2']);
});

test('blur covers its pictures, too, until they are pointed at', async ({ page }) => {
  await answer(page, { get_settings: { patch: { blurPreviews: true } } });
  await open(page, '/#library', 'Library');
  const post = page.getByRole('article').filter({ hasText: 'Spring Sketchbook' });
  await post.getByRole('button', { name: 'Make a PDF' }).click();
  const picture = pictures(page).first().locator('img');
  await page.mouse.move(0, 0);
  await expect(picture).toHaveCSS('filter', /blur/);
  await pictures(page).first().hover();
  await expect(picture).toHaveCSS('filter', 'none');
});

test('the listing of the last time is there at once, and then corrected', async ({ page }) => {
  await answer(page, { library_kept: { value: library(2) } });
  await open(page, '/#help', 'Help');
  // The look at the disk is still on its way: what was there last time shows.
  const come = await late(page, 'library_media', { value: library(3) });
  await page.evaluate(() => (location.hash = '#tools/pdf'));
  const names = page.locator('ul.posts strong');
  await expect(names).toHaveCount(2);
  // Choices made meanwhile stay.
  await box(page, 'Post 1').click();
  await come();
  await expect(names).toHaveCount(3);
  await expect(box(page, 'Post 1')).not.toBeChecked();
  await expect(box(page, 'Post 0')).toBeChecked();
});

test('a post come for that is not listed yet waits for the look at the disk', async ({ page }) => {
  await open(page, '/#library', 'Library');
  await page.getByRole('article').filter({ hasText: 'Spring Sketchbook' }).waitFor();
  // Its creator goes before the look that follows: another one is chosen.
  await answer(page, { library_media: { value: library(1) } });
  await page
    .getByRole('article')
    .filter({ hasText: 'Spring Sketchbook' })
    .getByRole('button', { name: 'Make a PDF' })
    .click();
  await expect(page.locator('ul.posts strong')).toHaveText(['Post 0']);
});

test('a look that changes nothing, or ends after the page was left, is quiet', async ({ page }) => {
  await answer(page, { library_kept: { value: library(2) } });
  await open(page, '/#help', 'Help');
  await answer(page, { library_media: { value: null } });
  await page.evaluate(() => (location.hash = '#tools/pdf'));
  await expect(page.locator('ul.posts strong')).toHaveCount(2);
  await page.evaluate(() => (location.hash = '#help'));
  const come = await late(page, 'library_media', { value: library(3) });
  await page.evaluate(() => (location.hash = '#tools/pdf'));
  await expect(page.locator('ul.posts strong')).toHaveCount(2);
  await page.evaluate(() => (location.hash = '#help'));
  await expect(page).toHaveTitle(/^Help/);
  await come();
});

test('left before anything is listed, nothing is remembered', async ({ page }) => {
  await open(page, '/#help', 'Help');
  const slow = await late(page, 'library_kept', { value: null });
  await page.evaluate(() => (location.hash = '#tools/pdf'));
  await expect(page).toHaveTitle(/^Tools|^Make a PDF/);
  await page.evaluate(() => (location.hash = '#help'));
  await expect(page).toHaveTitle(/^Help/);
  await slow();
});

test('when the creator on show is gone, another one is chosen', async ({ page }) => {
  await answer(page, { library_kept: { value: library(2) } });
  await open(page, '/#help', 'Help');
  const gone = await late(page, 'library_media', { value: { ...library(0), creators: [] } });
  await page.evaluate(() => (location.hash = '#tools/pdf'));
  await expect(page.locator('ul.posts strong')).toHaveCount(2);
  await gone();
  await expect(page.getByText('No pictures yet')).toBeVisible();
});
