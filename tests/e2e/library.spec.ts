import { expect, test, type Page } from './test';
import { answer, calls, emit, inApp, late, usual } from './demo';
import { toast } from './pages';

const SVG =
  'data:image/svg+xml;utf8,<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><rect width="400" height="300" fill="teal"/></svg>';
const GONE = 'data:image/png;base64,AAAA';
const CLIP = 'data:video/mp4;base64,AAAA';

type Row = Record<string, unknown>;
const media = (name: string, patch: Row = {}): Row => ({
  hash: name,
  name,
  kind: 'image',
  size: 1000,
  path: `/d/${name}`,
  at: 1,
  demo: { src: SVG, thumb: SVG },
  ...patch,
});
const post = (n: number, files: Row[], patch: Row = {}) => ({
  key: `patreon:1:${n}`,
  creatorKey: 'patreon:1',
  service: 'patreon',
  site: 'pawchive',
  creatorId: '1',
  postId: String(n),
  title: `Post ${n}`,
  creatorName: 'Someone',
  folder: `/d/${n}`,
  at: Date.parse('2026-11-01T00:00:00Z'),
  files,
  ...patch,
});
const gallery = (posts: ReturnType<typeof post>[], patch: Row = {}) => ({
  library_media: {
    value: {
      posts,
      creators: [
        {
          key: 'patreon:1',
          service: 'patreon',
          site: 'pawchive',
          creatorId: '1',
          name: 'Someone',
          posts: posts.length,
          images: 1,
          videos: 0,
          bytes: 1000,
          at: 1,
        },
      ],
      images: 1,
      videos: 0,
      bytes: 1000,
      missing: 0,
      ...patch,
    },
  },
});

async function show(page: Page, answers: Parameters<typeof answer>[1] = {}) {
  await answer(page, answers);
  await page.goto('/#library');
  await expect(page.getByRole('heading', { name: 'Library', level: 1 })).toBeVisible();
}
const posts = (page: Page) => page.locator('article.post');
const titles = (page: Page) => page.locator('article.post h3');
const viewer = (page: Page) => page.getByRole('dialog');
const open = (page: Page, name: string) =>
  page.getByRole('button', { name, exact: true }).first().click();

test('the posts are searched, sorted and kept to one creator or kind', async ({ page }) => {
  await show(page);
  await expect(posts(page)).toHaveCount(4);
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('night');
  await expect(titles(page)).toHaveText(['Night Market Concept Set']);
  await search.fill('nothing like it');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await search.fill('');
  await page.getByRole('radio', { name: 'Videos' }).click();
  await expect(posts(page)).toHaveCount(2);
  await page.getByRole('radio', { name: 'All', exact: true }).click();
  const order = page.getByRole('combobox', { name: 'Order', exact: true });
  await order.selectOption('oldest');
  await expect(titles(page).first()).toHaveText('Night Market Concept Set');
  await order.selectOption('title');
  await expect(titles(page).first()).toHaveText(/^Character Sheets/);
  await page.getByRole('radio', { name: 'L', exact: true }).click();
  await expect(page.locator('section.posts')).toHaveAttribute('style', /240px/);

  const creators = page.getByRole('complementary', { name: 'Creators' });
  await creators.getByRole('button', { name: /Aster Vale/ }).click();
  await expect(posts(page)).toHaveCount(2);
  // The one chosen stays in the list while others are searched for.
  await search.fill('lumen');
  await expect(creators.getByRole('button', { name: /Aster Vale/ })).toBeVisible();
  await search.fill('');
  await page.locator('.current').getByRole('button', { name: 'Open in Browse' }).click();
  await expect(page).toHaveTitle(/^Browse/);
  await page.goBack();
  await creators.getByRole('button', { name: /All creators/ }).click();
  await expect(posts(page)).toHaveCount(4);

  // How it was sorted and how large is remembered.
  await page.reload();
  await expect(order).toHaveValue('title');
  await expect(page.getByRole('radio', { name: 'L', exact: true })).toBeChecked();
});

test('it works when nothing can be remembered', async ({ page }) => {
  await page.addInitScript(() => {
    for (const name of ['getItem', 'setItem'] as const)
      Storage.prototype[name] = () => {
        throw new Error('blocked');
      };
  });
  await show(page);
  await expect(page.getByRole('combobox', { name: 'Order', exact: true })).toHaveValue('newest');
  await page.getByRole('radio', { name: 'S', exact: true }).click();
  await expect(page.locator('section.posts')).toHaveAttribute('style', /120px/);
});

test('an empty one leads to Browse, one that cannot be read is tried again', async ({ page }) => {
  await show(page, gallery([]));
  await page.locator('.empty').getByRole('button', { name: 'Browse' }).click();
  await expect(page).toHaveTitle(/^Browse/);
  await show(page, { library_media: { fail: 'disk gone' } });
  await expect(page.getByText('The library could not be read')).toBeVisible();
  await usual(page, 'library_media');
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(posts(page)).toHaveCount(4);
});

test('many posts come a part at a time, and files that are gone are told', async ({ page }) => {
  const many = Array.from({ length: 60 }, (_, i) => post(i, [media(`f${i}`)]));
  await show(page, gallery(many, { missing: 3 }));
  await expect(posts(page)).toHaveCount(16);
  // It also loads more by itself once it is in sight.
  await page.getByRole('button', { name: 'Show more' }).dispatchEvent('click');
  await expect(posts(page)).not.toHaveCount(16);
  const before = await posts(page).count();
  await posts(page).last().scrollIntoViewIfNeeded();
  await expect.poll(() => posts(page).count()).toBeGreaterThan(before);
  await page.getByRole('button', { name: '3 files are no longer on disk' }).click();
  await expect(page).toHaveTitle(/^Statistics/);
});

test('it is as it was after a look at another page', async ({ page }) => {
  const many = Array.from({ length: 30 }, (_, n) => post(n, [media(`file ${n}`)]));
  await show(page, gallery(many));
  await page
    .getByRole('radio', { name: 'Images' })
    .or(page.getByRole('button', { name: 'Images' }))
    .first()
    .click();
  const main = page.locator('main');
  await main.evaluate((el) => el.scrollTo(0, 900));
  await expect.poll(() => main.evaluate((el) => el.scrollTop)).toBe(900);
  await page.evaluate(() => (location.hash = '#settings'));
  await expect(page).toHaveTitle(/^Settings/);
  await page.evaluate(() => (location.hash = '#library'));
  await expect(posts(page).first()).toBeVisible();
  await expect.poll(() => main.evaluate((el) => el.scrollTop)).toBe(900);
});

test('left while it loads, it does not move the next page', async ({ page }) => {
  const many = Array.from({ length: 30 }, (_, n) => post(n, [media(`file ${n}`)]));
  await show(page, gallery(many));
  const main = page.locator('main');
  await main.evaluate((el) => el.scrollTo(0, 900));
  await page.evaluate(() => (location.hash = '#settings'));
  await expect(page).toHaveTitle(/^Settings/);
  const arrive = await late(page, 'library_media', gallery(many).library_media);
  await page.evaluate(() => (location.hash = '#library'));
  await expect(page).toHaveTitle(/^Library/);
  await page.evaluate(() => (location.hash = '#settings'));
  await expect(page).toHaveTitle(/^Settings/);
  await arrive();
  await page.waitForTimeout(200);
  expect(await main.evaluate((el) => el.scrollTop)).toBe(0);
});

