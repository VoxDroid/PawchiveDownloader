import { describe, expect, it } from 'vitest';
import { placeTip, splitTip } from '../../src/lib/tips';
import {
  chunk,
  gridColumns,
  nextSort,
  PRESET_NAMES,
  PRESETS,
  presetOf,
  sortPosts,
} from '../../src/lib/layout';

describe('tips', () => {
  it('takes the keys off the end', () => {
    expect(splitTip('Collapse (Ctrl+B)')).toEqual({ words: 'Collapse', keys: ['Ctrl', 'B'] });
    expect(splitTip('Batch (Ctrl+Shift+B)').keys).toEqual(['Ctrl', 'Shift', 'B']);
    expect(splitTip('Larger (Ctrl++)').keys).toEqual(['Ctrl', '+']);
    expect(splitTip('Files (12)')).toEqual({ words: 'Files (12)', keys: [] });
    expect(splitTip('Plain')).toEqual({ words: 'Plain', keys: [] });
  });

  const view = { width: 400, height: 300, top: 48 };
  const tip = { width: 100, height: 30 };
  const at = (left: number, top: number) => ({ left, top, width: 20, height: 20 });

  it('sits on the side asked for and points at the middle', () => {
    expect(placeTip(at(190, 150), tip, view)).toEqual({ x: 150, y: 111, side: 'top', arrow: 50 });
    expect(placeTip(at(190, 150), tip, view, 'bottom').y).toBe(179);
    expect(placeTip(at(190, 150), tip, view, 'left')).toMatchObject({ x: 81, y: 145, arrow: 15 });
    expect(placeTip(at(190, 150), tip, view, 'right').x).toBe(219);
  });

  it('changes sides without room, and stays inside the window', () => {
    expect(placeTip(at(190, 60), tip, view).side).toBe('bottom');
    expect(placeTip(at(10, 150), tip, view, 'left').side).toBe('right');
    const corner = placeTip(at(378, 150), tip, view);
    expect(corner.x + tip.width).toBeLessThanOrEqual(view.width - 8);
    expect(corner.arrow).toBe(90);
    expect(placeTip(at(0, 150), tip, view)).toMatchObject({ x: 8, arrow: 10 });
    expect(placeTip(at(190, 280), tip, view, 'right').y).toBe(262);
  });
});

describe('layouts', () => {
  it('knows its presets and calls everything else a mix', () => {
    for (const name of PRESET_NAMES) expect(presetOf({ ...PRESETS[name] })).toBe(name);
    expect(presetOf({ ...PRESETS.simple, downloadList: true })).toBeNull();
  });

  it('sorts a column one way, the other way, and not at all', () => {
    const down = nextSort(null, 'files');
    expect(down).toEqual({ key: 'files', down: true });
    const up = nextSort(down, 'files');
    expect(up).toEqual({ key: 'files', down: false });
    expect(nextSort(up, 'files')).toBeNull();
    expect(nextSort(up, 'title')).toEqual({ key: 'title', down: false });
  });

  it('sorts posts without touching the list given', () => {
    const post = (title: string, published: string | null, files: number) => ({
      title,
      published,
      files: Array.from({ length: files }),
    });
    const posts = [
      post('Part 10', '2026-01-02', 1),
      post('part 2', null, 3),
      post('A', '2026-03-01', 2),
    ];
    const titles = (sort: Parameters<typeof sortPosts>[1]) =>
      sortPosts(posts, sort, 'en').map((p) => p.title);
    expect(titles({ key: 'title', down: false })).toEqual(['A', 'part 2', 'Part 10']);
    expect(titles({ key: 'published', down: true })).toEqual(['A', 'Part 10', 'part 2']);
    expect(titles({ key: 'files', down: true })).toEqual(['part 2', 'A', 'Part 10']);
    expect(titles(null)).toEqual(['Part 10', 'part 2', 'A']);
    expect(posts[0]!.title).toBe('Part 10');
  });

  it('fills rows with as many pictures as fit', () => {
    expect(gridColumns(0)).toBe(3);
    expect(gridColumns(388)).toBe(3);
    expect(gridColumns(1020)).toBe(6);
    expect(chunk([1, 2, 3, 4, 5], 2)).toEqual([[1, 2], [3, 4], [5]]);
    expect(chunk([], 3)).toEqual([]);
  });
});
