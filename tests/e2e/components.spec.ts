import { expect, test, type Page } from './test';
import { answer, calls, emit } from './demo';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';
const toast = (page: Page, words: string | RegExp) =>
  page.locator('.toast').filter({ hasText: words });

async function open(page: Page, text: string) {
  await page.locator('.linkbar input').fill(text);
  await page.locator('.linkbar input').press('Enter');
}

test('every page moves in, unless animations are off', async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { moved: string[] };
    w.moved = [];
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      w.moved.push(this.className.toString().split(' ')[0]!);
      return animate.apply(this, args);
    };
  });
  const moved = async (id: string) => {
    await page.evaluate((route) => {
      (window as unknown as { moved: string[] }).moved = [];
      location.hash = `#${route}`;
    }, id);
    await expect(page).toHaveTitle(new RegExp(`^${id}`, 'i'));
    await page.waitForTimeout(100);
    return page.evaluate(() => (window as unknown as { moved: string[] }).moved.includes('page'));
  };
  for (const layout of ['standard', 'simple']) {
    await page.goto(`/?layout=${layout}`);
    await expect(page.locator('.linkbar input')).toBeVisible();
    for (const id of ['history', 'watchlist', 'settings', 'browse'])
      expect(await moved(id), `${layout} ${id}`).toBe(true);
  }
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/?layout=standard');
  await expect(page.locator('.linkbar input')).toBeVisible();
  expect(await moved('history')).toBe(false);
});

test.describe('a dropdown', () => {
  const proxy = (page: Page) => page.getByRole('combobox', { name: 'Proxy', exact: true });
  const list = (page: Page) => page.getByRole('listbox', { name: 'Proxy' });

  test('opens upwards where there is no room below', async ({ page }) => {
    await page.goto('/#settings');
    await proxy(page).evaluate((el) => {
      const row = el.parentElement!;
      row.style.cssText = 'position:fixed;left:200px;bottom:4px';
    });
    await proxy(page).click();
    await expect(list(page)).toHaveClass(/up/);
    // A window that changes its size, or loses the focus, closes it.
    await page.setViewportSize({ width: 1000, height: 600 });
    await expect(list(page)).toHaveCount(0);
    await proxy(page).press('Enter');
    await expect(list(page)).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    await expect(list(page)).toHaveCount(0);
    // Little room either way: the list scrolls.
    await page.setViewportSize({ width: 1000, height: 150 });
    await proxy(page).press('Enter');
    const box = (await list(page).boundingBox())!;
    expect(box.height).toBeLessThan(120);
  });

  test('is driven by the keys alone', async ({ page }) => {
    await page.goto('/#settings');
    await proxy(page).focus();
    // Letters on the closed control are the system's.
    await page.keyboard.press('Shift');
    await expect(list(page)).toHaveCount(0);
    await page.keyboard.press('Alt+ArrowDown');
    await expect(list(page)).toBeFocused();
    const active = () =>
      list(page).evaluate((el) => el.querySelector('.active')!.textContent!.trim());
    // Two letters in a row are the start of one word; without a match it stays.
    await page.keyboard.press('n');
    await page.keyboard.press('o');
    expect(await active()).toBe('No proxy');
    await page.keyboard.press('q');
    await page.keyboard.press('Shift');
    expect(await active()).toBe('No proxy');
    await page.keyboard.press('End');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('Tab');
    await expect(list(page)).toHaveCount(0);
    // The one it has already changes nothing.
    const saved = (await calls(page, 'update_settings')).length;
    await proxy(page).press('F4');
    await page.keyboard.press('Enter');
    await expect(list(page)).toHaveCount(0);
    expect(await calls(page, 'update_settings')).toHaveLength(saved);
    // A press beside the list only closes it.
    await proxy(page).press('Enter');
    await page.mouse.click(5, 400);
    await expect(list(page)).toHaveCount(0);
    // The right button is not for it.
    await proxy(page).click({ button: 'right' });
    await expect(list(page)).toHaveCount(0);
  });

  test('is used with the mouse in a dialog too', async ({ page }) => {
    await page.goto('/');
    await open(page, 'https://pawchive.pw/posts');
    await page.getByRole('button', { name: 'More options' }).click();
    await page.locator('footer.bar').getByRole('button', { name: 'File filters' }).click();
    const dialog = page.getByRole('dialog');
    const largest = dialog.getByRole('combobox', { name: 'Largest file' });
    await largest.click();
    // (A click goes through only to what is on top.)
    await page
      .getByRole('listbox', { name: 'Largest file' })
      .getByRole('option', { name: '500 MB' })
      .click();
    await expect(largest).toHaveValue('512000');
    await expect(dialog).toBeVisible();
    // Tips are over dialogs as well.
    const layer = (selector: string) =>
      page.locator(selector).evaluate((el) => Number(getComputedStyle(el).zIndex));
    expect(await layer('[role="tooltip"]')).toBeGreaterThan(await layer('[role="dialog"]'));
  });

  test("is the phone's own picker on a phone", async ({ page }) => {
    await page.setViewportSize({ width: 412, height: 892 });
    await answer(page, { storage_access: { value: true } });
    await page.goto('/?platform=android#settings');
    const language = page.getByRole('combobox', { name: 'Language' });
    await language.dispatchEvent('mousedown', { button: 0 });
    await language.press('Enter');
    await expect(page.locator('.layer')).toHaveCount(0);
    await language.selectOption('de');
    await expect(page.getByRole('heading', { name: 'Einstellungen', level: 1 })).toBeVisible();
  });
});

