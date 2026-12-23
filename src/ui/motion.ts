/**
 * The app's movement: things arrive quickly, go a touch too far and settle,
 * as if they had weight. `--spring` in theme.css is the same curve for CSS.
 */
export function spring(t: number): number {
  if (t >= 1) return 1;
  return 1 - Math.exp(-6.2 * t) * Math.cos(5.4 * t);
}
