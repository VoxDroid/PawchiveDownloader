import { describe, expect, it } from 'vitest';
import { fromHsl, PALETTE, readColor } from '../../src/lib/color';

describe('colors to pick', () => {
  it('come from the wheel', () => {
    expect(fromHsl(0, 1, 0.5)).toBe('#ff0000');
    expect(fromHsl(120, 1, 0.5)).toBe('#00ff00');
    expect(fromHsl(240, 1, 0.5)).toBe('#0000ff');
    expect(fromHsl(200, 0, 0)).toBe('#000000');
    expect(fromHsl(200, 0, 1)).toBe('#ffffff');
  });
  it('are all different, and each reads as itself', () => {
    const all = PALETTE.flat();
    expect(new Set(all).size).toBe(60);
    expect(all.map(readColor)).toEqual(all);
  });
  it('are read as people type them', () => {
    expect(readColor(' #AABBCC ')).toBe('#aabbcc');
    expect(readColor('aabbcc')).toBe('#aabbcc');
    expect(readColor('#abc')).toBe('#aabbcc');
    for (const wrong of ['', '#', 'red', '#abcd', '#aabbccdd', 'ggg']) {
      expect(readColor(wrong)).toBeNull();
    }
  });
});
