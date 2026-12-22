/**
 * The hand-drawn looks: their colors, and how each one draws icons and the
 * mascot. The page styles for each look are in styles/looks.css; colors the
 * drawings use come from CSS variables set there (--look-*), so a drawing
 * never hard-codes a color.
 */
import type { Look } from '../../lib/types';
import { ICONS, type IconName } from '../icons';
import {
  hash,
  hatch,
  jitter,
  parsePath,
  rng,
  shift,
  stroke,
  toPath,
  type Contour,
  type Layer,
  type Pt,
  type Rng,
} from './sketch';

export type HandLook = Exclude<Look, 'standard'>;

export interface LookInfo {
  /** Dark looks build on the midnight theme, light ones on the light theme. */
  dark: boolean;
  accent: string;
  /** Swatch colors for the picker: page, panel, ink, accent, second accent. */
  swatch: [string, string, string, string, string];
}

export const LOOK_INFO: Record<HandLook, LookInfo> = {
  ink: {
    dark: true,
    accent: '#8b7cf6',
    swatch: ['#0c0e13', '#12151c', '#e6e9f0', '#8b7cf6', '#f5a524'],
  },
  sketchbook: {
    dark: false,
    accent: '#6d5ce6',
    swatch: ['#f2ede3', '#fbf8f1', '#2c2b31', '#6d5ce6', '#e0922a'],
  },
  riso: {
    dark: false,
    accent: '#33259c',
    swatch: ['#f1eadc', '#ffd9cf', '#33259c', '#ff6b57', '#ffb8ab'],
  },
  blueprint: {
    dark: true,
    accent: '#b4a9ff',
    swatch: ['#14244f', '#18295a', '#eef3ff', '#b4a9ff', '#ffd27a'],
  },
  neon: {
    dark: true,
    accent: '#8b7cf6',
    swatch: ['#09090f', '#0f0f18', '#f6f3ff', '#8b7cf6', '#ff4fa3'],
  },
  sticker: {
    dark: true,
    accent: '#8b7cf6',
    swatch: ['#1c1736', '#272047', '#f6f3ff', '#ffb547', '#5fd3a4'],
  },
};

export function isHandLook(look: Look | string | undefined): look is HandLook {
  return !!look && look !== 'standard' && look in LOOK_INFO;
}

// ------------------------------------------------------------------ shapes

interface Fill {
  contours: Contour[];
  role: 'a' | 'b' | 'b2' | 'ink';
}

interface Shape {
  lines: Contour[];
  fills: Fill[];
}

const INK = 'currentColor';

function pass(
  lines: Contour[],
  r: Rng,
  color: string,
  width: number,
  amp: number,
  opts: { over?: number; ext?: number; gap?: number; opacity?: number; step?: number } = {},
): Layer {
  const { opacity, ...rest } = opts;
  const d = toPath(lines.map((c) => ({ pts: stroke(c, r, amp, rest), closed: false })));
  return { d, stroke: color, width, opacity };
}

function solid(contours: Contour[], r: Rng, color: string, amp: number, opacity?: number): Layer {
  return { d: toPath(contours.map((c) => jitter(c, r, amp))), fill: color, opacity };
}

function hatched(
  contours: Contour[],
  r: Rng,
  color: string,
  spacing: number,
  angle: number,
  width: number,
  opacity?: number,
): Layer {
  const lines = hatch(contours, spacing, angle).map(([a, b]): Contour => ({
    pts: [
      [a[0] + (r() - 0.5) * 0.2, a[1] + (r() - 0.5) * 0.2],
      [b[0] + (r() - 0.5) * 0.2, b[1] + (r() - 0.5) * 0.2],
    ],
    closed: false,
  }));
  return { d: toPath(lines), stroke: color, width, opacity };
}

/** Glowing glass tubes: a wide faint halo, a brighter glow, the tube, a hot core. */
function tubes(lines: Contour[], r: Rng, glow: string, scale: number): Layer[] {
  const d = toPath(
    lines.map((c) => ({
      pts: stroke(c, r, 0.08 * scale, { gap: 3, step: 0.5 * scale }),
      closed: false,
    })),
  );
  return [
    { d, stroke: glow, width: 2.5 * scale, opacity: 0.14 },
    { d, stroke: glow, width: 1.45 * scale, opacity: 0.32 },
    { d, stroke: glow, width: 0.8 * scale },
    { d, stroke: 'var(--look-core)', width: 0.3 * scale, opacity: 0.9 },
  ];
}

