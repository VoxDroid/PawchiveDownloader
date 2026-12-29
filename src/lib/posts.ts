/** How the Library puts its posts and creators in order, and finds them. */
import { fold } from './tags';
import type { MediaCreator, MediaPost } from './types';

export const SORTS = ['newest', 'oldest', 'posted', 'postedOldest', 'title', 'size'] as const;
export type Sort = (typeof SORTS)[number];

const NEVER = Number.MAX_SAFE_INTEGER;

const sizes = new WeakMap<MediaPost, number>();
export function sizeOf(post: MediaPost): number {
  let size = sizes.get(post);
  if (size === undefined) {
    size = post.files.reduce((sum, f) => sum + f.size, 0);
    sizes.set(post, size);
  }
  return size;
}

/** `list` (last added first, as it comes) in the order asked for. */
export function sorted(list: MediaPost[], sort: Sort): MediaPost[] {
  if (sort === 'oldest') list.reverse();
  // (Those without a day come last.)
  else if (sort === 'posted') list.sort((a, b) => (b.posted ?? 0) - (a.posted ?? 0));
  else if (sort === 'postedOldest') list.sort((a, b) => (a.posted ?? NEVER) - (b.posted ?? NEVER));
  else if (sort === 'title') list.sort((a, b) => a.title.localeCompare(b.title));
  else if (sort === 'size') list.sort((a, b) => sizeOf(b) - sizeOf(a));
  return list;
}

/** A month of the posts on show, and where its first post is. */
export interface Month {
  /** `2026-03`. */
  key: string;
  at: number;
}

/**
 * The months the posts reach, in their order: none for an order that is not by
 * a day. By the day posted (the same everywhere) or the day saved (here).
 */
export function months(posts: MediaPost[], sort: Sort): Month[] {
  if (sort === 'title' || sort === 'size') return [];
  const posted = sort === 'posted' || sort === 'postedOldest';
  const found: Month[] = [];
  const seen = new Set<string>();
  posts.forEach((post, at) => {
    const time = posted ? post.posted : post.at;
    if (time === null) return;
    const day = new Date(time);
    const [year, month] = posted
      ? [day.getUTCFullYear(), day.getUTCMonth()]
      : [day.getFullYear(), day.getMonth()];
    const key = `${year}-${String(month + 1).padStart(2, '0')}`;
    if (seen.has(key)) return;
    seen.add(key);
    found.push({ key, at });
  });
  return found;
}

export const CREATOR_ORDERS = ['recent', 'name', 'size', 'files'] as const;
export type CreatorOrder = (typeof CREATOR_ORDERS)[number];

/** The creators (last added first, as they come) in the order asked for. */
export function creatorsBy(creators: MediaCreator[], order: CreatorOrder): MediaCreator[] {
  if (order === 'recent') return creators;
  const files = (c: MediaCreator) => c.images + c.videos;
  return [...creators].sort((a, b) =>
    order === 'name'
      ? a.name.localeCompare(b.name)
      : order === 'size'
        ? b.bytes - a.bytes
        : files(b) - files(a),
  );
}

const named = new WeakMap<MediaPost, string>();
/** The names of a post's files, folded for searching. */
function fileNames(post: MediaPost): string {
  let names = named.get(post);
  if (names === undefined) {
    names = fold(post.files.map((f) => f.name).join('\n'));
    named.set(post, names);
  }
  return names;
}

/** Whether every word is in the title, the creator's name, a file name or what `said` has. */
export function hasWords(
  post: MediaPost,
  words: string[],
  said: (word: string) => boolean,
): boolean {
  const text = fold(`${post.title} ${post.creatorName}`);
  return words.every((w) => text.includes(w) || said(w) || fileNames(post).includes(w));
}

/** The names of the files that have words the post's title and creator do not. */
export function foundFiles(post: MediaPost, words: string[]): string[] {
  const text = fold(`${post.title} ${post.creatorName}`);
  const only = words.filter((w) => !text.includes(w));
  if (!only.length) return [];
  return post.files.filter((f) => only.some((w) => fold(f.name).includes(w))).map((f) => f.name);
}
