/** What of the loaded posts a list shows: nothing of it asks the site. */

import type { Post } from '../../lib/types';

export interface ViewFilter {
  title: string;
  from: string;
  to: string;
  onlyFiles: boolean;
  hideDownloaded: boolean;
}

export const noFilter = (): ViewFilter => ({
  title: '',
  from: '',
  to: '',
  onlyFiles: false,
  hideDownloaded: false,
});

/** How many of its parts narrow the list. */
export const activeCount = (f: ViewFilter): number =>
  [f.from || f.to, f.onlyFiles, f.hideDownloaded, f.title.trim()].filter(Boolean).length;

/** `downloaded` holds the ids of the posts saved already. */
export function passes(f: ViewFilter, post: Post, downloaded: ReadonlySet<string>): boolean {
  const date = (post.published ?? '').slice(0, 10);
  if (f.from && date && date < f.from) return false;
  if (f.to && date && date > f.to) return false;
  if (f.onlyFiles && post.files.length === 0) return false;
  if (f.hideDownloaded && downloaded.has(post.id)) return false;
  const needle = f.title.trim().toLowerCase();
  return !needle || post.title.toLowerCase().includes(needle) || post.id.includes(needle);
}
