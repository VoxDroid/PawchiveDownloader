/**
 * Draws shapes by hand, the way the hand-drawn looks need them.
 *
 * Icons are filled outlines (from the Nerd Font), so each look turns their
 * contours into its own marks: wobbly ink, pencil lines with hatching, two
 * offset riso inks, drafting lines, glowing tubes or die-cut stickers. The
 * same shape always comes out the same (the randomness is seeded by name),
 * so icons do not change between renders.
 *
 * Everything here works in the shape's own units (24 for an icon) and gives
 * back SVG path data; colors are CSS values, so the page's theme decides them.
 */

export type Pt = [number, number];

export interface Contour {
  pts: Pt[];
  closed: boolean;
}

/** One SVG path to draw. */
export interface Layer {
  d: string;
  fill?: string;
  stroke?: string;
  width?: number;
  opacity?: number;
}

// ------------------------------------------------------------------ random

/** A 32-bit FNV-1a hash, for seeding. */
export function hash(text: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

export type Rng = () => number;

/** A small seeded generator (mulberry32), uniform in [0, 1). */
export function rng(seed: number): Rng {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const uniform = (r: Rng, lo: number, hi: number) => lo + (hi - lo) * r();

// ------------------------------------------------------------------ paths

const NUM = /[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/y;
const ARGS: Record<string, number> = { m: 2, l: 2, h: 1, v: 1, c: 6, s: 4, q: 4, t: 2, a: 7, z: 0 };

function quad(out: Pt[], p0: Pt, p1: Pt, p2: Pt): void {
  const len = Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) + Math.hypot(p2[0] - p1[0], p2[1] - p1[1]);
  const n = Math.max(2, Math.min(16, Math.ceil(len / 0.7)));
  for (let i = 1; i <= n; i++) {
    const t = i / n;
    const u = 1 - t;
    out.push([
      u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0],
      u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1],
    ]);
  }
}

function cubic(out: Pt[], p0: Pt, p1: Pt, p2: Pt, p3: Pt): void {
  const len =
    Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) +
    Math.hypot(p2[0] - p1[0], p2[1] - p1[1]) +
    Math.hypot(p3[0] - p2[0], p3[1] - p2[1]);
  const n = Math.max(2, Math.min(20, Math.ceil(len / 0.7)));
  for (let i = 1; i <= n; i++) {
    const t = i / n;
    const u = 1 - t;
    const a = u * u * u;
    const b = 3 * u * u * t;
    const c = 3 * u * t * t;
    const d = t * t * t;
    out.push([
      a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
      a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
    ]);
  }
}

/** An elliptical arc (SVG endpoint form), flattened as in SVG 1.1 F.6.5. */
function arc(
  out: Pt[],
  p0: Pt,
  radiusX: number,
  radiusY: number,
  degrees: number,
  large: boolean,
  sweep: boolean,
  p1: Pt,
): void {
  if (p0[0] === p1[0] && p0[1] === p1[1]) return;
  let rx = Math.abs(radiusX);
  let ry = Math.abs(radiusY);
  if (!rx || !ry) {
    out.push(p1);
    return;
  }
  const phi = (degrees * Math.PI) / 180;
  const cos = Math.cos(phi);
  const sin = Math.sin(phi);
  const hx = (p0[0] - p1[0]) / 2;
  const hy = (p0[1] - p1[1]) / 2;
  const x1 = cos * hx + sin * hy;
  const y1 = -sin * hx + cos * hy;
  // Radii too small to reach the end point grow until they just do.
  const fit = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
  if (fit > 1) {
    rx *= Math.sqrt(fit);
    ry *= Math.sqrt(fit);
  }
  const num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
  const den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
  const k = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, num / den));
  const cx1 = (k * rx * y1) / ry;
  const cy1 = (-k * ry * x1) / rx;
  const cx = cos * cx1 - sin * cy1 + (p0[0] + p1[0]) / 2;
  const cy = sin * cx1 + cos * cy1 + (p0[1] + p1[1]) / 2;
  const angle = (ux: number, uy: number, vx: number, vy: number) =>
    Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
  const ux = (x1 - cx1) / rx;
  const uy = (y1 - cy1) / ry;
  const t0 = angle(1, 0, ux, uy);
  let dt = angle(ux, uy, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
  if (!sweep && dt > 0) dt -= 2 * Math.PI;
  else if (sweep && dt < 0) dt += 2 * Math.PI;
  const n = Math.max(2, Math.min(24, Math.ceil((Math.abs(dt) * Math.max(rx, ry)) / 0.7)));
  for (let i = 1; i < n; i++) {
    const t = t0 + (dt * i) / n;
    const x = rx * Math.cos(t);
    const y = ry * Math.sin(t);
    out.push([cos * x - sin * y + cx, sin * x + cos * y + cy]);
  }
  out.push(p1);
}

