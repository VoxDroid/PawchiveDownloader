import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  formatBytes,
  formatDate,
  formatDuration,
  formatRelative,
  translate,
} from '../../src/lib/i18n';
import { LINKS } from '../../src/lib/links';
import { whileShown } from '../../src/lib/media';
import { sanitizePath, sanitizeSegment } from '../../src/lib/naming/sanitize';
import {
  buildArchivePath,
  buildFilePath,
  removeWords,
  renderTemplate,
  validateTemplate,
  withoutWords,
  type NameContext,
} from '../../src/lib/naming/template';
import { htmlToText } from '../../src/lib/text';
import { EMPTY_FILTER, isFilterEmpty, resolveLocale } from '../../src/lib/types';
import {
  browseUrlOf,
  pageUrls,
  serviceLabel,
  siteName,
  siteOf,
  siteOrigin,
  splitService,
} from '../../src/lib/urls';
import { closeOnBack } from '../../src/ui/state/back';

afterEach(() => vi.unstubAllEnvs());

const ctx = (more: Partial<NameContext> = {}): NameContext => ({
  service: 'patreon@kemono',
  creatorId: '5',
  creatorName: 'Aster',
  postId: '9',
  postTitle: 'Title',
  published: '2026-01-02T03:04:05',
  added: null,
  index: 1,
  count: 12,
  fileName: 'a.png',
  ext: 'png',
  hash: 'abcdef',
  role: 'file',
  ...more,
});

describe('words in every language', () => {
  it('falls back to the common plural, the plain message and the key', () => {
    // French has a form of its own for a million; the messages do not.
    expect(translate('fr', 'downloads.showItems', { count: 1_000_000 })).toMatch(
      /^Afficher 1\s000\s000 éléments$/,
    );
    expect(translate('en', 'common.retry', { count: 1 })).toBe('Retry');
    expect(translate('en', 'no.such.key')).toBe('no.such.key');
    expect(translate('en', 'net.works', {})).toBe('Works, {ms} ms');
  });

  it('shows sizes, times and dates at a sensible precision', () => {
    expect([100, 15 * 1024, 150 * 1024 ** 2].map((n) => formatBytes(n))).toEqual([
      '100 B',
      '15.0 KB',
      '150 MB',
    ]);
    expect(formatDuration(3_660_000)).toBe('1h 1m');
    const minute = 60_000;
    const ago = (ms: number) => formatRelative(0, 'en', ms);
    expect([5, 300, 3 * 1440, 60 * 1440, 800 * 1440].map((m) => ago(m * minute))).toEqual([
      '5 minutes ago',
      '5 hours ago',
      '3 days ago',
      '2 months ago',
      '2 years ago',
    ]);
    expect(formatDate(0, 'en', true)).toMatch(/19(69|70).*:/);
    expect(formatDate('2026-01-02T12:00:00Z')).toBe('Jan 2, 2026');
    expect(formatDate('not a date')).toBe('');
  });

  it('picks a language it has', () => {
    expect(resolveLocale('xx' as never, 'de')).toBe('en');
    expect(resolveLocale('auto', 'nl-NL')).toBe('en');
  });
});

describe('names of files and folders', () => {
  it('copes with endings that are no extension, and with nothing', () => {
    const odd = sanitizeSegment(`${'a'.repeat(130)}.${'b'.repeat(40)}`);
    expect(odd).toBe('a'.repeat(120));
    expect(sanitizeSegment('...', '')).toBe('');
  });

  it('shortens the longest folder first', () => {
    const path = sanitizePath(`${'a'.repeat(60)}/${'b'.repeat(119)}/${'c'.repeat(100)}.png`);
    const [a, b, c] = path.split('/');
    expect(path.length).toBeLessThanOrEqual(240);
    expect([a!.length, c!.length]).toEqual([60, 104]);
    expect(b!.length).toBeLessThan(119);
  });

  it('fills in what a post does not have', () => {
    const now = new Date(2026, 5, 7, 8, 9);
    expect(renderTemplate('{site} {service}', ctx())).toBe('Kemono patreon');
    expect(renderTemplate('{date:YYYYMMDD-HHmm}', ctx({ now }))).toBe('20260607-0809');
    expect(renderTemplate('{date}', ctx({ now }))).toBe('2026-06-07');
    expect(renderTemplate('{date:YYYY}', ctx())).toMatch(/^20\d\d$/);
    expect(renderTemplate('{added:YYYY}', ctx({ added: '2026-01-02T23:00:00-05:00' }))).toBe(
      '2026',
    );
    expect(renderTemplate('{added}|{published}', ctx({ published: 'soon' }))).toBe('|');
    expect(renderTemplate('{added}', ctx({ added: '2026-01-02T23:00:00-05:00' }))).toBe(
      '2026-01-03',
    );
    expect(renderTemplate('{name}', ctx({ fileName: 'raw', ext: '' }))).toBe('raw');
    expect(buildFilePath('', '', ctx())).toBe('01_a.png');
    expect(buildFilePath('', '{added}', ctx({ fileName: '' }))).toBe('9_1.png');
    expect(buildArchivePath('x', '{added}', ctx())).toBe('x/9.zip');
    expect(buildArchivePath('x', '', ctx())).toBe('x/Aster - 2026-01-02 Title [9].zip');
    expect(buildArchivePath('', 'n', ctx())).toBe('n.zip');
  });

  it('says what is wrong with a template', () => {
    expect(validateTemplate('Pawchive', 'folder')).toBeNull();
    expect(validateTemplate('a}', 'folder')).toBe('braces');
    expect(validateTemplate('a{', 'folder')).toBe('braces');
  });

  it('takes unwanted words out, never the whole name', () => {
    expect(removeWords('a b', [])).toBe('a b');
    const same = ctx();
    expect(withoutWords(same, [])).toBe(same);
    const names = (fileName: string) => withoutWords(ctx({ fileName }), ['promo']).fileName;
    expect(['promo.png', 'promo x', ''].map(names)).toEqual(['file.png', 'x', '']);
  });
});