test('a post is shown in its folder and in Browse', async ({ page }) => {
  await show(page);
  const first = posts(page).first();
  await first.getByRole('button', { name: 'Show in folder' }).click();
  expect(await calls(page, 'open_path')).toHaveLength(1);
  await answer(page, { open_path: { fail: 'not there' } });
  await first.getByRole('button', { name: 'Show in folder' }).click();
  await expect(page.locator('.toast.error')).toBeVisible();
  await first.getByRole('button', { name: 'Open in Browse' }).click();
  await expect(page).toHaveTitle(/^Browse/);
});

test('files found in the folder have no page to open', async ({ page }) => {
  const found = post(1, [media('a')], { creatorId: '', postId: '', site: '' });
  const answers = gallery([found]);
  Object.assign(answers.library_media.value.creators[0]!, { creatorId: '', site: '' });
  await show(page, answers);
  await expect(page.getByRole('button', { name: 'Open in Browse' })).toHaveCount(0);
  await page.getByRole('button', { name: /^Someone|Someone 1 file/ }).click();
  await expect(page.locator('.current')).toContainText('1 post');
  await open(page, 'a');
  await expect(viewer(page).getByRole('button', { name: 'Open in Browse' })).toHaveCount(0);
});

test('a download that ends brings its files in, also twice at once', async ({ page }) => {
  await show(page);
  await expect(posts(page)).toHaveCount(4);
  const job = (id: string, status = 'done') => ({
    id,
    title: id,
    status,
    finishedAt: 1,
    stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0 },
    speed: 0,
    current: [],
  });
  await answer(page, { ...gallery([post(1, [media('new')])]), list_jobs: { value: [] } });
  const before = (await calls(page, 'library_media')).length;
  // The second ends while the first is still being read in.
  const come = await late(page, 'library_media', gallery([post(1, [media('new')])]).library_media);
  await emit(page, 'jobs', [job('a')]);
  await emit(page, 'jobs', [job('a'), { ...job('b', 'failed'), finishedAt: null }]);
  await expect.poll(async () => (await calls(page, 'library_media')).length).toBe(before + 1);
  await come();
  await expect(posts(page)).toHaveCount(1);
  await expect.poll(async () => (await calls(page, 'library_media')).length).toBe(before + 2);
});

test('a video tile plays while the pointer is on it', async ({ page }) => {
  const clip = media('clip', { kind: 'video', demo: { src: CLIP, thumb: CLIP } });
  await show(page, gallery([post(1, [clip])]));
  await page.evaluate(() => {
    const w = window as unknown as { plays: string[] };
    w.plays = [];
    HTMLMediaElement.prototype.play = async () => {
      w.plays.push('play');
      throw new Error('blocked');
    };
    HTMLMediaElement.prototype.pause = () => void w.plays.push('pause');
  });
  const video = page.locator('.frame video');
  await video.dispatchEvent('loadeddata');
  await expect(video).toHaveClass(/ready/);
  await video.dispatchEvent('pointerenter');
  await video.dispatchEvent('pointerleave');
  // Far off the screen it is let go.
  await page.locator('.frame').evaluate((el) => (el.style.marginTop = '5000px'));
  await expect(video).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { plays: string[] }).plays)).toEqual([
    'play',
    'pause',
    'pause',
  ]);
});

test.describe('the viewer', () => {
  const SET = [
    post(1, [
      media('one'),
      media('two', { demo: { src: GONE, thumb: GONE } }),
      media('clip', { kind: 'video', demo: undefined }),
    ]),
    post(2, [media('four')]),
  ];

  test('moves with its buttons, keys and strip', async ({ page }) => {
    await show(page, gallery(SET));
    await open(page, 'one');
    await expect(viewer(page).locator('.count')).toHaveText('1 / 4');
    for (const [key, name] of [
      ['ArrowRight', 'two'],
      ['ArrowLeft', 'one'],
      ['ArrowLeft', 'four'],
      ['Control+ArrowLeft', 'four'],
      ['x', 'four'],
    ] as const) {
      await page.keyboard.press(key);
      await expect(viewer(page)).toHaveAccessibleName(name);
    }
    // A post with a single file has no strip.
    await expect(viewer(page).locator('.strip')).toHaveCount(0);
    await viewer(page).locator('.nav.next').click();
    await expect(viewer(page)).toHaveAccessibleName('one');
    await viewer(page).locator('.nav.prev').click();
    await expect(viewer(page)).toHaveAccessibleName('four');
    await viewer(page).locator('.nav.next').click();
    await viewer(page).locator('.strip').getByRole('button', { name: 'two' }).click();
    await expect(viewer(page)).toContainText('This image could not be loaded');
    await viewer(page).getByRole('button', { name: 'Open with the default app' }).last().click();
    expect(await calls(page, 'open_media')).toEqual([{ hash: 'two' }]);
    await answer(page, { open_media: { fail: 'gone' }, reveal_path: { fail: 'gone' } });
    await viewer(page).getByRole('button', { name: 'Open with the default app' }).first().click();
    await viewer(page).getByRole('button', { name: 'Show in folder' }).click();
    await expect(page.locator('.toast.error')).not.toHaveCount(0);
    expect(await calls(page, 'reveal_path')).toEqual([{ path: '/d/two' }]);
    await viewer(page).getByRole('button', { name: 'Open in Browse' }).click();
    await expect(page).toHaveTitle(/^Browse/);
    await expect(viewer(page)).toHaveCount(0);
  });

  test('keeps Tab inside, and gives the focus back however it closes', async ({ page }) => {
    await show(page, gallery(SET));
    const tile = page.getByRole('button', { name: 'one', exact: true });
    await tile.press('Enter');
    await expect(viewer(page)).toBeFocused();
    await page.keyboard.press('Shift+Tab');
    const inside = () =>
      page.evaluate(() => !!document.activeElement?.closest('[aria-modal="true"]'));
    expect(await inside()).toBe(true);
    await page.keyboard.press('Tab');
    expect(await inside()).toBe(true);
    await page.keyboard.press('Escape');
    await expect(viewer(page)).toHaveCount(0);
    await expect(tile).toBeFocused();
    await tile.click();
    await viewer(page)
      .locator('.scrim')
      .click({ position: { x: 4, y: 300 } });
    await expect(viewer(page)).toHaveCount(0);
    await tile.click();
    await viewer(page).locator('header').getByRole('button', { name: 'Close' }).click();
    await expect(viewer(page)).toHaveCount(0);
    await tile.click();
    await page.goBack();
    await expect(viewer(page)).toHaveCount(0);
    await expect(page).toHaveTitle(/^Library/);
  });

  test('shows them one after the other by itself', async ({ page }) => {
    await page.clock.install();
    await show(page, gallery([SET[0]!]));
    await page.clock.runFor(1000);
    await open(page, 'one');
    await page.clock.runFor(1000);
    await page.keyboard.press('Space');
    await expect(viewer(page).getByRole('button', { name: /^Stop the slideshow/ })).toBeVisible();
    await page.clock.runFor(4500);
    await expect(viewer(page)).toHaveAccessibleName('two');
    // One that cannot be shown does not hold it up, and a video plays to its end.
    await page.clock.runFor(4500);
    await expect(viewer(page)).toHaveAccessibleName('clip');
    const video = viewer(page).locator('video');
    await video.dispatchEvent('loadeddata');
    await video.dispatchEvent('ended');
    await expect(viewer(page)).toHaveAccessibleName('one');
    await viewer(page)
      .getByRole('button', { name: /^Stop the slideshow/ })
      .click();
    await page.clock.runFor(9000);
    await expect(viewer(page)).toHaveAccessibleName('one');
    await page.keyboard.press('ArrowLeft');
    await expect(viewer(page)).toHaveAccessibleName('clip');
    await video.dispatchEvent('ended');
    await expect(viewer(page)).toHaveAccessibleName('clip');
  });

  test('a video that cannot be played does not hold the slideshow up', async ({ page }) => {
    await page.clock.install();
    const files = [media('one'), media('clip', { kind: 'video', demo: undefined }), media('three')];
    await show(page, gallery([post(1, files)]));
    await page.clock.runFor(1000);
    await open(page, 'one');
    await page.clock.runFor(1000);
    await page.keyboard.press('Space');
    await page.clock.runFor(4500);
    await expect(viewer(page)).toHaveAccessibleName('clip');
    await viewer(page).locator('video').dispatchEvent('error');
    await expect(viewer(page)).toContainText('This video cannot be played here');
    await page.clock.runFor(4500);
    await expect(viewer(page)).toHaveAccessibleName('three');
    // It can be stopped there, with its button and with Space.
    await page.keyboard.press('ArrowLeft');
    await viewer(page).locator('video').dispatchEvent('error');
    await viewer(page)
      .getByRole('button', { name: /^Stop the slideshow/ })
      .click();
    await page.clock.runFor(9000);
    await expect(viewer(page)).toHaveAccessibleName('clip');
    await viewer(page).focus();
    await page.keyboard.press('Space');
    await page.clock.runFor(4500);
    await expect(viewer(page)).toHaveAccessibleName('three');
  });

  test('plays and pauses a video with Space, and says when it cannot', async ({ page }) => {
    // A video that is still on its way: it has not failed.
    const src = 'https://n1.pawchive.pw/data/slow.mp4';
    await page.route(src, () => {});
    await show(page, gallery([post(1, [media('clip', { kind: 'video', demo: { src } })])]));
    await page.evaluate(() => {
      const w = window as unknown as { plays: string[] };
      w.plays = [];
      let paused = true;
      Object.defineProperty(HTMLMediaElement.prototype, 'paused', { get: () => paused });
      HTMLMediaElement.prototype.play = async () => {
        paused = false;
        w.plays.push('play');
      };
      HTMLMediaElement.prototype.pause = () => {
        paused = true;
        w.plays.push('pause');
      };
    });
    await page.locator('.tile.video').click();
    await expect(viewer(page).locator('.nav')).toHaveCount(0);
    // (The tile played under the pointer: only what the keys do counts.)
    await page.evaluate(() => ((window as unknown as { plays: string[] }).plays.length = 0));
    await page.keyboard.press('Space');
    await page.keyboard.press('Space');
    expect(await page.evaluate(() => (window as unknown as { plays: string[] }).plays)).toEqual([
      'play',
      'pause',
    ]);
    await viewer(page).locator('video').dispatchEvent('error');
    await expect(viewer(page)).toContainText('This video cannot be played here');
  });

  test('shows a post that holds the same file twice', async ({ page }) => {
    const twice = post(1, [media('one'), media('again', { hash: 'one' })]);
    await show(page, gallery([twice]));
    await open(page, 'one');
    await expect(viewer(page).locator('.strip button')).toHaveCount(2);
    await expect(viewer(page).locator('.strip .on')).toHaveCount(1);
  });

  test('closes when its file leaves the list', async ({ page }) => {
    await show(page, gallery(SET));
    await open(page, 'one');
    await answer(page, gallery([SET[1]!]));
    await page.evaluate(() =>
      [...document.querySelectorAll('button')]
        .find((b) => b.textContent!.trim() === 'Refresh')!
        .click(),
    );
    await expect(viewer(page)).toHaveCount(0);
  });

  test('has its buttons under the picture on a phone', async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 800 });
    await show(page, gallery(SET));
    await open(page, 'one');
    const [back, next] = [
      viewer(page).locator('.page').first(),
      viewer(page).locator('.page').last(),
    ];
    await next.click();
    await expect(viewer(page)).toHaveAccessibleName('two');
    await back.click();
    await expect(viewer(page)).toHaveAccessibleName('one');
  });
});

