import { render } from '@testing-library/svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { DEFAULT_SETTINGS, LOOKS } from '../../src/lib/types';
import Empty from '../../src/ui/components/Empty.svelte';
import Icon from '../../src/ui/components/Icon.svelte';
import { ICONS, type IconName } from '../../src/ui/icons';
import {
  iconSketch,
  isHandLook,
  LOOK_INFO,
  mascotSketch,
  type HandLook,
} from '../../src/ui/looks/looks';
import {
  hash,
  hatch,
  jitter,
  parsePath,
  resample,
  rng,
  simplify,
  stroke,
  toPath,
  type Contour,
  type Pt,
} from '../../src/ui/looks/sketch';
import { activeLook, app, themeAttributes } from '../../src/ui/state/app.svelte';

const HAND = LOOKS.filter(isHandLook);
const NAMES = Object.keys(ICONS) as IconName[];
const square = (x0: number, y0: number, x1: number, y1: number): Contour => ({
  pts: [
    [x0, y0],
    [x1, y0],
    [x1, y1],
    [x0, y1],
  ],
  closed: true,
});
/** Every number in path data. */
const numbers = (d: string) => (d.match(/-?\d+(\.\d+)?(e-?\d+)?|NaN|Infinity/g) ?? []).map(Number);

describe('path flattening', () => {
  it('reads absolute and relative lines and closes subpaths', () => {
    const [a, b] = parsePath('M0 0H10V10L0 10Zm20 0h5v5h-5z');
    expect(a).toEqual(square(0, 0, 10, 10));
    expect(b).toEqual(square(20, 0, 25, 5));
  });

  it('treats pairs after a move as lines and keeps open paths open', () => {
    const [c] = parsePath('M0 0 4 0 4 4');
    expect(c).toEqual({
      pts: [
        [0, 0],
        [4, 0],
        [4, 4],
      ],
      closed: false,
    });
  });

  it('starts a new subpath where the last one closed', () => {
    const [, b] = parsePath('M2 2H6V6ZL10 2V6Z');
    expect(b!.pts[0]).toEqual([2, 2]);
  });

  it('flattens quadratic and cubic curves through their end points', () => {
    for (const d of ['M0 0Q5 10 10 0', 'M0 0C0 10 10 10 10 0', 'M0 0Q5 10 10 0T20 0']) {
      const [c] = parsePath(d);
      const end = c!.pts[c!.pts.length - 1]!;
      expect(c!.pts.length).toBeGreaterThan(3);
      expect(end[0]).toBeCloseTo(d.endsWith('20 0') ? 20 : 10);
      expect(end[1]).toBeCloseTo(0);
      // A curve bulging to y=5 (quadratic) or 7.5 (cubic) at its middle.
      expect(Math.max(...c!.pts.map((p) => p[1]))).toBeGreaterThan(4.9);
    }
  });

  it('carries the bend of a curve on into the next one', () => {
    const last = (d: string) => parsePath(d)[0]!.pts.at(-1)!;
    const dip = (d: string) => Math.min(...parsePath(d)[0]!.pts.map((p) => p[1]));
    // After a curve the smooth forms mirror its handle and swing below.
    expect(dip('M0 0C0 10 10 10 10 0S20 -10 20 0')).toBeLessThan(-7);
    expect(dip('M0 0Q5 10 10 0T20 0')).toBeLessThan(-4.9);
    // After anything else they start straight.
    expect(dip('M0 0L10 0T20 0')).toBeCloseTo(0);
    expect(dip('M0 0S10 5 20 0')).toBeCloseTo(0);
    expect(dip('M0 0Q5 10 10 0S20 5 20 0')).toBeCloseTo(0);
    expect(dip('M0 0C0 10 10 10 10 0T20 0')).toBeCloseTo(0);
    expect(last('m1 1s4 0 6 2')).toEqual([7, 3]);
  });

  it('turns an arc the way its flags say', () => {
    const middle = (flags: string) => {
      const { pts } = parsePath(`M0 0A10 10 0 ${flags} 10 10`)[0]!;
      return pts[Math.floor(pts.length / 2)]!;
    };
    // The four arcs through the same two points: short or long, either side.
    const near = (p: number[], x: number, y: number) => {
      expect(p[0]).toBeCloseTo(x, 0);
      expect(p[1]).toBeCloseTo(y, 0);
    };
    near(middle('0 1'), 7, 3);
    near(middle('0 0'), 3, 7);
    expect(middle('1 1')[0]).toBeGreaterThan(10);
    expect(middle('1 0')[0]).toBeLessThan(0);
    // An arc to where it starts draws nothing; straight up is not that.
    expect(parsePath('M5 5A3 3 0 0 1 5 5')).toEqual([]);
    expect(parsePath('M5 5A3 3 0 0 1 5 9')[0]!.pts.length).toBeGreaterThan(3);
  });

  it('draws arcs as curves, with flags written together or apart', () => {
    for (const d of ['M0 0A5 5 0 0 1 10 0', 'M0 0a5 5 0 0110 0', 'M0,0 A5,5,0,0,1,10,0']) {
      const [c] = parsePath(d);
      const end = c!.pts[c!.pts.length - 1]!;
      expect(end[0], d).toBeCloseTo(10);
      expect(end[1], d).toBeCloseTo(0);
      expect(c!.pts.length, d).toBeGreaterThan(4);
      // A half circle of radius 5 reaches 5 away from its chord.
      expect(Math.max(...c!.pts.map((p) => Math.abs(p[1]))), d).toBeCloseTo(5, 1);
    }
    // Radii too small to reach the end grow to fit; zero radii draw a line.
    const [grown] = parsePath('M0 0A1 1 0 0 0 10 0');
    expect(Math.max(...grown!.pts.map((p) => Math.abs(p[1])))).toBeCloseTo(5, 1);
    expect(parsePath('M0 0A0 5 0 0 1 10 0')[0]!.pts).toEqual([
      [0, 0],
      [10, 0],
    ]);
  });

  it('draws what comes before broken path data and stops there', () => {
    expect(parsePath('M0 0L1 1Z 2 2')).toEqual([
      {
        pts: [
          [0, 0],
          [1, 1],
        ],
        closed: true,
      },
    ]);
    expect(parsePath('M0 0L4 0L4')[0]!.pts).toEqual([
      [0, 0],
      [4, 0],
    ]);
    for (const d of ['', '5 5', 'X1 2', 'M0 0A5 5 0 2 1 10 0', 'M1e999 0L1 1', 'M0 0B4 4']) {
      expect(() => parsePath(d), d).not.toThrow();
      for (const c of parsePath(d)) {
        expect(c.pts.flat().every(Number.isFinite), d).toBe(true);
      }
    }
  });

  it('reads every icon, inside its box, with solid shapes closed', () => {
    for (const name of NAMES) {
      const { t = '', s = '', f = '' } = ICONS[name];
      expect(t + s + f, name).not.toBe('');
      for (const c of [...parsePath(t), ...parsePath(f)]) expect(c.closed, name).toBe(true);
      for (const [x, y] of [t, s, f].flatMap(parsePath).flatMap((c) => c.pts)) {
        expect(Math.min(x, y), name).toBeGreaterThanOrEqual(0);
        expect(Math.max(x, y), name).toBeLessThanOrEqual(32);
      }
    }
  });

  it('leaves out points on a straight run and keeps corners', () => {
    const run: Pt[] = [
      [0, 0],
      [1, 0.01],
      [2, 0],
      [3, 0],
      [3, 3],
    ];
    expect(simplify(run, 0.03)).toEqual([
      [0, 0],
      [3, 0],
      [3, 3],
    ]);
    expect(simplify(run, 0)).toBe(run);
    expect(
      simplify(
        [
          [1, 1],
          [1, 1],
          [1, 1],
        ],
        0.03,
      ),
    ).toEqual([
      [1, 1],
      [1, 1],
    ]);
    expect(toPath([{ pts: run, closed: false }])).toBe('M0 0L3 0 3 3');
  });

  it('writes path data back in hundredths', () => {
    expect(
      toPath([
        {
          pts: [
            [0.123, 4.567],
            [1, 2],
          ],
          closed: true,
        },
      ]),
    ).toBe('M0.12 4.57L1 2Z');
  });
});

