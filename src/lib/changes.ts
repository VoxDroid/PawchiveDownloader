import type { Post, PostFile } from './types';
import { htmlToText } from './text';

export interface Line {
  kind: 'same' | 'gone' | 'new';
  text: string;
}

export interface Changes {
  /** Files today's post does not have, or only a preview of. */
  gone: PostFile[];
  /** Files the older version did not have. */
  added: PostFile[];
  title: boolean;
  /** The lines of both texts; empty when the text is the same. */
  text: Line[];
}

const mark = (file: PostFile) => (file.previewOnly ? 'preview:' : '') + (file.hash ?? file.path);

/** What is different between an older version of a post and today's. */
export function changesOf(older: Post, now: Post): Changes {
  // (A file that is there in full is no loss as a preview.)
  const without = (files: PostFile[], other: PostFile[]) => {
    const there = new Set(other.flatMap((f) => [mark(f), mark({ ...f, previewOnly: true })]));
    return files.filter((f) => !there.has(mark(f)));
  };
  const before = htmlToText(older.contentHtml);
  const after = htmlToText(now.contentHtml);
  return {
    gone: without(older.files, now.files),
    added: without(now.files, older.files),
    title: older.title !== now.title,
    text: before === after ? [] : compareLines(before.split('\n'), after.split('\n')),
  };
}

/** More pairs of lines than this are not compared one by one. */
const MOST = 4_000_000;

/** Both texts as one, each line said to be in both, gone or new. */
export function compareLines(before: string[], after: string[]): Line[] {
  const same = (text: string): Line => ({ kind: 'same', text });
  const gone = (text: string): Line => ({ kind: 'gone', text });
  const fresh = (text: string): Line => ({ kind: 'new', text });

  let start = 0;
  while (start < before.length && start < after.length && before[start] === after[start]) start++;
  let end = 0;
  while (
    end < before.length - start &&
    end < after.length - start &&
    before[before.length - 1 - end] === after[after.length - 1 - end]
  )
    end++;
  const a = before.slice(start, before.length - end);
  const b = after.slice(start, after.length - end);

  const middle: Line[] = [];
  if (a.length * b.length > MOST) {
    middle.push(...a.map(gone), ...b.map(fresh));
  } else {
    // The most lines both have in the same order, from each place on.
    const width = b.length + 1;
    const most = new Uint32Array((a.length + 1) * width);
    const at = (i: number, j: number) => most[i * width + j] as number;
    for (let i = a.length - 1; i >= 0; i--)
      for (let j = b.length - 1; j >= 0; j--)
        most[i * width + j] =
          a[i] === b[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
    let i = 0;
    let j = 0;
    while (i < a.length || j < b.length) {
      if (i < a.length && j < b.length && a[i] === b[j]) {
        middle.push(same(a[i] as string));
        i++;
        j++;
      } else if (j === b.length || (i < a.length && at(i + 1, j) >= at(i, j + 1))) {
        middle.push(gone(a[i++] as string));
      } else {
        middle.push(fresh(b[j++] as string));
      }
    }
  }
  return [
    ...before.slice(0, start).map(same),
    ...middle,
    ...before.slice(before.length - end).map(same),
  ];
}
