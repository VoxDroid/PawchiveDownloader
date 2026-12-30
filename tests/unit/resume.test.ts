import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  comicPlaces,
  drawn,
  forgetPlaces,
  noteComic,
  notePlaying,
  noteSlides,
  noteVideo,
  readPlaying,
  readSlides,
  videoPlace,
} from '../../src/lib/resume';

beforeEach(() => localStorage.clear());

describe('where it was left', () => {
  it('is kept for long videos, not at their start or end', () => {
    expect(videoPlace('a')).toBeUndefined();
    noteVideo('a', 50.7, 600);
    expect(videoPlace('a')).toBe(50);
    // Short, or of no known length.
    noteVideo('b', 50, 119);
    noteVideo('c', 50, Number.NaN);
    expect([videoPlace('b'), videoPlace('c')]).toEqual([undefined, undefined]);
    // Over: nothing to go on with. Barely begun: the same.
    noteVideo('a', 590, 600);
    expect(videoPlace('a')).toBeUndefined();
    noteVideo('a', 100, 600);
    noteVideo('a', 3, 600);
    expect(videoPlace('a')).toBeUndefined();
  });

  it('is kept for comics between their first and last pictures', () => {
    noteComic('p', '/c/3', 2, 10);
    // The first one is the way in; a short post is no comic.
    noteComic('p', '/c/1', 0, 10);
    noteComic('q', '/d/2', 1, 7);
    expect([...comicPlaces()]).toEqual([['p', '/c/3']]);
    noteComic('p', '/c/10', 9, 10);
    expect(comicPlaces().size).toBe(0);
  });

  it('keeps only so many, the newest', () => {
    for (let i = 0; i < 305; i += 1) noteComic(`p${i}`, '/a', 1, 10);
    expect(comicPlaces().size).toBe(300);
    expect(comicPlaces().has('p4')).toBe(false);
    expect(comicPlaces().has('p5')).toBe(true);
  });

  it('is forgotten with the record of the files, how they play is not', () => {
    noteVideo('a', 100, 600);
    noteComic('p', '/c/3', 2, 10);
    notePlaying({ volume: 0.3, muted: true, speed: 1.5 });
    forgetPlaces();
    expect([videoPlace('a'), comicPlaces().size]).toEqual([undefined, 0]);
    expect(readPlaying().volume).toBe(0.3);
  });

  it('is nothing when what was written cannot be read or written', () => {
    localStorage.setItem('pdl.library.comics', '{');
    expect(comicPlaces().size).toBe(0);
    localStorage.setItem('pdl.library.comics', '5');
    expect(comicPlaces().size).toBe(0);
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('full');
    });
    expect(() => noteComic('p', '/a', 1, 10)).not.toThrow();
  });
});

describe('how it is played', () => {
  it('is as it was chosen, or the usual way', () => {
    expect(readPlaying()).toEqual({ volume: 1, muted: false, speed: 1 });
    notePlaying({ volume: 0.3, muted: true, speed: 1.5 });
    expect(readPlaying()).toEqual({ volume: 0.3, muted: true, speed: 1.5 });
    for (const bad of [
      { volume: 2, speed: 9 },
      { volume: -1, speed: 0 },
      { volume: 'x', speed: 'y', muted: 'yes' },
    ]) {
      localStorage.setItem('pdl.library.playing', JSON.stringify(bad));
      expect(readPlaying()).toEqual({ volume: 1, muted: false, speed: 1 });
    }
  });

  it('is so for the slideshow too', () => {
    expect(readSlides()).toEqual({ seconds: 4, shuffle: false });
    noteSlides({ seconds: 15, shuffle: true });
    expect(readSlides()).toEqual({ seconds: 15, shuffle: true });
    localStorage.setItem('pdl.library.slides', '{"seconds":7}');
    expect(readSlides()).toEqual({ seconds: 4, shuffle: false });
  });
});

describe('a shuffled slideshow', () => {
  it('shows every picture once before any comes again', () => {
    const bag: number[] = [];
    let now = 0;
    const seen = [now];
    for (let i = 0; i < 4; i += 1) {
      now = drawn(bag, 5, now);
      seen.push(now);
    }
    expect([...seen].sort()).toEqual([0, 1, 2, 3, 4]);
    expect(drawn(bag, 5, now)).not.toBe(now);
  });

  it('goes on when the list got shorter, and stays with a single picture', () => {
    expect(drawn([9, 7], 3, 1)).not.toBe(1);
    expect(drawn([], 1, 0)).toBe(0);
  });
});
