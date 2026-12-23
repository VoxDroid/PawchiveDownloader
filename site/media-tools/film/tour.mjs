// The steps of the film's tour, run by footage.mjs (as `f`).
// Each beat() starts a part: a chapter and its caption. The caption words are
// each language's film.cues in site/content/<lang>.json, keyed by the beat's id.

const CREATOR = 'https://pawchive.pw/patreon/user/48151623';

/** The music: 96 BPM in 4/4, first downbeat of the body at 4 s, one bar 2.5 s. */
const BAR = 2.5;
const OUTRO = 7;

export default async function tour(f) {
  const app = f.app;
  const button = (name) => app.getByRole('button', { name });
  const menu = app.getByRole('navigation').first();
  const page = (name) => menu.getByRole('link', { name: new RegExp(`^${name}`) });
  const posts = app.getByRole('option');

  // ------------------------------------------------------------- intro (4 s)
  await f.beat('intro');
  await f.stage('intro');
  await f.wait(0.93);
  await f.still('intro-paw');
  f.sound('land');
  await f.wait(2.4);
  await f.still('intro');
  await f.stage('wipe');
  f.sound('wipe');
  await f.wait(0.43);
  await f.stage('introGone');
  await f.wait(4 - f.now());

  // ------------------------------------------------ paste: the small window
  await f.beat('paste');
  f.at = { x: 1010, y: 640 };
  await f.wait(0.25);
  await f.stage('word');
  f.sound('word');
  await f.wait(0.5);
  await f.still('start');
  await f.stage('pointer', f.at.x, f.at.y);
  await f.click(app.getByRole('textbox', { name: /Paste a Pawchive/ }), { x: 0.3, after: 0.3 });
  await f.type(CREATOR);
  await f.wait(0.3);
  await f.key('Enter');
  await f.until(app.getByRole('heading', { name: 'Aster Vale' }));
  await f.wait(1.1);
  await f.scroll(app.locator('main'), 190, 1.1);
  await f.wait(0.5);

  // ------------------------------------------------------------------ pick
  await f.beat('pick');
  await f.stage('word');
  f.sound('word');
  for (const i of [1, 2, 4]) await f.click(posts.nth(i), { y: 0.4, after: 0.25 });
  await f.wait(0.3);
  await f.still('picked');
  await f.click(button('Download options'), { after: 0.5 });
  await f.click(app.getByRole('radio', { name: 'ZIP archive' }), { after: 0.6 });
  await f.still('zip');
  await f.click(app.getByRole('radio', { name: 'Thumbnails' }), { after: 0.35 });
  await f.click(app.getByRole('radio', { name: 'Separate files' }), { after: 0.4 });

  // -------------------------------------------------------------- download
  await f.beat('download');
  await f.click(button(/^Download 3 posts/), { after: 0.15 });
  await f.stage('word');
  f.sound('added');
  await f.wait(0.9);
  await f.still('added');
  await f.click(app.getByRole('status').getByRole('button', { name: 'Downloads' }), { after: 0.8 });
  await f.still('downloads');
  // The new one has the creator's name.
  const job = app
    .locator('article.job')
    .filter({ has: app.locator('button.title', { hasText: /^\s*Aster Vale\s*$/ }) })
    .first();
  // Up where its button is clear of the bar at the foot.
  await f.bring(job, 70, 0.8);
  await f.wait(0.5);
  await f.click(job.getByRole('button', { name: /^Show \d+ items/ }), { after: 0.6 });
  await f.scroll(job, 190, 0.9);
  await f.wait(1.1);
  await f.still('items');

  // --------------------------------------------------------------- layouts
  await f.beat('layouts');
  await f.click(button('All pages'), { after: 0.35 });
  await f.click(app.getByRole('link', { name: 'Settings' }), { after: 0.6 });
  await f.still('layout-settings');
  const preset = (name) =>
    app.locator('#s-layout .preset').filter({ hasText: new RegExp(`^\\s*${name}`) });
  await f.click(preset('Standard'), { after: 0.2 });
  f.sound('grow');
  // The side menu would slide across the page while the window is in between.
  await f.snap(true);
  for (let i = 1; i <= 28; i++) {
    const k = i / 28;
    await f.stage('size', k < 0.5 ? 4 * k ** 3 : 1 - (-2 * k + 2) ** 3 / 2);
    await f.frame();
  }
  await f.snap(false);
  await f.wait(0.35);
  await f.click(page('Browse'), { after: 0.3 });
  await f.click(posts.nth(1), { x: 0.35, after: 0.8 });
  await f.still('standard');
  await f.click(page('Settings'), { after: 0.35 });
  await f.click(preset('Power'), { after: 0.3 });
  await f.click(page('Browse'), { after: 0.2 });
  await f.glide({ x: 640, y: 430 });
  await f.wait(1.25);
  await f.still('power');
  await f.click(page('Settings'), { after: 0.35 });
  await f.click(preset('Gallery'), { after: 0.3 });
  await f.click(page('Browse'), { after: 0.7 });
  await f.still('gallery');
  f.sound('poster');
  await f.scroll(app.locator('main'), 420, 1);
  await f.wait(0.3);

  // ----------------------------------------------------------------- links
  await f.beat('links');
  await f.scroll(app.locator('main'), -900, 0.6);
  const first = posts.nth(0);
  await f.move(first, { y: 0.4 });
  await f.wait(0.2);
  await f.click(first.getByRole('button', { name: 'Open post' }), { after: 1.1 });
  await f.still('post');
  await f.click(app.getByText(/^\d+ links$/), { after: 1.3 });
  await f.still('links');
  await f.move(app.getByText('forest2026').first(), { x: 0.6 });
  await f.wait(1.6);

  // --------------------------------------------------------------- library
  await f.beat('library');
  await f.click(page('Library'), { after: 1 });
  await f.still('library');
  await f.click(app.locator('article.post .grid button').nth(1), { after: 0.8 });
  await f.click(button('Full screen (F)'), { after: 0.95 });
  await f.still('fullscreen');
  await f.click(button('Next'), { after: 1 });
  await f.still('next');
  await f.key('Escape');
  await f.wait(0.9);
  await f.still('back');

  // ------------------------------------------------- watchlist, then tools
  await f.beat('watch');
  await f.click(page('Watchlist'), { after: 2 });
  await f.still('watchlist');
  await f.click(app.locator('nav button.more'), { after: 0.25 });
  await f.click(page('Tools'), { after: 0.6 });
  await f.click(button('Find creators'), { after: 1.3 });
  await f.still('tools');

  // ----------------------------------------------------------------- looks
  await f.beat('looks');
  await f.click(page('Settings'), { after: 0.3 });
  await f.bring(app.locator('.looks'), 190, 0.7);
  const look = (name) =>
    app.locator('.looks button').filter({ hasText: new RegExp(`^\\s*${name}\\s*$`) });
  for (const name of [
    'Night ink',
    'Sketchbook',
    'Riso print',
    'Blueprint',
    'Neon',
    'Sticker pack',
  ]) {
    await f.click(look(name), { seconds: 0.4, after: 0.62 });
    await f.still(`look-${name.replace(' ', '-')}`);
  }
  await f.click(look('Standard'), { seconds: 0.45, after: 0.5 });
  for (const theme of ['cherry', 'ocean', 'midnight'])
    await f.click(app.locator(`.theme-swatch[data-preview="${theme}"]`), {
      seconds: 0.35,
      after: 0.35,
    });
  await f.still('themes');

  // The outro starts where the music's last bar lands as its link settles.
  const length = 8 + BAR * Math.ceil((f.now() + 0.6 + OUTRO - 8) / BAR);
  await f.wait(length - OUTRO - f.now());

  // ----------------------------------------------------------------- outro
  await f.beat('outro');
  await f.stage('wipe');
  f.sound('wipe');
  await f.wait(0.43);
  await f.stage('hidePointer');
  await f.stage('outro');
  await f.wait(0.35);
  f.sound('land');
  await f.wait(1.65);
  await f.still('outro-half');
  await f.wait(length - f.now());
  await f.still('outro');
}