describe('hand drawing', () => {
  it('copies points when there is no step to space them by', () => {
    const pts = square(0, 0, 2, 2).pts;
    expect(resample(pts, true, 0)).toEqual(pts);
    expect(resample(pts, true, -1)).toEqual(pts);
    expect(resample([], false, 1)).toEqual([]);
  });

  it('spaces points evenly along a line', () => {
    const P = resample(square(0, 0, 10, 10).pts, true, 1);
    expect(P).toHaveLength(40);
    P.forEach(([x, y], i) => {
      const [nx, ny] = P[(i + 1) % P.length]!;
      expect(Math.hypot(nx - x, ny - y)).toBeCloseTo(1);
    });
  });

  it('is the same for the same seed and differs for another', () => {
    const c = square(0, 0, 12, 12);
    const a = toPath([jitter(c, rng(hash('a')), 0.3)]);
    expect(toPath([jitter(c, rng(hash('a')), 0.3)])).toBe(a);
    expect(toPath([jitter(c, rng(hash('b')), 0.3)])).not.toBe(a);
  });

  it('keeps a filled outline close to the original and closed', () => {
    const c = jitter(square(0, 0, 12, 12), rng(1), 0.3);
    expect(c.closed).toBe(true);
    for (const [x, y] of c.pts) {
      expect(Math.min(Math.abs(x), Math.abs(x - 12), Math.abs(y), Math.abs(y - 12))).toBeLessThan(
        0.31,
      );
    }
  });

  it('runs a stroke past its start on a closed outline', () => {
    const P = stroke(square(0, 0, 10, 10), rng(2), 0, { over: 0.1 });
    expect(P.length).toBeGreaterThan(resample(square(0, 0, 10, 10).pts, true, 0.5).length);
  });

  it('makes nothing of a shape without a size', () => {
    const dot = { pts: [[3, 3]] as [number, number][], closed: true };
    expect(stroke(dot, rng(1), 0.2)).toEqual([[3, 3]]);
    expect(toPath([dot])).toBe('');
    // Out and back again: no side to drift to.
    const there: Contour = {
      pts: [
        [0, 0],
        [0.5, 0],
      ],
      closed: true,
    };
    expect(jitter(there, rng(1), 0.3).pts.flat().every(Number.isFinite)).toBe(true);
  });

  it('hatches inside a shape and leaves its holes empty', () => {
    const outer = square(0, 0, 10, 10);
    const lines = hatch([outer], 2, 0, 0);
    expect(lines).toHaveLength(5);
    for (const [a, b] of lines) expect(b[0] - a[0]).toBeCloseTo(10);
    // A hole drawn the other way round splits the lines through it.
    const hole: Contour = { pts: [...square(4, 4, 6, 6).pts].reverse(), closed: true };
    const split = hatch([outer, hole], 2, 0, 0);
    expect(split).toHaveLength(6);
    // Which way round the hole is drawn makes no difference.
    expect(hatch([outer, square(4, 4, 6, 6)], 2, 0, 0)).toHaveLength(6);
  });
});

