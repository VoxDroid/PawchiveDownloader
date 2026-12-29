import { expect, test, type Page } from './test';
import { answer, calls, menu, usual } from './demo';
import { last, open, times, toast } from './pages';

const bridge = (page: Page) => page.locator('#s-bridge');
const headline = (page: Page) => bridge(page).locator('.head strong');
const paired = (page: Page) => bridge(page).getByRole('list', { name: 'Paired browsers' });
const browser = (page: Page, name: string) =>
  paired(page).getByRole('listitem').filter({ hasText: name });
const code = (page: Page) => bridge(page).getByLabel('4 8 2 9 1 7');
const enable = (page: Page) =>
  page.getByRole('switch', { name: 'Accept downloads from the browser' });

const now = () => Date.now();
const pairing = (id: string, name: string, lastUsed: number | null, created = 3_600_000) => ({
  id,
  name,
  createdAt: now() - created,
  lastUsedAt: lastUsed === null ? null : now() - lastUsed,
});
const status = (more: object = {}) => ({
  running: true,
  port: 49517,
  pairings: [],
  code: null,
  codeExpiresAt: null,
  ...more,
});

/** Settings with the bridge switched on, on a clock the test can move. */
async function switchedOn(page: Page) {
  await answer(page, { get_settings: { patch: { bridgeEnabled: true } } });
  await page.clock.install();
  await open(page, '/#settings', 'Settings');
  await bridge(page).scrollIntoViewIfNeeded();
}

test('switched off, there is only the switch', async ({ page }) => {
  await open(page, '/#settings', 'Settings');
  await expect(enable(page)).not.toBeChecked();
  await expect(bridge(page).locator('.bridge')).toHaveCount(0);
  await enable(page).click();
  await expect
    .poll(async () => (await last(page, 'update_settings'))?.patch)
    .toEqual({
      bridgeEnabled: true,
    });
  await expect(bridge(page).getByText('Listening on 127.0.0.1:49517')).toBeVisible();
  await enable(page).click();
  await expect(bridge(page).locator('.bridge')).toHaveCount(0);
});

test('the paired browsers, the one in use first', async ({ page }) => {
  await switchedOn(page);
  await expect(headline(page)).toHaveText('Connected to Microsoft Edge');
  await expect(paired(page).getByRole('listitem')).toHaveCount(2);
  await expect(browser(page, 'Microsoft Edge')).toContainText('Pawchive Downloader, Paired');
  await expect(browser(page, 'Microsoft Edge').locator('.presence')).toHaveText('Connected');
  await expect(browser(page, 'Mozilla Firefox').locator('.presence')).toContainText(
    'Last seen 3 hours ago',
  );
});

test('browsers not seen yet are listed by when they were paired', async ({ page }) => {
  await answer(page, {
    bridge_status: {
      value: status({
        pairings: [pairing('a', 'opera', null, 7_200_000), pairing('b', 'vivaldi', null, 60_000)],
      }),
    },
  });
  await switchedOn(page);
  await expect(paired(page).getByRole('listitem')).toHaveText([/Vivaldi/, /Opera/]);
});

test('the headline counts who is connected, paired or nobody', async ({ page }) => {
  await answer(page, {
    bridge_status: {
      value: status({
        pairings: [
          pairing('a', 'firefox', null, 60_000),
          pairing('b', 'Brave: Pawchive: Downloader', 1000),
          pairing('c', 'Netscape: Helper', 2000),
        ],
      }),
    },
  });
  await switchedOn(page);
  await expect(headline(page)).toHaveText('2 browsers connected');
  // The one used or paired last comes first.
  await expect(paired(page).locator('.who strong')).toHaveText([
    'Brave',
    'Netscape: Helper',
    'Mozilla Firefox',
  ]);
  await expect(browser(page, 'Brave')).toContainText('Pawchive: Downloader, Paired');
  await expect(browser(page, 'Mozilla Firefox').locator('.presence')).toHaveText(
    'Not connected yet',
  );

  await answer(page, {
    bridge_status: { value: status({ pairings: [pairing('a', 'Vivaldi', null)] }) },
  });
  await page.clock.runFor(1100);
  await expect(headline(page)).toHaveText('1 browser paired, not connected right now');
  await answer(page, { bridge_status: { value: status() } });
  await page.clock.runFor(1100);
  await expect(headline(page)).toHaveText('No browser paired yet');
  await expect(bridge(page).getByRole('button', { name: 'Pair a browser' })).toBeEnabled();
  await expect(paired(page)).toHaveCount(0);
});