test('a choice of a few moves with the arrow keys', async ({ page }) => {
  await page.goto('/');
  await open(page, CREATOR);
  await page.getByRole('button', { name: 'More options' }).click();
  const mode = page.locator('footer.bar').getByRole('radiogroup').first();
  const picked = () => mode.locator('[aria-checked="true"]').textContent();
  const first = await picked();
  await mode.press('ArrowRight');
  expect(await picked()).not.toBe(first);
  await mode.press('ArrowLeft');
  await mode.press('x');
  expect(await picked()).toBe(first);
  // From the first to the last.
  await mode.press('ArrowLeft');
  await expect(mode.getByRole('radio').last()).toBeChecked();
});

test('a tick box works with the keys', async ({ page }) => {
  await page.goto('/');
  await open(page, CREATOR);
  const box = page.locator('footer.bar').getByRole('checkbox').first();
  const before = await box.getAttribute('aria-checked');
  await box.press('Space');
  await expect(box).not.toHaveAttribute('aria-checked', before!);
  await box.press('x');
  await box.press('Enter');
  await expect(box).toHaveAttribute('aria-checked', before!);
});

test('a dialog closes with Back, Cancel and a click beside it, and keeps Tab inside', async ({
  page,
}) => {
  await page.goto('/?layout=standard');
  await expect(page.locator('.linkbar input')).toBeVisible();
  const dialog = page.getByRole('dialog');
  const show = async () => {
    await page.keyboard.press('Control+Shift+b');
    await expect(dialog).toBeVisible();
  };
  await show();
  for (let i = 0; i < 8; i += 1) {
    await page.keyboard.press('Tab');
    expect(await dialog.evaluate((el) => el.contains(document.activeElement))).toBe(true);
  }
  await page.goBack();
  await expect(dialog).toHaveCount(0);
  await show();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(dialog).toHaveCount(0);
  await show();
  await page.locator('.scrim').click({ position: { x: 20, y: 300 } });
  await expect(dialog).toHaveCount(0);
});

