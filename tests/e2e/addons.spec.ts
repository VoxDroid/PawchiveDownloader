import { expect, test, type Page } from './test';
import { answer, calls, emit, usual } from './demo';

const NAME = 'AI tags for the Library';

type Row = Record<string, unknown>;
/** The add-on as the core would say it, in some state. */
const addon = (state: Row, more: Row = {}) => [
  {
    id: 'ai-tags',
    version: 1,
    download: 0,
    installed: 0,
    license: 'Apache-2.0',
    source: 'huggingface.co',
    on: false,
    kept: false,
    work: null,
    ...state,
    ...more,
  },
];
const ABSENT = addon({ state: 'absent' }, { download: 378_536_000 });
const HERE = { installed: 378_536_000, kept: true, on: true };
const work = (done: number, total: number, waiting: string | null = null, failed = 0) => ({
  done,
  total,
  failed,
  waiting,
});
const ready = (more: Row = {}) => addon({ state: 'ready' }, { ...HERE, ...more });

async function open(page: Page, list: unknown = ABSENT) {
  await answer(page, { addons_list: { value: list } });
  await page.goto('/#settings/addons');
  await expect(block(page)).toBeVisible();
}
const section = (page: Page) => page.locator('#s-addons');
const block = (page: Page) => page.getByRole('group', { name: NAME });
const status = (page: Page) => block(page).locator('.status p');
const spoken = (page: Page) => block(page).locator('[aria-live]');
const button = (page: Page, name: string) => block(page).getByRole('button', { name, exact: true });
const buttons = (page: Page) => block(page).locator('.buttons button');
const toggle = (page: Page) => block(page).getByRole('switch', { name: NAME });
const bar = (page: Page) => block(page).getByRole('progressbar');
const dialog = (page: Page) => page.getByRole('dialog');
const send = (page: Page, list: unknown) => emit(page, 'addons', list);
/** The calls that change something, in order. */
const sent = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { __demo: { calls: Array<[string, Row]> } }).__demo.calls.filter(
      ([command]) => command.startsWith('addon_'),
    ),
  );

test('it says what it is before anything is asked for', async ({ page }) => {
  await open(page);
  await expect(section(page).getByRole('heading', { name: 'Add-ons' })).toBeVisible();
  await expect(section(page)).toContainText('Nothing is downloaded until you press Get.');
  await expect(block(page)).toContainText('361 MB to download, License: Apache-2.0');
  for (const text of [
    'Your pictures never leave this computer.',
    'downloaded from huggingface.co, and only after you press Get.',
    'nothing about sex, body shape or age',
    'tries to leave photos out',
    'about 1 to 2 seconds',
    'about 450 MB of memory',
    'The computer can be wrong.',
  ]) {
    await expect(block(page)).toContainText(text);
  }
  await expect(buttons(page)).toHaveText(['Get']);
  await expect(toggle(page)).toHaveCount(0);
  await expect(status(page)).toHaveCount(0);
  await expect(bar(page)).toHaveCount(0);
  expect(await sent(page)).toEqual([]);
  // The demo itself downloads nothing, and says so.
  await button(page, 'Get').click();
  await expect(page.locator('.toast')).toContainText('add-ons work only in the app');
  expect(await sent(page)).toEqual([['addon_get', { id: 'ai-tags' }]]);
});

test('the demo backend alone shows it as not there', async ({ page }) => {
  await page.goto('/#settings/addons');
  await expect(buttons(page)).toHaveText(['Get']);
  await expect(block(page)).toBeInViewport();
});