test.describe('a picture', () => {
  const zoom = (page: Page) => page.locator('.zoom');
  const percent = (page: Page) => page.locator('.bar .pct');
  test.beforeEach(async ({ page }) => {
    await show(page, gallery([post(1, [media('one'), media('two')])]));
    await open(page, 'one');
    await expect(percent(page)).toHaveText('100%');
  });

  test('is made larger and smaller with the wheel, keys, bar and a double click', async ({
    page,
  }) => {
    const larger = () => expect(percent(page)).not.toHaveText('100%');
    const fits = () => expect(percent(page)).toHaveText('100%');
    await zoom(page).hover();
    await page.mouse.wheel(0, -400);
    await larger();
    await page.mouse.wheel(0, 4000);
    await fits();
    for (const key of ['+', '=']) {
      await page.keyboard.press(key);
      await larger();
      await page.keyboard.press('-');
      await fits();
    }
    await page.keyboard.press('+');
    await page.keyboard.press('0');
    await fits();
    await page.keyboard.press('1');
    await page.keyboard.press('Control+0');
    await page.keyboard.press('0');
    const bar = page.getByRole('toolbar');
    await expect(bar.getByRole('button', { name: /out/i })).toBeDisabled();
    for (let i = 0; i < 7; i += 1) await bar.getByRole('button', { name: /in/i }).last().click();
    await expect(percent(page)).toHaveText('1000%');
    await bar.getByRole('button', { name: /out/i }).click();
    await percent(page).click();
    await fits();
    await bar.getByRole('button', { name: '1:1' }).click();
    await bar.locator('.word').first().click();
    await fits();
    await zoom(page).dblclick();
    await larger();
    await zoom(page).dblclick();
    await fits();
  });

  test('waits until it is there', async ({ page }) => {
    await page.keyboard.press('Escape');
    await page.evaluate(() => {
      document.addEventListener('load', (e) => e.stopImmediatePropagation(), true);
    });
    await open(page, 'two');
    await expect(viewer(page)).toBeVisible();
    await zoom(page).dispatchEvent('dblclick');
    await zoom(page).dispatchEvent('wheel', { deltaY: -400 });
    await page.keyboard.press('+');
    for (const pointerId of [1, 2])
      await zoom(page).dispatchEvent('pointerdown', { pointerId, pointerType: 'touch' });
    await expect(viewer(page).getByRole('toolbar')).toHaveCount(0);
    expect(await page.locator('.zoom img').getAttribute('style')).toContain('scale(1)');
  });

  test('is moved while it is larger than the window', async ({ page }) => {
    const box = (await zoom(page).boundingBox())!;
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    const drag = async () => {
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x + 60, y + 30, { steps: 4 });
      await page.mouse.up();
    };
    const at = () => page.locator('.zoom img').getAttribute('style');
    const still = await at();
    await drag();
    expect(await at()).toBe(still);
    for (let i = 0; i < 5; i += 1) await page.keyboard.press('+');
    await expect(percent(page)).not.toHaveText('100%');
    const before = await at();
    await drag();
    expect(await at()).not.toBe(before);
  });

  test('follows fingers: a swipe moves on, two of them zoom', async ({ page }) => {
    const touch = (steps: Array<[string, number, number, number]>) =>
      page.evaluate((list) => {
        const el = document.querySelector('.zoom img')!;
        for (const [type, pointerId, clientX, clientY] of list)
          el.dispatchEvent(
            new PointerEvent(type, {
              pointerId,
              clientX,
              clientY,
              pointerType: 'touch',
              bubbles: true,
              cancelable: true,
            }),
          );
      }, steps);
    const swipe = (dx: number, dy = 0) =>
      touch([
        ['pointerdown', 1, 400, 300],
        ['pointermove', 1, 400 + dx, 300 + dy],
        ['pointerup', 1, 400 + dx, 300 + dy],
      ]);
    // Too short, or more down than across: nothing.
    await swipe(-30);
    await swipe(-80, -200);
    await expect(viewer(page)).toHaveAccessibleName('one');
    await swipe(-120);
    await expect(viewer(page)).toHaveAccessibleName('two');
    await swipe(120);
    await expect(viewer(page)).toHaveAccessibleName('one');
    await expect(percent(page)).toHaveText('100%');
    await touch([
      ['pointerdown', 1, 380, 300],
      ['pointerdown', 2, 420, 300],
      ['pointerdown', 3, 430, 300],
      ['pointermove', 2, 500, 300],
      ['pointerup', 3, 430, 300],
      ['pointerup', 2, 500, 300],
      ['pointercancel', 1, 380, 300],
    ]);
    await expect(percent(page)).not.toHaveText('100%');
    // Two fingers on the same spot have no distance to compare.
    const before = await percent(page).textContent();
    await touch([
      ['pointerdown', 1, 400, 300],
      ['pointerdown', 2, 400, 300],
      ['pointermove', 2, 450, 300],
      ['pointerup', 2, 450, 300],
      ['pointerup', 1, 400, 300],
    ]);
    await expect(percent(page)).toHaveText(before as string);
  });
});

