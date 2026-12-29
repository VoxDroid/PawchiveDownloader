import { describe, expect, it } from 'vitest';
import { creatorsBy, foundFiles, hasWords, months, sizeOf, sorted } from '../../src/lib/posts';
import type { MediaCreator, MediaPost } from '../../src/lib/types';

const post = (
  title: string,
  at: number,
  posted: number | null,
  sizes: number[],
  names: string[] = [],
): MediaPost =>
  ({
    key: title,
    title,
    creatorName: 'Aster',
    at,
    posted,
    files: sizes.map((size, i) => ({ size, name: names[i] ?? `${i}.png` })),
  }) as MediaPost;

// (At noon, so that the day is the same in every time zone.)
const day = (month: number, d = 15) => Date.UTC(2026, month - 1, d, 12);
// Last added first, as they come.
const posts = [
  post('Bee', day(3), day(1), [5]),
  post('Ant', day(2), null, [7, 7]),
  post('Cat', day(2, 2), day(2), [1]),
  post('Dog', day(1), day(2, 3), [100]),
];
const titles = (list: MediaPost[]) => list.map((p) => p.title);

describe('the order of the posts', () => {
  it('is by when they were saved, posted, what they are called or how large they are', () => {
    const by = (sort: Parameters<typeof sorted>[1]) => titles(sorted([...posts], sort));
    expect(by('newest')).toEqual(['Bee', 'Ant', 'Cat', 'Dog']);
    expect(by('oldest')).toEqual(['Dog', 'Cat', 'Ant', 'Bee']);
    expect(by('posted')).toEqual(['Cat', 'Dog', 'Bee', 'Ant']);
    expect(by('postedOldest')).toEqual(['Bee', 'Dog', 'Cat', 'Ant']);
    expect(by('title')).toEqual(['Ant', 'Bee', 'Cat', 'Dog']);
    expect(by('size')).toEqual(['Dog', 'Ant', 'Bee', 'Cat']);
    expect(sizeOf(posts[1]!)).toBe(14);
    expect(sizeOf(posts[1]!)).toBe(14);
  });

  it('gives the months it reaches, where there is an order by a day', () => {
    expect(months(posts, 'newest')).toEqual([
      { key: '2026-03', at: 0 },
      { key: '2026-02', at: 1 },
      { key: '2026-01', at: 3 },
    ]);
    // By the day posted, without the one whose day is not known.
    expect(months(sorted([...posts], 'posted'), 'posted')).toEqual([
      { key: '2026-02', at: 0 },
      { key: '2026-01', at: 2 },
    ]);
    expect(months(sorted([...posts], 'postedOldest'), 'postedOldest')).toEqual([
      { key: '2026-01', at: 0 },
      { key: '2026-02', at: 1 },
    ]);
    expect(months(posts, 'title')).toEqual([]);
    expect(months(posts, 'size')).toEqual([]);
  });
});

it('puts the creators in the order asked for', () => {
  const creator = (name: string, bytes: number, images: number, videos: number) =>
    ({ name, bytes, images, videos }) as MediaCreator;
  const list = [creator('Bee', 1, 1, 9), creator('Ant', 9, 1, 0), creator('Cat', 5, 2, 0)];
  const names = (order: Parameters<typeof creatorsBy>[1]) =>
    creatorsBy(list, order).map((c) => c.name);
  expect(names('recent')).toEqual(['Bee', 'Ant', 'Cat']);
  expect(names('name')).toEqual(['Ant', 'Bee', 'Cat']);
  expect(names('size')).toEqual(['Ant', 'Cat', 'Bee']);
  expect(names('files')).toEqual(['Bee', 'Cat', 'Ant']);
  expect(list[0]!.name).toBe('Bee');
});

it('finds posts by their titles, creators, file names and what was found elsewhere', () => {
  const one = post('Forest walk', 0, null, [1, 1], ['Mossy.png', 'ink.jpg']);
  const none = () => false;
  expect(hasWords(one, [], none)).toBe(true);
  expect(hasWords(one, ['walk', 'aster', 'moss'], none)).toBe(true);
  expect(hasWords(one, ['walk', 'rain'], none)).toBe(false);
  expect(hasWords(one, ['walk', 'rain'], (w) => w === 'rain')).toBe(true);
  // Named only where the words are not in the title already.
  expect(foundFiles(one, ['walk'])).toEqual([]);
  expect(foundFiles(one, ['walk', 'moss'])).toEqual(['Mossy.png']);
  expect(foundFiles(one, ['.png', '.jpg'])).toEqual(['Mossy.png', 'ink.jpg']);
});