test('every state says where it stands and offers what fits it', async ({ page }) => {
  await open(page);
  const is = async (
    list: unknown,
    lines: string[],
    offered: string[],
    switched: boolean,
    progress: boolean,
  ) => {
    await send(page, list);
    await expect(status(page)).toHaveText(lines);
    await expect(buttons(page)).toHaveText(offered);
    await expect(toggle(page)).toHaveCount(switched ? 1 : 0);
    await expect(bar(page)).toHaveCount(progress ? 1 : 0);
  };
  await is(addon({ state: 'notHere' }), ['Not available on this system.'], [], false, false);
  await is(
    addon({ state: 'absent' }, { installed: 2000, kept: true, on: true }),
    ['The add-on is not on this computer yet. The tags found so far are kept.'],
    ['Get', 'Remove'],
    true,
    false,
  );
  const fetching = (offline: boolean) =>
    addon(
      { state: 'fetching', done: 104_857_600, total: 209_715_200, offline },
      { download: 104_857_600, installed: 104_857_600 },
    );
  await is(fetching(false), ['Downloading: 100 MB of 200 MB'], ['Pause', 'Stop'], false, true);
  await expect(bar(page)).toHaveAttribute('aria-valuenow', '50');
  await expect(bar(page)).toHaveAccessibleName(`Download of ${NAME}`);
  await expect(block(page)).toContainText('100 MB to download, 100 MB on disk');
  await is(
    fetching(true),
    [
      'Waiting for the network. The download goes on by itself. If it stays like this, check your connection, proxy or Tor.',
    ],
    ['Pause', 'Stop'],
    false,
    true,
  );
  const paused = (why: string | null, more: Row = {}) =>
    addon({ state: 'paused', done: 1024, total: 2048, why }, more);
  await is(paused(null), ['Paused: 1.00 KB of 2.00 KB'], ['Resume', 'Stop'], false, true);
  await is(paused(null, HERE), ['Paused: 1.00 KB of 2.00 KB'], ['Resume', 'Remove'], true, true);
  for (const [why, words] of [
    ['full', 'Not enough free space. Free some space, then press Resume.'],
    ['cannotWrite', 'The file could not be saved.'],
    ['network', 'Check your connection, proxy or Tor, then press Resume.'],
    ['checksum', 'The file did not arrive intact.'],
  ]) {
    await send(page, paused(why!));
    await expect(status(page)).toContainText(words!);
    await expect(status(page)).toHaveClass(/warn/);
    await expect(buttons(page)).toHaveText(['Resume', 'Stop']);
  }
  await is(
    paused('gone'),
    ['This file is no longer offered. Look for a newer version of the app.'],
    ['Resume', 'Look for a newer version', 'Stop'],
    false,
    true,
  );
  await is(addon({ state: 'checking' }), ['Checking the downloaded files.'], ['Stop'], false, true);
  await expect(bar(page)).not.toHaveAttribute('aria-valuenow');
  await is(
    addon({ state: 'updateThere' }, HERE),
    ['This version of the app needs a new download of this add-on.'],
    ['Download again', 'Remove'],
    true,
    false,
  );
  await is(
    addon({ state: 'damaged', why: 'files' }, HERE),
    ['Some of its files are damaged.'],
    ['Download again', 'Remove'],
    true,
    false,
  );
  await is(
    addon({ state: 'damaged', why: 'missing' }, HERE),
    ['Some of its files are missing. A virus scanner may have removed them.'],
    ['Download again', 'Remove'],
    true,
    false,
  );
  await is(addon({ state: 'removing', stuck: false }, HERE), ['Removing.'], [], false, true);
  await is(
    addon({ state: 'removing', stuck: true }, HERE),
    ['Some files are still in use. They are removed when the app starts again.'],
    ['Try again'],
    false,
    false,
  );
});

test('it tells how far the pictures are, and why it waits', async ({ page }) => {
  await open(page);
  const says = async (list: unknown, lines: string[], offered: string[]) => {
    await send(page, list);
    await expect(status(page)).toHaveText(lines);
    await expect(buttons(page)).toHaveText(offered);
  };
  await says(
    ready({ on: false }),
    ['No pictures are looked at, and found tags are hidden in the Library.'],
    ['Remove'],
  );
  await expect(block(page)).toContainText('361 MB on disk, License');
  await expect(block(page).locator('.switching')).toContainText('Off');
  await says(ready(), ['Looking for pictures.'], ['Pause', 'Remove']);
  await says(
    ready({ work: work(0, 0) }),
    ['There are no pictures in the Library yet.'],
    ['Remove'],
  );
  await says(
    ready({ work: work(1200, 4800) }),
    ['1,200 of 4,800 pictures looked at.'],
    ['Pause', 'Remove'],
  );
  await expect(bar(page)).toHaveAccessibleName('Pictures looked at');
  await expect(bar(page)).toHaveAttribute('aria-valuenow', '25');
  await expect(block(page).locator('.switching')).toContainText('On');
  await says(
    ready({ work: work(1, 4, 'paused') }),
    ['Paused: 1 of 4 pictures looked at.'],
    ['Resume', 'Remove'],
  );
  await says(ready({ work: work(0, 0, 'paused') }), ['Paused.'], ['Resume', 'Remove']);
  await says(
    ready({ work: work(1, 4, 'trouble') }),
    [
      'The pictures cannot be looked at right now. It may help to free some memory or disk space. The app tries again by itself.',
    ],
    ['Try again', 'Remove'],
  );
  await expect(status(page)).toHaveClass(/warn/);
  for (const [waiting, words] of [
    ['downloads', 'Waiting until your downloads are done.'],
    ['battery', 'Waiting until the computer is plugged in.'],
    ['busy', 'Waiting until another task is done.'],
  ]) {
    await says(
      ready({ work: work(1, 4, waiting!) }),
      [words!, '1 of 4 pictures looked at.'],
      ['Pause', 'Remove'],
    );
  }
  await says(
    ready({ work: work(4, 4, null, 1) }),
    [
      'All 4 pictures have been looked at. New ones follow by themselves.',
      '1 picture could not be read.',
    ],
    ['Remove'],
  );
});