test('keys go to the dialog over a viewer, not to the picture under it', async ({ page }) => {
  await answer(page, gallery([post(1, [media('a.png'), media('b.png')])]));
  await page.goto('/#library');
  await page.locator('main button.tile').first().click();
  const viewer = page.locator('.viewer');
  await expect(viewer).toContainText('1 / 2');
  await emit(
    page,
    'open-links',
    'https://pawchive.pw/patreon/user/1 https://kemono.cr/patreon/user/2',
  );
  const batch = page.getByRole('dialog', { name: 'Queue many links' });
  await batch.getByRole('textbox').pressSequentially(' x y');
  await page.keyboard.press('ArrowRight');
  await expect(batch.getByRole('textbox')).toHaveValue(/ x y$/);
  await expect(viewer).toContainText('1 / 2');
  await page.keyboard.press('Escape');
  await expect(batch).toHaveCount(0);
  await expect(viewer).toBeVisible();
  await page.keyboard.press('ArrowRight');
  await expect(viewer).toContainText('2 / 2');
});

test('the strip of a long post goes along with the picture on show', async ({ page }) => {
  const files = Array.from({ length: 60 }, (_, i) => media(`p${i}.png`));
  await answer(page, gallery([post(1, files)]));
  await page.goto('/#library');
  await page.locator('main button.tile').first().click();
  const current = page.locator('.strip .on');
  await expect(current).toBeInViewport();
  for (let i = 0; i < 40; i += 1) await page.keyboard.press('ArrowRight');
  await expect(page.locator('.viewer')).toContainText('41 / 60');
  await expect(current).toHaveAttribute('aria-label', 'p40.png');
  await expect(current).toBeInViewport();
});

test('the words and tags of the posts are searched, and shown where they are', async ({ page }) => {
  await show(page);
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('pines');
  await expect(titles(page)).toHaveText(['Spring Sketchbook: Forest Studies']);
  await expect(posts(page).getByText('Morning light in the pines')).toBeVisible();
  // One word of the title and one of the tags.
  await search.fill('market concept');
  await expect(titles(page)).toHaveText(['Night Market Concept Set']);
  await expect(posts(page).getByText('Tags: concept')).toBeVisible();
  // Looked up once: the same posts in another order need no second look.
  const looked = (await calls(page, 'library_found_in')).length;
  await page.getByRole('combobox', { name: 'Order', exact: true }).selectOption('oldest');
  await expect(posts(page).getByText('Tags: concept')).toBeVisible();
  expect((await calls(page, 'library_found_in')).length).toBe(looked);
  await search.fill('');
  await expect(posts(page)).toHaveCount(4);
  await expect(page.getByText('Tags: concept')).toHaveCount(0);
});

test('a search goes on by names when the texts cannot be read', async ({ page }) => {
  await show(page, { library_search: { fail: 'busy' }, library_found_in: { fail: 'busy' } });
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('pines');
  await expect(page.getByText('Nothing matches')).toBeVisible();
  await usual(page, 'library_search');
  // New texts were read in the meantime.
  await emit(page, 'library-words', null);
  await expect(titles(page)).toHaveText(['Spring Sketchbook: Forest Studies']);
  await expect(posts(page).getByText('Morning light')).toHaveCount(0);
});

test('an answer to an earlier search is not shown', async ({ page }) => {
  await show(page);
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  const arrive = await late(page, 'library_search', {
    value: { words: ['x'], posts: [['none']] },
  });
  await search.fill('pines');
  await expect.poll(async () => (await calls(page, 'library_search')).length).toBe(1);
  await usual(page, 'library_search');
  await search.fill('lanterns');
  await arrive();
  await expect(titles(page)).toHaveText(['Night Market Concept Set']);
  const later = await late(page, 'library_found_in', { value: {} });
  await search.fill('wallpaper');
  await expect.poll(async () => (await calls(page, 'library_found_in')).length).toBeGreaterThan(1);
  await search.fill('');
  await later();
  await expect(posts(page)).toHaveCount(4);
});

test('posts are in the order they were posted, those without a day last', async ({ page }) => {
  const day = (d: string) => Date.parse(`${d}T12:00:00Z`);
  const list = [
    post(1, [media('a')], { posted: day('2026-03-01') }),
    post(2, [media('b')], { posted: null }),
    post(3, [media('c')], { posted: day('2026-05-01') }),
    post(4, [media('d')], { posted: null }),
  ];
  await show(page, gallery(list));
  const order = page.getByRole('combobox', { name: 'Order', exact: true });
  await order.selectOption('posted');
  await expect(titles(page)).toHaveText(['Post 3', 'Post 1', 'Post 2', 'Post 4']);
  await expect(posts(page).first()).toContainText('posted May 1, 2026');
  await order.selectOption('postedOldest');
  await expect(titles(page)).toHaveText(['Post 1', 'Post 3', 'Post 2', 'Post 4']);
});

test('what came since the last look is marked as new, and can be looked at alone', async ({
  page,
}) => {
  const [was, is] = [Date.parse('2026-11-01T00:00:00Z'), Date.parse('2026-11-05T00:00:00Z')];
  await page.addInitScript((seen) => {
    if (!sessionStorage.getItem('set')) localStorage.setItem('pdl.library.seen', String(seen));
    sessionStorage.setItem('set', '1');
  }, was + 1);
  await show(page, gallery([post(2, [media('b')], { at: is }), post(1, [media('a')])]));
  await expect(posts(page).filter({ hasText: 'New' })).toHaveCount(1);
  await expect(posts(page).first()).toContainText('New');
  const only = page.getByRole('button', { name: 'New 1' });
  await only.click();
  await expect(posts(page)).toHaveCount(1);
  await only.click();
  await expect(posts(page)).toHaveCount(2);
  // Seen once the page is left.
  await page.goto('/#history');
  await expect(page.getByRole('heading', { name: 'History', level: 1 })).toBeVisible();
  await page.goto('/#library');
  await expect(posts(page)).toHaveCount(2);
  await expect(only).toHaveCount(0);
});

