import { afterEach, describe, expect, it, vi } from 'vitest';
import { linesOf } from '../../src/features/pdf/cover';
import {
  chosen,
  dayOf,
  documentsOf,
  draftsOf,
  keepOptions,
  movePage,
  readOptions,
  sums,
  USUAL,
  usualFolder,
} from '../../src/features/pdf/plan';
import type { Gallery, MediaFile, MediaPost } from '../../src/lib/types';

const file = (name: string, kind: 'image' | 'video' = 'image') =>
  ({ hash: `#${name}`, name, kind, size: 100, path: `/x/${name}`, at: 0 }) as MediaFile;
const post = (id: string, files: MediaFile[], more: Partial<MediaPost> = {}) =>
  ({
    key: `p:7:${id}`,
    creatorKey: 'p:7',
    postId: id,
    at: 0,
    posted: null,
    title: `Post ${id}`,
    creatorName: 'Aster',
    files,
    ...more,
  }) as MediaPost;
const gallery = {
  posts: [
    post('3', [file('3a'), file('3b'), file('3c')]),
    post('2', [file('film', 'video')]),
    post('9', [file('9a')], { creatorKey: 'p:8' }),
    post('1', [file('1a'), file('film2', 'video')]),
  ],
} as Gallery;
const drafts = (one: string | null = null) => draftsOf(gallery, 'p:7', one);
const options = (more = {}) => ({ ...USUAL, ...more });

afterEach(() => {
  localStorage.clear();
  vi.restoreAllMocks();
});

describe('what goes into a PDF', () => {
  it('is the pictures of a creator, oldest first', () => {
    expect(drafts().map((d) => [d.post.title, d.on, d.open, d.pages.length])).toEqual([
      ['Post 1', true, false, 1],
      ['Post 3', true, false, 3],
    ]);
  });

  it('goes by the day they were posted, then by number, then by when they were saved', () => {
    const order = (...posts: MediaPost[]) =>
      draftsOf({ posts } as Gallery, 'p:7', null).map((d) => d.post.postId);
    const of = (id: string, more: Partial<MediaPost>) => post(id, [file(id)], more);
    // Downloaded newest first, as a creator is.
    expect(order(of('10', { posted: 5, at: 1 }), of('30', { posted: 2, at: 2 }))).toEqual([
      '30',
      '10',
    ]);
    expect(order(of('30', { posted: 5 }), of('10', { posted: 5 }))).toEqual(['10', '30']);
    expect(order(of('100', { posted: 5, at: 1 }), of('20', { at: 2 }))).toEqual(['20', '100']);
    expect(order(of('ab', { at: 9 }), of('cd', { at: 3 }))).toEqual(['cd', 'ab']);
    expect([dayOf(of('1', { posted: 5, at: 9 })), dayOf(of('1', { at: 9 }))]).toEqual([5, 9]);
  });

  it('or those of one post, which is open', () => {
    expect(drafts('p:7:3').map((d) => [d.on, d.open])).toEqual([
      [false, false],
      [true, true],
    ]);
  });

  it('leaves out posts without a picture left', () => {
    const list = drafts();
    list[0]!.pages[0]!.on = false;
    expect(chosen(list).map((d) => d.post.title)).toEqual(['Post 3']);
  });

  it('can be put in another order', () => {
    const { pages } = drafts()[1]!;
    const names = () => pages.map((p) => p.file.name).join();
    movePage(pages, 0, 2);
    expect(names()).toBe('3b,3c,3a');
  });

  it('is counted before it is made', () => {
    const list = drafts();
    expect(sums(list, options())).toEqual({ pictures: 4, bytes: 400, pages: 4, files: 2 });
    expect(sums(list, options({ together: true, titles: true }))).toMatchObject({
      pages: 6,
      files: 1,
    });
    list[1]!.pages[1]!.on = false;
    // 1 + title, 3a + title, 3c.
    const split = options({ together: true, titles: true, split: 2 });
    expect(sums(list, split)).toEqual({ pictures: 3, bytes: 300, pages: 5, files: 3 });
  });

  it('is asked for post by post, or all in one', async () => {
    const list = drafts();
    list[1]!.pages[0]!.on = false;
    const cover = vi.fn(() => 'drawn');
    const [first, second, ...more] = await documentsOf(list, options(), cover);
    expect(more).toEqual([]);
    expect(first).toEqual({
      name: 'Aster - Post 1',
      title: 'Post 1',
      author: 'Aster',
      chapters: [{ title: 'Post 1', cover: undefined, files: ['#1a'] }],
    });
    expect(second!.chapters[0]!.files).toEqual(['#3b', '#3c']);
    expect(cover).not.toHaveBeenCalled();

    const [all, ...rest] = await documentsOf(
      list,
      options({ together: true, titles: true }),
      cover,
    );
    expect(rest).toEqual([]);
    expect([all!.name, all!.title]).toEqual(['Aster', 'Aster']);
    expect(all!.chapters.map((c) => [c.title, c.cover])).toEqual([
      ['Post 1', 'drawn'],
      ['Post 3', 'drawn'],
    ]);
    // Of one post, it has the name of the post.
    const [one] = await documentsOf(drafts('p:7:3'), options({ together: true }), cover);
    expect(one!.name).toBe('Aster - Post 3');
  });
});

describe('how it looks', () => {
  it('is remembered', () => {
    expect(readOptions()).toEqual(USUAL);
    const mine = options({ together: true, paper: 'a4', split: 200, folder: 'D:\\PDF' });
    keepOptions(mine);
    expect(readOptions()).toEqual(mine);
  });

  it('but not what makes no sense', () => {
    const kept = { paper: 'round', split: 'often', folder: 7, titles: true };
    localStorage.setItem('pdl.pdf', JSON.stringify(kept));
    expect(readOptions()).toEqual(options({ titles: true }));
    localStorage.setItem('pdl.pdf', '{');
    expect(readOptions()).toEqual(USUAL);
  });

  it('works without a memory', () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('full');
    });
    expect(() => keepOptions(USUAL)).not.toThrow();
  });

  it('goes in a folder beside the downloads', () => {
    expect(usualFolder('C:\\Saved\\')).toBe('C:\\Saved\\PDF');
    expect(usualFolder('/home/me/Saved')).toBe('/home/me/Saved/PDF');
  });
});

describe('the lines of a title page', () => {
  const lines = (text: string, room = 10) => linesOf(text, room, (part) => part.length);

  it('break between words', () => {
    expect(lines('  one two three four ')).toEqual(['one two', 'three four']);
  });

  it('or anywhere in a text without spaces', () => {
    expect(lines('ab ' + '猫'.repeat(12))).toEqual(['ab', '猫'.repeat(10), '猫猫']);
  });

  it('are none for nothing', () => {
    expect(lines(' ')).toEqual([]);
  });
});