/** Straight runs of a closed outline, drawn past both ends like drafting guides. */
function guides(contours: Contour[], ext: number): Contour[] {
  const out: Contour[] = [];
  for (const c of contours) {
    const n = c.pts.length;
    for (let i = 0; i < n; i++) {
      const a = c.pts[i]!;
      const b = c.pts[(i + 1) % n]!;
      const L = Math.hypot(b[0] - a[0], b[1] - a[1]);
      if (L < 4) continue;
      const ux = (b[0] - a[0]) / L;
      const uy = (b[1] - a[1]) / L;
      out.push({
        pts: [
          [a[0] - ux * ext, a[1] - uy * ext],
          [b[0] + ux * ext, b[1] + uy * ext],
        ],
        closed: false,
      });
    }
  }
  return out;
}

// ------------------------------------------------------------------ icons

/** An icon taken apart: its soft tone, its lines and its solid shapes. */
interface Drawing {
  tone: Contour[];
  lines: Contour[];
  solids: Contour[];
  width: number;
}

function iconLayers({ tone, lines, solids, width: w }: Drawing, look: HandLook, r: Rng): Layer[] {
  switch (look) {
    case 'ink':
      // A loaded brush: the line swells where the second pass strays from it.
      return [
        solid(tone, r, 'var(--look-2)', 0.5, 0.42),
        pass(lines, r, INK, w * 0.95, 0.3, { over: 0.04, ext: 0.7 }),
        pass(lines, r, INK, w * 0.45, 0.9, { over: 0.08, ext: 1.1 }),
        solid(solids, r, INK, 0.35),
      ];
    case 'sketchbook':
      return [
        hatched(tone, r, 'var(--look-hatch)', 2.5, -62, 1, 0.85),
        // Solid: a hatch this small only makes noise.
        solid(solids, r, 'var(--look-hatch)', 0.2),
        pass([...lines, ...solids], r, INK, w * 0.68, 0.35, { over: 0.06, ext: 0.8 }),
        pass([...lines, ...solids], r, INK, w * 0.34, 0.9, { over: 0.1, ext: 1.6, opacity: 0.6 }),
      ];
    case 'riso': {
      // The second color never lands quite where the first one did.
      const off = (list: Contour[]) => list.map((c) => shift(c, 1.7, 1.7));
      const under = tone.length ? [] : lines;
      return [
        solid(off(tone.length ? tone : solids), r, 'var(--look-2)', 0.2),
        { d: toPath(off(under)), stroke: 'var(--look-2)', width: w },
        { d: toPath(lines), stroke: INK, width: w },
        solid(solids, r, INK, 0),
      ];
    }
    case 'blueprint':
      return [
        hatched(tone, r, INK, 2.3, 45, 0.6, 0.6),
        solid(solids, r, INK, 0),
        { d: toPath(guides([...lines, ...solids], 2)), stroke: INK, width: 0.5, opacity: 0.45 },
        { d: toPath([...lines, ...solids]), stroke: INK, width: w * 0.62 },
      ];
    case 'neon':
      // What is solid is lit from inside: a filled star is not an empty one.
      return [
        solid(tone, r, INK, 0, 0.14),
        solid(solids, r, INK, 0, 0.92),
        ...tubes([...lines, ...solids], r, INK, w * 0.76),
      ];
    case 'sticker': {
      const all = [...tone, ...solids, ...lines];
      const back = { fill: 'var(--look-shadow)', stroke: 'var(--look-shadow)', width: w + 3 };
      const card = { fill: 'var(--look-white)', stroke: 'var(--look-white)', width: w + 3 };
      const filled = all.filter((c) => c.closed);
      const open = all.filter((c) => !c.closed);
      const moved = (list: Contour[]) => toPath(list.map((c) => shift(c, 0.8, 1.6)));
      return [
        { ...back, d: moved(filled) },
        { ...back, d: moved(open), fill: undefined },
        { ...card, d: toPath(filled) },
        { ...card, d: toPath(open), fill: undefined },
        solid(tone, r, 'var(--look-glyph)', 0),
        { d: toPath(solids), fill: 'var(--look-glyph)', stroke: 'var(--look-line)', width: 1 },
        { d: toPath(lines), stroke: 'var(--look-line)', width: w },
      ];
    }
  }
}

const iconCache = new Map<string, Layer[]>();