describe('sites', () => {
  it('names them, and an unknown one is Pawchive', () => {
    expect(splitService('x@nowhere')).toEqual({ site: 'pawchive', service: 'x' });
    expect(siteName('nowhere' as never)).toBe('Pawchive');
    expect(siteOrigin('nowhere' as never)).toBe('https://pawchive.pw');
    expect([serviceLabel('fanbox'), serviceLabel('fanbox@kemono')]).toEqual([
      'fanbox',
      'fanbox / Kemono',
    ]);
    expect([siteOf('N1.Pawchive.pw.'), siteOf('evilpawchive.pw')]).toEqual(['pawchive', null]);
    expect(pageUrls.recent('coomer')).toBe('https://coomer.st/posts');
    expect(LINKS.site).toBe(siteOrigin('pawchive'));
  });

  it('finds the page a download came from', () => {
    const ref = (creatorId: string, postId: string) => ({ service: 'fanbox', creatorId, postId });
    const post = 'https://pawchive.pw/fanbox/user/5/post/9';
    const creator = 'https://pawchive.pw/fanbox/user/5';
    expect(browseUrlOf(null, [ref('5', '9')])).toBe(post);
    expect(browseUrlOf({ service: 'fanbox', id: '5' }, [])).toBe(creator);
    expect(browseUrlOf(null, [ref('5', '9'), ref('5', '8')])).toBe(creator);
    expect(browseUrlOf(null, [ref('5', '9'), ref('6', '8')])).toBeNull();
    expect(browseUrlOf(null, [])).toBeNull();
  });

  it('asks no site for pictures in the demo on the website', () => {
    expect(pageUrls.icon('fanbox@kemono', '5')).toBe('https://img.kemono.cr/icons/fanbox/5');
    vi.stubEnv('MODE', 'demo');
    expect(pageUrls.icon('fanbox', '5')).toBeNull();
  });
});

it('writes a link once when its text is the address', () => {
  expect(htmlToText('<a href="https://a.b">https://a.b</a> <a href="https://c.d">C</a>')).toBe(
    'https://a.b C (https://c.d)',
  );
});

it('notices any rule of a filter', () => {
  expect(isFilterEmpty({ ...EMPTY_FILTER })).toBe(true);
  for (const key of ['keywords', 'skipWords', 'fileSkipWords', 'extensions', 'skipExtensions'])
    expect(isFilterEmpty({ ...EMPTY_FILTER, [key]: ['x'] }), key).toBe(false);
  expect(isFilterEmpty({ ...EMPTY_FILTER, maxPosts: 1 })).toBe(false);
  expect(isFilterEmpty({ ...EMPTY_FILTER, minSizeKb: 1 })).toBe(false);
  expect(isFilterEmpty({ ...EMPTY_FILTER, maxSizeKb: 1 })).toBe(false);
});

it('leaves history alone when a dialog closes before it settled', async () => {
  const length = history.length;
  closeOnBack(() => undefined)();
  await new Promise((r) => setTimeout(r, 20));
  expect(history.length).toBe(length);
});

it('hears a picture only while it is on the page', () => {
  const told = vi.fn();
  const img = document.createElement('img');
  img.addEventListener('load', whileShown(told));
  document.body.append(img);
  img.dispatchEvent(new Event('load'));
  expect(told).toHaveBeenCalledTimes(1);
  img.remove();
  img.dispatchEvent(new Event('load'));
  expect(told).toHaveBeenCalledTimes(1);
});
