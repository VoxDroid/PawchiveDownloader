import { expect, test, type Page } from './test';

const from = (page: Page) => page.locator('.range .day').first();
const to = (page: Page) => page.locator('.range .day').nth(1);
const calendar = (page: Page) => page.getByRole('dialog', { name: /^(From|To)$/ });
const day = (page: Page, name: string) => calendar(page).getByRole('button', { name });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 18, 12));
  await page.goto('/?layout=standard');
  const field = page.locator('.linkbar input');
  await field.fill('https://pawchive.pw/patreon/user/48151623');
  await field.press('Enter');
  await expect(page.getByText('50 of 214 loaded')).toBeVisible();
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
});

test('two days picked with the mouse narrow the posts', async ({ page }) => {
  await from(page).click();
  await day(page, 'Tuesday, November 10, 2026').click();
  await expect(calendar(page)).toHaveCount(0);
  await expect(from(page)).toHaveAccessibleName('From: Nov 10, 2026');
  await expect(from(page)).toBeFocused();
  await expect(page.getByText('50 of 214 loaded')).toHaveCount(0);

  // Nothing before the first day can be the last one.
  await to(page).click();
  const early = day(page, 'Monday, November 9, 2026');
  await expect(early).toHaveAttribute('aria-disabled', 'true');
  await early.click({ force: true });
  await expect(calendar(page)).toBeVisible();
  await day(page, 'Today').click();
  await expect(to(page)).toHaveAccessibleName('To: Nov 18, 2026');

  // Cleared in the calendar, and with the button in the field.
  await to(page).click();
  await day(page, 'Clear').click();
  await expect(to(page)).toHaveAccessibleName('To');
  await page.getByRole('button', { name: 'Clear: From' }).click();
  await expect(from(page)).toBeFocused();
  await expect(page.getByText('50 of 214 loaded')).toBeVisible();
});

test('a day is picked with the keys', async ({ page }) => {
  await from(page).press('Enter');
  const focused = page.locator('.calendar .on:focus');
  const isOn = (name: string) => expect(focused).toHaveAccessibleName(name);
  await isOn('Wednesday, November 18, 2026');
  const steps: Array<[string, string]> = [
    ['ArrowLeft', 'Tuesday, November 17, 2026'],
    ['ArrowRight', 'Wednesday, November 18, 2026'],
    ['ArrowUp', 'Wednesday, November 11, 2026'],
    ['ArrowDown', 'Wednesday, November 18, 2026'],
    ['Home', 'Sunday, November 15, 2026'],
    ['End', 'Saturday, November 21, 2026'],
    ['PageUp', 'Wednesday, October 21, 2026'],
    ['PageDown', 'Saturday, November 21, 2026'],
    ['Shift+PageUp', 'Friday, November 21, 2025'],
    ['Shift+PageDown', 'Saturday, November 21, 2026'],
    ['x', 'Saturday, November 21, 2026'],
  ];
  for (const [key, name] of steps) {
    await page.keyboard.press(key);
    await isOn(name);
  }
  await page.keyboard.press('Enter');
  await expect(from(page)).toHaveAccessibleName('From: Nov 21, 2026');
});

test('another year is a few keys away, and Escape steps back', async ({ page }) => {
  await from(page).click();
  const title = calendar(page).locator('.title');
  await title.click();
  const focused = page.locator('.calendar .on:focus');
  for (const [key, name] of [
    ['ArrowLeft', 'October 2026'],
    ['ArrowRight', 'November 2026'],
    ['ArrowUp', 'August 2026'],
    ['ArrowDown', 'November 2026'],
    ['PageUp', 'November 2025'],
    ['PageDown', 'November 2026'],
  ] as const) {
    await page.keyboard.press(key);
    await expect(focused).toHaveAccessibleName(name);
  }
  await day(page, '2025').click();
  await expect(title).toHaveText('2025');
  await day(page, '2026').click();
  await day(page, 'March 2026').click();
  await expect(title).toHaveText('March 2026');
  await title.click();
  await page.keyboard.press('Escape');
  await expect(title).toHaveText('March 2026');
  await page.keyboard.press('Escape');
  await expect(calendar(page)).toHaveCount(0);
  await expect(from(page)).toHaveAccessibleName('From');
});

test('the calendar closes beside it, on Tab past its end and when the window changes', async ({
  page,
}) => {
  const ways = [
    () => page.mouse.click(1000, 600),
    () => page.setViewportSize({ width: 1100, height: 460 }),
    async () => {
      // Without room below it opens above; Today is its last button.
      await day(page, 'Today').focus();
      await page.keyboard.press('Tab');
    },
  ];
  for (const close of ways) {
    await from(page).click();
    await expect(calendar(page)).toBeVisible();
    await close();
    await expect(calendar(page)).toHaveCount(0);
  }
});

test('a phone keeps its own date picker', async ({ page }) => {
  await page.setViewportSize({ width: 412, height: 892 });
  await page.goto('/?platform=android');
  await page.getByRole('button', { name: 'Not now' }).click();
  const field = page.getByRole('textbox', { name: /Paste a Pawchive/ });
  await field.fill('https://pawchive.pw/patreon/user/48151623');
  await field.press('Enter');
  // The filters are still open from before.
  await expect(page.getByRole('button', { name: /^Filters/ }).first()).toHaveAttribute(
    'aria-pressed',
    'true',
  );
  await expect(page.locator('.range input[type="date"]')).toHaveCount(2);
});