/** An icon drawn in a hand-drawn look, as layers of SVG paths in its 32 box. */
export function iconSketch(name: IconName, look: HandLook): Layer[] {
  const key = `${look}:${name}`;
  let layers = iconCache.get(key);
  if (!layers) {
    const { t = '', s = '', f = '', w = 2.6 } = ICONS[name];
    const drawing = { tone: parsePath(t), lines: parsePath(s), solids: parsePath(f), width: w };
    layers = iconLayers(drawing, look, rng(hash(key))).filter((l) => l.d);
    iconCache.set(key, layers);
  }
  return layers;
}

// ------------------------------------------------------------------ mascot

/** The mascot's box: x, y, width, height. */
export const MASCOT_BOX = [4, 0, 42, 36] as const;

function q(p0: Pt, p1: Pt, p2: Pt, n = 20): Pt[] {
  const out: Pt[] = [];
  for (let i = 0; i <= n; i++) {
    const t = i / n;
    const u = 1 - t;
    out.push([
      u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0],
      u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1],
    ]);
  }
  return out;
}

function ellipse(cx: number, cy: number, rx: number, ry: number, rot = 0, n = 36): Pt[] {
  const a = (rot * Math.PI) / 180;
  const out: Pt[] = [];
  for (let i = 0; i < n; i++) {
    const t = (2 * Math.PI * i) / n;
    const x = rx * Math.cos(t);
    const y = ry * Math.sin(t);
    out.push([cx + x * Math.cos(a) - y * Math.sin(a), cy + x * Math.sin(a) + y * Math.cos(a)]);
  }
  return out;
}

let mascotShape: Shape | null = null;

/** The cat waving, drawn y-up as on the design board and flipped here. */
function mascot(): Shape {
  if (mascotShape) return mascotShape;
  const head: Pt[] = [
    [11.0, 23.2],
    [11.8, 33.4],
    [17.0, 26.7],
    ...q([17.0, 26.7], [20, 27.9], [23.0, 26.7]).slice(1, -1),
    [23.0, 26.7],
    [28.2, 33.4],
    [29.0, 23.2],
  ];
  for (let i = 1; i < 48; i++) {
    const t = ((35 - (250 * i) / 48) * Math.PI) / 180;
    head.push([20 + 11 * Math.cos(t), 18 + 9 * Math.sin(t)]);
  }
  const earL: Pt[] = [
    [12.7, 25.0],
    [13.0, 30.6],
    [15.8, 26.8],
  ];
  const earR: Pt[] = [
    [27.3, 25.0],
    [27.0, 30.6],
    [24.2, 26.8],
  ];
  const nose: Pt[] = [
    [18.8, 16.5],
    [21.2, 16.5],
    [20, 15.1],
  ];
  const paw = ellipse(37.4, 18.6, 3.4, 3.9, -18);
  const open = (pts: Pt[]): Contour => ({ pts, closed: false });
  const closed = (pts: Pt[]): Contour => ({ pts, closed: true });
  const lines = [
    closed(head),
    open(q([13.8, 18.4], [15.9, 21.6], [18.0, 18.4])),
    open(q([22.0, 18.4], [24.1, 21.6], [26.2, 18.4])),
    closed(nose),
    open(q([20, 15.1], [19.6, 13.2], [17.8, 14.1])),
    open(q([20, 15.1], [20.4, 13.2], [22.2, 14.1])),
    open([
      [12.6, 16.3],
      [6.6, 17.5],
    ]),
    open([
      [12.6, 14.7],
      [6.8, 13.5],
    ]),
    open([
      [27.4, 16.3],
      [32.0, 17.1],
    ]),
    open([
      [27.4, 14.7],
      [31.8, 13.9],
    ]),
    open(q([12.4, 10.9], [9.3, 7.0], [8.6, 1.0])),
    closed(paw),
    open(q([27.4, 10.9], [32.2, 11.4], [35.0, 15.3])),
    open(q([29.8, 1.0], [36.8, 5.6], [39.4, 15.0])),
    open(q([35.4, 21.6], [35.7, 23.1], [36.8, 22.6])),
    open(q([37.2, 22.4], [37.9, 23.8], [38.8, 23.0])),
    open(q([41.9, 21.8], [43.3, 19.8], [42.5, 17.0])),
    open(q([40.6, 25.2], [42.6, 24.8], [43.8, 22.8])),
  ];
  const fills: Fill[] = [
    { contours: [closed(head)], role: 'a' },
    { contours: [closed(paw)], role: 'a' },
    { contours: [closed(earL)], role: 'b' },
    { contours: [closed(earR)], role: 'b' },
    { contours: [closed(ellipse(14.2, 15.4, 1.7, 1.1, 0, 20))], role: 'b2' },
    { contours: [closed(ellipse(25.8, 15.4, 1.7, 1.1, 0, 20))], role: 'b2' },
    { contours: [closed(nose)], role: 'ink' },
  ];
  const flip = (c: Contour): Contour => ({
    pts: c.pts.map(([x, y]) => [x, 34.6 - y] as Pt),
    closed: c.closed,
  });
  mascotShape = {
    lines: lines.map(flip),
    fills: fills.map((f) => ({ ...f, contours: f.contours.map(flip) })),
  };
  return mascotShape;
}

