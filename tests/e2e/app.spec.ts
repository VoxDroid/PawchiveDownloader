import { expect, test, type Page } from './test';
import { answer, calls, menu } from './demo';
import { EMPTY_FILTER } from '../../src/lib/types';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';

async function openLink(page: Page, url: string) {
  const bar = page.getByRole('textbox', { name: /Paste a Pawchive/ });
  await bar.fill(url);
  await bar.press('Enter');
}

test.beforeEach(async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
});

test('every page opens from the sidebar', async ({ page }) => {
  const pages: Array<[string, string]> = [
    ['Downloads', 'Downloads'],
    ['History', 'History'],
    ['Watchlist', 'Watchlist'],
    ['Favorites', 'Favorites'],
    ['Statistics', 'Statistics'],
    ['Tools', 'Tools'],
    ['Logs', 'Logs'],
    ['Settings', 'Settings'],
    ['Help', 'Help'],
  ];
  await page.locator('nav button.more').click();
  for (const [link, heading] of pages) {
    // Badges (running jobs, new posts) are part of a link's name.
    await page
      .getByRole('navigation')
      .getByRole('link', { name: new RegExp(`^${link}`) })
      .click();
    await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible();
  }
  await page.keyboard.press('Control+1');
  await expect(page).toHaveURL(/#browse$/);
});

test('a creator can be browsed, filtered and queued', async ({ page }) => {
  await openLink(page, CREATOR);
  await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
  await expect(page.getByText('50 of 214 loaded')).toBeVisible();
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
  await page.getByRole('textbox', { name: 'Filter by title or ID' }).fill('Lighthouse');
  const rows = page.getByRole('option');
  await expect(rows.first()).toContainText('Lighthouse');
  await rows.first().click();
  await rows.nth(1).click({ modifiers: ['Shift'] });
  await expect(page.getByRole('button', { name: /Download 2 posts/ })).toBeVisible();
  await page.getByRole('button', { name: /Download 2 posts/ }).click();
  await expect(page.getByText('Added 2 posts to the queue')).toBeVisible();
  await page.getByRole('button', { name: 'Load 50 more' }).click();
  await expect(page.getByText(/of 100 loaded/)).toBeVisible();
});

test('a post shows its files and text', async ({ page }) => {
  await openLink(page, CREATOR);
  await page.getByRole('option').first().dblclick();
  const files = page.getByRole('listbox', { name: 'Files in this post' });
  await expect(files).toBeVisible();
  const first = files.getByRole('option').first();
  await expect(first).toHaveAttribute('aria-selected', 'true');
  await first.click();
  await expect(first).toHaveAttribute('aria-selected', 'false');
  await page.getByRole('radio', { name: 'Text' }).click();
  await expect(page.getByText('Thank you all for the support this month!')).toBeVisible();
});

test('the same download is not queued twice', async ({ page }) => {
  await openLink(page, CREATOR);
  await page.getByRole('option').first().dblclick();
  await page.getByRole('listbox', { name: 'Files in this post' }).waitFor();
  const download = page.getByRole('button', { name: /^Download \d+ files?$/ });
  await download.click();
  await expect(page.getByText(/^Added \d+ files? to the queue$/)).toBeVisible();
  await download.click();
  await expect(page.getByText('This download is already in the queue.')).toBeVisible();
});

test('the batch dialog counts links', async ({ page }) => {
  await page.keyboard.press('Control+Shift+B');
  const dialog = page.getByRole('dialog', { name: 'Queue many links' });
  await expect(dialog).toBeVisible();
  await dialog
    .getByRole('textbox')
    .fill(
      `${CREATOR}\nhttps://pawchive.pw/fanbox/user/90210/post/1\nnot a link\nhttps://example.com/x`,
    );
  await expect(dialog.getByText('1 creator')).toBeVisible();
  await expect(dialog.getByText('1 post')).toBeVisible();
  await expect(dialog.getByText('1 link from another site left out')).toBeVisible();
  const searches = dialog.getByText('Searches cannot be queued here');
  await expect(searches).toHaveCount(0);
  const before = await dialog.getByRole('textbox').inputValue();
  await dialog.getByRole('textbox').fill('https://pawchive.pw/posts?q=fog');
  await expect(searches).toBeVisible();
  await expect(dialog.getByRole('button', { name: /^Queue/ })).toHaveCount(0);
  await dialog.getByRole('textbox').fill('https://pawchive.pw/patreon/user/ https://kemono.cr/x');
  await expect(dialog.getByText('2 links lead to no post or creator')).toBeVisible();
  await expect(searches).toHaveCount(0);
  await dialog.getByRole('textbox').fill('');
  await expect(dialog.getByText('lead to no post')).toHaveCount(0);
  await dialog.getByRole('textbox').fill(before);
  // Closed without queueing, the links are still there the next time.
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await page.keyboard.press('Control+Shift+B');
  await expect(dialog.getByRole('textbox')).toHaveValue(/90210/);
  await dialog.getByRole('button', { name: 'Queue 2 links' }).click();
  await expect(page.getByText(/to the queue/)).toBeVisible();
});

test('jobs can be paused and resumed', async ({ page }) => {
  await page.getByRole('link', { name: /^Downloads/ }).click();
  const job = page.getByRole('article').filter({ hasText: 'Spring Sketchbook' });
  await job.getByRole('button', { name: 'Pause' }).click();
  await expect(job.getByText('Paused')).toBeVisible();
  await job.getByRole('button', { name: 'Resume' }).click();
  await expect(job.getByRole('button', { name: 'Pause' })).toBeVisible();
  await job.getByRole('button', { name: /Show \d+ items/ }).click();
  await expect(job.getByText('forest-01.png')).toBeVisible();
});

test('settings change the theme and the language', async ({ page }) => {
  await page.keyboard.press('Control+,');
  await page.getByRole('button', { name: 'Plum' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'plum');
  await page.getByRole('combobox', { name: 'Language' }).selectOption('ja');
  await expect(page.getByRole('navigation').getByRole('link', { name: 'ブラウズ' })).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('lang', 'ja');
});

test('a hand-drawn look redraws the app and Standard brings it back', async ({ page }) => {
  await page.keyboard.press('Control+,');
  const nav = page.getByRole('navigation').first();
  await expect(nav.locator('svg.hand')).toHaveCount(0);
  await page.getByRole('button', { name: 'Riso print' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-look', 'riso');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await expect(page.getByText('Riso print brings its own colors.', { exact: false })).toBeVisible();
  expect(await nav.locator('svg.hand').count()).toBeGreaterThan(5);
  await page.getByRole('button', { name: 'Neon' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-look', 'neon');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'midnight');
  await page.getByRole('button', { name: 'Standard', exact: true }).click();
  await expect(page.locator('html')).toHaveAttribute('data-look', 'standard');
  await expect(nav.locator('svg.hand')).toHaveCount(0);
});

test('the help guide can be searched', async ({ page }) => {
  await menu(page, 'help');
  await page.getByRole('textbox', { name: 'Search the guide' }).fill('socks5');
  await expect(page.getByRole('button', { name: 'Proxy and Tor' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Favorites' })).toHaveCount(0);
});

test('favorites can be edited', async ({ page }) => {
  await menu(page, 'favorites');
  const row = page.getByRole('article').filter({ hasText: 'Brush Pack' });
  await row.getByRole('button', { name: 'Edit favorite' }).click();
  const dialog = page.getByRole('dialog', { name: 'Edit favorite' });
  await dialog.getByRole('textbox', { name: 'Title' }).fill('Brushes');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(page.getByRole('button', { name: 'Brushes' })).toBeVisible();
});

test('a link already in favorites is not added or counted again', async ({ page }) => {
  await menu(page, 'favorites');
  const rows = page.getByRole('article');
  await expect(rows.first()).toBeVisible();
  const before = await rows.count();
  const box = page.getByPlaceholder(/Paste post or creator links/);
  await box.fill(`${CREATOR} ${CREATOR}`);
  await page.getByRole('button', { name: /Add to favorites/ }).click();
  await expect(page.getByText('Those are in your favorites already.')).toBeVisible();
  await expect(rows).toHaveCount(before);
  // A new one twice in the same paste counts once.
  const post = 'https://pawchive.pw/patreon/user/48151623/post/175580008';
  await box.fill(`${post} ${post}`);
  await page.getByRole('button', { name: /Add to favorites/ }).click();
  await expect(page.getByText('Added 1 favorite')).toBeVisible();
  await expect(rows).toHaveCount(before + 1);
});

test('a post with nothing picked and its text unticked queues nothing', async ({ page }) => {
  await openLink(page, `${CREATOR}/post/175580008`);
  const files = page.getByRole('listbox', { name: 'Files in this post' });
  await expect(files).toBeVisible();
  // Clear the selection, then untick the text.
  await page.getByRole('button', { name: 'Select none' }).click();
  await expect(page.getByText(/^0 of \d+ selected/)).toBeVisible();
  await page.getByRole('checkbox', { name: 'Save post text' }).uncheck();
  await page.getByRole('button', { name: 'Save post text only' }).click();
  await expect(page.getByText(/there is nothing to save/)).toBeVisible();
});

test('plain words search creators and open the one picked', async ({ page }) => {
  await openLink(page, 'moss');
  await expect(page.getByRole('heading', { name: 'Creators matching "moss"' })).toBeVisible();
  await page.locator('button.row').filter({ hasText: 'Moss and Marrow' }).click();
  await expect(page.getByRole('heading', { name: 'Moss and Marrow' })).toBeVisible();
});

test('a creator download can carry its own filters', async ({ page }) => {
  await openLink(page, CREATOR);
  await page.getByRole('button', { name: 'More options' }).click();
  await page.getByRole('button', { name: 'File filters' }).click();
  const dialog = page.getByRole('dialog');
  const skip = dialog.getByRole('textbox', { name: 'Skip posts with' });
  await skip.fill('wip');
  await skip.press('Enter');
  await expect(dialog.getByRole('button', { name: 'Remove wip' })).toBeVisible();
  await dialog.getByRole('button', { name: 'Apply' }).click();
  const filters = page.getByRole('button', { name: /File filters\s*1/ });
  await expect(filters).toBeVisible();
  // Cancelled, it stays as it was.
  await filters.click();
  await skip.fill('sketch');
  await skip.press('Enter');
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(filters).toBeVisible();
  await filters.click();
  await expect(dialog.getByRole('button', { name: 'Remove wip' })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Remove sketch' })).toHaveCount(0);
});

test('statistics list missing files and offer to fetch them again', async ({ page }) => {
  await menu(page, 'stats');
  await expect(page.getByRole('heading', { name: 'Most downloaded creators' })).toBeVisible();
  await page.getByRole('button', { name: 'Check now' }).click();
  await expect(page.getByText('3 files are missing, in 2 posts.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Download them again' })).toBeVisible();
});

test('Back returns to the creator as it was, and Browse keeps its place', async ({ page }) => {
  await openLink(page, CREATOR);
  const shown = page.locator('.view:not([hidden])');
  await expect(shown.locator('.row').first()).toBeVisible();
  // Mark the loaded list, to tell it was kept rather than loaded again.
  await shown.evaluate((el) => el.setAttribute('data-kept', 'yes'));
  await shown.locator('.row').nth(1).dblclick();
  await expect(page.locator('.view')).toHaveCount(2);
  const trail = page.getByRole('navigation', { name: 'Pages opened in Browse' });
  await expect(trail.locator('.now')).not.toHaveText('Post');

  await page.keyboard.press('Alt+ArrowLeft');
  await expect(page.locator('.view')).toHaveCount(1);
  await expect(page.locator('.view[data-kept="yes"]')).toBeVisible();
  await page.keyboard.press('Alt+ArrowRight');
  await expect(page.locator('.view')).toHaveCount(2);

  // Another page and back: the post is still open, the creator still kept.
  await page.getByRole('link', { name: /^Settings/ }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
  await page.getByRole('navigation').getByRole('link', { name: 'Browse', exact: true }).click();
  await expect(page.locator('.view')).toHaveCount(2);
  await page.getByRole('button', { name: 'Back (Alt+Left)' }).click();
  await expect(page.locator('.view[data-kept="yes"]')).toBeVisible();
  await trail.getByRole('button', { name: 'Start' }).click();
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
});

test('the library shows downloads by creator and opens them in its viewer', async ({ page }) => {
  await page.getByRole('navigation').getByRole('link', { name: 'Library' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Library' })).toBeVisible();
  await expect(page.getByText('34 images')).toBeVisible();
  const creators = page.getByRole('complementary', { name: 'Creators' });
  await creators.getByRole('button', { name: /Moss & Ember/ }).click();
  await expect(page.getByRole('heading', { level: 2, name: 'Moss & Ember' })).toBeVisible();
  await page.getByRole('radio', { name: 'Videos', exact: true }).click();
  await expect(page.locator('.tile')).toHaveCount(1);
  await page.getByRole('radio', { name: 'Images', exact: true }).click();
  await page.locator('.tile').first().click();
  const viewer = page.getByRole('dialog');
  await expect(viewer.getByText('1 / 7')).toBeVisible();
  await page.keyboard.press('ArrowRight');
  await expect(viewer.getByText('2 / 7')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(viewer).toBeHidden();
  // Search narrows the creators and posts.
  await creators.getByRole('button', { name: /All creators/ }).click();
  await page.getByRole('textbox', { name: 'Search names, tags and texts' }).fill('night market');
  await expect(page.getByRole('heading', { level: 3 })).toHaveText(['Night Market Concept Set']);
});

test('images open in the viewer and can be selected there', async ({ page }) => {
  await openLink(page, `${CREATOR}/post/175580025`);
  await page.getByRole('button', { name: 'View' }).first().click();
  const viewer = page.getByRole('dialog');
  await expect(viewer.getByText(/1 \/ \d+/)).toBeVisible();
  // Every file starts selected; the viewer can take one out and put it back.
  await viewer.getByRole('button', { name: 'Selected' }).click();
  await expect(viewer.getByRole('button', { name: 'Select', exact: true })).toBeVisible();
  await page.keyboard.press('Space');
  await expect(viewer.getByRole('button', { name: 'Selected' })).toBeVisible();
  // Zoom: the keyboard and the bar, back to fitting the window.
  const zoom = viewer.getByRole('toolbar', { name: 'Zoom' });
  await expect(zoom.getByText('100%')).toBeVisible();
  await page.keyboard.press('+');
  await expect(zoom.getByText('140%')).toBeVisible();
  await zoom.getByRole('button', { name: 'Fit', exact: true }).click();
  await expect(zoom.getByText('100%')).toBeVisible();
  await expect(viewer.getByRole('button', { name: 'Full screen (F)' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(viewer).toBeHidden();
});

test('recent posts load and stay loaded', async ({ page }) => {
  await page.getByRole('button', { name: /Recent posts/ }).click();
  await expect(page.getByRole('heading', { name: 'Recent posts' })).toBeVisible();
  const loading = page.getByText('Loading...');
  await expect(loading).toBeHidden({ timeout: 5000 });
  // It used to start over after every page, forever.
  await page.waitForTimeout(1500);
  await expect(loading).toBeHidden();
});

test('the sidebar collapses to icons and remembers it', async ({ page }) => {
  await page.getByRole('button', { name: 'Collapse sidebar' }).click();
  const nav = page.getByRole('navigation').first();
  await expect(nav.getByText('History', { exact: true })).toBeHidden();
  await menu(page, 'history');
  await expect(page.getByRole('heading', { name: 'History', exact: true })).toBeVisible();
  await page.reload();
  await expect(page.getByRole('button', { name: 'Expand sidebar' })).toBeVisible();
  await page.keyboard.press('Control+b');
  await expect(nav.getByText('History', { exact: true })).toBeVisible();
});

test('settings can be searched', async ({ page }) => {
  await page
    .getByRole('link', { name: /^Settings/ })
    .first()
    .click();
  const search = page.getByRole('textbox', { name: /Search settings/ });
  await search.fill('proxy');
  await expect(page.getByRole('heading', { name: 'Network' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Appearance' })).toBeHidden();
  await search.fill('zzzz nothing here');
  await expect(page.getByText('No setting matches')).toBeVisible();
  await search.fill('');
  await expect(page.getByRole('heading', { name: 'Appearance' })).toBeVisible();
});

test('a fresh install starts with the language and the download folder', async ({ page }) => {
  await page.goto('/?setup=1');
  await expect(page.getByRole('heading', { name: 'Welcome to Pawchive Downloader' })).toBeVisible();
  await page.getByRole('radio', { name: 'Deutsch' }).click();
  await expect(page.getByRole('radio', { name: 'Deutsch' })).toHaveAttribute(
    'aria-checked',
    'true',
  );
  await expect(page.locator('html')).toHaveAttribute('lang', 'de');
  await page.getByRole('button', { name: 'Weiter' }).click();
  await expect(
    page.getByRole('heading', { name: 'Wohin sollen Downloads gespeichert werden?' }),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Zurück' }).click();
  await expect(page.getByRole('radio', { name: 'Deutsch' })).toBeVisible();
  await page.getByRole('button', { name: 'Weiter' }).click();
  await page.getByRole('button', { name: 'Weiter' }).click();
  await expect(
    page.getByRole('navigation').getByRole('link', { name: 'Durchsuchen' }),
  ).toBeVisible();
});

test('files are organized from the Tools page and the run is undone', async ({ page }) => {
  await menu(page, 'tools');
  await page.getByRole('button', { name: 'Find creators' }).click();
  await expect(page.getByText('Creators in this folder')).toBeVisible();
  // With no creator ticked there is nothing to compare.
  for (const box of await page.getByRole('checkbox').all()) await box.click();
  await expect(page.getByRole('button', { name: 'Compare files' })).toBeDisabled();
  await page.getByRole('checkbox').first().click();
  await page.getByRole('button', { name: 'Compare files' }).click();

  const move = page.getByRole('button', { name: /^Move \d+ files$/ });
  await expect(move).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText('Already in place')).toBeVisible();
  // Back drops the plan; comparing again makes a new one.
  await page.getByRole('button', { name: 'Back' }).click();
  await expect(page.getByRole('button', { name: 'Compare files' })).toBeVisible();
  await page.getByRole('button', { name: 'Compare files' }).click();
  await expect(move).toBeVisible({ timeout: 15_000 });

  await move.click();
  await page
    .getByRole('dialog')
    .getByRole('button', { name: /^Move \d+ files$/ })
    .click();
  await expect(page.getByText(/^\s*Moved \d+ files\s*$/)).toBeVisible({ timeout: 15_000 });
  await page.getByRole('button', { name: 'Undo' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Undo' }).click();
  await expect(page.getByText(/^\s*Moved \d+ files back\s*$/)).toBeVisible({ timeout: 15_000 });
  // An undone run offers no second undo.
  await expect(page.getByRole('button', { name: 'Undo', exact: true })).toHaveCount(0);
});

test('a download can leave out files that are too small or too large', async ({ page }) => {
  // A size set by hand, or by a later version, stays among the choices.
  await answer(page, {
    get_settings: { patch: { filter: { ...EMPTY_FILTER, minSizeKb: 33 } } },
  });
  await page.goto('/');
  await openLink(page, CREATOR);
  await page.getByRole('button', { name: 'More options' }).click();
  const button = page.getByRole('button', { name: /File filters/ });
  await expect(button).toContainText('1');
  await button.click();
  const dialog = page.getByRole('dialog');
  // Each rule has its room, with none over the next.
  const boxes = await dialog.locator('.editor > *').evaluateAll((all) =>
    all.map((el) => {
      const inside = [...el.querySelectorAll('*')].map((e) => e.getBoundingClientRect().bottom);
      return { top: el.getBoundingClientRect().top, bottom: Math.max(...inside, 0) };
    }),
  );
  for (const [i, box] of boxes.slice(1).entries())
    expect(box.top, `rule ${i + 1}`).toBeGreaterThanOrEqual(boxes[i]!.bottom + 8);
  const smallest = dialog.getByRole('combobox', { name: 'Smallest file' });
  await expect(smallest).toHaveValue('33');
  await smallest.selectOption({ label: '100 KB' });
  await dialog.getByRole('combobox', { name: 'Largest file' }).selectOption({ label: '500 MB' });
  await dialog.getByRole('button', { name: 'Apply' }).click();
  // Both are one rule.
  await expect(button).toContainText('1');
  await page.locator('footer.bar .go button').click();
  await expect
    .poll(async () => (await calls(page, 'create_job')).at(-1))
    .toMatchObject({ request: { options: { filter: { minSizeKb: 100, maxSizeKb: 512000 } } } });
});