test('a bridge that does not start is said to have failed', async ({ page }) => {
  await answer(page, { bridge_status: { value: status({ running: false, port: null }) } });
  await switchedOn(page);
  await expect(headline(page)).toHaveText('Starting...');
  await expect(bridge(page).getByText('The bridge starts in a moment.')).toBeVisible();
  await expect(bridge(page).getByRole('button', { name: 'Pair a browser' })).toBeDisabled();
  await page.clock.runFor(7000);
  await expect(headline(page)).toHaveText('The bridge could not start');
  await expect(bridge(page).getByText('Another program may be using its ports.')).toBeVisible();
});

test('the reason the bridge gives is shown at once', async ({ page }) => {
  await answer(page, {
    bridge_status: { value: status({ running: false, error: 'permission denied' }) },
  });
  await switchedOn(page);
  await expect(headline(page)).toHaveText('The bridge could not start');
  await expect(bridge(page).getByText('The folder does not take files.')).toBeVisible();
});

test('a status that cannot be read counts as not started', async ({ page }) => {
  await answer(page, { bridge_status: { fail: 'busy' } });
  await switchedOn(page);
  await expect(headline(page)).toHaveText('Starting...');
  await usual(page, 'bridge_status');
  await page.clock.runFor(1100);
  await expect(headline(page)).toHaveText('Connected to Microsoft Edge');
});

test('a code counts down, can be copied, renewed and called off', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await switchedOn(page);
  const pair = bridge(page).getByRole('button', { name: 'Pair another browser' });
  await pair.click();
  await expect(code(page)).toBeVisible();
  await expect(bridge(page).getByText(/Works once, expires in (2:00|1:5\d)/)).toBeVisible();
  await expect(pair).toHaveCount(0);

  await bridge(page).getByRole('button', { name: 'Copy' }).click();
  await expect(toast(page, 'Copied to clipboard')).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('482917');

  await page.clock.fastForward(105_000);
  await expect(bridge(page).locator('.timer.low')).toContainText(/0:1\d/);
  await bridge(page).getByRole('button', { name: 'New code' }).click();
  await expect(bridge(page).getByText(/expires in (2:00|1:5\d)/)).toBeVisible();
  expect(await times(page, 'bridge_pair')).toBe(2);

  await bridge(page).getByRole('button', { name: 'Cancel' }).click();
  await expect(code(page)).toHaveCount(0);
  await expect(pair).toBeVisible();
  expect(await times(page, 'bridge_cancel_pairing')).toBe(1);
});

test('a code that ran out is taken away', async ({ page }) => {
  await switchedOn(page);
  await bridge(page).getByRole('button', { name: 'Pair another browser' }).click();
  await expect(code(page)).toBeVisible();
  await page.clock.fastForward(125_000);
  await expect(code(page)).toHaveCount(0);
  await expect(bridge(page).getByRole('button', { name: 'Pair another browser' })).toBeVisible();
});

test('without a clipboard the code stays on screen', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: () => Promise.reject(new Error('blocked')) },
    });
  });
  await switchedOn(page);
  await bridge(page).getByRole('button', { name: 'Pair another browser' }).click();
  await bridge(page).getByRole('button', { name: 'Copy' }).click();
  await expect(code(page)).toBeVisible();
  await expect(toast(page, 'Copied to clipboard')).toHaveCount(0);
});

