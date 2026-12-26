import { expect, test, type Page } from './test';
import { answer } from './demo';

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';

async function open(page: Page, layout: string) {
  await page.goto(`/?layout=${layout}`);
  const field = page.locator('.linkbar input');
  await field.fill(CREATOR);
  await field.press('Enter');
  await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
}

const posts = (page: Page) => page.getByRole('option');

test('the title bar has the window buttons on every screen', async ({ page }) => {
  for (const address of ['/', '/?setup=1', '/?layout=simple']) {
    await page.goto(address);
    for (const name of ['Minimize', 'Maximize', 'Close window']) {
      await expect(page.getByRole('button', { name, exact: true })).toBeInViewport();
    }
  }
  await page.goto('/?platform=android');
  await expect(page.getByRole('heading', { name: 'Allow what the app needs' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Close window' })).toHaveCount(0);
});

test('the simple layout reaches every page and comes back', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 720 });
  await page.goto('/?layout=simple');
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
  const menu = page.getByRole('navigation', { name: 'All pages' });
  await page.getByRole('button', { name: 'All pages' }).click();
  await expect(menu.getByRole('link')).toHaveCount(12);
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await page.getByRole('button', { name: 'All pages' }).click();
  await menu.getByRole('link', { name: 'History' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'History' })).toBeVisible();
  await expect(menu).toHaveCount(0);
  await page.getByRole('button', { name: 'Back', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Drop a link on me' })).toBeVisible();
});

test('the simple layout picks pictures and downloads them', async ({ page }) => {
  await page.setViewportSize({ width: 420, height: 720 });
  await open(page, 'simple');
  // The link field makes room; Ctrl+L goes back to it.
  await expect(page.locator('.linkbar')).toBeHidden();
  await posts(page).nth(1).click();
  await expect(posts(page).nth(1)).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('button', { name: 'Download 1 post' })).toBeInViewport();
  await page.keyboard.press('Control+l');
  await expect(page.locator('.linkbar input')).toBeFocused();
});