/**
 * Flattens SVG path data into polylines: every command, absolute and
 * relative, with curves and arcs cut into short lines. Like a browser, it
 * draws what comes before an error in the data and stops there.
 */
export function parsePath(d: string): Contour[] {
  const out: Contour[] = [];
  let pts: Pt[] = [];
  let cur: Pt = [0, 0];
  let start: Pt = [0, 0];
  let ctrl: Pt | null = null;
  let prev = '';
  let cmd = '';
  let pos = 0;
  const skip = () => {
    while (pos < d.length && ' \t\n\r\f,'.includes(d[pos]!)) pos++;
  };
  const num = (): number | null => {
    skip();
    NUM.lastIndex = pos;
    const m = NUM.exec(d);
    if (!m) return null;
    pos = NUM.lastIndex;
    return Number(m[0]);
  };
  // Arc flags are single digits and may be written with nothing between them.
  const flag = (): number | null => {
    skip();
    const c = d[pos];
    if (c !== '0' && c !== '1') return null;
    pos++;
    return Number(c);
  };
  const end = (closed: boolean) => {
    if (pts.length > 1) out.push({ pts, closed });
    pts = [];
  };
  for (;;) {
    skip();
    if (pos >= d.length) break;
    const c = d[pos]!;
    if (/[a-z]/i.test(c)) {
      if (!(c.toLowerCase() in ARGS)) break;
      cmd = c;
      pos++;
      if (cmd === 'Z' || cmd === 'z') {
        end(true);
        cur = start;
        prev = 'z';
        continue;
      }
    } else if (!cmd || cmd === 'Z' || cmd === 'z') {
      // Numbers with no command to take them.
      break;
    }
    const lower = cmd.toLowerCase();
    const n = ARGS[lower]!;
    const a: number[] = [];
    for (let k = 0; k < n; k++) {
      const v = lower === 'a' && (k === 3 || k === 4) ? flag() : num();
      if (v === null || !Number.isFinite(v)) break;
      a.push(v);
    }
    if (a.length < n) break;
    const [a0, a1, a2, a3, a4, a5, a6] = a as [
      number,
      number,
      number,
      number,
      number,
      number,
      number,
    ];
    const rel = cmd !== cmd.toUpperCase();
    const ox = rel ? cur[0] : 0;
    const oy = rel ? cur[1] : 0;
    const at = (x: number, y: number): Pt => [ox + x, oy + y];
    if (lower !== 'm' && pts.length === 0) pts = [cur];
    switch (lower) {
      case 'm': {
        end(false);
        cur = at(a0, a1);
        start = cur;
        pts = [cur];
        // Further pairs after a move are lines.
        cmd = rel ? 'l' : 'L';
        ctrl = null;
        break;
      }
      case 'l':
        cur = at(a0, a1);
        pts.push(cur);
        ctrl = null;
        break;
      case 'h':
        cur = [rel ? cur[0] + a0 : a0, cur[1]];
        pts.push(cur);
        ctrl = null;
        break;
      case 'v':
        cur = [cur[0], rel ? cur[1] + a0 : a0];
        pts.push(cur);
        ctrl = null;
        break;
      case 'q': {
        const c1 = at(a0, a1);
        const p = at(a2, a3);
        quad(pts, cur, c1, p);
        ctrl = c1;
        cur = p;
        break;
      }
      case 't': {
        const c1: Pt =
          ctrl && 'qt'.includes(prev) ? [2 * cur[0] - ctrl[0], 2 * cur[1] - ctrl[1]] : cur;
        const p = at(a0, a1);
        quad(pts, cur, c1, p);
        ctrl = c1;
        cur = p;
        break;
      }
      case 'c': {
        const c2 = at(a2, a3);
        const p = at(a4, a5);
        cubic(pts, cur, at(a0, a1), c2, p);
        ctrl = c2;
        cur = p;
        break;
      }
      case 's': {
        const c1: Pt =
          ctrl && 'cs'.includes(prev) ? [2 * cur[0] - ctrl[0], 2 * cur[1] - ctrl[1]] : cur;
        const c2 = at(a0, a1);
        const p = at(a2, a3);
        cubic(pts, cur, c1, c2, p);
        ctrl = c2;
        cur = p;
        break;
      }
      case 'a': {
        const p = at(a5, a6);
        arc(pts, cur, a0, a1, a2, a3 === 1, a4 === 1, p);
        cur = p;
        ctrl = null;
        break;
      }
    }
    prev = lower;
  }
  end(false);
  return out;
}

/**
 * Drops points that sit within `eps` of the line through their neighbours
 * (Ramer-Douglas-Peucker). Drawn lines are sampled finely so they bend
 * smoothly; most of those points add nothing at icon size.
 */