test('a browser that pairs is welcomed, and its code is taken back', async ({ page }) => {
  await answer(page, { bridge_status: { value: status() } });
  await switchedOn(page);
  const pair = bridge(page).getByRole('button', { name: 'Pair a browser' });
  await expect(pair).toBeEnabled();
  // Held still from here: the next look would otherwise take the code away.
  await page.clock.pauseAt(Date.now() + 5000);
  await pair.click();
  await page.clock.runFor(100);
  await expect(code(page)).toBeVisible();

  const chrome = pairing('p3', 'Chrome: Pawchive Downloader', 500, 500);
  const offered = { code: '482917', codeExpiresAt: now() + 120_000 };
  await answer(page, { bridge_status: { value: status({ pairings: [chrome], ...offered }) } });
  await page.clock.runFor(1100);
  await expect(toast(page, 'Google Chrome is paired')).toBeVisible();
  const welcome = bridge(page).locator('.welcome');
  await expect(welcome).toContainText('Google Chrome is paired');
  await expect.poll(() => times(page, 'bridge_cancel_pairing')).toBe(1);
  // The core drops the code it was told to take back.
  await answer(page, { bridge_status: { value: status({ pairings: [chrome] }) } });
  await page.clock.runFor(1100);
  await expect(code(page)).toHaveCount(0);
  await welcome.getByRole('button', { name: 'Close' }).click();
  await expect(welcome).toHaveCount(0);
});

test('a browser that ends its pairing itself is not welcomed any longer', async ({ page }) => {
  await answer(page, { bridge_status: { value: status() } });
  await switchedOn(page);
  await bridge(page).getByRole('button', { name: 'Pair a browser' }).click();
  await answer(page, {
    bridge_status: { value: status({ pairings: [pairing('p3', 'Opera', 500, 500)] }) },
  });
  await page.clock.runFor(1100);
  await expect(bridge(page).locator('.welcome')).toContainText('Opera is paired');
  await answer(page, { bridge_status: { value: status() } });
  await page.clock.runFor(6000);
  await expect(bridge(page).locator('.welcome')).toHaveCount(0);
});

test('removing the browser just welcomed takes the welcome with it', async ({ page }) => {
  await answer(page, { bridge_status: { value: status() } });
  await switchedOn(page);
  await bridge(page).getByRole('button', { name: 'Pair a browser' }).click();
  // This one used up its code: none is left to take back.
  const opera = pairing('p3', 'Opera', 500, 500);
  await answer(page, {
    bridge_status: { value: status({ pairings: [opera] }) },
    bridge_revoke: { value: status() },
  });
  await page.clock.runFor(1100);
  await expect(bridge(page).locator('.welcome')).toContainText('Opera is paired');
  expect(await times(page, 'bridge_cancel_pairing')).toBe(0);

  // (The clock stands still until the bridge says so, too: a look at it in
  // between would find the browser paired again.)
  await page.clock.pauseAt(Date.now() + 5000);
  await browser(page, 'Opera').getByRole('button', { name: 'Remove this pairing' }).click();
  await answer(page, { bridge_status: { value: status() } });
  await page.clock.runFor(1100);
  await expect(bridge(page).locator('.welcome')).toHaveCount(0);
  await expect(paired(page)).toHaveCount(0);
  expect(await calls(page, 'bridge_revoke')).toEqual([{ id: 'p3' }]);
});

test('a pairing can be removed', async ({ page }) => {
  await switchedOn(page);
  await browser(page, 'Mozilla Firefox')
    .getByRole('button', { name: 'Remove this pairing' })
    .click();
  await expect(paired(page).getByRole('listitem')).toHaveCount(1);
  expect(await calls(page, 'bridge_revoke')).toEqual([{ id: 'p2' }]);
});

test('a change to the bridge that fails says why', async ({ page }) => {
  await switchedOn(page);
  await answer(page, {
    bridge_revoke: { fail: 'the disk is full' },
    update_settings: { fail: 'permission denied' },
  });
  await browser(page, 'Mozilla Firefox')
    .getByRole('button', { name: 'Remove this pairing' })
    .click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(paired(page).getByRole('listitem')).toHaveCount(2);
  await enable(page).click();
  await expect(toast(page, 'The folder does not take files.')).toBeVisible();
  await expect(enable(page)).toBeChecked();
});

test('leaving the page stops asking', async ({ page }) => {
  await switchedOn(page);
  await expect(headline(page)).toHaveText('Connected to Microsoft Edge');
  await menu(page, 'help');
  await expect(page.getByRole('heading', { level: 1, name: 'Help' })).toBeVisible();
  const before = await times(page, 'bridge_status');
  await page.clock.runFor(5000);
  expect(await times(page, 'bridge_status')).toBe(before);
});