test('each button asks the core for its own thing', async ({ page }) => {
  await open(page);
  const press = async (list: unknown, name: string, command: string, args: Row = {}) => {
    await send(page, list);
    const before = (await calls(page, command)).length;
    await button(page, name).click();
    await expect.poll(async () => (await calls(page, command)).length).toBe(before + 1);
    expect((await calls(page, command)).at(-1)).toEqual({ id: 'ai-tags', ...args });
  };
  const fetching = addon({ state: 'fetching', done: 0, total: 5, offline: false });
  await press(fetching, 'Pause', 'addon_pause');
  await press(addon({ state: 'paused', done: 1, total: 5, why: null }), 'Resume', 'addon_get');
  await press(addon({ state: 'damaged', why: 'files' }, HERE), 'Download again', 'addon_get');
  await press(ready({ work: work(1, 4) }), 'Pause', 'addon_work_pause', { paused: true });
  await press(ready({ work: work(1, 4, 'paused') }), 'Resume', 'addon_work_pause', {
    paused: false,
  });
  await press(ready({ work: work(1, 4, 'trouble') }), 'Try again', 'addon_get');
  await press(addon({ state: 'removing', stuck: true }, HERE), 'Try again', 'addon_remove');
  await send(page, ready());
  await toggle(page).click();
  await expect(toggle(page)).not.toBeChecked();
  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
  expect(await calls(page, 'addon_set_on')).toEqual([
    { id: 'ai-tags', on: false },
    { id: 'ai-tags', on: true },
  ]);
  await send(page, addon({ state: 'paused', done: 1, total: 5, why: 'gone' }));
  await button(page, 'Look for a newer version').click();
  await expect(page).toHaveURL(/#about/);
});

test('what would be lost is asked about first', async ({ page }) => {
  await open(page, ready());
  await button(page, 'Remove').click();
  await expect(dialog(page)).toHaveAccessibleName(`Remove ${NAME}?`);
  await expect(dialog(page)).toContainText('That frees 361 MB. Your pictures stay as they are.');
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toHaveCount(0);
  await button(page, 'Remove').click();
  await dialog(page).getByRole('button', { name: 'Cancel' }).click();
  expect(await calls(page, 'addon_remove')).toEqual([]);
  await button(page, 'Remove').click();
  await dialog(page).getByRole('button', { name: 'Remove' }).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(await calls(page, 'addon_remove')).toEqual([{ id: 'ai-tags' }]);

  const fetching = (done: number) =>
    addon({ state: 'fetching', done, total: 5000, offline: false });
  await send(page, fetching(1000));
  await button(page, 'Stop').click();
  await expect(dialog(page)).toHaveAccessibleName('Stop the download?');
  await expect(dialog(page)).toContainText('What was downloaded so far is deleted.');
  await dialog(page).getByRole('button', { name: 'Keep it' }).click();
  expect(await calls(page, 'addon_remove')).toHaveLength(1);
  await button(page, 'Stop').click();
  await dialog(page).getByRole('button', { name: 'Stop' }).click();
  await expect.poll(async () => (await calls(page, 'addon_remove')).length).toBe(2);

  // A download that ended while it was asked about is not one to stop.
  await send(page, fetching(1000));
  await button(page, 'Stop').click();
  await send(page, ready());
  await expect(dialog(page)).toHaveCount(0);

  // Nothing fetched, or only leftovers: nothing to ask.
  await send(page, fetching(0));
  await button(page, 'Stop').click();
  await expect.poll(async () => (await calls(page, 'addon_remove')).length).toBe(3);
  await send(page, addon({ state: 'absent' }, { installed: 10 }));
  await button(page, 'Remove').click();
  await expect.poll(async () => (await calls(page, 'addon_remove')).length).toBe(4);
  await expect(dialog(page)).toHaveCount(0);
});

test('what does not work is said in plain words', async ({ page }) => {
  await open(page, ready({ work: work(1, 4) }));
  const toasts = page.locator('.toast');
  await answer(page, { addon_work_pause: { fail: 'busy' } });
  await button(page, 'Pause').click();
  await expect(toasts.last()).toContainText('It is still being removed.');
  await answer(page, { addon_set_on: { fail: 'unknown-addon' } });
  await toggle(page).click();
  await expect(toasts.last()).toContainText('The app does not know this add-on.');
  // Not switched after all.
  await expect(toggle(page)).toBeChecked();
  await answer(page, { addon_remove: { fail: 'remove-failed' } });
  await button(page, 'Remove').click();
  await dialog(page).getByRole('button', { name: 'Remove' }).click();
  await expect(toasts.last()).toContainText('Some files are still in use.');
  await send(page, addon({ state: 'absent' }));
  await answer(page, { addon_get: { fail: 'not-supported' } });
  await button(page, 'Get').click();
  await expect(toasts.last()).toContainText('Not available on this system.');
  await usual(page, 'addon_get');
});

test('the focus stays on its button, or goes to the name', async ({ page }) => {
  await open(page);
  await button(page, 'Get').focus();
  await page.keyboard.press('Enter');
  const fetching = addon({ state: 'fetching', done: 1, total: 5, offline: false });
  await send(page, fetching);
  await expect(button(page, 'Pause')).toBeFocused();
  await send(page, addon({ state: 'paused', done: 1, total: 5, why: null }));
  await expect(button(page, 'Resume')).toBeFocused();
  await send(page, addon({ state: 'removing', stuck: false }));
  await expect(block(page).getByRole('heading', { name: NAME })).toBeFocused();
  // Focus that was somewhere else stays there.
  const search = page.getByRole('textbox', { name: 'Search settings (Ctrl+F)' });
  await search.focus();
  await send(page, fetching);
  await expect(button(page, 'Pause')).toBeVisible();
  await expect(search).toBeFocused();
});

test('a screen reader is told of new states, not of every step', async ({ page }) => {
  await open(page);
  await expect(spoken(page)).toHaveText('');
  const fetching = (done: number) =>
    addon({ state: 'fetching', done, total: 5000, offline: false });
  await send(page, fetching(1));
  await expect(spoken(page)).toHaveText('Downloading.');
  await send(page, fetching(4000));
  await expect(status(page)).toContainText('3.91 KB');
  await expect(spoken(page)).toHaveText('Downloading.');
  await send(page, ready({ work: work(1, 4) }));
  await expect(spoken(page)).toHaveText('Looking at pictures.');
  await send(page, ready({ work: work(4, 4) }));
  await expect(spoken(page)).toHaveText('All pictures have been looked at.');
});

test('the settings search and the section links find it', async ({ page }) => {
  await answer(page, { addons_list: { value: ABSENT } });
  await page.goto('/#settings');
  const link = page.locator('.jump').getByRole('link', { name: 'Add-ons' });
  await expect(section(page)).not.toBeInViewport();
  await link.click();
  await expect(section(page)).toBeInViewport();
  const search = page.getByRole('textbox', { name: 'Search settings (Ctrl+F)' });
  for (const word of ['plugin', 'ai tags', 'huggingface']) {
    await search.fill(word);
    await expect(block(page)).toBeVisible();
    await expect(page.locator('#s-data')).toBeHidden();
  }
  await search.fill('speed limit');
  await expect(section(page)).toBeHidden();
});

test.describe('on Android', () => {
  test.use({ viewport: { width: 412, height: 892 } });

  test('there is nothing of it', async ({ page }) => {
    // (Even with tags that came along somehow.)
    await answer(page, {
      storage_access: { value: true },
      addons_list: { value: ready() },
    });
    await page.goto('/?platform=android#settings');
    await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
    await expect(section(page)).toHaveCount(0);
    await expect(page.locator('.jump').getByRole('link', { name: 'Add-ons' })).toHaveCount(0);
    await page.evaluate(() => (location.hash = 'library'));
    const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
    await search.fill('forest');
    await expect(page.locator('article.post')).toHaveCount(1);
    await expect(page.locator('article.post')).toContainText('Tags: forest');
    await expect(page.locator('article.post')).not.toContainText('Found by the computer');
    await page.locator('article.post .tile').first().click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(page.getByRole('dialog')).not.toContainText('Found by the computer');
    expect(await calls(page, 'ai_tags')).toEqual([]);
    expect((await calls(page, 'library_search')).at(-1)).toEqual({ query: 'forest' });
  });
});

test.describe('in the Library', () => {
  async function library(page: Page, list: unknown = ready()) {
    await answer(page, { addons_list: { value: list } });
    await page.goto('/#library');
    await expect(page.locator('article.post')).toHaveCount(4);
  }
  const search = (page: Page) =>
    page.getByRole('textbox', { name: 'Search names, tags and texts' });
  const titles = (page: Page) => page.locator('article.post h3');
  const viewer = (page: Page) => page.getByRole('dialog');
  const found = (page: Page) => viewer(page).getByRole('group', { name: 'Found by the computer' });
  const SKETCH = 'Spring Sketchbook: Forest Studies';

  test('a search finds the tags of the computer, and says they are its own', async ({ page }) => {
    await library(page);
    await search(page).fill('blue hair');
    await expect(titles(page)).toHaveText([SKETCH]);
    await expect(page.locator('article.post')).toContainText('Found by the computer: Blue hair');
    await expect(page.locator('article.post')).not.toContainText('Tags:');
    expect((await calls(page, 'library_search')).at(-1)).toEqual({
      query: 'blue hair',
      tags: { blue: ['blue_hair'], hair: ['blue_hair'] },
    });
    expect((await calls(page, 'library_found_in')).at(-1)).toMatchObject({ tags: ['blue_hair'] });
    // The post's own tags are told apart.
    await search(page).fill('forest');
    await expect(page.locator('article.post')).toContainText('Tags: forest');
    await expect(page.locator('article.post')).toContainText('Found by the computer: Forest');
    // A word that is no tag sends none.
    await search(page).fill('crew');
    await expect(titles(page)).toHaveText(['Character Sheets Vol. 3']);
    expect((await calls(page, 'library_search')).at(-1)).toEqual({ query: 'crew' });
  });

  test('the tags come and go with the switch', async ({ page }) => {
    await library(page, ready({ on: false }));
    await search(page).fill('blue hair');
    await expect(page.getByText('Nothing matches')).toBeVisible();
    await send(page, addon({ state: 'damaged', why: 'files' }, HERE));
    await expect(titles(page)).toHaveText([SKETCH]);
    await expect(page.locator('article.post')).toContainText('Found by the computer: Blue hair');
    await send(page, ready({ on: false }));
    await expect(page.getByText('Nothing matches')).toBeVisible();
  });

  test('an open picture shows what was found in it', async ({ page }) => {
    await library(page);
    await page.locator('article.post').first().locator('.tile').first().click();
    await expect(found(page)).toContainText('Forest, Blue hair');
    await expect(found(page).getByRole('button')).toHaveCount(0);
    // Asked once for this picture and the ones beside it, and not again.
    const asked = (await calls(page, 'ai_tags')).length;
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowLeft');
    await expect(found(page)).toContainText('Forest, Blue hair');
    expect((await calls(page, 'ai_tags')).length).toBeLessThanOrEqual(asked + 1);
    // New tags are read again.
    await answer(page, { ai_tags: { value: {} } });
    await emit(page, 'library-words', null);
    await expect(found(page)).toHaveCount(0);
    await usual(page, 'ai_tags');
    await emit(page, 'library-words', null);
    await expect(found(page)).toBeVisible();
    // Switched off, they are not shown.
    await send(page, ready({ on: false }));
    await expect(found(page)).toHaveCount(0);
  });

  test('a video has no tags, and a picture without any shows no row', async ({ page }) => {
    await answer(page, { ai_tags: { fail: 'busy' } });
    await library(page);
    await page.locator('article.post').first().locator('.tile').first().click();
    await expect(viewer(page)).toBeVisible();
    await expect(found(page)).toHaveCount(0);
    await usual(page, 'ai_tags');
    await page.keyboard.press('ArrowRight');
    await expect(found(page)).toBeVisible();
    await viewer(page).locator('.strip').getByRole('button', { name: 'timelapse-1.mp4' }).click();
    await expect(found(page)).toHaveCount(0);
  });

  test('without the add-on nothing is asked about tags', async ({ page }) => {
    await library(page, ABSENT);
    await search(page).fill('forest');
    await expect(titles(page)).toHaveText([SKETCH]);
    await expect(page.locator('article.post')).not.toContainText('Found by the computer');
    await page.locator('article.post .tile').first().click();
    await expect(viewer(page)).toBeVisible();
    await expect(found(page)).toHaveCount(0);
    expect(await calls(page, 'ai_tags')).toEqual([]);
  });
});
