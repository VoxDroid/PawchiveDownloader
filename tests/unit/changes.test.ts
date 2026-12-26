import { describe, expect, it } from 'vitest';
import { changesOf, compareLines } from '../../src/lib/changes';
import type { Post, PostFile } from '../../src/lib/types';

const file = (name: string, patch: Partial<PostFile> = {}) =>
  ({ name, hash: name, path: `/${name}`, previewOnly: false, ...patch }) as PostFile;
const post = (files: PostFile[], title = 'T', contentHtml = '<p>one</p><p>two</p>') =>
  ({ files, title, contentHtml }) as Post;
const names = (files: PostFile[]) => files.map((f) => f.name);
const short = (before: string, after: string) =>
  compareLines([...before], [...after])
    .map((l) => ({ same: '', gone: '-', new: '+' })[l.kind] + l.text)
    .join(' ');

describe('what changed in a post', () => {
  it('tells the files that are gone from the new ones', () => {
    const found = changesOf(
      post([file('a'), file('b'), file('c', { hash: null })]),
      post([file('b'), file('d')]),
    );
    expect(names(found.gone)).toEqual(['a', 'c']);
    expect(names(found.added)).toEqual(['d']);
    expect(found.title).toBe(false);
    expect(found.text).toEqual([]);
  });

  it('counts a file as gone when only its preview is left', () => {
    const full = post([file('a')]);
    const preview = post([file('a', { previewOnly: true })]);
    expect(names(changesOf(full, preview).gone)).toEqual(['a']);
    expect(names(changesOf(full, preview).added)).toEqual([]);
    expect(names(changesOf(preview, full).gone)).toEqual([]);
    expect(names(changesOf(preview, full).added)).toEqual(['a']);
    expect(names(changesOf(preview, preview).gone)).toEqual([]);
  });

  it('sees another title and text', () => {
    const found = changesOf(post([]), post([], 'New', '<p>one</p><p>three</p>'));
    expect(found.title).toBe(true);
    expect(found.text).toEqual([
      { kind: 'same', text: 'one' },
      { kind: 'gone', text: 'two' },
      { kind: 'new', text: 'three' },
    ]);
  });

  it('compares lines', () => {
    expect(short('abc', 'abc')).toBe('a b c');
    expect(short('', 'ab')).toBe('+a +b');
    expect(short('ab', '')).toBe('-a -b');
    expect(short('abcde', 'axcye')).toBe('a -b +x c -d +y e');
    expect(short('xaby', 'yabx')).toBe('-x +y a b -y +x');
    // Lines that repeat are not counted twice at both ends.
    expect(short('aa', 'aaa')).toBe('a a +a');
  });

  it('does not compare endless texts line by line', () => {
    const many = (word: string) => Array.from({ length: 2100 }, (_, i) => `${word}${i}`);
    const lines = compareLines(['same', ...many('a')], ['same', ...many('b')]);
    expect(lines).toHaveLength(4201);
    expect(lines[0]!.kind).toBe('same');
    expect(lines[1]!.kind).toBe('gone');
    expect(lines[4200]!.kind).toBe('new');
  });
});