export function simplify(pts: Pt[], eps: number): Pt[] {
  if (pts.length < 3 || eps <= 0) return pts;
  const keep = new Uint8Array(pts.length);
  keep[0] = keep[pts.length - 1] = 1;
  const stack: [number, number][] = [[0, pts.length - 1]];
  while (stack.length) {
    const [a, b] = stack.pop()!;
    const [ax, ay] = pts[a]!;
    const [bx, by] = pts[b]!;
    const dx = bx - ax;
    const dy = by - ay;
    const len = Math.hypot(dx, dy);
    let far = -1;
    let best = eps;
    for (let i = a + 1; i < b; i++) {
      const [px, py] = pts[i]!;
      const dist = len
        ? Math.abs(dx * (ay - py) - dy * (ax - px)) / len
        : Math.hypot(px - ax, py - ay);
      if (dist > best) {
        best = dist;
        far = i;
      }
    }
    if (far < 0) continue;
    keep[far] = 1;
    stack.push([a, far], [far, b]);
  }
  return pts.filter((_, i) => keep[i]);
}

/** Path data in hundredths, with points closer than `eps` to a straight run left out. */
export function toPath(lines: Contour[], eps = 0.03): string {
  const f = (v: number) => String(Math.round(v * 100) / 100);
  let d = '';
  for (const line of lines) {
    if (line.pts.length < 2) continue;
    const pts = simplify(line.pts, eps);
    d += `M${f(pts[0]![0])} ${f(pts[0]![1])}L`;
    for (let i = 1; i < pts.length; i++)
      d += `${i > 1 ? ' ' : ''}${f(pts[i]![0])} ${f(pts[i]![1])}`;
    if (line.closed) d += 'Z';
  }
  return d;
}

export function length(pts: Pt[], closed: boolean): number {
  let s = 0;
  for (let i = 1; i < pts.length; i++) {
    s += Math.hypot(pts[i]![0] - pts[i - 1]![0], pts[i]![1] - pts[i - 1]![1]);
  }
  if (closed && pts.length > 1) {
    const a = pts[pts.length - 1]!;
    s += Math.hypot(pts[0]![0] - a[0], pts[0]![1] - a[1]);
  }
  return s;
}

/** Points every `step` along a polyline. */
export function resample(input: Pt[], closed: boolean, step: number): Pt[] {
  if (!input.length) return [];
  if (!(step > 0)) return input.map((p) => [p[0], p[1]] as Pt);
  const pts = closed ? [...input, input[0]!] : input;
  const out: Pt[] = [pts[0]!];
  let carry = 0;
  for (let i = 1; i < pts.length; i++) {
    const [x0, y0] = pts[i - 1]!;
    const [x1, y1] = pts[i]!;
    const seg = Math.hypot(x1 - x0, y1 - y0);
    if (seg === 0) continue;
    let d = step - carry;
    while (d <= seg) {
      const t = d / seg;
      out.push([x0 + (x1 - x0) * t, y0 + (y1 - y0) * t]);
      d += step;
    }
    carry = seg - (d - step);
  }
  const last = pts[pts.length - 1]!;
  const tail = out[out.length - 1]!;
  if (Math.hypot(tail[0] - last[0], tail[1] - last[1]) > step * 0.3) out.push(last);
  if (closed && out.length > 2) {
    const z = out[out.length - 1]!;
    if (Math.hypot(z[0] - out[0]![0], z[1] - out[0]![1]) < step * 0.5) out.pop();
  }
  return out;
}

/**
 * Moves each point sideways by a slow and a quick wave, like a hand that
 * drifts. On a closed outline the waves fit its length exactly (`seamless`),
 * so a filled shape has no kink where the outline starts.
 */
export function wobble(
  P: Pt[],
  r: Rng,
  amp: number,
  step: number,
  { closed = false, seamless = false, shift = 0 } = {},
): Pt[] {
  const n = P.length;
  if (n < 2 || amp === 0) return P.map((p) => [p[0], p[1]] as Pt);
  let f1 = (2 * Math.PI) / uniform(r, 6, 10);
  let f2 = (2 * Math.PI) / uniform(r, 1.8, 3);
  if (seamless) {
    const L = n * step;
    f1 = (2 * Math.PI * Math.max(1, Math.round((L * f1) / (2 * Math.PI)))) / L;
    f2 = (2 * Math.PI * Math.max(1, Math.round((L * f2) / (2 * Math.PI)))) / L;
  }
  const p1 = uniform(r, 0, 6.3);
  const p2 = uniform(r, 0, 6.3);
  const dx = (r() - 0.5) * shift;
  const dy = (r() - 0.5) * shift;
  const out: Pt[] = [];
  for (let i = 0; i < n; i++) {
    const a = closed ? P[(i - 1 + n) % n]! : P[Math.max(0, i - 1)]!;
    const b = closed ? P[(i + 1) % n]! : P[Math.min(n - 1, i + 1)]!;
    const tx = b[0] - a[0];
    const ty = b[1] - a[1];
    const tl = Math.hypot(tx, ty) || 1;
    const s = i * step;
    const k = amp * (0.65 * Math.sin(s * f1 + p1) + 0.35 * Math.sin(s * f2 + p2));
    out.push([P[i]![0] - (ty / tl) * k + dx, P[i]![1] + (tx / tl) * k + dy]);
  }
  return out;
}