test('what was seen is not new when the app was closed on this page', async ({ page }) => {
  const is = Date.parse('2026-11-05T00:00:00Z');
  await page.addInitScript(() => {
    if (!sessionStorage.getItem('set')) localStorage.setItem('pdl.library.seen', '5');
    sessionStorage.setItem('set', '1');
  });
  const kept = () => page.evaluate(() => Number(localStorage.getItem('pdl.library.seen')));
  await show(page, gallery([post(1, [media('a')], { at: is })]));
  await expect(posts(page).first()).toContainText('New');
  await expect.poll(kept).toBeGreaterThan(is);
  // What comes while nobody looks is seen when somebody does.
  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'hidden', { value: hidden, configurable: true });
      if (hidden) localStorage.setItem('pdl.library.seen', '5');
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await hide(true);
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect.poll(async () => (await calls(page, 'library_media')).length).toBe(2);
  expect(await kept()).toBe(5);
  await hide(false);
  expect(await kept()).toBeGreaterThan(is);
  await page.reload();
  await expect(posts(page)).toHaveCount(1);
  await expect(posts(page).first()).not.toContainText('New');
});

test('a search is asked again when the Library is read, and kept for coming back', async ({
  page,
}) => {
  await answer(page, { library_search: { value: { words: ['pines'], posts: [['patreon:1:1']] } } });
  await show(page, gallery([post(1, [media('a')]), post(2, [media('b')])]));
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('pines');
  await expect(titles(page)).toHaveText(['Post 1']);
  const asked = async () => (await calls(page, 'library_search')).length;
  const before = await asked();
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect.poll(asked).toBeGreaterThan(before);
  // What was found is there at once, before the app has answered again.
  await page.goto('/#history');
  await expect(page.getByRole('heading', { name: 'History', level: 1 })).toBeVisible();
  const answered = await late(page, 'library_search', { value: { words: [], posts: [] } });
  await page.goto('/#library');
  await expect(titles(page)).toHaveText(['Post 1']);
  await answered();
  await expect(titles(page)).toHaveCount(0);
});

test('only new ones can be turned off when none are left', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pdl.library.seen', '5'));
  await show(page, gallery([post(1, [media('a')], { at: 9 }), post(2, [media('b')], { at: 1 })]));
  await page.getByRole('button', { name: 'New 1' }).click();
  await expect(posts(page)).toHaveCount(1);
  await answer(page, gallery([post(2, [media('b')], { at: 1 })]));
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(posts(page)).toHaveCount(0);
  await page.getByRole('button', { name: 'New 0' }).click();
  await expect(posts(page)).toHaveCount(1);
});

test('names are found in wide letters, and a long question asks for its first words', async ({
  page,
}) => {
  await show(
    page,
    gallery([post(1, [media('a')], { title: '\uff32\uff41\uff49\uff4e a b c d e f g h i j k' })]),
  );
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('rain a b c d e f g h i j k and no more of it');
  await expect(posts(page)).toHaveCount(1);
  await search.fill('rain z');
  await expect(posts(page)).toHaveCount(0);
});

test.describe('far from the time of the site', () => {
  test.use({ timezoneId: 'Asia/Seoul' });
  test('a post has the day the site says', async ({ page }) => {
    const posted = Date.parse('2026-05-01T23:30:00Z');
    await show(page, gallery([post(1, [media('a')], { posted })]));
    await page.getByRole('combobox', { name: 'Order', exact: true }).selectOption('posted');
    await expect(posts(page).first()).toContainText('posted May 1, 2026');
  });
});

test('a picture in a comic shows the comic in its folder', async ({ page }) => {
  const inside = media('a', { path: '/d/Set.cbz/a', archive: '/d/Set.cbz' });
  await show(page, gallery([post(1, [inside])]));
  await open(page, 'a');
  await viewer(page).getByRole('button', { name: 'Show in folder' }).click();
  expect((await calls(page, 'reveal_path')).at(-1)).toMatchObject({ path: '/d/Set.cbz' });
});

// ------------------------------------------------------ a drive that is away

test('with its drive away the library says so instead of being empty', async ({ page }) => {
  await show(page, gallery([], { missing: 3, unreachable: ['E:/Art', 'F:/More'] }));
  await expect(page.getByText('The folder cannot be reached')).toBeVisible();
  await expect(page.getByText('E:/Art, F:/More')).toBeVisible();
  await expect(page.getByText('Your library is empty')).toHaveCount(0);
  const before = (await calls(page, 'library_media')).length;
  await page.locator('.empty').getByRole('button', { name: 'Retry' }).click();
  await expect.poll(async () => (await calls(page, 'library_media')).length).toBe(before + 1);
});

test('what is left out is said above the posts, or above an empty page', async ({ page }) => {
  const some = gallery([post(1, [media('a')])], {
    missing: 2,
    unreachable: ['E:/Art'],
    cut: true,
  });
  await show(page, some);
  await expect(page.getByRole('alert').first()).toContainText('Cannot reach E:/Art');
  await expect(page.getByRole('alert').last()).toContainText('first 500,000 files');
  await expect(page.getByRole('button', { name: '2 files are no longer on disk' })).toBeVisible();
  // Deleted, with every folder there: empty, and said why.
  await answer(page, gallery([], { missing: 2 }));
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(page.getByText('Your library is empty')).toBeVisible();
  await expect(page.getByRole('button', { name: '2 files are no longer on disk' })).toBeVisible();
});

// ------------------------------------------------------------ kept listings

test('the listing of the last time is there at once, and then corrected', async ({ page }) => {
  const old = gallery([post(1, [media('old')])], { revision: 'r1' });
  await answer(page, { library_kept: { value: old.library_media.value } });
  await page.goto('/#help');
  const come = await late(page, 'library_media', gallery([post(2, [media('new')])]).library_media);
  await page.evaluate(() => (location.hash = '#library'));
  await expect(titles(page)).toHaveText(['Post 1']);
  await expect(page.getByRole('button', { name: 'Refresh' })).toHaveAttribute('aria-busy', 'true');
  await come();
  await expect(titles(page)).toHaveText(['Post 2']);
  // It said what it had, and nothing new comes: it stays.
  await answer(page, { library_media: { value: null } });
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(titles(page)).toHaveText(['Post 2']);
});

test('a new creator asked for is waited for, not said to be missing', async ({ page }) => {
  const old = gallery([post(1, [media('old')])], { revision: 'r1' });
  await answer(page, { library_kept: { value: old.library_media.value } });
  await page.goto('/#help');
  const theirs = { creatorKey: 'patreon:2', creatorId: '2', key: 'patreon:2:2' };
  const next = gallery([post(2, [media('new')], theirs), post(1, [media('old')])]);
  Object.assign(next.library_media.value.creators[0]!, { key: 'patreon:2', creatorId: '2' });
  const come = await late(page, 'library_media', next.library_media);
  await page.evaluate(async () => {
    const router = await import('/src/ui/state/router.svelte.ts' as string);
    router.openLibrary('patreon', '2');
  });
  await expect(page.locator('.posts .loading')).toBeVisible();
  await expect(page.locator('.posts .empty')).toHaveCount(0);
  await come();
  await expect(titles(page)).toHaveText(['Post 2']);
  await expect(page.locator('.posts .loading')).toHaveCount(0);
});

