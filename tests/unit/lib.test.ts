import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { errorText } from '../../src/lib/api';
import {
  formatBytes,
  formatDate,
  formatDuration,
  formatRelative,
  translate,
} from '../../src/lib/i18n';
import { createMockBackend } from '../../src/lib/mock';
import { CATEGORY_ICON, htmlToText, parseApiDate } from '../../src/lib/text';
import { DEFAULT_SETTINGS, LOCALES, resolveLocale } from '../../src/lib/types';
import type { PostPage, PostView, Settings } from '../../src/lib/types';
import { isDiscord, pageUrls, refOfPage, watchKey, withTag } from '../../src/lib/urls';

describe('text helpers', () => {
  it('turns post HTML into plain text', () => {
    expect(
      htmlToText('<p>One &amp; two</p><ul><li>a</li></ul><a href="https://x.y">site</a><br>end'),
    ).toBe('One & two\n- a\nsite (https://x.y)\nend');
    expect(htmlToText('&#72;i&nbsp;&lt;3')).toBe('Hi <3');
  });

  it('parses API dates as UTC', () => {
    expect(parseApiDate('2026-11-17T08:59:08')).toBe(Date.UTC(2026, 10, 17, 8, 59, 8));
    expect(parseApiDate('2026-11-17T08:59:08+02:00')).toBe(Date.UTC(2026, 10, 17, 6, 59, 8));
    expect(parseApiDate(null)).toBeNull();
    expect(parseApiDate('nope')).toBeNull();
    expect(CATEGORY_ICON.other).toBe('file');
  });

  it('builds page links with encoding', () => {
    expect(pageUrls.creator('fanbox@kemono', '1', 'a b')).toBe(
      'https://kemono.cr/fanbox/user/1?tag=a%20b',
    );
    const server = 'https://kemono.cr/discord/server/9';
    expect(pageUrls.creator('discord@kemono', '9')).toBe(server);
    expect(pageUrls.creator('discord@kemono', '9', 'art')).toBe(`${server}?tag=art`);
    expect(pageUrls.post('discord@kemono', '9', '11-1000')).toBe(`${server}/11#1000`);
    expect(pageUrls.creator('fanbox', '1', null)).toBe('https://pawchive.pw/fanbox/user/1');
    expect(pageUrls.post('patreon', '1', '2')).toBe('https://pawchive.pw/patreon/user/1/post/2');
    expect(pageUrls.creator('fanbox', 'a b')).toBe('https://pawchive.pw/fanbox/user/a%20b');
    expect(pageUrls.icon('patreon', '1')).toBe('https://pawchive.pw/icons/patreon/1');
  });

  it('reads errors from the Rust side', () => {
    expect(errorText('not-found')).toBe('not-found');
    expect(errorText(new Error('boom'))).toBe('boom');
    expect(errorText(42)).toBe('42');
  });
});

describe('locales and formatting', () => {
  it('maps system languages to locales', () => {
    expect(resolveLocale('auto', 'pt-BR')).toBe('pt_BR');
    expect(resolveLocale('auto', 'zh-Hans-CN')).toBe('zh_CN');
    expect(resolveLocale('auto', 'zh')).toBe('zh_CN');
    for (const tag of ['zh-TW', 'zh_HK', 'zh-Hant', 'zh-Hant-MO'])
      expect(resolveLocale('auto', tag)).toBe('zh_TW');
    expect(resolveLocale('auto', 'zh-Hans-HK')).toBe('zh_CN');
    expect(resolveLocale('auto', 'tl-PH')).toBe('fil');
    expect(resolveLocale('auto', 'fil-PH')).toBe('fil');
    expect(resolveLocale('auto', 'in-ID')).toBe('id');
    expect(resolveLocale('auto', 'de-AT')).toBe('de');
    expect(resolveLocale('auto', 'xx')).toBe('en');
    expect(resolveLocale('ja', 'en-US')).toBe('ja');
  });

  it('translates with plurals and placeholders in every language', () => {
    for (const locale of LOCALES) {
      expect(translate(locale, 'batch.posts', { count: 2 })).toContain('2');
      expect(translate(locale, 'nav.browse')).not.toBe('nav.browse');
      expect(translate(locale, 'help.start.body').length).toBeGreaterThan(80);
    }
    expect(translate('en', 'batch.posts', { count: 1 })).toBe('1 post');
    expect(translate('ru', 'batch.posts', { count: 5 })).toBe('5 публикаций');
    expect(translate('en', 'missing.key')).toBe('missing.key');
  });

  it('formats sizes, durations and dates', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(1536)).toBe('1.50 KB');
    expect(formatDuration(61_000)).toMatch(/1m\s*1s/);
    // Japanese in its own words, not the letters of English.
    expect(formatDuration(61_000, 'ja')).toMatch(/^1\s*分 1\s*秒$/);
    expect(formatRelative(Date.now() - 3_600_000)).toMatch(/hour/);
    expect(formatDate('2026-01-02T00:00:00')).toContain('2026');
    expect(formatDate(null)).toBe('');
  });
});

