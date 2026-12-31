import { expect, test, type Page } from './test';
import { answer, calls, dialogs, emit, inApp, late, pick, usual } from './demo';
import { last, open, saved, times, toast } from './pages';

const DOWNLOADS = 'C:\\Users\\you\\Downloads\\Pawchive';

const section = (page: Page, id: string) => page.locator(`#s-${id}`);
const toggle = (page: Page, name: string) => page.getByRole('switch', { name, exact: true });
const select = (page: Page, name: string) => page.getByRole('combobox', { name, exact: true });
const field = (page: Page, name: string) => page.getByRole('textbox', { name, exact: true });
const radio = (page: Page, group: string, name: string) =>
  page.getByRole('radiogroup', { name: group, exact: true }).getByRole('radio', { name });
/** What the last change sent to be saved. */
const sent = (page: Page) => async () => (await last(page, 'update_settings'))?.patch;
const sends = (page: Page, patch: object) => expect.poll(sent(page)).toEqual(patch);

/** Changes the demo's settings as the app's own window would see it. */
async function withSettings(page: Page, patch: object) {
  await answer(page, { get_settings: { patch } });
}

test.describe('on a computer', () => {
  test.beforeEach(async ({ page }) => {
    await open(page, '/#settings', 'Settings');
  });

  test('looks, themes and colors are saved as they are picked', async ({ page }) => {
    const here = section(page, 'appearance');
    await toggle(page, 'Blur previews').click();
    await sends(page, { blurPreviews: true });
    await expect(toast(page, 'Saved')).toBeVisible();
    await radio(page, 'Animations', 'Reduced').click();
    await sends(page, { reduceMotion: 'on' });
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    await here.getByRole('button', { name: 'Plum', exact: true }).click();
    await sends(page, { theme: 'plum' });
    await here.getByRole('button', { name: '#3ccf91' }).click();
    await sends(page, { accent: '#3ccf91' });
    // A color of one's own: typed, or picked with the mouse or the keys.
    const own = here.getByRole('button', { name: 'Custom color' });
    const palette = page.getByRole('dialog', { name: 'Custom color' });
    const field = palette.getByRole('textbox');
    await own.click();
    await field.fill('nice');
    await field.press('Enter');
    await expect(field).toHaveAttribute('aria-invalid', 'true');
    await field.fill('123456');
    await field.press('Enter');
    await sends(page, { accent: '#123456' });
    await expect(palette).toHaveCount(0);
    await own.click();
    await expect(field).toHaveValue('#123456');
    const colors = palette.getByRole('group').getByRole('button');
    await expect(colors).toHaveCount(60);
    await expect(colors.first()).toBeFocused();
    for (const key of ['ArrowUp', 'ArrowRight', 'ArrowDown', 'ArrowLeft', 'x']) {
      await page.keyboard.press(key);
    }
    await expect(colors.nth(12)).toBeFocused();
    const color = await colors.nth(12).getAttribute('aria-label');
    await page.keyboard.press('Enter');
    await sends(page, { accent: color });
    await expect(own).toBeFocused();
    // Left alone with Escape, a click beside it, or the Tab key.
    await own.click();
    await expect(colors.nth(12)).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.press('Escape');
    await expect(palette).toHaveCount(0);
    await own.click();
    await page.mouse.click(5, 300);
    await expect(palette).toHaveCount(0);
    await own.click();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Shift+Tab');
    await expect(palette).toHaveCount(0);
    expect(await last(page, 'update_settings')).toEqual({ patch: { accent: color } });
    await here.getByRole('button', { name: 'Sketchbook', exact: true }).click();
    await sends(page, { look: 'sketchbook' });
    await expect(here.getByText('Sketchbook brings its own colors.')).toBeVisible();
    await select(page, 'Language').selectOption('de');
    await sends(page, { language: 'de' });
    await expect(page.getByRole('heading', { level: 1, name: 'Einstellungen' })).toBeVisible();
  });

  test('every choice about downloads is saved', async ({ page }) => {
    const switches: Array<[string, string, boolean]> = [
      ['Fast mode', 'fastMode', true],
      ['Keep the computer awake', 'keepAwake', false],
      ['Copy files that another post has', 'completeFolders', true],
      ['Stop at posts already downloaded', 'stopAtKnown', true],
      ['Skip files already downloaded', 'skipDownloaded', false],
      ['Verify downloaded files', 'verifyHashes', false],
      ['Download outside links', 'downloadOutsideLinks', true],
      ['Look for links in comments', 'linksInComments', true],
      ['Fall back to thumbnails', 'thumbnailFallback', true],
      ['Save metadata', 'saveMetadata', true],
      ['Save outside links', 'saveLinks', false],
      ['Save comments', 'saveComments', true],
      ['Save announcements', 'saveAnnouncements', true],
      ['Older versions of edited posts', 'saveOlder', true],
      ["Files get the post's date", 'postDates', true],
    ];
    for (const [name, key, value] of switches) {
      await toggle(page, name).click();
      await sends(page, { [key]: value });
    }
    // Without knowing what is there, a scan cannot end at it.
    await expect(toggle(page, 'Stop at posts already downloaded')).toBeDisabled();
    const selects: Array<[string, string, string, unknown]> = [
      ['Time between requests', '3000', 'requestIntervalMs', 3000],
      ['Speed limit', '1024', 'speedLimitKbps', 1024],
      ['Try failed files again', '60', 'autoRetryMinutes', 60],
      ['Keep free on the drive', '2048', 'minFreeSpaceMb', 2048],
      ['Retries per file', '10', 'maxRetries', 10],
      ['If a file already exists', 'overwrite', 'conflictAction', 'overwrite'],
      ['Preview-only files', 'thumbnail', 'previewOnly', 'thumbnail'],
      ['Unpack archives', 'keep', 'extractArchives', 'keep'],
      ['Post text', 'both', 'saveContent', 'both'],
    ];
    for (const [name, option, key, value] of selects) {
      await select(page, name).selectOption(option);
      await sends(page, { [key]: value });
    }
    await radio(page, 'Default format', 'ZIP').click();
    await sends(page, { downloadMode: 'zip' });
    await radio(page, 'Simultaneous downloads', '5').click();
    await sends(page, { concurrency: 5 });
    await section(page, 'downloads').getByRole('button', { name: 'Videos' }).click();
    await expect.poll(sent(page)).toMatchObject({ categories: { video: false, image: true } });
    await select(page, 'Largest archive').selectOption('4096');
    await sends(page, { zipMaxSizeMb: 4096 });
    await toggle(page, 'Save videos next to the archive').click();
    await expect.poll(sent(page)).toHaveProperty('zipVideosSeparately');
  });

  test('posts go into folders of their own or one for each creator', async ({ page }) => {
    const folders = select(page, 'Folders');
    await expect(folders.locator('option')).toHaveText([
      'Folder per post',
      'Folder per creator',
      'One folder',
      'By year and month',
    ]);
    await folders.selectOption({ label: 'Folder per creator' });
    await sends(page, { folderTemplate: '{site}/{creator} ({service})' });
    // One written by hand is named, too, and can be left for a ready one.
    const own = page.getByRole('textbox', { name: 'Folder', exact: true });
    await own.fill('{creator}/{title}');
    await own.press('Enter');
    await sends(page, { folderTemplate: '{creator}/{title}' });
    await expect(folders.locator('option:checked')).toHaveText('Your own template');
    await folders.selectOption({ label: 'One folder' });
    await sends(page, { folderTemplate: 'Pawchive' });
    await expect(own).toHaveValue('Pawchive');
    // The one written by hand is still there to go back to.
    await folders.selectOption({ label: 'Your own template' });
    await expect(own).toHaveValue('{creator}/{title}');
  });

  test('on a phone the times are its own clock, which cannot be emptied', async ({ page }) => {
    await answer(page, { storage_access: { value: true } });
    await page.goto('/?platform=android#settings');
    await toggle(page, 'Download window').click();
    const start = page.locator('#s-downloads input[type="time"]').first();
    await start.fill('');
    await start.press('Tab');
    await start.fill('02:30');
    await start.press('Tab');
    await sends(page, { scheduleStart: '02:30' });
  });

  test('the download window shows its times only while it is on', async ({ page }) => {
    const time = (name: string) => page.getByRole('spinbutton', { name, exact: true });
    await expect(page.getByRole('group', { name: 'Start', exact: true })).toHaveCount(0);
    await toggle(page, 'Download window').click();
    await sends(page, { scheduleEnabled: true });
    await expect(page.locator('#s-downloads input[type="time"]')).toHaveCount(0);
    const hours = time('Start: hours');
    const minutes = time('Start: minutes');
    await expect(hours).toHaveValue('01');
    await expect(minutes).toHaveAttribute('aria-valuenow', '0');

    // Typed: two digits of an hour lead on to the minutes.
    await hours.click();
    await page.keyboard.type('22');
    await expect(minutes).toBeFocused();
    await page.keyboard.type('30');
    await sends(page, { scheduleStart: '22:30' });
    // A digit that no second one can follow is the whole number.
    await time('End: hours').click();
    await page.keyboard.type('6');
    await page.keyboard.type('15');
    await sends(page, { scheduleEnd: '06:15' });
    // Where two digits are no time, the second stands alone.
    await time('End: hours').focus();
    await page.keyboard.type('29');
    await sends(page, { scheduleEnd: '09:15' });

    // The arrow keys turn, round the clock.
    await hours.focus();
    await page.keyboard.press('ArrowUp');
    await sends(page, { scheduleStart: '23:30' });
    await page.keyboard.press('ArrowUp');
    await sends(page, { scheduleStart: '00:30' });
    await page.keyboard.press('ArrowDown');
    await sends(page, { scheduleStart: '23:30' });
    await page.keyboard.press('PageDown');
    await sends(page, { scheduleStart: '17:30' });
    await page.keyboard.press('PageUp');
    await page.keyboard.press('Home');
    await sends(page, { scheduleStart: '00:30' });
    await page.keyboard.press('End');
    await sends(page, { scheduleStart: '23:30' });
    await page.keyboard.press('ArrowRight');
    await expect(minutes).toBeFocused();
    await page.keyboard.press('ArrowLeft');
    await expect(hours).toBeFocused();

    // What a phone's keyboard or a paste puts in; nothing else is a time.
    await minutes.fill('45');
    await sends(page, { scheduleStart: '23:45' });
    const before = await times(page, 'update_settings');
    await minutes.fill('');
    await expect(minutes).toHaveValue('45');
    await minutes.fill('99');
    await expect(minutes).toHaveValue('45');
    // Keys of the window are not taken: Tab moves on.
    await hours.focus();
    await page.keyboard.press('Control+ArrowUp');
    await page.keyboard.press('Tab');
    await expect(minutes).toBeFocused();
    expect(await times(page, 'update_settings')).toBe(before);
  });

  test('startup, notifications and logging are saved', async ({ page }) => {
    const switches: Array<[string, string]> = [
      ['Keep running in the tray when closed', 'closeToTray'],
      ['Start in the tray', 'startMinimized'],
      ['Notice copied links', 'watchClipboard'],
      ['Private notifications', 'privateNotifications'],
      ['Check for updates', 'checkUpdates'],
      ['Keep download history', 'recordHistory'],
    ];
    for (const [name, key] of switches) {
      await toggle(page, name).click();
      await expect.poll(sent(page)).toHaveProperty(key);
    }
    await select(page, 'Notifications').selectOption('errors');
    await sends(page, { notifications: 'errors' });
    await select(page, 'Check watched creators').selectOption('1440');
    await sends(page, { watchIntervalMinutes: 1440 });
    await radio(page, 'Log detail', 'Errors').click();
    await sends(page, { logLevel: 'error' });
    // Starting at sign-in needs the installed app.
    await expect(toggle(page, 'Start when you sign in')).toBeDisabled();
  });

  test('a setting that cannot be saved says why and goes back', async ({ page }) => {
    await answer(page, { update_settings: { fail: 'the disk is full' } });
    await toggle(page, 'Fast mode').click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(toggle(page, 'Fast mode')).not.toBeChecked();
    await expect(toast(page, 'Saved')).toHaveCount(0);
    // One that was changed meanwhile, and saved, stays.
    await usual(page, 'update_settings');
    const come = await late(page, 'update_settings', { fail: 'the disk is full' });
    await toggle(page, 'Fast mode').click();
    await usual(page, 'update_settings');
    await toggle(page, 'Save comments').click();
    await expect(toggle(page, 'Save comments')).toBeChecked();
    await come();
    await expect(toggle(page, 'Fast mode')).not.toBeChecked();
    await expect(toggle(page, 'Save comments')).toBeChecked();
  });

  test('another download folder is checked before it is saved', async ({ page }) => {
    const here = section(page, 'downloads');
    const change = here.getByRole('button', { name: 'Change' });
    // The dialog closed without a folder.
    await change.click();
    expect(await times(page, 'ensure_dir')).toBe(0);

    await pick(page, 'C:\\Program Files\\Locked');
    await answer(page, { ensure_dir: { fail: 'folder-unwritable: denied' } });
    await change.click();
    await expect(toast(page, 'The download folder cannot be written to.')).toBeVisible();
    expect(await times(page, 'update_settings')).toBe(0);
    await expect(here.locator('.path')).toHaveText(DOWNLOADS);

    await usual(page, 'ensure_dir');
    await pick(page, 'D:\\Art');
    await change.click();
    await sends(page, { downloadDir: 'D:\\Art' });
    await expect(here.locator('.path')).toHaveText('D:\\Art');
    await expect(page.locator('.example code').first()).toContainText('D:\\Art\\');
  });

  test('the download folder opens, or says why it cannot', async ({ page }) => {
    const button = section(page, 'downloads').getByRole('button', { name: 'Open', exact: true });
    await answer(page, { open_path: { fail: 'no-app' } });
    await button.click();
    await expect(toast(page, 'No app on this device can open this.')).toBeVisible();
    await usual(page, 'open_path');
    // Not being able to create it does not stop the attempt to open it.
    await answer(page, { ensure_dir: { fail: 'permission denied' } });
    await button.click();
    await expect
      .poll(() => calls(page, 'open_path'))
      .toEqual([{ path: DOWNLOADS }, { path: DOWNLOADS }]);
  });

  test('a file name template is saved once it is valid', async ({ page }) => {
    const here = section(page, 'naming');
    const folder = field(page, 'Folder');
    await folder.fill('{creator}/{nothing}');
    await expect(here.getByText('Contains an unknown token.')).toBeVisible();
    await folder.press('Enter');
    expect(await times(page, 'update_settings')).toBe(0);
    await folder.fill('{creator}/{title}');
    await folder.press('Enter');
    await sends(page, { folderTemplate: '{creator}/{title}' });
    await expect(here.locator('.example code').first()).toContainText('Aster Vale\\Spring');
    expect(await times(page, 'update_settings')).toBe(1);

    await field(page, 'File name').fill('{hash}');
    await field(page, 'File name').blur();
    await sends(page, { fileTemplate: '{hash}' });
    await field(page, 'File name').fill('');
    await expect(here.getByText('This cannot be empty.')).toBeVisible();

    await here.getByRole('button', { name: 'Post ID' }).click();
    await sends(page, { archiveTemplate: '{post_id}' });
    await expect(here.locator('.example code').last()).toHaveText(/\\175580645\.zip$/);
  });

  test('templates are built from presets and tokens', async ({ page }) => {
    const here = section(page, 'naming');
    await here.getByRole('button', { name: 'One folder' }).click();
    await sends(page, { folderTemplate: 'Pawchive' });
    await here.getByRole('button', { name: 'Content hash' }).click();
    await sends(page, { fileTemplate: '{hash}.{ext}' });
    // The preset in use is marked, and picking it again saves nothing.
    await expect(here.getByRole('button', { name: 'One folder' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    const before = await times(page, 'update_settings');
    await here.getByRole('button', { name: 'One folder' }).click();
    expect(await times(page, 'update_settings')).toBe(before);

    const show = here.getByRole('button', { name: 'Show tokens' }).first();
    await show.click();
    await here.getByRole('button', { name: /^\{creator_id\}/ }).click();
    await sends(page, { folderTemplate: 'Pawchive{creator_id}' });
    await here.getByRole('button', { name: 'Hide tokens' }).click();
    await expect(here.getByRole('button', { name: /^\{creator_id\}/ })).toHaveCount(0);

    await field(page, 'Remove from names').fill('Sketchbook');
    await field(page, 'Remove from names').press('Enter');
    await sends(page, { nameRemove: ['Sketchbook'] });
  });

  test('words of a filter are typed, pasted and taken out again', async ({ page }) => {
    const words = section(page, 'filters').getByRole('group', { name: 'Only posts with' });
    const input = words.getByRole('textbox');
    const has = (...keywords: string[]) =>
      expect.poll(sent(page)).toMatchObject({ filter: { keywords } });
    const paste = (text: string) =>
      input.evaluate((el, value) => {
        const clipboardData = new DataTransfer();
        clipboardData.setData('text', value);
        const init = { clipboardData, bubbles: true, cancelable: true };
        return el.dispatchEvent(new ClipboardEvent('paste', init));
      }, text);
    // A comma ends a word, but not inside a pattern.
    await input.pressSequentially('comic,');
    await has('comic');
    await input.pressSequentially('/a{1,2}/');
    await input.press('Enter');
    await has('comic', '/a{1,2}/');
    // (Enter also ends a word that an input method puts together.)
    await input.fill('にほ');
    await input.dispatchEvent('keydown', { key: 'Enter', bubbles: true, isComposing: true });
    await expect(input).toHaveValue('にほ');
    await input.fill('');
    await expect(words.locator('.regex')).toHaveText('/a{1,2}/');
    // The same again, or nothing, changes nothing.
    await input.fill('COMIC, ,');
    await input.press('Enter');
    await expect(input).toHaveValue('');
    await expect(words.locator('.term')).toHaveCount(2);
    // Left with a word half entered: it counts.
    await input.fill('wip');
    await input.blur();
    await has('comic', '/a{1,2}/', 'wip');
    // A list is taken apart; one word is left to the field.
    expect(await paste('one\ntwo, three')).toBe(false);
    await has('comic', '/a{1,2}/', 'wip', 'one', 'two', 'three');
    expect(await paste('single')).toBe(true);
    await words.click({ position: { x: 3, y: 3 } });
    await expect(input).toBeFocused();
    await input.press('Backspace');
    await has('comic', '/a{1,2}/', 'wip', 'one', 'two');
    await words.getByRole('button', { name: 'Remove wip' }).click();
    await has('comic', '/a{1,2}/', 'one', 'two');
    await expect(input).toBeFocused();
    await paste(Array.from({ length: 120 }, (_, i) => `w${i}`).join(','));
    await expect(words.locator('.term')).toHaveCount(100);
  });

  test('the default filters are saved', async ({ page }) => {
    const here = section(page, 'filters');
    await here.getByRole('textbox', { name: 'Only posts with' }).fill('comic');
    await here.getByRole('textbox', { name: 'Only posts with' }).press('Enter');
    await expect.poll(sent(page)).toMatchObject({ filter: { keywords: ['comic'] } });
    await here.getByRole('textbox', { name: 'Skip posts with' }).fill('wip');
    await here.getByRole('textbox', { name: 'Skip posts with' }).press('Enter');
    await expect.poll(sent(page)).toMatchObject({ filter: { skipWords: ['wip'] } });
    await here.getByRole('radio', { name: 'Also the text' }).click();
    await expect.poll(sent(page)).toMatchObject({ filter: { scope: 'all' } });
    await select(page, 'Posts to take').selectOption('25');
    await expect.poll(sent(page)).toMatchObject({ filter: { maxPosts: 25 } });
    await here.getByRole('textbox', { name: 'Only file types' }).fill('.PNG');
    await here.getByRole('textbox', { name: 'Only file types' }).press('Enter');
    await expect.poll(sent(page)).toMatchObject({ filter: { extensions: ['png'] } });
    await here.getByRole('textbox', { name: 'Skip file types' }).fill('psd');
    await here.getByRole('textbox', { name: 'Skip file types' }).press('Enter');
    await expect.poll(sent(page)).toMatchObject({ filter: { skipExtensions: ['psd'] } });
    await here.getByRole('textbox', { name: 'Skip files named with' }).fill('censored');
    await here.getByRole('textbox', { name: 'Skip files named with' }).press('Enter');
    await expect.poll(sent(page)).toMatchObject({
      filter: { keywords: ['comic'], fileSkipWords: ['censored'], maxPosts: 25 },
    });
  });

  test('the proxy is chosen, and an address is saved only when it is whole', async ({ page }) => {
    const here = section(page, 'network');
    await select(page, 'Proxy').selectOption('tor');
    await sends(page, { proxy: { mode: 'tor', url: '' } });
    await expect(here.getByText('Tor must be running on this computer.')).toBeVisible();
    await select(page, 'Proxy').selectOption('custom');
    await sends(page, { proxy: { mode: 'custom', url: '' } });

    const address = field(page, 'Proxy address');
    const save = here.getByRole('button', { name: 'Save' });
    const before = await times(page, 'update_settings');
    await address.fill('localhost');
    await save.click();
    await expect(here.getByText('Enter a full address')).toBeVisible();
    await answer(page, { check_proxy_url: { fail: 'broken' } });
    await address.fill('http://proxy:8080');
    await address.press('Enter');
    await expect(here.getByText('Enter a full address')).toBeVisible();
    expect(await times(page, 'update_settings')).toBe(before);
    // Nor does it slip in with another choice.
    await select(page, 'Proxy').selectOption('none');
    await sends(page, { proxy: { mode: 'none', url: '' } });
    await select(page, 'Proxy').selectOption('custom');
    await sends(page, { proxy: { mode: 'custom', url: '' } });

    await usual(page, 'check_proxy_url');
    await address.fill('socks5h://127.0.0.1:1080  ');
    await save.click();
    await sends(page, { proxy: { mode: 'custom', url: 'socks5h://127.0.0.1:1080' } });
    await expect(here.getByText('Enter a full address')).toHaveCount(0);
  });

  test('the search shows only what matches, and the section links step aside', async ({ page }) => {
    const search = field(page, 'Search settings (Ctrl+F)');
    await page.keyboard.press('Control+f');
    await expect(search).toBeFocused();
    await search.fill('speed limit');
    await expect(toggle(page, 'Fast mode')).toBeHidden();
    await expect(select(page, 'Speed limit')).toBeVisible();
    await expect(page.locator('.jump')).toBeHidden();
    await search.fill('zzz nothing');
    await expect(page.getByText('No setting matches')).toBeVisible();
    await search.press('Escape');
    await expect(search).toHaveValue('');
    await expect(toggle(page, 'Fast mode')).toBeVisible();
    // Other keys leave the search alone.
    await search.fill('tray');
    await search.press('ArrowLeft');
    await expect(search).toHaveValue('tray');
  });

  test('the links at the top scroll to their section', async ({ page }) => {
    const data = section(page, 'data');
    await expect(data).not.toBeInViewport();
    await page.locator('.jump').getByRole('link', { name: 'Data' }).click();
    await expect(data).toBeInViewport();
    await page.locator('.jump').getByRole('link', { name: 'Layout' }).click();
    await expect(section(page, 'layout')).toBeInViewport();
    await expect(page).toHaveURL(/#settings$/);
  });

  test('in a narrow window the section names scroll with the wheel and arrows', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 400, height: 640 });
    const bar = page.locator('.jump .row');
    const at = () => bar.evaluate((e) => Math.round(e.scrollLeft));
    const back = page.locator('.jump .before');
    const on = page.locator('.jump .after');
    await expect(on).toBeVisible();
    await expect(back).toBeHidden();

    // The wheel, turned twice in a row: both turns count.
    await bar.hover();
    await page.mouse.wheel(0, 100);
    await expect.poll(at).toBe(100);
    await bar.evaluate((e) => {
      const turn = () => new WheelEvent('wheel', { deltaY: 50, bubbles: true, cancelable: true });
      setTimeout(() => (e.dispatchEvent(turn()), e.dispatchEvent(turn())), 300);
    });
    await expect.poll(at).toBe(200);
    await expect(back).toBeVisible();
    // Sideways, the browser moves it; with Ctrl held it is no turn for the bar.
    await page.mouse.wheel(40, 0);
    await expect.poll(at).toBe(240);
    await page.keyboard.down('Control');
    await page.mouse.wheel(0, 100);
    await page.keyboard.up('Control');
    expect(await at()).toBe(240);

    // The arrows go on to the end and back.
    await expect(async () => {
      if (await on.isVisible()) await on.click();
      await expect(on).toBeHidden({ timeout: 500 });
    }).toPass();
    await expect(page.locator('.jump').getByRole('link', { name: 'Data' })).toBeInViewport({
      ratio: 0.95,
    });
    await expect(async () => {
      if (await back.isVisible()) await back.click();
      await expect(back).toBeHidden({ timeout: 500 });
    }).toPass();

    // Reading on brings the name of the part into view.
    await page.locator('#s-shortcuts').evaluate((e) => e.scrollIntoView());
    const current = page.locator('.jump [aria-current]');
    await expect(current).toHaveText('Keyboard shortcuts');
    await expect(current).toBeInViewport({ ratio: 0.95 });

    // With room beside the page there is a list, and the wheel moves the page.
    await page.setViewportSize({ width: 1280, height: 700 });
    await expect(page.locator('.jump .end')).toHaveCount(0);
    const top = () => page.locator('main').evaluate((e) => e.scrollTop);
    const before = await top();
    await bar.hover();
    await page.mouse.wheel(0, -100);
    await expect.poll(top).toBeLessThan(before);
  });

  test('the shortcuts are listed key by key', async ({ page }) => {
    const list = section(page, 'shortcuts');
    const keys = (words: string) => list.locator('.row', { hasText: words }).locator('kbd');
    await expect(keys('Go to the link bar')).toHaveText(['Ctrl', 'L']);
    await expect(keys('Switch pages')).toHaveText(['Ctrl', '1 ... 9']);
    await expect(keys('Previous page')).toHaveCount(0);
    // The keys of the pictures and videos, which the README promises here.
    await expect(list.getByRole('heading', { name: 'In the viewers' })).toBeVisible();
    for (const [words, key] of [
      ['Zoom in and out', '+ / -'],
      ['Show the whole picture', '0'],
      ['Actual size', '1'],
      ['Full screen', 'F'],
      ['Close the viewer', 'Esc'],
      ['Video: sound off and on', 'M'],
    ] as const) {
      await expect(keys(words)).toHaveText([key]);
    }
  });

  test('text can be made larger, and the colors stronger', async ({ page }) => {
    const size = select(page, 'Text size');
    await expect(size.locator('option')).toHaveText([
      '100%',
      '115%',
      '130%',
      '150%',
      '175%',
      '200%',
    ]);
    await size.selectOption('150');
    await sends(page, { textSize: 150 });

    const app = page.locator('#app');
    await page.locator('.theme-swatch', { hasText: 'Neon' }).click();
    await expect(app).toHaveAttribute('data-look', 'neon');
    await toggle(page, 'High contrast').click();
    await sends(page, { highContrast: true });
    await expect(app).toHaveAttribute('data-contrast', 'high');
    await expect(app).toHaveAttribute('data-look', 'standard');
    await expect(app).toHaveAttribute('data-theme', 'pitch');
    await expect(app).toHaveCSS('background-color', 'rgb(0, 0, 0)');
    await expect(page.locator('.themes.looks')).toHaveClass(/overridden/);
    await page.locator('.theme-swatch[data-preview="paper"]').click();
    await toggle(page, 'High contrast').click();
    await expect(app).toHaveAttribute('data-contrast', 'normal');
    await expect(app).toHaveAttribute('data-look', 'neon');
  });

  test('pale grey text reads well on every surface of every theme and look', async ({ page }) => {
    const faint = await page.evaluate(() => {
      const pen = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
      const light = (...colors: string[]) => {
        for (const color of ['white', ...colors]) {
          pen.fillStyle = color;
          pen.fillRect(0, 0, 1, 1);
        }
        const [r, g, b] = [...pen.getImageData(0, 0, 1, 1).data].slice(0, 3).map((v) => {
          const c = v / 255;
          return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
      };
      const probe = document.createElement('span');
      document.getElementById('app')!.append(probe);
      const color = (name: string) => {
        probe.style.color = `var(${name})`;
        return getComputedStyle(probe).color;
      };
      const themes = 'midnight graphite plum forest ember ocean cherry pitch light paper mint';
      const looks = { ink: 'midnight', sketchbook: 'light', riso: 'light', blueprint: 'midnight' };
      const all = [
        ...themes.split(' ').map((theme) => ['standard', theme, 'normal']),
        ...Object.entries({ ...looks, neon: 'midnight', sticker: 'midnight' }).map(
          ([look, theme]) => [look, theme, 'normal'],
        ),
        ['standard', 'pitch', 'high'],
        ['standard', 'light', 'high'],
      ];
      const poor: string[] = [];
      for (const [look, theme, contrast] of all) {
        for (const el of [document.documentElement, document.getElementById('app')!]) {
          Object.assign(el.dataset, { look, theme, contrast });
        }
        for (const under of ['--bg', '--bg-elev', '--bg-elev-2', '--bg-elev-3']) {
          const back = light(color(under));
          const front = light(color(under), color('--text-faint'));
          const ratio = (Math.max(back, front) + 0.05) / (Math.min(back, front) + 0.05);
          const least = contrast === 'high' ? 7 : 4.5;
          if (ratio < least) poor.push(`${look} ${theme} ${under}: ${ratio.toFixed(2)}`);
        }
      }
      return poor;
    });
    expect(faint).toEqual([]);
  });

  test('the question before very large downloads can be switched off', async ({ page }) => {
    await expect(toggle(page, 'Ask before very large downloads')).toBeChecked();
    await toggle(page, 'Ask before very large downloads').click();
    await sends(page, { confirmLargeJobs: false });
    // A list of links is a format that can be kept, like the others.
    await radio(page, 'Default format', 'Link list').click();
    await sends(page, { downloadMode: 'links' });
  });

  test('settings are saved to a file', async ({ page }) => {
    const file = await saved(page, () =>
      section(page, 'data').getByRole('button', { name: 'Export' }).first().click(),
    );
    expect(file.name).toMatch(/^pawchive-downloader-settings-.*\.json$/);
    expect(JSON.parse(file.text)).toMatchObject({ downloadDir: DOWNLOADS, theme: 'midnight' });
    await expect(toast(page, 'Settings saved to a file')).toBeVisible();
  });

  test('settings are loaded from a file, and another file is refused', async ({ page }) => {
    const button = section(page, 'data').getByRole('button', { name: 'Import' });
    // The dialog closed without a file.
    await button.click();
    expect(await times(page, 'read_text_file')).toBe(0);

    await pick(page, 'C:\\settings.json');
    for (const text of ['not json', 'null', '42', '[1]', '{"watch": []}']) {
      await answer(page, { read_text_file: { value: text } });
      await button.click();
      await expect(toast(page, 'That file does not contain')).toBeVisible();
      await toast(page, 'That file does not contain').getByRole('button').click();
      await expect(toast(page, 'That file does not contain')).toHaveCount(0);
    }
    await answer(page, { read_text_file: { fail: 'not-text' } });
    await button.click();
    await expect(toast(page, 'That file does not contain')).toBeVisible();
    expect(await times(page, 'update_settings')).toBe(0);

    await answer(page, { read_text_file: { value: '{"theme": "forest"}' } });
    await button.click();
    await sends(page, { theme: 'forest' });
    await expect(toast(page, 'Settings imported')).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'forest');
  });

  test('a settings file sets a proxy, and never takes one away', async ({ page }) => {
    const button = section(page, 'data').getByRole('button', { name: 'Import' });
    await pick(page, 'C:\\settings.json');
    const load = async (mode: string) => {
      const text = JSON.stringify({ theme: 'forest', proxy: { mode, url: '' } });
      await answer(page, { read_text_file: { value: text } });
      await button.click();
    };
    // The system's proxy is one, too.
    await load('none');
    await sends(page, { theme: 'forest' });
    await load('tor');
    await sends(page, { theme: 'forest', proxy: { mode: 'tor', url: '' } });
    // With Tor on, no file says otherwise.
    const before = await times(page, 'update_settings');
    await load('system');
    await expect.poll(() => times(page, 'update_settings')).toBe(before + 1);
    expect(await sent(page)()).toEqual({ theme: 'forest' });
  });

  test('a backup is saved and restored', async ({ page }) => {
    const here = section(page, 'data');
    const save = here.getByRole('button', { name: 'Save backup' });
    const restore = here.getByRole('button', { name: 'Restore' });
    await save.click();
    await restore.click();
    expect(await times(page, 'export_backup')).toBe(0);
    expect(await times(page, 'import_backup')).toBe(0);

    await pick(page, 'C:\\backup.json');
    await save.click();
    await expect(toast(page, 'Backup saved')).toBeVisible();
    expect(await last(page, 'export_backup')).toEqual({ path: 'C:\\backup.json' });
    await expect(toast(page, 'not in the backup')).toHaveCount(0);
    await answer(page, { export_backup: { value: { outside: 2, gone: 1200 } } });
    await save.click();
    await expect(toast(page, '2 downloaded files are not in the backup')).toBeVisible();
    await expect(toast(page, 'not where they were saved. If their drive')).toBeVisible();
    await answer(page, { export_backup: { fail: 'the disk is full' } });
    await save.click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();

    // What is in it is shown and asked about before anything changes.
    const asked = page.getByRole('dialog', { name: 'Restore this backup?' });
    const yes = asked.getByRole('button', { name: 'Restore' });
    await restore.click();
    await expect(asked).toContainText(
      'watched creators: 2, favorites: 3, downloads: 5, downloaded files: 40.',
    );
    await expect(asked).toContainText('Its settings replace yours.');
    await expect(asked).toContainText(
      'A proxy or Tor you set here stays. If you have none set, one in the backup is used.',
    );
    await asked.getByRole('button', { name: 'Cancel' }).click();
    await expect(asked).toHaveCount(0);
    expect(await times(page, 'import_backup')).toBe(0);
    await answer(page, { import_backup: { value: { watch: 2, favorites: 3, history: 4 } } });
    await restore.click();
    await yes.click();
    await expect(
      toast(page, 'Restored. Watched creators: 2, favorites: 3, downloads: 4.'),
    ).toBeVisible();
    // Another kind of file is said before the question.
    await answer(page, { peek_backup: { fail: 'not-a-backup' } });
    await restore.click();
    await expect(toast(page, 'That file is not a Pawchive Downloader backup')).toBeVisible();
    await expect(asked).toHaveCount(0);
  });

  test('while one of them is busy, the other waits', async ({ page }) => {
    const save = section(page, 'data').getByRole('button', { name: 'Save backup' });
    const restore = section(page, 'data').getByRole('button', { name: 'Restore' });
    await pick(page, 'C:\\backup.json');
    const saved = await late(page, 'export_backup', { value: { outside: 0, gone: 0 } });
    await save.click();
    await expect(save).toHaveAttribute('aria-disabled', 'true');
    await expect(restore).toBeDisabled();
    await saved();
    await expect(restore).toBeEnabled();
    const restored = await late(page, 'import_backup', { fail: 'not-a-backup' });
    await restore.click();
    await page.getByRole('dialog').getByRole('button', { name: 'Restore' }).click();
    await expect(restore).toHaveAttribute('aria-disabled', 'true');
    await expect(save).toBeDisabled();
    await restored();
    await expect(save).toBeEnabled();
  });

  test('restoring says how many downloaded files were found', async ({ page }) => {
    const restore = section(page, 'data').getByRole('button', { name: 'Restore' });
    const dialog = page.getByRole('dialog', { name: 'Backup restored' });
    const found = (more: object) => ({
      import_backup: { value: { watch: 0, favorites: 0, history: 0, ...more } },
    });
    await pick(page, 'C:\\backup.json');

    const restoreNow = async () => {
      await restore.click();
      const asked = page.getByRole('dialog', { name: 'Restore this backup?' });
      await asked.getByRole('button', { name: 'Restore' }).click();
    };
    await answer(page, found({ files: 1200, found: 1200, posts: 40 }));
    await restoreNow();
    await expect(dialog).toContainText(
      'Downloaded files found in the download folder: 1,200 of 1,200.',
    );
    await expect(dialog).toContainText('40 posts now count as downloaded');
    await expect(dialog).not.toContainText('For the rest');
    await expect(dialog.getByRole('button', { name: 'Open Tools' })).toHaveCount(0);
    await dialog.getByRole('button', { name: 'Close' }).click();
    await expect(dialog).toHaveCount(0);

    await answer(page, found({ files: 3, found: 0, posts: 0 }));
    await restoreNow();
    await expect(dialog).toContainText('download folder: 0 of 3.');
    await expect(dialog).not.toContainText('now count');
    await expect(dialog).toContainText('copy what is in your old download folder into');
    await expect(dialog).toContainText('"Organize downloaded files" on the Tools page');
    await dialog.getByRole('button', { name: 'Open Tools' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Tools' })).toBeVisible();
  });

  test('the app data folder opens', async ({ page }) => {
    await section(page, 'data').getByRole('button', { name: 'Open', exact: true }).click();
    await expect
      .poll(async () => (await last(page, 'open_path'))?.path)
      .toContain('pawchivedownloader');
  });

  test('the remembered files can be forgotten', async ({ page }) => {
    const here = section(page, 'data');
    await expect(here).toContainText('1,342 files and 187 posts are recognized');
    const button = here.getByRole('button', { name: 'Forget' });
    const dialog = page.getByRole('dialog', { name: 'Forget downloaded files?' });
    await button.click();
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog).toHaveCount(0);
    expect(await times(page, 'forget_known')).toBe(0);

    // Where videos and comics were left goes with them; how they play stays.
    await page.evaluate(() => {
      localStorage.setItem('pdl.library.videos', '[["hash",300]]');
      localStorage.setItem('pdl.library.comics', '[["patreon:1:1","/d/1/4.png"]]');
      localStorage.setItem('pdl.library.playing', '{"volume":0.5}');
    });
    const kept = () =>
      page.evaluate(() =>
        ['videos', 'comics', 'playing'].map((n) => localStorage.getItem(`pdl.library.${n}`)),
      );
    await button.click();
    await answer(page, { library_counts: { patch: { files: 0, posts: 0 } } });
    await dialog.getByRole('button', { name: 'Forget' }).click();
    await expect(toast(page, 'Remembered files cleared')).toBeVisible();
    expect(await kept()).toEqual(['[]', '[]', '{"volume":0.5}']);
    expect(await times(page, 'forget_known')).toBe(1);
    await expect(here).toContainText('0 files and 0 posts');
    await expect(button).toBeDisabled();
    await expect(dialog).toHaveCount(0);
  });

  test('a reset puts every setting back after a question', async ({ page }) => {
    await select(page, 'Proxy').selectOption('custom');
    await field(page, 'Proxy address').fill('http://proxy:8080');
    await field(page, 'Proxy address').press('Enter');
    await sends(page, { proxy: { mode: 'custom', url: 'http://proxy:8080' } });
    await toggle(page, 'Blur previews').click();
    await field(page, 'Proxy address').fill('http://typed-and-not-saved:1');
    const button = section(page, 'data').getByRole('button', { name: 'Reset settings' });
    const dialog = page.getByRole('dialog', { name: 'Reset all settings?' });
    await button.click();
    // It says beforehand that Tor or the proxy stays.
    await expect(dialog).toContainText('your proxy or Tor setting stay');
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    expect(await times(page, 'reset_settings')).toBe(0);
    await button.click();
    await dialog.getByRole('button', { name: 'Reset settings' }).click();
    await expect(toast(page, 'Settings reset')).toBeVisible();
    await expect(dialog).toHaveCount(0);
    await expect(toggle(page, 'Blur previews')).not.toBeChecked();
    await expect(select(page, 'Proxy')).toHaveValue('custom');
    await expect(field(page, 'Proxy address')).toHaveValue('http://proxy:8080');
  });

  test('a reset or a clean-up that fails says why', async ({ page }) => {
    await answer(page, {
      reset_settings: { fail: 'the disk is full' },
      forget_known: { fail: 'permission denied' },
    });
    const here = section(page, 'data');
    await here.getByRole('button', { name: 'Reset settings' }).click();
    const reset = page.getByRole('dialog', { name: 'Reset all settings?' });
    await reset.getByRole('button', { name: 'Reset settings' }).click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(toast(page, 'Settings reset')).toHaveCount(0);
    await reset.getByRole('button', { name: 'Cancel' }).click();
    await here.getByRole('button', { name: 'Forget' }).click();
    const forget = page.getByRole('dialog', { name: 'Forget downloaded files?' });
    await forget.getByRole('button', { name: 'Forget' }).click();
    await expect(toast(page, 'The folder does not take files.')).toBeVisible();
    await expect(toast(page, 'Remembered files cleared')).toHaveCount(0);
  });

  test('a layout that cannot be saved says why', async ({ page }) => {
    await answer(page, { update_settings: { fail: 'permission denied' } });
    await page.locator('.preset', { hasText: 'Power' }).click();
    await expect(toast(page, 'The folder does not take files.')).toBeVisible();
    await expect(page.locator('.preset', { hasText: 'Standard' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    await answer(page, { update_settings: { fail: 'the disk is full' } });
    await toggle(page, 'Side menu').click();
    await expect(toast(page, 'The disk is full.')).toBeVisible();
    await expect(toggle(page, 'Side menu')).toBeChecked();
  });

  test('a change from elsewhere shows at once', async ({ page }) => {
    const settings = await page.evaluate(() => {
      const w = window as unknown as { __demo: { calls: unknown[] } };
      return w.__demo.calls.length;
    });
    expect(settings).toBeGreaterThan(0);
    await toggle(page, 'Fast mode').click();
    await expect(toggle(page, 'Fast mode')).toBeChecked();
    await emit(page, 'queue', {
      hold: null,
      whenDone: 'nothing',
      actionAt: null,
      awake: false,
      downSites: [],
    });
    await expect(toggle(page, 'Fast mode')).toBeChecked();
  });
});

test('a number of posts of one’s own is offered among the others', async ({ page }) => {
  await answer(page, {
    get_settings: {
      patch: {
        filter: {
          keywords: [],
          skipWords: [],
          scope: 'title',
          maxPosts: 7,
          extensions: [],
          skipExtensions: [],
          fileSkipWords: [],
        },
      },
    },
  });
  await open(page, '/#settings', 'Settings');
  await expect(select(page, 'Posts to take')).toHaveValue('7');
  const options = await select(page, 'Posts to take').locator('option').allTextContents();
  expect(options.slice(0, 5)).toEqual([
    'All posts',
    'Newest 1 post',
    'Newest 5 posts',
    'Newest 7 posts',
    'Newest 10 posts',
  ]);
});

test('with nothing remembered there is nothing to forget', async ({ page }) => {
  await answer(page, { library_counts: { fail: 'database is locked' } });
  await open(page, '/#settings', 'Settings');
  await expect(section(page, 'data').getByRole('button', { name: 'Forget' })).toBeDisabled();
});

test.describe('on Android', () => {
  test.use({ viewport: { width: 412, height: 892 } });

  /** Settings on a phone that may or may not save files yet. */
  async function phone(page: Page, storage: boolean) {
    if (storage) await answer(page, { storage_access: { value: true } });
    await page.goto('/?platform=android#settings');
    if (!storage) await page.getByRole('button', { name: 'Not now' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
  }

  test('there are no shortcuts, extension, tray or data folder', async ({ page }) => {
    await phone(page, true);
    await expect(section(page, 'shortcuts')).toHaveCount(0);
    await expect(section(page, 'bridge')).toHaveCount(0);
    await expect(page.locator('.jump').getByRole('link')).toHaveCount(9);
    await expect(section(page, 'background')).toContainText('Background and permissions');
    await expect(toggle(page, 'Keep running in the tray when closed')).toHaveCount(0);
    await expect(section(page, 'data').getByText('App data folder')).toHaveCount(0);
    await expect(page.locator('.preset')).toHaveCount(0);
    await expect(page.locator('.example code').first()).toContainText(
      '/storage/emulated/0/Download/Pawchive/',
    );
    await expect(section(page, 'background')).toContainText('Access to files');
    await expect(section(page, 'background').getByText('Allowed').first()).toBeVisible();
  });

  test("a color of one's own comes from the phone's picker", async ({ page }) => {
    await phone(page, true);
    await section(page, 'appearance').locator('input[type="color"]').fill('#a1b2c3');
    await sends(page, { accent: '#a1b2c3' });
  });

  test('the folder is typed, and must be in the device storage', async ({ page }) => {
    await phone(page, true);
    const change = section(page, 'downloads').getByRole('button', { name: 'Change' });
    const dialog = page.getByRole('dialog', { name: 'Download folder' });
    const path = dialog.getByRole('textbox', { name: 'Folder path' });
    const save = dialog.getByRole('button', { name: 'Save' });
    const refused = dialog.getByText('Choose a folder in the device storage');
    await change.click();
    await expect(path).toHaveValue('/storage/emulated/0/Download/Pawchive');
    for (const wrong of ['/data/local/Pawchive', '/storage/emulated/../secret', 'Download']) {
      await path.fill(wrong);
      await expect(refused).toHaveCount(0);
      await save.click();
      await expect(refused).toBeVisible();
    }
    expect(await times(page, 'ensure_dir')).toBe(0);

    await answer(page, { ensure_dir: { fail: 'storage-access' } });
    await path.fill('/storage/emulated/0/Art');
    await save.click();
    await expect(dialog.getByText('The app cannot save files yet.')).toBeVisible();
    expect(await times(page, 'update_settings')).toBe(0);

    await usual(page, 'ensure_dir');
    await path.fill(' /sdcard/Art// ');
    await path.press('Enter');
    await sends(page, { downloadDir: '/sdcard/Art' });
    await expect(toast(page, 'Saved')).toBeVisible();
    await expect(dialog).toHaveCount(0);

    await change.click();
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(section(page, 'downloads').locator('.path')).toHaveText('/sdcard/Art');
  });

  test('access to files is asked for from here', async ({ page }) => {
    await phone(page, false);
    const here = section(page, 'background').locator('.row', { hasText: 'Access to files' });
    const allow = here.getByRole('button', { name: 'Allow' });
    await answer(page, { request_storage_access: { fail: 'no-app' } });
    await allow.click();
    await expect(toast(page, 'No app on this device can open this.')).toBeVisible();
    await answer(page, { request_storage_access: { value: false } });
    await allow.click();
    await expect(toast(page, 'Access to files was not allowed.')).toBeVisible();
    await usual(page, 'request_storage_access');
    await allow.click();
    await expect(here.getByText('Allowed')).toBeVisible();
  });

  test('site links are allowed in the system settings', async ({ page }) => {
    await phone(page, true);
    const here = section(page, 'background').locator('.row', { hasText: 'Open site links' });
    const button = here.getByRole('button', { name: 'Open settings' });
    await answer(page, { open_link_settings: { fail: 'no-app' } });
    await button.click();
    await expect(toast(page, 'No app on this device can open this.')).toBeVisible();
    await usual(page, 'open_link_settings');
    await button.click();
    await expect.poll(() => times(page, 'open_link_settings')).toBe(2);
    // Back from the system settings.
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(here.getByText('Allowed')).toBeVisible();
  });

  test('a choice about downloads is saved on a phone too', async ({ page }) => {
    await phone(page, true);
    await withSettings(page, {});
    await toggle(page, 'Keep the device awake').click();
    await sends(page, { keepAwake: false });
    expect((await calls(page, 'update_settings')).length).toBe(1);
  });
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 412, height: 866 } });

  test('a switch is hit just above it too', async ({ page }) => {
    await page.goto('/#settings');
    const control = page.getByRole('switch', { name: 'Blur previews' });
    await control.scrollIntoViewIfNeeded();
    await expect(control).toHaveAttribute('aria-checked', 'false');
    const box = (await control.boundingBox())!;
    await page.touchscreen.tap(box.x + box.width / 2, box.y - 8);
    await expect(control).toHaveAttribute('aria-checked', 'true');
  });
});

test.describe('inside the app', () => {
  test.beforeEach(async ({ page }) => {
    await inApp(page);
  });

  test('closing a save dialog saves nothing and says nothing', async ({ page }) => {
    await open(page, '/#settings', 'Settings');
    await section(page, 'data').getByRole('button', { name: 'Save backup' }).click();
    await expect.poll(() => dialogs(page)).toHaveLength(1);
    await section(page, 'data').getByRole('button', { name: 'Export', exact: true }).click();
    await expect.poll(() => dialogs(page)).toHaveLength(2);
    expect((await dialogs(page))[0]).toMatch(/^pawchive-downloader-backup-.*\.json$/);
    await expect(page.locator('.toast')).toHaveCount(0);
    expect(await times(page, 'export_backup')).toBe(0);
    expect(await times(page, 'write_text_file')).toBe(0);
  });

  test('starting at sign-in can be chosen', async ({ page }) => {
    await open(page, '/#settings', 'Settings');
    await toggle(page, 'Start when you sign in').click();
    await sends(page, { launchAtLogin: true });
  });

  test('a phone is asked for notifications', async ({ page }) => {
    await answer(page, { storage_access: { value: true } });
    await page.goto('/?platform=android#settings');
    const row = section(page, 'background');
    const allow = row.getByRole('button', { name: 'Allow', exact: true });
    await expect(row.locator('.granted')).toHaveCount(1);
    await allow.click();
    await expect(allow).toHaveCount(0);
    await expect(row.locator('.granted')).toHaveCount(2);
  });
});

test('the thumbnails are told by size and cleared after a question', async ({ page }) => {
  await open(page, '/#settings/data', 'Settings');
  const here = section(page, 'data');
  await expect(here).toContainText('They take 45.8 MB now.');
  const clear = here.getByRole('button', { name: 'Clear thumbnails' });
  const asked = page.getByRole('dialog', { name: 'Clear all thumbnails?' });
  await clear.click();
  await asked.getByRole('button', { name: 'Cancel' }).click();
  await expect(asked).toHaveCount(0);
  expect(await calls(page, 'clear_thumbnails')).toEqual([]);
  await answer(page, { clear_thumbnails: { fail: 'the disk is full' } });
  await clear.click();
  await asked.getByRole('button', { name: 'Clear thumbnails' }).click();
  await expect(asked).toHaveCount(0);
  await expect(toast(page, 'The disk is full.')).toBeVisible();
  await usual(page, 'clear_thumbnails');
  await answer(page, { thumbnails_size: { value: 0 } });
  await clear.click();
  await asked.getByRole('button', { name: 'Clear thumbnails' }).click();
  await expect(asked).toHaveCount(0);
  await expect(toast(page, 'Thumbnails cleared')).toBeVisible();
  // Nothing left to clear.
  await expect(clear).toBeDisabled();
});

test('thumbnails that cannot be measured say so', async ({ page }) => {
  await answer(page, { thumbnails_size: { fail: 'database is locked' } });
  await open(page, '/#settings/data', 'Settings');
  await expect(toast(page, 'database is locked')).toBeVisible();
  await expect(
    section(page, 'data').getByRole('button', { name: 'Clear thumbnails' }),
  ).toBeDisabled();
});

test('a Mac is named its own keys, and a phone what it cannot do', async ({ page }) => {
  await open(page, '/?platform=macos#settings', 'Settings');
  const keys = (words: string) =>
    section(page, 'shortcuts').locator('.row', { hasText: words }).locator('kbd');
  await expect(keys('Go to the link bar')).toHaveText(['⌘', 'L']);
  await expect(keys('Back and forward')).toHaveText(['Option', 'Left / Right']);
  await expect(toggle(page, 'Keep running in the menu bar when closed')).toBeVisible();
  await expect(page.getByPlaceholder('Search settings (⌘F)')).toBeVisible();

  await answer(page, { storage_access: { value: true } });
  await open(page, '/?platform=android#settings', 'Settings');
  await expect(section(page, 'network')).toContainText("Android's Wi-Fi settings");
  await expect(select(page, 'Text size')).toHaveCount(0);
  await expect(toggle(page, 'High contrast')).toBeVisible();
});

test('a Linux is told what it cannot do', async ({ page }) => {
  await answer(page, { app_info: { patch: { powerControl: false, platform: 'linux' } } });
  await open(page, '/?platform=linux#settings', 'Settings');
  await expect(section(page, 'downloads')).toContainText('does not run systemd');
  await expect(section(page, 'network')).toContainText('GNOME, Cinnamon, MATE or KDE');
});

test('archive passwords are added, shown and removed after a question', async ({ page }) => {
  await open(page, '/#settings/downloads', 'Settings');
  const list = page.locator('.passwords li');
  const field = page.getByLabel('New password', { exact: true });
  const add = page.getByRole('button', { name: 'Add password' });
  await expect(list).toHaveText(['••••••••']);
  await expect(add).toBeDisabled();
  await field.press('Enter');
  await field.fill('kitty');
  await add.click();
  await expect(field).toHaveValue('');
  await expect(list).toHaveCount(2);
  expect(await last(page, 'add_archive_password')).toEqual({ password: 'kitty' });
  await page.getByRole('checkbox', { name: 'Show passwords' }).click();
  await expect(list).toHaveText(['forest2026', 'kitty']);
  // Asked first; kept when the answer is no.
  const question = page.getByRole('dialog', { name: 'Remove this password?' });
  const remove = list.filter({ hasText: 'kitty' }).getByRole('button', {
    name: 'Remove this password',
  });
  await remove.click();
  await question.getByRole('button', { name: 'Cancel' }).click();
  await expect(list).toHaveCount(2);
  await remove.click();
  await question.getByRole('button', { name: 'Remove' }).click();
  await expect(list).toHaveText(['forest2026']);
  // A full list says so, and what was typed stays.
  await answer(page, { add_archive_password: { fail: 'too-many-passwords' } });
  await field.fill('more');
  await field.press('Enter');
  await expect(toast(page, 'The list is full.')).toBeVisible();
  await expect(field).toHaveValue('more');
  await answer(page, { archive_passwords: { value: [] } });
  await usual(page, 'add_archive_password');
  await add.click();
  await expect(page.getByText('No passwords saved.')).toBeVisible();
  // A list that cannot be read says so.
  await answer(page, { archive_passwords: { fail: 'the disk is full' } });
  await page.reload();
  await expect(toast(page, 'The disk is full.')).toBeVisible();
});
