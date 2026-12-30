import type { PdfPaper } from '../../lib/types';

const WIDTH = 1000;
const SIDE = 90;
const HEIGHTS: Record<PdfPaper, number> = { picture: 1414, a4: 1414, letter: 1294 };
const FONT =
  '"Segoe UI", Roboto, "Noto Sans", "Noto Sans CJK JP", system-ui, sans-serif, "PDL CJK", "PDL Scripts"';

/** Breaks a text into lines no wider than `room`, between words if it can. */
export function linesOf(text: string, room: number, width: (text: string) => number): string[] {
  const lines: string[] = [];
  let line = '';
  // (Japanese and Chinese have no spaces to break at: any letter will do.)
  for (const word of text.trim().match(/\S+\s*/g) ?? []) {
    if (line && width((line + word).trimEnd()) > room) {
      lines.push(line.trimEnd());
      line = '';
    }
    for (const letter of word) {
      if (line && width((line + letter).trimEnd()) > room) {
        lines.push(line);
        line = '';
      }
      line += letter;
    }
  }
  if (line.trim()) lines.push(line.trimEnd());
  return lines;
}

/**
 * Draws a title page and gives it as a picture (PNG, base64). Here and not in
 * the app: the page's fonts have the letters of every language.
 */
export function drawCover(title: string, facts: string[], paper: PdfPaper): string {
  const canvas = document.createElement('canvas');
  canvas.width = WIDTH;
  canvas.height = HEIGHTS[paper];
  const pen = canvas.getContext('2d')!;
  pen.fillStyle = '#fff';
  pen.fillRect(0, 0, WIDTH, canvas.height);
  pen.fillStyle = '#111';
  pen.textBaseline = 'top';
  const room = WIDTH - 2 * SIDE;
  let top = 300;
  pen.fillRect(SIDE, top - 60, 120, 12);
  const write = (text: string, size: number, weight: number, most: number) => {
    pen.font = `${weight} ${size}px ${FONT}`;
    const lines = linesOf(text, room, (part) => pen.measureText(part).width);
    if (lines.length > most) lines.splice(most, Infinity, '…');
    for (const line of lines) {
      pen.fillText(line, SIDE, top);
      top += size * 1.25;
    }
  };
  write(title, 72, 800, 7);
  top += 36;
  pen.fillStyle = '#444';
  for (const fact of facts) write(fact, 32, 500, 2);
  return canvas.toDataURL('image/png').split(',')[1]!;
}