describe('demo backend', () => {
  it('answers like the Rust side', async () => {
    const backend = createMockBackend();
    const settings = await backend.invoke<Settings>('get_settings');
    expect(settings.concurrency).toBe(DEFAULT_SETTINGS.concurrency);
    const events: Settings[] = [];
    await backend.listen<Settings>('settings', (s) => events.push(s));
    const next = await backend.invoke<Settings>('update_settings', { patch: { theme: 'plum' } });
    expect(next.theme).toBe('plum');
    expect(events[0]?.theme).toBe('plum');
    const page = await backend.invoke<PostPage>('get_creator_posts', {
      creatorId: '48151623',
      offset: 0,
      query: null,
    });
    expect(page.posts).toHaveLength(50);
    const view = await backend.invoke<PostView>('get_post', {
      creatorId: page.posts[0]?.creatorId,
      postId: page.posts[0]?.id,
    });
    expect(view.post.files.length).toBeGreaterThan(0);
    await expect(backend.invoke('nope')).rejects.toThrow(/no "nope"/);
  });
});

describe('sites', () => {
  it('splits services and builds page URLs per site', async () => {
    const { splitService, pageUrls, mentionsSite, serviceLabel, siteOf } =
      await import('../../src/lib/urls');
    expect(splitService('patreon')).toEqual({ site: 'pawchive', service: 'patreon' });
    expect(splitService('fansly@coomer')).toEqual({ site: 'coomer', service: 'fansly' });
    expect(pageUrls.post('fanbox@kemono', '9', '3')).toBe('https://kemono.cr/fanbox/user/9/post/3');
    expect(pageUrls.creator('patreon', '1')).toBe('https://pawchive.pw/patreon/user/1');
    expect(pageUrls.icon('patreon@kemono', '5')).toBe('https://img.kemono.cr/icons/patreon/5');
    expect(serviceLabel('onlyfans@coomer')).toBe('onlyfans / Coomer');
    expect(mentionsSite('see https://kemono.su/patreon/user/1')).toBe(true);
    expect(mentionsSite('https://example.com/')).toBe(false);
    expect(siteOf('n2.coomer.st')).toBe('coomer');
    const { mentionsLink } = await import('../../src/lib/urls');
    for (const link of [
      'https://mega.nz/folder/a#k',
      'see drive.google.com/drive/folders/x',
      'https://www.dropbox.com/s/a/b.zip',
      'https://pixeldrain.com/l/x',
      'https://pawchive.pw/patreon/user/1',
      'https://example.com/sets/pack.zip',
      'get https://example.com/a.EPUB, then',
      'https://example.com/movie.m4v?key=1',
      'https://files.catbox.moe/abc',
    ])
      expect(mentionsLink(link), link).toBe(true);
    for (const text of [
      'https://example.com/pack',
      'https://example.com/page.html',
      'https://example.zip',
      'http://asset.localhost/C%3A/a.png',
      'http://127.0.0.1:1420/a.png',
      'pack.zip',
    ])
      expect(mentionsLink(text), text).toBe(false);
  });
});

