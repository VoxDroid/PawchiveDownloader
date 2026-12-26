import { api } from '../../lib/api';
import { router } from '../../ui/state/router.svelte';

/** What is on the two lists now, by key. */
export interface Marks {
  watched: Set<string>;
  favorites: Set<string>;
}

/**
 * Browse stays as it was while another page is open, and there a creator or a
 * post can be put on the watchlist or the favorites, or taken off. Tells what
 * is on them each time one comes back.
 */
export function onReturn(tell: (marks: Marks) => void): void {
  let away = false;
  $effect(() => {
    if (router.route !== 'browse') {
      away = true;
      return;
    }
    if (!away) return;
    away = false;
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