test('forgotten files are not shown from the listing the window held', async ({ page }) => {
  await show(page, gallery([post(1, [media('old')])], { revision: 'r1' }));
  await expect(titles(page)).toHaveText(['Post 1']);
  await page.goto('/#settings');
  await page.locator('#s-data').getByRole('button', { name: 'Forget' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Forget' }).click();
  await expect(toast(page, 'Remembered files cleared')).toBeVisible();
  const come = await late(page, 'library_media', gallery([]).library_media);
  await page.evaluate(() => (location.hash = '#library'));
  await expect(page).toHaveTitle(/^Library/);
  await expect(titles(page)).toHaveCount(0);
  await come();
  await expect(page.getByText('Your library is empty')).toBeVisible();
});

test('without a listing of the last time it waits for the disk', async ({ page }) => {
  await show(page, { library_kept: { fail: 'unreadable' } });
  await expect(posts(page)).toHaveCount(4);
  // An empty one of the last time is not shown ahead of the disk.
  await page.goto('/#help');
  await answer(page, { library_kept: { value: gallery([]).library_media.value } });
  await page.reload();
  const come = await late(page, 'library_media', gallery([post(1, [media('a')])]).library_media);
  await page.evaluate(() => (location.hash = '#library'));
  await expect(page).toHaveTitle(/^Library/);
  await expect(page.getByText('Your library is empty')).toHaveCount(0);
  await come();
  await expect(titles(page)).toHaveText(['Post 1']);
});

test('after a download it says which, so only its folders are read', async ({ page }) => {
  // (The demo's own downloads stand still.)
  await show(page, { list_jobs: { value: [] } });
  await expect(posts(page)).toHaveCount(4);
  const job = (id: string) => ({
    id,
    title: id,
    status: 'done',
    finishedAt: 5,
    stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0 },
    speed: 0,
    current: [],
  });
  const asked = async () => (await calls(page, 'library_media')).at(-1)?.jobs;
  expect(await asked()).toBeNull();
  await emit(page, 'jobs', [job('a')]);
  await expect.poll(asked).toEqual(['a']);
  // Two that end while one is read are asked for together.
  const come = await late(page, 'library_media', { value: null });
  await emit(page, 'jobs', [job('a'), job('b')]);
  await emit(page, 'jobs', [job('a'), job('b'), job('c')]);
  await emit(page, 'jobs', [job('a'), job('b'), job('c'), job('d')]);
  await usual(page, 'library_media');
  await come();
  await expect.poll(asked).toEqual(['c', 'd']);
});

// ----------------------------------------------------- jumping and finding

const monthly = () => {
  // Three posts a month, last added first.
  const list = Array.from({ length: 60 }, (_, n) =>
    post(n, [media(`file ${n}.png`)], {
      at: Date.UTC(2026, 11, 28) - Math.floor(n / 3) * 2_592_000_000 - n,
      posted: Date.UTC(2026, 11 - Math.floor(n / 3), 10, 12),
    }),
  );
  return gallery(list);
};

test('the list is jumped to a month, and goes back up from there', async ({ page }) => {
  await show(page, monthly());
  const order = page.getByRole('combobox', { name: 'Order', exact: true });
  await order.selectOption('posted');
  const jump = page.getByRole('combobox', { name: 'Jump to month' });
  await jump.selectOption('2026-03');
  await expect(titles(page).first()).toHaveText('Post 27');
  await expect(titles(page).first()).toBeInViewport();
  await expect(jump).toHaveValue('');
  const earlier = page.getByRole('button', { name: 'Show earlier posts' });
  await earlier.click();
  await expect(titles(page).first()).toHaveText('Post 11');
  await earlier.click();
  await expect(titles(page).first()).toHaveText('Post 0');
  await expect(earlier).toHaveCount(0);
  // A month near the end: the rest comes as it is scrolled to.
  await jump.selectOption('2025-06');
  await expect(titles(page).first()).toHaveText('Post 54');
  await expect(titles(page)).toHaveCount(6);
  // Another order starts at the top; one that is not by a day has no months.
  await order.selectOption('size');
  await expect(jump).toHaveCount(0);
  await expect(earlier).toHaveCount(0);
});

test('the largest posts and the creators come in the order asked for', async ({ page }) => {
  const list = [
    post(1, [media('a', { size: 10 })]),
    post(2, [media('b', { size: 900 })], { creatorKey: 'patreon:2', creatorName: 'Abel' }),
  ];
  const answers = gallery(list);
  const creator = answers.library_media.value.creators[0]!;
  answers.library_media.value.creators.push({
    ...creator,
    key: 'patreon:2',
    creatorId: '2',
    name: 'Abel',
    bytes: 90_000,
    images: 9,
  });
  await show(page, answers);
  await page.getByRole('combobox', { name: 'Order', exact: true }).selectOption('size');
  await expect(titles(page)).toHaveText(['Post 2', 'Post 1']);
  const names = page.getByRole('complementary', { name: 'Creators' }).locator('strong');
  await expect(names).toHaveText(['All creators', 'Someone', 'Abel']);
  const order = page.getByRole('combobox', { name: 'Order of creators' });
  for (const by of ['name', 'size', 'files']) {
    await order.selectOption(by);
    await expect(names).toHaveText(['All creators', 'Abel', 'Someone']);
  }
  await page.reload();
  await expect(order).toHaveValue('files');
});

test('file names are searched, and the files found are named', async ({ page }) => {
  const list = [
    post(
      1,
      ['one', 'two', 'three', 'four'].map((n) => media(`moss ${n}.png`)),
    ),
    post(2, [media('other.png')]),
  ];
  await show(page, { ...gallery(list), library_search: { value: { words: [], posts: [] } } });
  const search = page.getByRole('textbox', { name: 'Search names, tags and texts' });
  await search.fill('moss');
  await expect(titles(page)).toHaveText(['Post 1']);
  await expect(posts(page)).toContainText(
    'File names: moss one.png, moss two.png, moss three.png, …',
  );
  await search.fill('post other');
  await expect(titles(page)).toHaveText(['Post 2']);
  await expect(posts(page)).toContainText('File names: other.png');
});

// ------------------------------------------------- coming from other pages

test('other pages lead to what there is of a creator or a post', async ({ page }) => {
  await answer(page, gallery(Array.from({ length: 40 }, (_, n) => post(n, [media(`f${n}`)]))));
  await page.goto('/#favorites');
  const ask = (creator: string, id: string | null = null) =>
    page.evaluate(
      async ([c, i]) => {
        const router = await import('/src/ui/state/router.svelte.ts' as string);
        router.openLibrary('patreon', c, i);
      },
      [creator, id] as const,
    );
  await ask('1', '35');
  await expect(page).toHaveTitle(/^Library/);
  await expect(page.locator('.current h2')).toHaveText('Someone');
  await expect(titles(page).filter({ hasText: /^Post 35$/ })).toBeInViewport();
  await page.goto('/#help');
  await ask('404');
  await expect(page.getByText('Nothing of this creator here yet')).toBeVisible();
  await page.getByRole('button', { name: 'Show the whole Library' }).click();
  await expect(posts(page)).toHaveCount(16);
});

test('each of those pages has the button', async ({ page }) => {
  const press = async (hash: string, within?: string) => {
    await page.goto(`/${hash}`);
    // (The queue is asked for as the app starts.)
    if (hash === '#downloads') await page.reload();
    const where = within ? page.locator(within).first() : page.locator('main');
    await where.getByRole('button', { name: 'Show in Library' }).first().click();
    await expect(page).toHaveTitle(/^Library/);
    await expect(page.locator('.current, .empty').first()).toBeVisible();
  };
  await press('#favorites');
  await press('#history');
  await press('#stats', '.rank');
  await answer(page, {
    list_jobs: {
      value: [
        {
          id: 'done',
          title: 'A download',
          status: 'done',
          mode: 'individual',
          finishedAt: 5,
          stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0, bytes: 1 },
          speed: 0,
          current: [],
          browseUrl: 'https://pawchive.pw/patreon/user/48151623',
        },
      ],
    },
  });
  await press('#downloads');
  await page.goto('/#browse');
  await page.evaluate(async () => {
    const router = await import('/src/ui/state/router.svelte.ts' as string);
    router.openLink('https://pawchive.pw/patreon/user/48151623');
  });
  await page.locator('.hero-actions').getByRole('button', { name: 'Show in Library' }).click();
  await expect(page.locator('.current h2')).toHaveText('Aster Vale');
});

