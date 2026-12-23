/** Colors to pick from, as `#rrggbb`. */

/** A color of the wheel: `hue` in degrees, the others from 0 to 1. */
export function fromHsl(hue: number, saturation: number, lightness: number): string {
  const strength = saturation * Math.min(lightness, 1 - lightness);
  const part = (n: number) => {
    const k = (n + hue / 30) % 12;
    const value = lightness - strength * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return Math.round(value * 255)
      .toString(16)
      .padStart(2, '0');
  };
  return `#${part(0)}${part(8)}${part(4)}`;
}

/** What was typed as a color, or null: `#AABBCC`, `aabbcc` or `#abc`. */
export function readColor(text: string): string | null {
  const hex = /^#?([0-9a-f]{6}|[0-9a-f]{3})$/i.exec(text.trim())?.[1]?.toLowerCase();
  if (!hex) return null;
  return `#${hex.length === 3 ? [...hex].map((c) => c + c).join('') : hex}`;
}

/** Rows of light to dark, each once around the wheel. */
export const PALETTE: readonly (readonly string[])[] = [0.82, 0.7, 0.6, 0.5, 0.38].map((light) =>
  Array.from({ length: 12 }, (_, i) => fromHsl(i * 30, 0.85, light)),
);
