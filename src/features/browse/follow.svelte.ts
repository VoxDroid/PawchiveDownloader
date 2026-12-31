/**
 * Watching, starring and hiding a creator from wherever they are named. What
 * would be lost with it (filters, new posts, a note) is asked about first.
 */

import { api } from '../../lib/api';
import type { Favorite, WatchEntry } from '../../lib/types';
import { watchKey, withTag } from '../../lib/urls';
import { t } from '../../ui/state/app.svelte';
import { describeError } from '../../ui/state/errors';
import { toast } from '../../ui/state/toasts.svelte';

export interface Who {
  service: string;
  creatorId: string;
  name: string;
  /** Only the posts with this tag. */
  tag?: string | null;
}

export const favoriteKeyOf = (who: Who) => `c:${watchKey(who.service, who.creatorId, who.tag)}`;

/** What is asked before something goes; null while nothing is. */
export const followPrompt = $state({ open: false, title: '', body: '' });

let answer: ((yes: boolean) => void) | null = null;

export function answerFollow(yes: boolean): void {
  followPrompt.open = false;
  answer?.(yes);
  answer = null;
}

function ask(title: string, body: string): Promise<boolean> {
  answerFollow(false);
  Object.assign(followPrompt, { open: true, title, body });
  return new Promise((resolve) => (answer = resolve));
}

const hasChoices = (e: WatchEntry) =>
  e.autoDownload || e.newPosts.length > 0 || Object.values(e.options ?? {}).some(Boolean);

/** Stops or starts watching; gives whether they are watched now. */
export async function toggleWatch(who: Who, watched: boolean): Promise<boolean> {
  const name = withTag(who.name, who.tag);
  try {
    if (!watched) {
      await api.addWatch(who.service, who.creatorId, who.name, who.tag ?? null);
      toast(t('watch.added', { name }), 'success');
      return true;
    }
    const key = watchKey(who.service, who.creatorId, who.tag);
    const entry = (await api.listWatch()).find((e) => e.key === key);
    if (entry && hasChoices(entry)) {
      if (!(await ask(t('watch.removeTitle', { name }), t('watch.removeBody')))) return true;
    }
    await api.removeWatch([key]);
    toast(t('watch.removed', { name }), 'info');
    return false;
  } catch (e) {
    toast(describeError(e), 'error');
    return watched;
  }
}

/** Stars or unstars a creator; gives whether they are a favorite now. */
export async function toggleFavorite(who: Who, favorite: boolean): Promise<boolean> {
  try {
    const { service, creatorId, tag = null } = who;
    if (!favorite) {
      await api.addFavorite({ service, creatorId, title: who.name, ...(tag ? { tag } : {}) });
      toast(t('favorites.added'), 'success');
      return true;
    }
    const key = favoriteKeyOf(who);
    const kept: Favorite | undefined = (await api.listFavorites()).find((f) => f.key === key);
    if (kept?.note) {
      const title = t('favorites.removeTitle', { count: 1 });
      if (!(await ask(title, t('favorites.removeBody')))) return true;
    }
    await api.removeFavorites([key]);
    toast(t('favorites.removed'), 'info');
    return false;
  } catch (e) {
    toast(describeError(e), 'error');
    return favorite;
  }
}

/** The keys of what is watched and starred now; empty without an answer. */
export async function followed(): Promise<{ watched: Set<string>; favorites: Set<string> }> {
  const [watch, favorites] = await Promise.all([api.listWatch(), api.listFavorites()]).catch(
    () => [[], []] as [WatchEntry[], Favorite[]],
  );
  return {
    watched: new Set(watch.map((w) => w.key)),
    favorites: new Set(favorites.map((f) => f.key)),
  };
}
