/**
 * The SHA-256 of a file of any size, read piece by piece: the browser's own
 * digest wants the whole file in memory, which a long video does not fit in.
 */

const primes: number[] = [];
for (let n = 2; primes.length < 64; n++) if (primes.every((p) => n % p)) primes.push(n);
/** The first 32 bits behind the point of a root. */
const bits = (root: number) => ((root % 1) * 2 ** 32) | 0;
const K = Int32Array.from(primes, (p) => bits(Math.cbrt(p)));
const START = Int32Array.from(primes.slice(0, 8), (p) => bits(Math.sqrt(p)));

const PIECE = 4 * 1024 * 1024;

/** Mixes whole 64 byte blocks into `h`. */
function mix(h: Int32Array, bytes: Uint8Array): void {
  const w = new Int32Array(64);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let [a, b, c, d, e, f, g, i] = h as unknown as [
    number,
    number,
    number,
    number,
    number,
    number,
    number,
    number,
  ];
  for (let at = 0; at < bytes.length; at += 64) {
    for (let n = 0; n < 16; n++) w[n] = view.getInt32(at + n * 4);
    for (let n = 16; n < 64; n++) {
      const x = w[n - 15]!;
      const y = w[n - 2]!;
      const s0 = ((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3);
      const s1 = ((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10);
      w[n] = (w[n - 16]! + s0 + w[n - 7]! + s1) | 0;
    }
    const before = [a, b, c, d, e, f, g, i] as const;
    for (let n = 0; n < 64; n++) {
      const s1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const t1 = (i + s1 + ((e & f) ^ (~e & g)) + K[n]! + w[n]!) | 0;
      const s0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const t2 = (s0 + ((a & b) ^ (a & c) ^ (b & c))) | 0;
      i = g;
      g = f;
      f = e;
      e = (d + t1) | 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) | 0;
    }
    a = (a + before[0]) | 0;
    b = (b + before[1]) | 0;
    c = (c + before[2]) | 0;
    d = (d + before[3]) | 0;
    e = (e + before[4]) | 0;
    f = (f + before[5]) | 0;
    g = (g + before[6]) | 0;
    i = (i + before[7]) | 0;
  }
  h.set([a, b, c, d, e, f, g, i]);
}

/** `onpart` hears how much is read (0 to 1) and stops it by returning false. */
export async function sha256(
  file: Blob,
  onpart: (part: number) => boolean = () => true,
): Promise<string | null> {
  const h = START.slice();
  let rest = new Uint8Array(0);
  for (let at = 0; at < file.size; at += PIECE) {
    const piece = new Uint8Array(await file.slice(at, at + PIECE).arrayBuffer());
    const whole = piece.length - (piece.length % 64);
    mix(h, piece.subarray(0, whole));
    rest = piece.slice(whole);
    if (!onpart(Math.min(1, (at + PIECE) / file.size))) return null;
  }
  // What is left, a single 1 bit, zeros, and the length in bits.
  const end = new Uint8Array(rest.length < 56 ? 64 : 128);
  end.set(rest);
  end[rest.length] = 0x80;
  new DataView(end.buffer).setBigUint64(end.length - 8, BigInt(file.size) * 8n);
  mix(h, end);
  return Array.from(h, (n) => (n >>> 0).toString(16).padStart(8, '0')).join('');
}
