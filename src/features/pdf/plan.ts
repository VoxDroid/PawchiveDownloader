import type { Gallery, MediaFile, MediaPost, PdfDocument, PdfPaper } from '../../lib/types';

/** A picture of a post, and whether it becomes a page. */
export interface Page {
  file: MediaFile;
  on: boolean;
}

/** A post whose pictures can become pages, in the order chosen for them. */
export interface Draft {
  post: MediaPost;
  on: boolean;
  open: boolean;
  pages: Page[];
}

export interface Options {
  /** Everything in one PDF rather than one for each post. */
  together: boolean;
  newestFirst: boolean;
  paper: PdfPaper;
  smaller: boolean;
  titles: boolean;
  /** A new file after so many pages; 0 is never. */
  split: number;
  /** Another folder than the usual one. */
  folder: string | null;
}

export const USUAL: Options = {
  together: false,
  newestFirst: false,
  paper: 'picture',
  smaller: false,
  titles: false,
  split: 0,
  folder: null,
};

const KEY = 'pdl.pdf';

export function readOptions(): Options {
  try {
    const kept = JSON.parse(localStorage.getItem(KEY)!) as Partial<Options> | null;
    const read = { ...USUAL };
    for (const name of Object.keys(USUAL) as Array<keyof Options>) {
      // (Only what still has the kind it should have.)
      const value = kept?.[name];
      if (typeof value === (name === 'folder' ? 'string' : typeof USUAL[name]))
        Object.assign(read, { [name]: value });
    }
    if (!['picture', 'a4', 'letter'].includes(read.paper)) read.paper = USUAL.paper;
    return read;
  } catch {
    return { ...USUAL };
  }
}

export function keepOptions(options: Options): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(options));
  } catch {
    // Only a convenience.
  }
}

/** The day a post is sorted by: when it was posted, or else saved. */
export const dayOf = (post: MediaPost) => post.posted ?? post.at;

/**
 * By the day they were posted. Where one does not tell it, their numbers do
 * better than when they were saved: a creator is downloaded newest first.
 */
function oldestFirst(posts: MediaPost[]): MediaPost[] {
  const dated = posts.every((p) => p.posted !== null);
  const numbered = posts.every((p) => /^\d+$/.test(p.postId));
  const day = (p: MediaPost) => (dated ? dayOf(p) : numbered ? 0 : p.at);
  return posts.sort(
    (a, b) => day(a) - day(b) || a.postId.localeCompare(b.postId, 'en', { numeric: true }),
  );
}

/** The posts of a creator that have pictures, oldest first. */
export function draftsOf(gallery: Gallery, creator: string, post: string | null): Draft[] {
  return oldestFirst(gallery.posts.filter((p) => p.creatorKey === creator))
    .map((p) => ({
      post: p,
      on: post === null || p.key === post,
      open: p.key === post,
      pages: p.files.filter((f) => f.kind === 'image').map((file) => ({ file, on: true })),
    }))
    .filter((d) => d.pages.length > 0);
}

/** Picks and order as they were before, for the posts and pictures still there. */
export function putBack(drafts: Draft[], before: Draft[]): Draft[] {
  const old = new Map(before.map((d) => [d.post.key, d]));
  return drafts.map((draft) => {
    const was = old.get(draft.post.key);
    if (!was) return draft;
    const place = new Map(was.pages.map((p, i) => [p.file.path, { i, on: p.on }]));
    const at = (p: Page) => place.get(p.file.path)?.i ?? was.pages.length;
    const pages = draft.pages
      .map((p) => ({ ...p, on: place.get(p.file.path)?.on ?? true }))
      .sort((a, b) => at(a) - at(b));
    return { ...draft, on: was.on, open: was.open, pages };
  });
}

/** The drafts something is taken from. */
export const chosen = (drafts: Draft[]) => drafts.filter((d) => d.on && d.pages.some((p) => p.on));

/** How much it will be. A strip on paper takes more pages than counted here. */
export function sums(drafts: Draft[], options: Options) {
  let pictures = 0;
  let bytes = 0;
  let pages = 0;
  let files = 0;
  let inFile = 0;
  for (const draft of chosen(drafts)) {
    if (!options.together) inFile = 0;
    let first = true;
    for (const page of draft.pages) {
      if (!page.on) continue;
      // (The app starts the next file the same way.)
      if (inFile === 0 || (options.split && inFile >= options.split)) {
        files += 1;
        inFile = 0;
      }
      const count = first && options.titles ? 2 : 1;
      first = false;
      pictures += 1;
      bytes += page.file.size;
      pages += count;
      inFile += count;
    }
  }
  return { pictures, bytes, pages, files };
}

/**
 * What the app is asked to make. `cover` draws the title page of a post; there
 * can be many, so the window gets a moment between them.
 */
export async function documentsOf(
  drafts: Draft[],
  options: Options,
  cover: (draft: Draft) => string,
): Promise<PdfDocument[]> {
  const parts: Array<{ post: MediaPost; chapter: PdfDocument['chapters'][number] }> = [];
  for (const [n, draft] of chosen(drafts).entries()) {
    if (options.titles && n % 8 === 0) await new Promise((done) => setTimeout(done));
    parts.push({
      post: draft.post,
      chapter: {
        title: draft.post.title,
        cover: options.titles ? cover(draft) : undefined,
        files: draft.pages.filter((p) => p.on).map((p) => p.file.hash),
      },
    });
  }
  const named = (title: string, post: MediaPost, chapters: PdfDocument['chapters']) => ({
    name: [post.creatorName, title].filter(Boolean).join(' - '),
    title: title || post.creatorName,
    author: post.creatorName,
    chapters,
  });
  if (!options.together) return parts.map((p) => named(p.post.title, p.post, [p.chapter]));
  const { post } = parts[0]!;
  const title = parts.length === 1 ? post.title : '';
  return [
    named(
      title,
      post,
      parts.map((p) => p.chapter),
    ),
  ];
}

/** Moves a page to another place. */
export function movePage(pages: Page[], from: number, to: number): void {
  pages.splice(to, 0, ...pages.splice(from, 1));
}

/** Where the app saves PDFs unless told otherwise. */
export const usualFolder = (downloads: string) =>
  downloads.replace(/[\\/]+$/, '') + (downloads.includes('\\') ? '\\PDF' : '/PDF');
