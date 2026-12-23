import { expect, test, type Page } from './test';
import { answer, calls } from './demo';

/*
 * The viewers with the whole screen: always on a phone, on a computer in
 * full screen. library.spec.ts and post.spec.ts have them in a window.
 */
const PNG =
  'data:image/svg+xml;utf8,<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><rect width="400" height="300" fill="teal"/></svg>';
const GONE = 'data:video/mp4;base64,AAAA';

type Row = Record<string, unknown>;
const media = (name: string, kind = 'image', patch: Row = {}): Row => ({
  hash: name,
  name,
  kind,
  size: 1000,
  path: `/d/${name}`,
  at: 1,
  demo: kind === 'image' ? { src: PNG, thumb: PNG } : { src: GONE, thumb: PNG },
  ...patch,
});
const library = (files: Row[]) => ({
  storage_access: { value: true },
  library_media: {
    value: {
      posts: [
        {
          key: 'patreon:1:1',
          creatorKey: 'patreon:1',
          service: 'patreon',
          site: 'pawchive',
          creatorId: '1',
          postId: '1',
          title: 'Post',
          creatorName: 'Someone',
          folder: '/d',
          at: 1,
          files,
        },
      ],
      creators: [],
      images: 1,
      videos: 1,
      bytes: 1000,
      missing: 0,
    },
  },
});

const viewer = (page: Page) => page.locator('.viewing');
const picture = (page: Page) => page.locator('.zoom img');
const header = (page: Page) => viewer(page).locator('header');
const immersive = async (page: Page) => (await calls(page, 'set_immersive')).map((c) => c['on']);

type Step = [type: string, id: number, x: number, y: number];
const touch = (page: Page, on: string, steps: Step[]) =>
  page.evaluate(
    ([where, list]) => {
      const el = document.querySelector(where)!;
      for (const [type, pointerId, clientX, clientY] of list)
        el.dispatchEvent(
          new PointerEvent(type, {
            pointerId,
            clientX,
            clientY,
            pointerType: 'touch',
            bubbles: true,
          }),
        );
    },
    [on, steps] as const,
  );
const swipe = (page: Page, on: string, dx: number, dy: number) =>
  touch(page, on, [
    ['pointerdown', 1, 200, 300],
    ['pointermove', 1, 200 + dx, 300 + dy],
    ['pointerup', 1, 200 + dx, 300 + dy],
  ]);

const FILES = [media('one'), media('clip', 'video'), media('three')];

test.describe('on a phone', () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 800 });
    await answer(page, library(FILES));
    await page.goto('/?platform=android#library');
    await page.getByRole('button', { name: 'one', exact: true }).click();
    await expect(picture(page)).toBeVisible();
  });

  test('a picture fills the screen, without the bars of the system', async ({ page }) => {
    await expect.poll(() => immersive(page)).toEqual([true]);
    await expect
      .poll(() => picture(page).evaluate((el) => el.getBoundingClientRect().toJSON()))
      .toMatchObject({ left: 0, width: 400, height: 300 });
    await expect(viewer(page).locator('.bar')).toBeHidden();
    await answer(page, { set_immersive: { fail: 'gone' } });
    await header(page).getByRole('button', { name: 'Close' }).click();
    await expect(viewer(page)).toHaveCount(0);
    expect(await immersive(page)).toEqual([true, false]);
  });

  test('a tap takes the controls away and brings them back, two zoom', async ({ page }) => {
    await expect(header(page)).toBeVisible();
    await swipe(page, '.zoom', 2, 2);
    await expect(header(page)).toBeHidden();
    await expect(viewer(page).locator('.nav.next')).toBeHidden();
    // Beside the picture is a tap like any other, and never a way out.
    await swipe(page, '.zoom', 0, 0);
    await expect(header(page)).toBeVisible();
    await swipe(page, '.zoom', 0, 0);
    await swipe(page, '.zoom', 0, 0);
    await picture(page).dispatchEvent('dblclick', { clientX: 200, clientY: 400 });
    await expect(picture(page)).toHaveCSS('transform', /matrix\((?!1,)/);
    await page.waitForTimeout(400);
    await expect(header(page)).toBeVisible();
  });

  test('a picture follows the finger to the next one, or away', async ({ page }) => {
    const at = () => picture(page).evaluate((el) => (el as HTMLElement).style.transform);
    await touch(page, '.zoom', [
      ['pointerdown', 1, 200, 300],
      ['pointermove', 1, 150, 305],
    ]);
    await expect.poll(at).toContain('translate(-50px, 0px)');
    await touch(page, '.zoom', [['pointermove', 1, 205, 340]]);
    await expect.poll(at).toContain('translate(0px, 40px)');
    // A second finger takes over.
    await touch(page, '.zoom', [
      ['pointerdown', 2, 260, 340],
      ['pointerup', 2, 260, 340],
      ['pointerup', 1, 205, 340],
    ]);
    await expect.poll(at).toContain('translate(0px, 0px)');
    await expect(viewer(page)).toHaveAccessibleName('one');
    await swipe(page, '.zoom', 120, 0);
    await expect(viewer(page)).toHaveAccessibleName('three');
    await expect(viewer(page).locator('.stage')).toHaveClass(/slide/);
    await swipe(page, '.zoom', 10, 160);
    await expect(viewer(page)).toHaveCount(0);
  });

  test('a video has the same, and its controls leave by themselves', async ({ page }) => {
    await page.clock.install();
    await swipe(page, '.zoom', -120, 0);
    await expect(viewer(page)).toHaveAccessibleName('clip');
    await page.clock.runFor(3000);
    await expect(header(page)).toBeHidden();
    await swipe(page, 'video', 0, 0);
    await expect(header(page)).toBeVisible();
    // A mouse, another finger, the video's own controls and a touch that
    // the system took say nothing; a short way neither.
    await page.locator('video').dispatchEvent('pointerdown', { pointerType: 'mouse' });
    await touch(page, 'video', [
      ['pointerdown', 1, 200, 300],
      ['pointerdown', 2, 220, 300],
      ['pointerup', 2, 20, 300],
      ['pointerdown', 1, 200, 790],
      ['pointerup', 1, 20, 790],
      ['pointerdown', 1, 200, 300],
      ['pointercancel', 1, 200, 300],
      ['pointerup', 1, 20, 300],
    ]);
    await swipe(page, 'video', 40, 0);
    await expect(viewer(page)).toHaveAccessibleName('clip');
    await swipe(page, 'video', -120, 0);
    await expect(viewer(page)).toHaveAccessibleName('three');
    await swipe(page, '.zoom', 120, 0);
    await swipe(page, 'video', 0, 160);
    await expect(viewer(page)).toHaveCount(0);
  });
});

