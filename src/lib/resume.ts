/**
 * Where long videos and comics were left, and how videos and the slideshow are
 * played. Kept on this computer; without it everything still works.
 */

/** A video this long (seconds) goes on where it was left. */
export const LONG_VIDEO = 120;
/** A post with so many pictures is read like a comic. */
export const COMIC = 8;
/** So many places are kept; the oldest go first. */
const MOST = 300;

function read(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? 'null');
  } catch {
    return null;
  }
}

function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Only a convenience.
  }
}

/** Places by what they are in, the last one noted at the end. */
function places<T>(key: string): Array<[string, T]> {
  const list = read(key);
  return Array.isArray(list) ? (list as Array<[string, T]>) : [];
}

function note<T>(key: string, id: string, place: T | null): void {
  const others = places<T>(key).filter(([other]) => other !== id);
  if (place !== null) others.push([id, place]);
  write(key, others.slice(-MOST));
}

const find = <T>(key: string, id: string) => places<T>(key).find(([other]) => other === id)?.[1];

const VIDEOS = 'pdl.library.videos';
const COMICS = 'pdl.library.comics';

/** The second a video was left at. */
export const videoPlace = (hash: string) => find<number>(VIDEOS, hash);

/**
 * Notes how far a video is. Of a short one, one barely begun or all but over
 * there is nothing to go on with.
 */
export function noteVideo(hash: string, at: number, length: number): void {
  if (!(length >= LONG_VIDEO)) return;
  const over = at >= length - Math.max(15, length * 0.03);
  note(VIDEOS, hash, at >= 10 && !over ? Math.floor(at) : null);
}

/** The pictures (their paths) comics were left at, by their posts. */
export const comicPlaces = () => new Map(places<string>(COMICS));

/**
 * Notes the picture on show, `at` of `of` in its post. The first one keeps the
 * place there was (it is only the way in); the last one ends it.
 */
export function noteComic(post: string, path: string, at: number, of: number): void {
  if (of < COMIC || at <= 0) return;
  note(COMICS, post, at < of - 1 ? path : null);
}

/**
 * Forgets where videos and comics were left, with the record of the files: the
 * places name posts and paths. How they are played stays.
 */
export function forgetPlaces(): void {
  write(VIDEOS, []);
  write(COMICS, []);
}

/** How videos are played, for the next one. */
export interface Playing {
  volume: number;
  muted: boolean;
  speed: number;
}

const PLAYING = 'pdl.library.playing';

export function readPlaying(): Playing {
  const { volume, muted, speed } = (read(PLAYING) ?? {}) as Partial<Playing>;
  return {
    volume: typeof volume === 'number' && volume >= 0 && volume <= 1 ? volume : 1,
    muted: muted === true,
    speed: typeof speed === 'number' && speed >= 0.25 && speed <= 4 ? speed : 1,
  };
}

export const notePlaying = (playing: Playing) => write(PLAYING, playing);

/** The seconds a picture can stay in the slideshow. */
export const SLIDE_SECONDS = [2, 4, 8, 15] as const;

export interface Slides {
  seconds: (typeof SLIDE_SECONDS)[number];
  shuffle: boolean;
}

const SLIDES = 'pdl.library.slides';

export function readSlides(): Slides {
  const { seconds, shuffle } = (read(SLIDES) ?? {}) as Partial<Slides>;
  return {
    seconds: SLIDE_SECONDS.find((s) => s === seconds) ?? 4,
    shuffle: shuffle === true,
  };
}

export const noteSlides = (slides: Slides) => write(SLIDES, slides);

/**
 * The next picture of a shuffled slideshow of `count`, taken from `bag`: each
 * comes once before any comes again, and never twice in a row.
 */
export function drawn(bag: number[], count: number, now: number): number {
  // (The list can have changed since the bag was filled.)
  let next = bag.pop();
  while (next !== undefined && (next >= count || next === now)) next = bag.pop();
  if (next !== undefined) return next;
  for (let i = 0; i < count; i += 1) if (i !== now) bag.push(i);
  for (let i = bag.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [bag[i], bag[j]] = [bag[j]!, bag[i]!];
  }
  return bag.pop() ?? now;
}
