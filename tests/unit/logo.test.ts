import { describe, expect, it } from 'vitest';
import { LOGO, logoColors, logoMatrix } from '../../src/ui/logo';
import { themeAccent } from '../../src/ui/state/app.svelte';
import { DEFAULT_SETTINGS } from '../../src/lib/types';

/** What the browser does with one color and the matrix. */
function recolor(hex: string, matrix: string): string {
  const n = parseInt(hex.slice(1), 16);
  const from = [(n >> 16) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255, 1, 1];
  const v = matrix.split(/\s+/).map(Number);
  const to = [0, 1, 2].map((row) =>
    Math.round(255 * from.reduce((sum, part, i) => sum + part * v[row * 5 + i]!, 0)),
  );
  return `#${to.map((c) => c.toString(16).padStart(2, '0')).join('')}`;
}

describe('the logo in the colors in use', () => {
  it('is the picture as it was drawn where nothing was changed', () => {
    expect(logoColors('standard', 'midnight', '#8b7cf6', true)).toBeNull();
    for (const c of Object.values(LOGO)) expect(recolor(c, logoMatrix(LOGO))).toBe(c);
  });

  it('gives each of its three colors the one of the theme or look', () => {
    for (const to of [
      logoColors('standard', 'forest', '#8b7cf6', true)!,
      logoColors('neon', 'midnight', '#8b7cf6', true)!,
    ])
      for (const part of ['ink', 'fur', 'pads'] as const)
        expect(recolor(LOGO[part], logoMatrix(to))).toBe(to[part]);
  });

  it('puts a chosen accent on the pads', () => {
    expect(logoColors('standard', 'midnight', '#ff0000', false)).toEqual({
      ...LOGO,
      pads: '#ff0000',
    });
    expect(logoColors('standard', 'mint', '#ff0000', false)?.pads).toBe('#ff0000');
  });
});

describe('themeAccent', () => {
  it('is the theme’s own color until another one is chosen', () => {
    const own = themeAccent('forest', DEFAULT_SETTINGS.accent);
    expect(own).not.toBe(DEFAULT_SETTINGS.accent);
    expect(themeAccent('forest', '#123456')).toBe('#123456');
    expect(themeAccent('midnight', DEFAULT_SETTINGS.accent)).toBe(DEFAULT_SETTINGS.accent);
  });
});