test('posts show as pictures, a list and a table, and the keys move in each', async ({ page }) => {
  await open(page, 'gallery');
  const show = async (name: string) => {
    await page.keyboard.press('Control+,');
    await page.getByRole('radio', { name, exact: true }).click();
    await page.keyboard.press('Control+1');
  };
  await posts(page).first().focus();
  await page.keyboard.press('ArrowRight');
  await expect(posts(page).nth(1)).toBeFocused();
  await page.keyboard.press('Space');
  await expect(posts(page).nth(1)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowLeft');
  await expect(posts(page).first()).toBeFocused();
  // What was picked stays picked in the other ways of showing posts.
  for (const name of ['List', 'Table']) {
    await show(name);
    await expect(posts(page).nth(1)).toHaveAttribute('aria-selected', 'true');
    await posts(page).first().focus();
    await page.keyboard.press('ArrowDown');
    await expect(posts(page).nth(1)).toBeFocused();
  }
});

test('the table sorts by its columns', async ({ page }) => {
  await open(page, 'power');
  const first = posts(page).first();
  const before = await first.textContent();
  const header = page.getByRole('button', { name: /^Post(,|$)/ });
  await header.click();
  await expect(first).toContainText('Behind the Scenes');
  await expect(header).toHaveAccessibleName('Post, ascending');
  await header.click();
  await expect(header).toHaveAccessibleName('Post, descending');
  await header.click();
  await expect(header).toHaveAccessibleName('Post');
  expect(await first.textContent()).toBe(before);
});

test('the details show the post picked last, with the download beside', async ({ page }) => {
  await open(page, 'standard');
  const details = page.getByRole('complementary', { name: 'Details' });
  await expect(details.getByText('Click the posts you want')).toBeVisible();
  await posts(page).nth(1).click();
  await expect(details.getByText('Lighthouse Keeper, Final Colors')).toBeVisible();
  await expect(details.getByText('1 post picked')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Download 1 post' })).toBeInViewport();
  await details.getByRole('button', { name: 'Open post' }).click();
  await expect(
    page.getByRole('heading', { name: 'Lighthouse Keeper, Final Colors' }),
  ).toBeVisible();
});

test('a low window hides the picture, never the download button', async ({ page }) => {
  for (const [height, picture] of [
    [900, true],
    [720, false],
    [620, false],
  ] as const) {
    await page.setViewportSize({ width: 1280, height });
    await open(page, 'power');
    await posts(page).first().click();
    const button = page.getByRole('button', { name: 'Download 1 post' });
    await expect(button).toBeInViewport({ ratio: 1 });
    const dock = page.getByRole('region', { name: 'Download list' });
    const [below, above] = [await dock.boundingBox(), await button.boundingBox()];
    expect(above!.y + above!.height).toBeLessThanOrEqual(below!.y);
    await expect(page.locator('main aside .picture')).toBeVisible({ visible: picture });
    const count = page.getByText('1 post picked');
    await expect(count).toBeInViewport({ ratio: 1 });
    // Also with the words about a format that needs some.
    await page.getByRole('radio', { name: 'Comic', exact: false }).click();
    await expect(page.locator('main .mode-hint')).toBeVisible();
    await expect(count).toBeInViewport({ ratio: 1 });
    await expect(button).toBeInViewport({ ratio: 1 });
    // The options scroll between the two, and lie over neither.
    const box = async (what: ReturnType<Page['locator']>) => (await what.boundingBox())!;
    const picked = await box(page.locator('main aside .picked'));
    const options = await box(page.locator('main .bar .options'));
    expect(picked.y + picked.height).toBeLessThanOrEqual(options.y + 1);
    expect(options.y + options.height).toBeLessThanOrEqual((await box(button)).y + 1);
    const folder = page.locator('main button.folder');
    await folder.scrollIntoViewIfNeeded();
    const last = await box(folder);
    expect(last.y + last.height).toBeLessThanOrEqual(options.y + options.height + 1);
    // (The layout keeps the format for the next round.)
  }
});

test('a layout changes at once, part by part, and the bar switches back', async ({ page }) => {
  await page.goto('/');
  await page.keyboard.press('Control+,');
  const preset = (name: string) => page.locator('.preset', { hasText: name });
  await expect(preset('Standard')).toHaveAttribute('aria-pressed', 'true');
  await preset('Power').click();
  const list = page.getByRole('region', { name: 'Download list' });
  await expect(list).toBeVisible();
  // A mix of one's own is no preset.
  await page.getByRole('switch', { name: 'Details beside posts' }).click();
  await expect(page.locator('.preset[aria-pressed="true"]')).toHaveCount(0);
  await page.getByRole('switch', { name: 'Details beside posts' }).click();
  await page.getByRole('button', { name: 'Small window', exact: true }).click();
  await expect(preset('Simple')).toHaveAttribute('aria-pressed', 'true');
  await expect(list).toHaveCount(0);
  await page.getByRole('button', { name: 'Full window', exact: true }).click();
  await expect(preset('Power')).toHaveAttribute('aria-pressed', 'true');
  await expect(list).toBeVisible();
});

test('the docked download list pauses and resumes', async ({ page }) => {
  await page.goto('/?layout=power');
  const list = page.getByRole('region', { name: 'Download list' });
  await list.getByRole('button', { name: 'Pause all' }).click();
  await expect(list.getByText('Paused').first()).toBeVisible();
  await list.getByRole('button', { name: 'Resume all' }).click();
  await expect(list.getByRole('button', { name: 'Pause all' })).toBeVisible();
});

test('the docked download list says how long the last files take', async ({ page }) => {
  await answer(page, {
    list_jobs: {
      value: [
        {
          id: 'last',
          title: 'Last file',
          subtitle: '',
          creator: null,
          status: 'running',
          mode: 'individual',
          createdAt: 0,
          startedAt: 0,
          finishedAt: null,
          postCount: 1,
          stats: {
            total: 1,
            done: 0,
            failed: 0,
            skipped: 0,
            cancelled: 0,
            active: 1,
            bytes: 0,
            totalBytes: 120_000_000,
            partial: 0,
          },
          scan: null,
          error: null,
          speed: 1_000_000,
          current: ['a.png'],
          folder: 'D:/',
        },
      ],
    },
  });
  await page.goto('/?layout=power');
  const list = page.getByRole('region', { name: 'Download list' });
  await expect(list.locator('.row').first()).toContainText('2m 0s');
});

test('the docked download list folds, and stops one download', async ({ page }) => {
  await page.goto('/?layout=power');
  const list = page.getByRole('region', { name: 'Download list' });
  const first = list.locator('.row').first();
  await expect(first).toContainText(/\/s/);
  await first.getByRole('button', { name: 'Cancel' }).click();
  await expect(list.getByText('Cancelled').first()).toBeVisible();
  await list.getByRole('button', { name: 'Fold the list' }).click();
  await expect(first).toBeHidden();
  await page.reload();
  await expect(first).toBeHidden();
  await list.getByRole('button', { name: 'Unfold the list' }).click();
  await expect(first).toBeVisible();
});

test('the keys pick posts and reach the search field', async ({ page }) => {
  await open(page, 'power');
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  const picked = (n: number) =>
    expect(page.getByRole('complementary', { name: 'Details' })).toContainText(
      `${n} post${n === 1 ? '' : 's'} picked`,
    );
  // The heading is there before the posts are.
  await expect(posts(page).first()).toBeVisible();
  // Down starts at the first post; with Shift the posts on the way are picked.
  await page.keyboard.press('ArrowDown');
  await expect(posts(page).first()).toBeFocused();
  await page.keyboard.press('Shift+ArrowDown');
  await page.keyboard.press('Shift+ArrowDown');
  await picked(3);
  await page.keyboard.press('Shift+ArrowUp');
  await picked(2);
  await page.keyboard.press('Control+a');
  await picked(50);
  await page.keyboard.press('Control+f');
  const search = page.getByRole('textbox', { name: "Search this creator's posts" });
  await expect(search).toBeFocused();
  // In a field the keys are the field's, and behind a dialog nobody's.
  await search.fill('fog');
  await page.keyboard.press('Control+a');
  await picked(50);
  await page.keyboard.press('Control+Shift+b');
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Control+f');
  await expect(search).not.toBeFocused();
  await page.evaluate(() => {
    (document.activeElement as HTMLElement).blur();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true }));
  });
  await picked(50);
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  // A page without a search field leaves the keys to the window.
  await page.goto('/#downloads');
  await expect(page.getByRole('heading', { level: 1, name: 'Downloads' })).toBeVisible();
  await page.keyboard.press('Control+f');
  await expect(page.locator('input:focus')).toHaveCount(0);
});