const ROLE = {
  a: 'var(--look-a)',
  b: 'var(--look-b)',
  b2: 'var(--look-b2)',
  ink: 'var(--look-line)',
};

function mascotLayers(look: HandLook, r: Rng): Layer[] {
  const { lines, fills } = mascot();
  const line = ROLE.ink;
  const byRole = (role: Fill['role']) =>
    fills.filter((f) => f.role === role).flatMap((f) => f.contours);
  switch (look) {
    case 'ink':
      return [
        ...fills.map((f) => solid(f.contours, r, ROLE[f.role], 0.25)),
        pass(lines, r, line, 0.95, 0.25, { over: 0.06 }),
      ];
    case 'sketchbook':
      return [
        hatched(byRole('a'), r, ROLE.a, 1.9, -62, 0.4),
        hatched(byRole('b'), r, ROLE.b, 1.0, 30, 0.35),
        hatched(byRole('b2'), r, ROLE.b2, 0.8, 30, 0.32),
        solid(byRole('ink'), r, line, 0.1),
        pass(lines, r, line, 0.62, 0.3, { over: 0.1, ext: 1.0 }),
        pass(lines, r, line, 0.42, 0.5, { over: 0.14, ext: 1.5, opacity: 0.5 }),
      ];
    case 'riso':
      return [
        solid(
          byRole('a').map((c) => shift(c, 0.8, 0.8)),
          r,
          'var(--look-2)',
          0.4,
        ),
        solid([...byRole('b'), ...byRole('b2')], r, ROLE.b, 0.2),
        solid(byRole('ink'), r, line, 0.1),
        pass(lines, r, line, 1.05, 0.25, { over: 0.03 }),
      ];
    case 'blueprint':
      return [
        hatched(byRole('a'), r, ROLE.a, 1.7, 45, 0.3),
        hatched([...byRole('b'), ...byRole('b2')], r, ROLE.b, 0.8, -45, 0.28),
        solid(byRole('ink'), r, line, 0.05),
        pass(lines, r, line, 0.7, 0.12),
      ];
    case 'neon':
      return tubes(lines, r, 'var(--look-2)', 1.4);
    case 'sticker': {
      const body = [...byRole('a')].map((c) => jitter(c, r, 0.2));
      const strokes = lines.map((c) => ({ pts: stroke(c, r, 0.15), closed: false }));
      const outline = toPath([...body, ...strokes]);
      const back = toPath([
        ...body.map((c) => shift(c, 0.7, 1.1)),
        ...strokes.map((c) => shift(c, 0.7, 1.1)),
      ]);
      return [
        { d: back, stroke: 'var(--look-shadow)', fill: 'var(--look-shadow)', width: 3.4 },
        { d: outline, stroke: 'var(--look-white)', fill: 'var(--look-white)', width: 3.4 },
        { d: toPath(body), fill: ROLE.a },
        solid([...byRole('b'), ...byRole('b2')], r, ROLE.b, 0.15),
        solid(byRole('ink'), r, line, 0.1),
        { d: toPath(strokes), stroke: line, width: 0.8 },
      ];
    }
  }
}

const mascotCache = new Map<HandLook, Layer[]>();

/** The mascot drawn in a look, in the MASCOT_BOX coordinates. */
export function mascotSketch(look: HandLook): Layer[] {
  let layers = mascotCache.get(look);
  if (!layers) {
    layers = mascotLayers(look, rng(hash(`mascot:${look}`))).filter((l) => l.d);
    mascotCache.set(look, layers);
  }
  return layers;
}