test('a creator is followed, and checked for new posts, from the Library', async ({ page }) => {
  await show(page, { list_watch: { value: [] } });
  const creators = page.getByRole('complementary', { name: 'Creators' });
  await creators.getByRole('button', { name: /Aster Vale/ }).click();
  const header = page.locator('.current');
  const watch = header.getByRole('button', { name: 'Watch', exact: true });
  await answer(page, { add_watch: { fail: 'the disk is full' } });
  await watch.click();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await usual(page, 'add_watch');
  await watch.click();
  expect((await calls(page, 'add_watch')).at(-1)).toMatchObject({
    service: 'patreon',
    creatorId: '48151623',
    name: 'Aster Vale',
  });
  const check = header.getByRole('button', { name: 'Check for new posts' });
  await answer(page, { check_watch: { value: { found: 2, failed: 0 } } });
  await check.click();
  expect((await calls(page, 'check_watch')).at(-1)?.keys).toEqual(['patreon:48151623']);
  await expect(toast(page, 'Found 2 new posts')).toBeVisible();
  await answer(page, { check_watch: { value: { found: 0, failed: 0 } } });
  await check.click();
  await expect(toast(page, 'No new posts')).toBeVisible();
  await answer(page, { check_watch: { value: { found: 0, failed: 1 } } });
  await check.click();
  await expect(toast(page, /Could not check 1 creator/)).toBeVisible();
  await answer(page, { check_watch: { fail: 'database is locked' } });
  await check.click();
  await expect(toast(page, 'database is locked')).toBeVisible();
  await answer(page, { check_watch: { value: { found: 1, failed: 0 } } });
  await check.click();
  await toast(page, 'Found 1 new post').getByRole('button', { name: 'Watchlist' }).click();
  await expect(page).toHaveTitle(/^Watchlist/);
  // Followed already: the button leads to the Watchlist.
  const entry = {
    key: 'patreon:48151623',
    service: 'patreon',
    creatorId: '48151623',
    name: 'Aster Vale',
    addedAt: 1,
    lastCheckedAt: null,
    seenIds: [],
    newPosts: [],
    error: null,
    autoDownload: false,
  };
  await answer(page, { list_watch: { value: [entry] } });
  await page.goto('/#library');
  await header.getByRole('button', { name: 'Watching' }).click();
  await expect(page).toHaveTitle(/^Watchlist/);
});

test('creator pictures are only asked for as they are saved', async ({ page }) => {
  const asked: string[] = [];
  page.on('request', (request) => {
    if (request.url().includes('?u=')) asked.push(decodeURIComponent(request.url()));
  });
  await inApp(page);
  await page.goto('/#library');
  await expect.poll(() => asked.filter((url) => url.includes('/icons/')).length).toBeGreaterThan(0);
  expect(asked.filter((url) => url.includes('/icons/') && !url.endsWith('&kept=1'))).toEqual([]);
});

// ------------------------------------------------------ coming back to place

test('closing the viewer goes to the file it was left at', async ({ page }) => {
  const list = Array.from({ length: 60 }, (_, n) => post(n, [media(`file ${n}`)]));
  await show(page, gallery(list));
  const tile = (n: number) => page.getByRole('button', { name: `file ${n}`, exact: true });
  await tile(0).click();
  // Round to the last one, far down the list.
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.press('Escape');
  await expect(tile(59)).toBeFocused();
  await expect(tile(59)).toBeInViewport();
  // And back up: what is above was not drawn.
  await tile(59).click();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Escape');
  await expect(tile(1)).toBeFocused();
  await expect(tile(1)).toBeInViewport();
  // A few further than is drawn: the list grows to there.
  await tile(1).click();
  for (let i = 0; i < 20; i += 1) await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Escape');
  await expect(tile(21)).toBeFocused();
  await expect(titles(page).first()).toHaveText('Post 0');
  // Where it was opened, nothing moves.
  await tile(21).click();
  await page.keyboard.press('Escape');
  await expect(tile(21)).toBeFocused();
});

test('a comic goes on at the picture it was left at', async ({ page }) => {
  const pages = Array.from({ length: 10 }, (_, i) => media(`page ${i + 1}`));
  await show(page, gallery([post(1, pages), post(2, [media('single')])]));
  const goOn = page.getByRole('button', { name: /Continue at picture/ });
  await expect(goOn).toHaveCount(0);
  await open(page, 'page 1');
  for (let i = 0; i < 3; i += 1) await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Escape');
  await expect(goOn).toHaveText('Continue at picture 4');
  await page.reload();
  await goOn.click();
  await expect(viewer(page)).toHaveAccessibleName('page 4');
  // Read to the end, there is nothing to go on with.
  for (let i = 0; i < 6; i += 1) await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Escape');
  await expect(goOn).toHaveCount(0);
});

// ------------------------------------------------- how videos are played

/** A long video that is still on its way: it has not failed. */
async function longVideo(page: Page) {
  const src = 'https://n1.pawchive.pw/data/long.mp4';
  await page.route(src, () => {});
  await page.addInitScript(() => {
    Object.defineProperty(HTMLMediaElement.prototype, 'duration', { get: () => 600 });
  });
  const clip = media('clip', { kind: 'video', demo: { src } });
  await show(page, gallery([post(1, [clip, media('still')])]));
}
const video = (page: Page) => viewer(page).locator('video');
const now = <K extends 'currentTime' | 'volume' | 'muted' | 'playbackRate'>(page: Page, key: K) =>
  video(page).evaluate((el, k) => (el as HTMLVideoElement)[k], key);

test('a video is skipped through and turned up and down by keys', async ({ page }) => {
  await longVideo(page);
  await open(page, 'clip');
  await expect(viewer(page).locator('footer')).toContainText('J and L skip 10 seconds');
  await page.keyboard.press('l');
  await page.keyboard.press('Shift+ArrowRight');
  expect(await now(page, 'currentTime')).toBe(20);
  await page.keyboard.press('j');
  await page.keyboard.press('Shift+ArrowLeft');
  await page.keyboard.press('Shift+ArrowLeft');
  expect(await now(page, 'currentTime')).toBe(0);
  await page.keyboard.press('L');
  await page.keyboard.press('Home');
  expect(await now(page, 'currentTime')).toBe(0);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  expect(await now(page, 'volume')).toBe(0.8);
  await page.keyboard.press('m');
  expect(await now(page, 'muted')).toBe(true);
  await page.keyboard.press('ArrowUp');
  expect(await now(page, 'muted')).toBe(false);
  await page.keyboard.press('m');
  await video(page).evaluate((el) => ((el as HTMLVideoElement).playbackRate = 1.5));
  // The next one is played the same way, also after a new start.
  await expect
    .poll(() => page.evaluate(() => localStorage.getItem('pdl.library.playing')))
    .toContain('1.5');
  await page.reload();
  await open(page, 'clip');
  expect([
    await now(page, 'volume'),
    await now(page, 'muted'),
    await now(page, 'playbackRate'),
  ]).toEqual([0.9, true, 1.5]);
  // Left and Right are still for the next file, where these keys do nothing.
  await page.keyboard.press('ArrowRight');
  await expect(viewer(page)).toHaveAccessibleName('still');
  await page.keyboard.press('m');
  await expect(viewer(page).locator('footer')).not.toContainText('J and L');
});