test('More folds, stays folded, and opens for a page in it', async ({ page }) => {
  await page.goto('/');
  const nav = page.getByRole('navigation').first();
  const more = nav.getByRole('button', { name: 'More' });
  const tools = nav.getByRole('link', { name: 'Tools' });
  // Folded until asked for; the page that is open shows all the same.
  await expect(more).toHaveAttribute('aria-expanded', 'false');
  await expect(tools).toHaveCount(0);
  await page.goto('/#tools');
  await expect(tools).toHaveAttribute('aria-current', 'page');
  await expect(more).toHaveAttribute('aria-expanded', 'false');
  for (const unfolded of [true, false, true]) {
    await more.click();
    await expect(nav.getByRole('link', { name: 'History' })).toBeVisible({ visible: unfolded });
  }
  await page.reload();
  await expect(more).toHaveAttribute('aria-expanded', 'true');
});

test('a link typed on another page opens in Browse', async ({ page }) => {
  await page.goto('/#library');
  const field = page.locator('.linkbar input');
  await field.fill(CREATOR);
  await field.press('Enter');
  await expect(page).toHaveURL(/#browse$/);
  await expect(page.getByRole('heading', { name: 'Aster Vale' })).toBeVisible();
});

test('connection help explains the problem and sets up a way through', async ({ page }) => {
  await page.goto('/#settings');
  const help = page.getByRole('region', { name: 'Connection help' });
  await help.getByRole('button', { name: 'Check my connection' }).click();
  await expect(help.getByText('Everything can be reached.', { exact: false })).toBeVisible();
  await expect(help.getByRole('button', { name: 'Find a way through' })).toHaveCount(0);

  // Tor is chosen but not running.
  const proxy = page.getByRole('combobox', { name: 'Proxy', exact: true });
  await proxy.selectOption('tor');
  await help.getByRole('button', { name: 'Check my connection' }).click();
  await expect(help.getByText('The proxy does not answer')).toHaveCount(3);
  await help.getByRole('button', { name: 'Find a way through' }).click();
  await expect(help.getByText('Tor Browser')).toBeVisible();
  // Nothing has changed until the person says so.
  await expect(proxy).toHaveValue('tor');
  await help.getByRole('button', { name: 'Use this' }).click();
  await expect(page.getByRole('textbox', { name: 'Proxy address' })).toHaveValue(
    'socks5h://127.0.0.1:9150',
  );
  await expect(help.getByText('Everything can be reached.', { exact: false })).toBeVisible();
});

test('a dropdown works with the mouse and the keys', async ({ page }) => {
  await page.goto('/#settings');
  const proxy = page.getByRole('combobox', { name: 'Proxy', exact: true });
  const list = page.getByRole('listbox', { name: 'Proxy' });
  await proxy.click();
  await expect(list.getByRole('option')).toHaveCount(4);
  await list.getByRole('option', { name: 'No proxy' }).click();
  await expect(list).toHaveCount(0);
  await expect(proxy).toHaveValue('none');
  await expect(proxy).toBeFocused();
  // Letters, arrows and Enter choose; Escape leaves everything as it was.
  await page.keyboard.press('Enter');
  await page.keyboard.press('t');
  await page.keyboard.press('Enter');
  await expect(proxy).toHaveValue('tor');
  await page.keyboard.press('Space');
  await page.keyboard.press('Home');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Escape');
  await expect(list).toHaveCount(0);
  await expect(proxy).toHaveValue('tor');
  // A click beside it only closes it.
  await proxy.click();
  await expect(list).toBeVisible();
  await page.mouse.click(700, 70);
  await expect(list).toHaveCount(0);
});

test('tips show the keys as keys, and stay under the title bar', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Collapse sidebar' }).hover();
  const tip = page.locator('.tooltip.visible');
  await expect(tip.locator('kbd')).toHaveText(['Ctrl', 'B']);
  await page.getByRole('button', { name: 'Small window', exact: true }).hover();
  await expect(tip).toContainText('Small window');
  await expect(tip).toHaveClass(/bottom/);
});

test('failed files come with the reason and what to do', async ({ page }) => {
  await page.goto('/#downloads');
  await page.getByRole('button', { name: /14 (files|items)/ }).click();
  const why = page.getByRole('region', { name: 'What went wrong' });
  await expect(why.getByRole('listitem')).toHaveCount(2);
  await expect(why).toContainText('No longer on the server.');
  await why.getByRole('button', { name: 'Connection help' }).click();
  await expect(page.getByRole('button', { name: 'Check my connection' })).toBeVisible();
});
