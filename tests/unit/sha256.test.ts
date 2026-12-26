import { createHash } from 'node:crypto';
import { expect, test } from 'vitest';
import { sha256 } from '../../src/lib/sha256';

const data = (size: number) => Uint8Array.from({ length: size }, (_, i) => (i * 131 + size) & 255);

test('the fingerprint is that of any other program, whatever the size', async () => {
  // Around the ends of a block, of the last block, and of a piece.
  const piece = 4 * 1024 * 1024;
  for (const size of [0, 1, 55, 56, 63, 64, 65, 119, 120, 1000, piece, piece + 60]) {
    const bytes = data(size);
    const right = createHash('sha256').update(bytes).digest('hex');
    expect(await sha256(new Blob([bytes])), String(size)).toBe(right);
  }
});

test('it says how far it is and can be stopped', async () => {
  const blob = new Blob([data(9 * 1024 * 1024)]);
  const parts: number[] = [];
  await sha256(blob, (part) => (parts.push(part), true));
  expect(parts).toEqual([4 / 9, 8 / 9, 1]);
  let heard = 0;
  expect(await sha256(blob, () => ++heard < 2)).toBeNull();
  expect(heard).toBe(2);
});
