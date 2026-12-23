/** A tip's words and the keys at its end: "Collapse (Ctrl+B)". */
export function splitTip(tip: string): { words: string; keys: string[] } {
  const match = /^(.*\S)\s*\(((?:(?:Ctrl|Cmd|Alt|Shift|Option)\+)+(?:\+|[^+()\s]+))\)$/su.exec(tip);
  if (!match) return { words: tip, keys: [] };
  const [, words = '', combo = ''] = match;
  // The last key can be the plus itself: Ctrl++.
  const keys = combo.endsWith('++') ? [...combo.slice(0, -2).split('+'), '+'] : combo.split('+');
  return { words, keys };
}

export type TipSide = 'top' | 'bottom' | 'left' | 'right';
interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

const GAP = 9;
const MARGIN = 8;

/**
 * Where a tip goes: on the side asked for, or the opposite one without room
 * there, kept inside the window. `arrow` is how far along its edge the tip
 * points at the element.
 */
export function placeTip(
  target: Box,
  tip: { width: number; height: number },
  view: { width: number; height: number; top: number },
  wanted: TipSide = 'top',
): { x: number; y: number; side: TipSide; arrow: number } {
  const room = {
    top: target.top - view.top,
    bottom: view.height - (target.top + target.height),
    left: target.left,
    right: view.width - (target.left + target.width),
  };
  const opposite = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' } as const;
  const upright = wanted === 'top' || wanted === 'bottom';
  const need = (upright ? tip.height : tip.width) + GAP + MARGIN;
  const side =
    room[wanted] < need && room[opposite[wanted]] > room[wanted] ? opposite[wanted] : wanted;
  const inside = (at: number, size: number, from: number, to: number) =>
    Math.max(from + MARGIN, Math.min(at, to - size - MARGIN));
  const middleX = target.left + target.width / 2;
  const middleY = target.top + target.height / 2;
  let x: number;
  let y: number;
  if (upright) {
    x = inside(middleX - tip.width / 2, tip.width, 0, view.width);
    y = side === 'top' ? target.top - GAP - tip.height : target.top + target.height + GAP;
    // With no room on either side it covers what it belongs to.
    y = inside(y, tip.height, view.top, view.height);
  } else {
    x = side === 'left' ? target.left - GAP - tip.width : target.left + target.width + GAP;
    y = inside(middleY - tip.height / 2, tip.height, view.top, view.height);
  }
  const along = upright ? middleX - x : middleY - y;
  const length = upright ? tip.width : tip.height;
  const arrow = Math.max(10, Math.min(along, length - 10));
  return { x: Math.round(x), y: Math.round(y), side, arrow: Math.round(arrow) };
}