test('a long video goes on where it was left', async ({ page }) => {
  await longVideo(page);
  const places = () => page.evaluate(() => localStorage.getItem('pdl.library.videos'));
  await open(page, 'clip');
  const at = async (second: number) => {
    await video(page).evaluate((el, s) => {
      (el as HTMLVideoElement).currentTime = s;
      el.dispatchEvent(new Event('timeupdate'));
    }, second);
  };
  await at(300);
  // (Not every second is written down.)
  await at(301);
  expect(await places()).toBe('[["clip",300]]');
  await page.keyboard.press('Escape');
  await expect(viewer(page)).toHaveCount(0);
  await open(page, 'clip');
  await video(page).dispatchEvent('loadedmetadata');
  expect(await now(page, 'currentTime')).toBe(300);
  const said = viewer(page).getByRole('status').filter({ hasText: 'Continued at 5:00' });
  await expect(said).toBeVisible();
  await said.getByRole('button', { name: 'Start over' }).click();
  expect(await now(page, 'currentTime')).toBe(0);
  await expect(said).toHaveCount(0);
  // Played to its end, it starts from the beginning the next time.
  await at(200);
  await video(page).dispatchEvent('ended');
  expect(await places()).toBe('[]');
  await page.keyboard.press('Escape');
  await expect(viewer(page)).toHaveCount(0);
  await open(page, 'clip');
  await video(page).dispatchEvent('loadedmetadata');
  expect(await now(page, 'currentTime')).toBe(0);
  // One left past an hour says the hours.
  await page.evaluate(() => {
    Object.defineProperty(HTMLMediaElement.prototype, 'duration', { get: () => 9000 });
    localStorage.setItem('pdl.library.videos', '[["clip",3725]]');
  });
  await video(page).dispatchEvent('loadedmetadata');
  await expect(viewer(page)).toContainText('Continued at 1:02:05');
});

test('a video that still plays while its viewer fades is no fault', async ({ page }) => {
  await longVideo(page);
  await open(page, 'clip');
  // (Events of the video, after the viewer was closed and before it is gone.)
  const still = await page.evaluate(async () => {
    const el = document.querySelector<HTMLVideoElement>('[role=dialog] video')!;
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await Promise.resolve();
    el.currentTime = 100;
    el.dispatchEvent(new Event('timeupdate'));
    el.dispatchEvent(new Event('loadedmetadata'));
    return el.isConnected;
  });
  expect(still).toBe(true);
  await expect(viewer(page)).toHaveCount(0);
});

test('the slideshow goes at the pace and in the order chosen', async ({ page }) => {
  await page.clock.install();
  const files = ['one', 'two', 'three', 'four'].map((n) => media(n));
  await show(page, gallery([post(1, files)]));
  await page.clock.runFor(1000);
  await open(page, 'one');
  await page.clock.runFor(1000);
  const pace = viewer(page).getByRole('radiogroup', { name: 'Seconds per picture' });
  await expect(pace).toHaveCount(0);
  await page.keyboard.press('Space');
  await pace.getByRole('radio', { name: '2 s' }).click();
  await page.clock.runFor(2500);
  await expect(viewer(page)).toHaveAccessibleName('two');
  // The arrows on the choice change the pace, not the picture.
  await pace.focus();
  await page.keyboard.press('ArrowRight');
  await expect(pace.getByRole('radio', { name: '4 s' })).toBeChecked();
  await expect(viewer(page)).toHaveAccessibleName('two');
  const shuffle = viewer(page).getByRole('button', { name: 'Shuffle' });
  await shuffle.click();
  await expect(shuffle).toHaveAttribute('aria-pressed', 'true');
  // Every other one once before any comes again.
  const seen = new Set<string>(['two']);
  let now = 'two';
  for (let i = 0; i < 3; i += 1) {
    // (The next picture is waited for, then its time begins.)
    await expect(viewer(page).locator('.zoom img')).toBeVisible();
    await page.clock.runFor(4200);
    await expect(viewer(page)).not.toHaveAccessibleName(now);
    now = (await viewer(page).getAttribute('aria-label'))!;
    seen.add(now);
  }
  expect([...seen].sort()).toEqual(['four', 'one', 'three', 'two']);
  // Chosen once, it stays.
  await page.keyboard.press('Escape');
  await page.reload();
  await open(page, 'one');
  await viewer(page)
    .locator('header')
    .getByRole('button', { name: /^Slideshow/ })
    .click();
  await expect(pace.getByRole('radio', { name: '4 s' })).toBeChecked();
  await expect(shuffle).toHaveAttribute('aria-pressed', 'true');
});

test('in full screen the choices of the slideshow can be pressed', async ({ page }) => {
  await show(page, gallery([post(1, [media('one'), media('two')])]));
  await open(page, 'one');
  await page.keyboard.press('f');
  await expect(viewer(page)).toHaveClass(/full/);
  await page.keyboard.press('Space');
  await viewer(page).getByRole('radio', { name: '8 s' }).click();
  await expect(viewer(page).getByRole('radio', { name: '8 s' })).toBeChecked();
  await page.keyboard.press('f');
});

test('asked again while it reads, or left meanwhile, it does what was asked', async ({ page }) => {
  await answer(page, { list_jobs: { value: [] } });
  await page.goto('/#help');
  const job = (id: string) => ({
    id,
    title: id,
    status: 'done',
    finishedAt: 5,
    stats: { total: 1, done: 1, failed: 0, skipped: 0, cancelled: 0, active: 0 },
    speed: 0,
    current: [],
  });
  const asked = async () => (await calls(page, 'library_media')).map((c) => c.jobs);
  // A download ends while the listing of the last time is still being read:
  // the look at everything that follows it is not left out.
  const kept = await late(page, 'library_kept', { value: null });
  const come = await late(page, 'library_media', { patch: {} });
  await page.evaluate(() => (location.hash = '#library'));
  await expect(page).toHaveTitle(/^Library/);
  await emit(page, 'jobs', [job('a')]);
  await expect.poll(asked).toEqual([['a']]);
  await kept();
  await usual(page, 'library_media');
  await come();
  await expect.poll(asked).toEqual([['a'], null]);
  await expect(posts(page)).toHaveCount(4);

  // Left while the listing of the last time is on its way: nothing is read
  // for a page that is gone.
  await page.goto('/#help');
  await page.reload();
  const slow = await late(page, 'library_kept', { value: null });
  await page.evaluate(() => (location.hash = '#library'));
  await expect(page).toHaveTitle(/^Library/);
  await page.evaluate(() => (location.hash = '#help'));
  await expect(page).toHaveTitle(/^Help/);
  await slow();
  await page.waitForTimeout(200);
  expect(await calls(page, 'library_media')).toEqual([]);

  // Left during the first look at the disk: the next page is not moved.
  const first = await late(page, 'library_media', gallery([post(1, [media('a')])]).library_media);
  await page.evaluate(() => (location.hash = '#library'));
  await expect.poll(async () => (await calls(page, 'library_media')).length).toBe(1);
  await page.evaluate(() => (location.hash = '#help'));
  await expect(page).toHaveTitle(/^Help/);
  await first();
  await page.waitForTimeout(200);
});

test('far down the list only what is around the file is drawn', async ({ page }) => {
  const list = Array.from({ length: 200 }, (_, n) => post(n, [media(`file ${n}`)]));
  await answer(page, gallery(list));
  await page.goto('/#help');
  await expect(page).toHaveTitle(/^Help/);
  // (What is followed cannot be read: the Library does without it.)
  await answer(page, { list_watch: { fail: 'database is locked' } });
  await page.evaluate(() => (location.hash = '#library'));
  await page.getByRole('button', { name: 'file 0', exact: true }).click();
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.press('Escape');
  const last = page.getByRole('button', { name: 'file 199', exact: true });
  await expect(last).toBeFocused();
  await expect(titles(page).first()).toHaveText('Post 199');
  await expect(page.getByRole('button', { name: 'Show earlier posts' })).toBeVisible();
});
