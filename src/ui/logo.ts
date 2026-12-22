/**
 * The logo in the colors of the theme or look in use. The picture itself is
 * never changed: it is drawn with three colors (the ink, the fur and the
 * pads), and a color matrix that moves each of them to another color
 * recolors every pixel in between with it.
 */
import type { Look, Theme } from '../lib/types';

export interface LogoColors {
  ink: string;
  fur: string;
  pads: string;
}

type Rgb = [number, number, number];

/** The colors the picture was drawn with (scripts/draw-icon.py). */
export const LOGO: LogoColors = { ink: '#2a2040', fur: '#fff8ee', pads: '#9d8cff' };

const LOOK_LOGO: Record<Exclude<Look, 'standard'>, LogoColors> = {
  ink: { ink: '#0a0c14', fur: '#ebe8f8', pads: '#f5a524' },
  sketchbook: { ink: '#2c2b31', fur: '#fffaf0', pads: '#8676ee' },
  riso: { ink: '#241a7c', fur: '#f6f0e4', pads: '#ff6b57' },
  blueprint: { ink: '#f0f5ff', fur: '#2a4796', pads: '#9dbcff' },
  neon: { ink: '#ff6fb5', fur: '#2a0f52', pads: '#a48bff' },
  sticker: { ink: '#1c1736', fur: '#ffffff', pads: '#ff7a9c' },
};

const THEME_LOGO: Partial<Record<Theme, LogoColors>> = {
  light: { ink: '#1a1038', fur: '#ffffff', pads: '#8a74ff' },
  paper: { ink: '#33210f', fur: '#fff6e4', pads: '#d9974f' },
  mint: { ink: '#0d3328', fur: '#f4fff9', pads: '#45c79a' },
  graphite: { ink: '#141414', fur: '#f3f3f3', pads: '#a2a2ab' },
  plum: { ink: '#2a0f33', fur: '#fdf0ff', pads: '#cf82f5' },
  forest: { ink: '#0b2318', fur: '#f3fbec', pads: '#4fc88d' },
  ember: { ink: '#33130a', fur: '#fff3e6', pads: '#ff8d55' },
  ocean: { ink: '#0a2136', fur: '#eef9ff', pads: '#56b4f7' },
  cherry: { ink: '#330d1c', fur: '#fff1f3', pads: '#ff6f92' },
  pitch: { ink: '#000000', fur: '#ffffff', pads: '#6f5cf0' },
};

function rgb(hex: string): Rgb {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
}

const minus = (a: Rgb, b: Rgb): Rgb => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const cross = (a: Rgb, b: Rgb): Rgb => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const dot = (a: Rgb, b: Rgb) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

/** The logo's colors here, or null where the picture is shown as it is. */
export function logoColors(
  look: Look,
  theme: string,
  accent: string,
  own: boolean,
): LogoColors | null {
  if (look !== 'standard') return LOOK_LOGO[look];
  const base = THEME_LOGO[theme as Theme];
  // A color of the person's own goes on the pads, whatever the theme.
  return own ? (base ?? null) : { ...(base ?? LOGO), pads: accent };
}

/** The values of an feColorMatrix (sRGB) that gives the picture these colors. */
export function logoMatrix(to: LogoColors): string {
  const from = { ink: rgb(LOGO.ink), fur: rgb(LOGO.fur), pads: rgb(LOGO.pads) };
  const ink = rgb(to.ink);
  const a = minus(from.fur, from.ink);
  const b = minus(from.pads, from.ink);
  const c = cross(a, b);
  const det = dot(c, c);
  // How much fur and how much pads a color has: one row of numbers for each.
  const fur = cross(b, c).map((v) => v / det) as Rgb;
  const pads = cross(c, a).map((v) => v / det) as Rgb;
  const f = minus(rgb(to.fur), ink);
  const p = minus(rgb(to.pads), ink);
  const rows = [0, 1, 2].map((i) => {
    const row = [0, 1, 2].map((k) => f[i]! * fur[k]! + p[i]! * pads[k]!) as Rgb;
    return [...row, 0, ink[i]! - dot(row, from.ink)];
  });
  return [...rows, [0, 0, 0, 1, 0]].map((r) => r.map((v) => +v.toFixed(5)).join(' ')).join('  ');
}