describe('looks', () => {
  it('draws every icon in every look, the same each time', () => {
    for (const look of HAND) {
      for (const name of NAMES) {
        const layers = iconSketch(name, look);
        expect(layers.length, `${look} ${name}`).toBeGreaterThan(0);
        for (const l of layers) {
          expect(l.d, `${look} ${name}`).toMatch(/^M/);
          expect(numbers(l.d).every(Number.isFinite), `${look} ${name}`).toBe(true);
          expect(l.fill ?? l.stroke, `${look} ${name}`).toBeTruthy();
        }
        expect(iconSketch(name, look)).toBe(layers);
      }
    }
  });

  it('draws the mascot in every look', () => {
    for (const look of HAND) {
      const layers = mascotSketch(look);
      expect(layers.length, look).toBeGreaterThan(1);
      for (const l of layers) expect(numbers(l.d).every(Number.isFinite), look).toBe(true);
    }
  });

  it('knows which looks are hand-drawn', () => {
    expect(isHandLook('standard')).toBe(false);
    expect(isHandLook('crayon')).toBe(false);
    expect(HAND).toEqual(Object.keys(LOOK_INFO));
  });
});

describe('looks in the app', () => {
  afterEach(() => {
    app.settings.look = 'standard';
    app.settings.theme = DEFAULT_SETTINGS.theme;
    app.settings.accent = DEFAULT_SETTINGS.accent;
    app.settings.reduceMotion = 'auto';
    app.forcedColors = false;
  });

  it('give the page their own theme and accent', () => {
    app.settings.theme = 'plum';
    app.settings.accent = '#123456';
    // jsdom has no matchMedia; 'on' does not ask it.
    app.settings.reduceMotion = 'on';
    expect(themeAttributes()).toMatchObject({ theme: 'plum', look: 'standard', accent: '#123456' });
    for (const look of HAND) {
      app.settings.look = look;
      const info = LOOK_INFO[look as HandLook];
      expect(themeAttributes()).toMatchObject({
        theme: info.dark ? 'midnight' : 'light',
        look,
        accent: info.accent,
      });
    }
  });

  it('step aside while high contrast is on', () => {
    app.settings.look = 'neon';
    app.settings.reduceMotion = 'on';
    expect(activeLook()).toBe('neon');
    app.forcedColors = true;
    expect(activeLook()).toBe('standard');
    expect(themeAttributes()).toMatchObject({ look: 'standard', accent: app.settings.accent });
    const icon = render(Icon, { name: 'download' });
    expect(icon.container.querySelector('svg.hand')).toBeNull();
    icon.unmount();
    // The cat stays, in ink like in the standard look.
    const page = render(Empty, { title: 'Nothing yet' });
    expect(page.container.querySelector('.mascot')).not.toBeNull();
  });

  it('redraw icons and keep the plain outline for Standard', () => {
    const { container, unmount } = render(Icon, { name: 'download' });
    expect(container.querySelectorAll('path')).toHaveLength(2);
    expect(container.querySelector('svg.hand')).toBeNull();
    unmount();
    app.settings.look = 'sketchbook';
    const drawn = render(Icon, { name: 'download' });
    expect(drawn.container.querySelector('svg.hand')).not.toBeNull();
    expect(drawn.container.querySelectorAll('path').length).toBeGreaterThan(1);
  });

  it('show the cat on empty pages in every look, not on failures or compact ones', () => {
    app.settings.look = 'neon';
    const page = render(Empty, { title: 'Nothing yet' });
    expect(page.container.querySelector('.mascot')).not.toBeNull();
    page.unmount();
    const failed = render(Empty, { title: 'Failed', icon: 'error' });
    expect(failed.container.querySelector('.mascot')).toBeNull();
    failed.unmount();
    const compact = render(Empty, { title: 'No matches', compact: true });
    expect(compact.container.querySelector('.mascot')).toBeNull();
    compact.unmount();
    app.settings.look = 'standard';
    const plain = render(Empty, { title: 'Nothing yet' });
    expect(plain.container.querySelector('.mascot')).not.toBeNull();
  });
});
