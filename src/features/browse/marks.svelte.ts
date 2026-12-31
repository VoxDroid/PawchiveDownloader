import { untrack } from 'svelte';
import { api } from '../../lib/api';
import type { Post } from '../../lib/types';
import { app } from '../../ui/state/app.svelte';
import { router } from '../../ui/state/router.svelte';

/** What is on the two lists now, by key. */
export interface Marks {
  watched: Set<string>;
  favorites: Set<string>;
}

/**
 * Browse stays as it was while another page is open, and there a creator or a
 * post can be put on the watchlist or the favorites, or taken off. So can the
 * browser extension, at any time. Tells what is on them each time one comes
 * back, and when the extension changed something.
 */
export function onListsChange(tell: (marks: Marks) => void): void {
  let away = false;
  let seen = untrack(() => app.listsChanged);
  $effect(() => {
    const changes = app.listsChanged;
    if (router.route !== 'browse') {
      away = true;
      return;
    }
    if (!away && changes === seen) return;
    away = false;
    seen = changes;
    void Promise.all([api.listWatch(), api.listFavorites()])
      .then(([watch, favorites]) =>
        tell({
          watched: new Set(watch.map((w) => w.key)),
          favorites: new Set(favorites.map((f) => f.key)),
        }),
      )
      // (They stay as they were then.)
      .catch(() => undefined);
  });
}

/**
 * The marks of posts and files on a page that stays loaded get old: calls
 * `ask` when the page comes back on top, and when a download ends while it
 * is there.
 */
export function onStale(shown: () => boolean, ask: () => void): void {
  // (Read only for the page on top: there can be thousands of jobs.)
  const ended = $derived(
    app.jobs
      .filter((j) => j.status === 'done' || j.status === 'failed' || j.status === 'cancelled')
      .map((j) => `${j.id}:${j.finishedAt}`)
      .join(','),
  );
  let before: string | null = null;
  let away = false;
  $effect(() => {
    if (!shown()) {
      away = true;
      return;
    }
    const now = ended;
    if (away || (before !== null && now !== before)) untrack(ask);
    away = false;
    before = now;
  });
}

/**
 * Asks what is downloaded and opened of these posts now. The answer brings a
 * list's two sets, by post id, up to date; null when there is nothing to ask
 * or no answer, and the marks stay as they are.
 */
export async function marksOf(posts: Post[]) {
  if (!posts.length) return null;
  const keyOf = (p: Post) => `${p.service}:${p.creatorId}:${p.id}`;
  const marks = await api.postMarks(posts.map(keyOf), []).catch(() => null);
  if (!marks) return null;
  const ids = (keys: string[]) => {
    const have = new Set(keys);
    return posts.filter((p) => have.has(keyOf(p))).map((p) => p.id);
  };
  return {
    /** A file can be gone by now, so these posts can lose the mark, too. */
    downloaded(before: Set<string>): Set<string> {
      const next = new Set(before);
      for (const p of posts) next.delete(p.id);
      for (const id of ids(marks.downloaded)) next.add(id);
      return next;
    },
    opened: (before: Set<string>): Set<string> => new Set([...before, ...ids(marks.seen)]),
  };
}