describe('the list of creators of a site', () => {
  it('is known with its search, however it is written', async () => {
    const { creatorListOf } = await import('../../src/lib/urls');
    expect(creatorListOf('https://pawchive.pw/artists')).toEqual({ site: 'pawchive', query: '' });
    expect(creatorListOf('www.kemono.su/artists/?q=+moss+&sort_by=name#top')).toEqual({
      site: 'kemono',
      query: 'moss',
    });
    for (const other of [
      'https://example.com/artists',
      'https://pawchive.pw/artists/updated',
      'https://pawchive.pw/posts',
      'artists',
    ]) {
      expect(creatorListOf(other)).toBeNull();
    }
  });
});

describe('a page address', () => {
  it('tells whose it is, and of which post', () => {
    for (const [service, creator, post] of [
      ['patreon', '7', '9'],
      ['fanbox@kemono', 'a b', null],
      ['onlyfans@coomer', 'x', '1'],
    ] as const) {
      const url = post ? pageUrls.post(service, creator, post) : pageUrls.creator(service, creator);
      expect(refOfPage(url)).toEqual({ service, creatorId: creator, postId: post });
    }
    expect(refOfPage(pageUrls.creator('discord', '5'))?.creatorId).toBe('5');
    for (const other of [null, undefined, '', 'https://example.com/patreon/user/7']) {
      expect(refOfPage(other)).toBeNull();
    }
    expect(refOfPage('https://pawchive.pw/posts')).toBeNull();
  });
});

describe('a tag of a creator', () => {
  it('has a key and a name of its own', () => {
    expect(watchKey('patreon', '7')).toBe('patreon:7');
    expect(watchKey('patreon', '7', 'WIP')).toBe('patreon:7?wip');
    expect(withTag('Aster')).toBe('Aster');
    expect(withTag('Aster', 'WIP')).toBe('Aster #WIP');
    expect(isDiscord('discord@kemono')).toBe(true);
    expect(isDiscord('patreon')).toBe(false);
  });
});

describe('the installers and packages', () => {
  const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8')) as {
    bundle: {
      shortDescription: string;
      longDescription: string;
      windows: { nsis: { languages: string[]; customLanguageFiles: Record<string, string> } };
      macOS: { minimumSystemVersion: string };
    };
  };

  it('set up Windows in every language NSIS has', () => {
    // NSIS has no Filipino: that setup is in English.
    const NSIS: Partial<Record<(typeof LOCALES)[number], string>> = {
      en: 'English',
      ja: 'Japanese',
      ko: 'Korean',
      zh_CN: 'SimpChinese',
      zh_TW: 'TradChinese',
      es: 'Spanish',
      pt_BR: 'PortugueseBR',
      ru: 'Russian',
      de: 'German',
      fr: 'French',
      it: 'Italian',
      id: 'Indonesian',
      vi: 'Vietnamese',
      th: 'Thai',
    };
    const { languages, customLanguageFiles } = config.bundle.windows.nsis;
    expect([...languages].sort()).toEqual(
      LOCALES.filter((l) => l !== 'fil')
        .map((l) => NSIS[l])
        .sort(),
    );
    // Tauri brings no words of its own for these two.
    const keys = (file: string) =>
      [...readFileSync(`src-tauri/${file}`, 'utf8').matchAll(/^LangString (\w+) /gm)].map(
        (m) => m[1],
      );
    const thai = keys(customLanguageFiles.Thai!);
    expect(thai).toHaveLength(21);
    expect(keys(customLanguageFiles.Indonesian!)).toEqual(thai);
  });

  it('name all three sites, and ask for a macOS that can draw the colors', () => {
    const { shortDescription, longDescription, macOS } = config.bundle;
    for (const text of [shortDescription, longDescription])
      for (const site of ['Pawchive', 'Kemono', 'Coomer']) expect(text).toContain(site);
    // Safari 16.2 draws color-mix(); macOS 10.15 stops before it.
    expect(Number(macOS.minimumSystemVersion.split('.')[0])).toBeGreaterThanOrEqual(11);
  });
});