test('what is gone from the site is told, other failures lead to the connection help', async ({
  page,
}) => {
  await page.goto('/?layout=standard');
  await answer(page, { get_creator: { fail: 'not-found' } });
  await open(page, CREATOR);
  await expect(page.locator('.empty')).toContainText('does not have this page');
  await expect(page.getByRole('button', { name: 'Connection help' })).toHaveCount(0);
  await answer(page, { get_creator: { fail: 'timed out' } });
  await page.getByRole('button', { name: 'Retry' }).click();
  await page.getByRole('button', { name: 'Connection help' }).click();
  await expect(page).toHaveURL(/#settings\/network$/);
});

test('a filter is emptied with its button', async ({ page }) => {
  await page.goto('/');
  await open(page, CREATOR);
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
  const words = page.getByRole('textbox', { name: 'Filter by title or ID' });
  await words.fill('no such post');
  await expect(page.getByText('No posts match')).toBeVisible();
  await words.locator('..').getByRole('button', { name: 'Clear' }).click();
  await expect(words).toHaveValue('');
  await expect(page.getByRole('option').first()).toBeVisible();
});

test('tips come with the keyboard too, and go when the page moves', async ({ page }) => {
  await page.goto('/?layout=standard');
  const tip = page.locator('.tooltip.visible');
  const collapse = page.getByRole('button', { name: 'Collapse sidebar' });
  await collapse.press('Shift');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Shift+Tab');
  await expect(tip).toContainText('Collapse sidebar');
  await collapse.evaluate((el) => el.blur());
  await expect(tip).toHaveCount(0);
  await collapse.hover();
  await expect(tip).toBeVisible();
  await page.evaluate(() => document.dispatchEvent(new Event('scroll')));
  await expect(tip).toHaveCount(0);
  // Gone before it came.
  await page.waitForTimeout(600);
  await collapse.hover({ position: { x: 3, y: 3 } });
  await page.mouse.move(700, 500);
  await page.waitForTimeout(500);
  await expect(tip).toHaveCount(0);
});

test('a hand-drawn look has its cat on empty pages, and not on failures', async ({ page }) => {
  await answer(page, { library_media: { patch: { posts: [], creators: [] } } });
  await page.goto('/?look=sketchbook#library');
  const empty = page.locator('.empty').filter({ visible: true });
  await expect(empty.locator('svg').first()).toBeVisible();
  await expect(empty.locator('.badge')).toHaveCount(0);
  await answer(page, { get_creator: { fail: 'timed out' } });
  await page.locator('.linkbar input').fill(CREATOR);
  await page.locator('.linkbar input').press('Enter');
  await expect(page.locator('.empty .badge')).toBeVisible();
});

test.describe('the title bar', () => {
  test('changes Maximize to Restore and back', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Maximize', exact: true }).click();
    await page.getByRole('button', { name: 'Restore', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Maximize', exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Minimize' }).click();
    await page.getByRole('button', { name: 'Close window' }).click();
  });

  test('goes back inside Browse, and says when the window cannot change', async ({ page }) => {
    await page.setViewportSize({ width: 420, height: 720 });
    await page.goto('/?layout=simple');
    await open(page, CREATOR);
    await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
    await page.getByRole('button', { name: 'Back', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
    await answer(page, { update_settings: { fail: 'disk full' }, fit_window: { fail: 'no' } });
    await page.getByRole('button', { name: 'Full window' }).click();
    await expect(page.locator('.toast.error')).toBeVisible();
  });
});

const job = (id: string, status: string, stats: object = {}, patch: object = {}) => ({
  id,
  title: `Job ${id}`,
  subtitle: '',
  status,
  createdAt: Number(id),
  finishedAt: null,
  speed: 0,
  current: [],
  stats: {
    total: 4,
    done: 1,
    failed: 0,
    skipped: 0,
    cancelled: 0,
    active: 0,
    bytes: 0,
    totalBytes: 0,
    ...stats,
  },
  ...patch,
});

test('the docked list acts on each download and leads to its settings', async ({ page }) => {
  await answer(page, { list_jobs: { value: [] }, job_action: { value: null } });
  await page.goto('/?layout=power');
  const list = page.getByRole('region', { name: 'Download list' });
  await expect(list.getByText('The queue is empty')).toBeVisible();
  await emit(page, 'jobs', [
    job('1', 'done', { done: 4 }, { title: '' }),
    job('2', 'done', { total: 0, done: 0 }),
    job('3', 'failed', { failed: 1, partial: 0.5 }),
    job('4', 'paused', { total: 0, done: 0 }),
    job('5', 'running', {}, { speed: 2_000_000 }),
  ]);
  const row = (name: string) => list.locator('.row').filter({ hasText: name });
  await expect(list.locator('.row').nth(0)).toContainText('Job 4');
  await expect(list.getByText('Untitled')).toBeVisible();
  await expect(list.locator('.speed')).toContainText('/s');
  await row('Job 3').hover();
  await row('Job 3').getByRole('button', { name: 'Retry' }).click();
  await row('Job 4').hover();
  await row('Job 4').getByRole('button', { name: 'Resume' }).click();
  await answer(page, { job_action: { fail: 'disk full' } });
  await row('Job 5').hover();
  await row('Job 5').getByRole('button', { name: 'Pause' }).click();
  await expect(page.locator('.toast.error')).toBeVisible();
  expect(await calls(page, 'job_action')).toEqual([
    { jobId: '3', action: 'retry' },
    { jobId: '4', action: 'resume' },
    { jobId: '5', action: 'pause' },
  ]);
  // One that ends goes below those that still run.
  await emit(page, 'jobs', [job('4', 'done'), job('5', 'running')]);
  await expect(list.locator('.row').first()).toContainText('Job 5');
  await list.getByRole('button', { name: 'No speed limit' }).click();
  await expect(page).toHaveURL(/#settings\/downloads$/);
  await list.locator('.fact').nth(1).click();
  await expect(page).toHaveURL(/#settings\/network$/);
  await list.getByRole('button', { name: 'Download list' }).click();
  await expect(page).toHaveTitle(/^Downloads/);
});

test('the docked list says the speed limit', async ({ page }) => {
  await answer(page, { get_settings: { patch: { speedLimitKbps: 2048 } } });
  await page.goto('/?layout=power');
  await expect(page.getByRole('button', { name: /^Up to 2.* MB\/s$/ })).toBeVisible();
});

test('the side menu names the download whose posts are still looked up', async ({ page }) => {
  const jobs = [
    job('1', 'done', {}, { title: 'Over' }),
    job('2', 'resolving', {}, { title: 'Moss' }),
  ];
  await answer(page, { list_jobs: { value: jobs } });
  await page.goto('/?layout=standard');
  await expect(page.locator('nav .what')).toHaveText('Moss');
});

test('the small window shows the download that runs, and leads to it', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 720 });
  await answer(page, { list_jobs: { value: [job('1', 'running', {}, { title: '' })] } });
  await page.goto('/?layout=simple');
  const going = page.locator('.foot .going');
  await expect(going).toContainText('Untitled');
  await going.click();
  await expect(page).toHaveTitle(/^Downloads/);
});

test('a note can be closed, and its button acts once', async ({ page }) => {
  await page.goto('/?layout=standard');
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
  await emit(page, 'clipboard-links', CREATOR);
  await expect(page.locator('.toast')).toHaveCount(1);
  await page.locator('.toast .close').click();
  await expect(page.locator('.toast')).toHaveCount(0);
});

test.describe('full screen', () => {
  const button = (page: Page, name: string) =>
    page.getByRole('dialog').getByRole('button', { name });
  const full = (page: Page) => page.evaluate(() => document.fullscreenElement !== null);
  test.beforeEach(async ({ page }) => {
    await page.goto('/#library');
    await page.locator('article.post .grid button').first().click();
    await expect(page.getByRole('dialog')).toBeVisible();
  });

  test('is turned on and off with its button and F, and ends with the viewer', async ({ page }) => {
    await button(page, 'Full screen (F)').click();
    await expect(button(page, 'Leave full screen (F)')).toBeVisible();
    expect(await full(page)).toBe(true);
    await page.keyboard.press('f');
    await expect(button(page, 'Full screen (F)')).toBeVisible();
    await page.keyboard.press('Control+f');
    await page.keyboard.press('x');
    expect(await full(page)).toBe(false);
    await page.keyboard.press('F');
    await expect(button(page, 'Leave full screen (F)')).toBeVisible();
    // In a text field F is a letter.
    await page
      .locator('input')
      .first()
      .evaluate((el) =>
        el.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', bubbles: true })),
      );
    expect(await full(page)).toBe(true);
    await page.keyboard.press('Escape');
    await expect.poll(() => full(page)).toBe(false);
  });

  test('is not offered on a phone, which has it already', async ({ page }) => {
    await page.setViewportSize({ width: 412, height: 892 });
    await answer(page, { storage_access: { value: true } });
    await page.goto('/?platform=android#library');
    await page.locator('article.post .grid button').first().click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('f');
    expect(await full(page)).toBe(false);
    await expect(page.locator('.fs')).toHaveCount(0);
  });

  test('stays off when it is refused', async ({ page }) => {
    await page.evaluate(() => {
      Element.prototype.requestFullscreen = () => Promise.reject(new Error('refused'));
    });
    await button(page, 'Full screen (F)').click();
    await expect(button(page, 'Full screen (F)')).toBeVisible();
    await expect(toast(page, /./)).toHaveCount(0);
  });

  test('closing the viewer goes well when it cannot be left', async ({ page }) => {
    await button(page, 'Full screen (F)').click();
    await expect(button(page, 'Leave full screen (F)')).toBeVisible();
    const failed: string[] = [];
    page.on('pageerror', (e) => failed.push(e.message));
    await page.evaluate(() => {
      Document.prototype.exitFullscreen = () => Promise.reject(new Error('refused'));
    });
    await button(page, 'Close').last().click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    expect(failed).toEqual([]);
  });
});