/** A filled outline redrawn by hand; keeps its direction, so holes stay holes. */
export function jitter(c: Contour, r: Rng, amp: number, step = 0.5): Contour {
  const P = resample(c.pts, c.closed, step);
  return {
    pts: wobble(P, r, amp, step, { closed: c.closed, seamless: c.closed }),
    closed: c.closed,
  };
}

/**
 * A line drawn by hand: it starts somewhere along a closed outline and runs
 * a little past where it began (`over`, a share of its length), and an open
 * line overshoots its ends (`ext`).
 */
export function stroke(
  c: Contour,
  r: Rng,
  amp: number,
  { step = 0.5, over = 0, ext = 0, gap = 0 } = {},
): Pt[] {
  let P = resample(c.pts, c.closed, step);
  if (P.length < 2) return P;
  if (c.closed) {
    const k = Math.floor(r() * P.length);
    P = [...P.slice(k), ...P.slice(0, k)];
    if (over) P = [...P, ...P.slice(0, Math.max(1, Math.round(P.length * over)))];
    else P = [...P, P[0]!];
    if (gap && P.length * step > 22) P = P.slice(0, P.length - gap);
  } else if (ext) {
    const grow = (a: Pt, b: Pt): Pt => {
      const d = Math.hypot(a[0] - b[0], a[1] - b[1]) || 1;
      const e = ext * uniform(r, 0.5, 1);
      return [a[0] + ((a[0] - b[0]) / d) * e, a[1] + ((a[1] - b[1]) / d) * e];
    };
    P = [grow(P[0]!, P[1]!), ...P, grow(P[P.length - 1]!, P[P.length - 2]!)];
  }
  return wobble(P, r, amp, step, { shift: amp * 0.5 });
}

/**
 * Parallel lines across a shape at `angle` degrees, `spacing` apart, kept
 * inside by the nonzero rule over all the contours (so holes stay empty).
 */
export function hatch(
  contours: Contour[],
  spacing: number,
  angle: number,
  trim = 0.25,
): [Pt, Pt][] {
  const a = (angle * Math.PI) / 180;
  const ux = Math.cos(a);
  const uy = Math.sin(a);
  // Rotate into (u, v): u along the hatch, v across it.
  const edges: [number, number, number, number][] = [];
  let vmin = Infinity;
  let vmax = -Infinity;
  for (const c of contours) {
    const n = c.pts.length;
    for (let i = 0; i < n; i++) {
      const p = c.pts[i]!;
      const q = c.pts[(i + 1) % n]!;
      const pu = p[0] * ux + p[1] * uy;
      const pv = -p[0] * uy + p[1] * ux;
      const qu = q[0] * ux + q[1] * uy;
      const qv = -q[0] * uy + q[1] * ux;
      edges.push([pu, pv, qu, qv]);
      vmin = Math.min(vmin, pv);
      vmax = Math.max(vmax, pv);
    }
  }
  const lines: [Pt, Pt][] = [];
  for (let v = vmin + spacing / 2; v < vmax; v += spacing) {
    const hits: [number, number][] = [];
    for (const [pu, pv, qu, qv] of edges) {
      if (pv <= v === qv <= v) continue;
      const t = (v - pv) / (qv - pv);
      hits.push([pu + (qu - pu) * t, qv > pv ? 1 : -1]);
    }
    hits.sort((x, y) => x[0] - y[0]);
    let wind = 0;
    let from = 0;
    for (const [u, dir] of hits) {
      const was = wind;
      wind += dir;
      if (was === 0 && wind !== 0) from = u;
      else if (was !== 0 && wind === 0) {
        const u0 = from + trim;
        const u1 = u - trim;
        if (u1 - u0 > 0.2) {
          lines.push([
            [u0 * ux - v * uy, u0 * uy + v * ux],
            [u1 * ux - v * uy, u1 * uy + v * ux],
          ]);
        }
      }
    }
  }
  return lines;
}

export function shift(c: Contour, dx: number, dy: number): Contour {
  return { pts: c.pts.map(([x, y]) => [x + dx, y + dy] as Pt), closed: c.closed };
}
