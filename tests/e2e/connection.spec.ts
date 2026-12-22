import { expect, test, type Page } from './test';
import { answer, calls, usual } from './demo';
import { open, times, toast } from './pages';

const help = (page: Page) => page.getByRole('region', { name: 'Connection help' });
const check = (page: Page) => help(page).getByRole('button', { name: 'Check my connection' });
const find = (page: Page) => help(page).getByRole('button', { name: 'Find a way through' });
const way = (page: Page, name: string) =>
  help(page).getByRole('listitem').filter({ hasText: name });

const UNREACHABLE = {
  sites: [
    { site: 'pawchive', ms: 0, problem: 'timeout' },
    { site: 'kemono', ms: 90, problem: null },
    { site: 'coomer', ms: 0, problem: 'connect' },
  ],
  script: true,
};
const FOUND = [
  { port: 9050, url: 'socks5h://127.0.0.1:9050' },
  { port: 1080, url: 'socks5h://127.0.0.1:1080' },
];

/** Checks while two sites cannot be reached; ways through are then tried for real. */
async function checkAndFail(page: Page) {
  await answer(page, {
    check_connection: { value: UNREACHABLE },
    find_proxies: { value: FOUND },
  });
  await check(page).click();
  await expect(way(page, 'Pawchive')).toContainText('No answer in time');
  await usual(page, 'check_connection');
}

test.beforeEach(async ({ page }) => {
  await open(page, '/#tools', 'Tools');
});

test('each site says whether it works, and a setup script is mentioned', async ({ page }) => {
  await page.clock.install();
  await page.reload();
  await expect(check(page)).toBeVisible();
  await answer(page, { check_connection: { value: UNREACHABLE } });
  // Held still, to see it while it checks.
  await page.clock.pauseAt(Date.now() + 5000);
  await check(page).click();
  await expect(help(page).getByRole('button', { name: 'Checking...' })).toBeDisabled();
  await page.clock.runFor(200);
  await expect(way(page, 'Kemono')).toContainText('Works, 90 ms');
  await expect(way(page, 'Coomer')).toContainText('Cannot be reached');
  await expect(help(page).getByText('Windows picks its proxy with a setup script.')).toBeVisible();
  await expect(find(page)).toBeVisible();
});

test('the ways through are tried, the best one first', async ({ page }) => {
  await checkAndFail(page);
  await find(page).click();
  await expect(help(page).getByText('Looking for Tor and VPN programs')).toBeVisible();
  const ways = help(page)
    .getByRole('listitem')
    .filter({ hasText: /Reaches/ });
  // The demo's Tor is not running, the other program is.
  await expect(ways).toHaveText([
    /Program on port 1080\s*Reaches 3 of 3 sites\s*Use this/,
    /Tor\s*Reaches 0 of 3 sites/,
  ]);
  await expect(way(page, 'Reaches 0').getByRole('button')).toHaveCount(0);
  const tried = (await calls(page, 'check_connection')).map((a) => a.proxy);
  expect(tried.slice(1)).toEqual([
    { mode: 'tor', url: '' },
    { mode: 'custom', url: 'socks5h://127.0.0.1:1080' },
  ]);

  await way(page, 'Program on port 1080').getByRole('button', { name: 'Use this' }).click();
  await expect(toast(page, 'Everything goes through Program on port 1080 now.')).toBeVisible();
  expect((await calls(page, 'update_settings')).at(-1)?.patch).toEqual({
    proxy: { mode: 'custom', url: 'socks5h://127.0.0.1:1080' },
  });
  await expect(help(page).getByText('Everything can be reached.')).toBeVisible();
});

test('a way that cannot be set says why and checks nothing again', async ({ page }) => {
  await checkAndFail(page);
  await find(page).click();
  // Listed once each has been tried.
  const use = way(page, 'Program on port 1080').getByRole('button', { name: 'Use this' });
  await expect(use).toBeVisible();
  await answer(page, { update_settings: { fail: 'the disk is full' } });
  const before = await times(page, 'check_connection');
  await use.click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await expect(toast(page, 'Everything goes through')).toHaveCount(0);
  expect(await times(page, 'check_connection')).toBe(before);
});

test('with a proxy of one’s own, nothing is tried through another program', async ({ page }) => {
  await answer(page, {
    get_settings: { patch: { proxy: { mode: 'custom', url: 'http://mine:8080' } } },
    find_proxies: {
      value: [
        { port: 9150, url: 'socks5h://127.0.0.1:9150' },
        { port: 1080, url: 'socks5h://127.0.0.1:1080' },
      ],
    },
    check_connection: { value: UNREACHABLE },
  });
  await page.reload();
  await check(page).click();
  await find(page).click();
  await expect(way(page, 'Tor Browser')).toContainText('Not tried, because it would replace');
  await expect(way(page, 'Tor Browser').getByRole('button', { name: 'Use this' })).toBeEnabled();
  await expect(way(page, 'Not tried')).toHaveText([/Tor Browser/, /Program on port 1080/]);
  expect(await times(page, 'check_connection')).toBe(1);
});

test('no program found says what to start', async ({ page }) => {
  await checkAndFail(page);
  await answer(page, { find_proxies: { value: [] } });
  await find(page).click();
  await expect(help(page).getByText('No proxy was found on this computer.')).toBeVisible();
});

test('a check or a search that fails says why and can be repeated', async ({ page }) => {
  await answer(page, { check_connection: { fail: 'timed out' } });
  await check(page).click();
  await expect(toast(page, 'The server took too long to answer')).toBeVisible();
  await expect(check(page)).toBeEnabled();
  await expect(help(page).getByRole('listitem')).toHaveCount(0);

  await checkAndFail(page);
  await answer(page, { find_proxies: { fail: 'permission denied' } });
  await find(page).click();
  await expect(toast(page, 'The folder does not take files.')).toBeVisible();
  await expect(find(page)).toBeEnabled();
  await expect(help(page).getByText('No proxy was found')).toHaveCount(0);
});