test('on a phone a video is a picture in the list, or a player where there is none', async ({
  page,
}) => {
  const odd = media('odd', 'video', { demo: { src: GONE, thumb: GONE } });
  await answer(page, library([media('one'), media('clip', 'video'), odd]));
  await page.goto('/?platform=android#library');
  const tiles = page.locator('article.post .frame');
  await expect(tiles.nth(0).locator('img')).toBeVisible();
  await expect(tiles.nth(0).locator('video')).toHaveCount(0);
  await expect(tiles.nth(1).locator('video')).toHaveCount(1);
  // Posts are no wider than the screen, whatever is left undrawn.
  await page.setViewportSize({ width: 360, height: 700 });
  const width = () =>
    page.locator('article.post').evaluate((el) => el.getBoundingClientRect().right);
  await expect.poll(width).toBe(360);
});

test('full screen on a computer: only the picture, until the mouse moves', async ({ page }) => {
  await answer(page, library(FILES));
  await page.goto('/#library');
  await page.getByRole('button', { name: 'one', exact: true }).click();
  await expect(viewer(page)).not.toHaveClass(/full/);
  await page.clock.install();
  await page.clock.runFor(4000);
  await expect(header(page)).toBeVisible();
  await page.keyboard.press('f');
  await expect(viewer(page)).toHaveClass(/full/);
  await page.clock.runFor(3000);
  await expect(header(page)).toBeHidden();
  await page.mouse.move(300, 300);
  await expect(header(page)).toBeVisible();
  // It counts from the last move.
  await page.clock.runFor(2000);
  await page.mouse.move(320, 300);
  await page.clock.runFor(2000);
  await expect(viewer(page)).not.toHaveClass(/bare/);
  await page.clock.runFor(1500);
  await expect(header(page)).toBeHidden();
  // A finger is no mouse; Tab needs something to go to.
  await viewer(page).dispatchEvent('pointermove', { pointerType: 'touch' });
  await expect(header(page)).toBeHidden();
  await page.keyboard.press('Tab');
  await expect(header(page)).toBeVisible();
  await expect(header(page).locator(':focus-visible')).toHaveCount(1);
  // Nor do they leave from under the keyboard.
  await page.clock.runFor(6000);
  await expect(viewer(page)).not.toHaveClass(/bare/);
  await page.mouse.click(550, 300);
  await page.clock.runFor(6000);
  await expect(header(page)).toBeHidden();
  expect(await immersive(page)).toEqual([]);
});
