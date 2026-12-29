import type { IconName } from '../icons';

export type Route =
  | 'browse'
  | 'downloads'
  | 'library'
  | 'history'
  | 'watchlist'
  | 'favorites'
  | 'stats'
  | 'tools'
  | 'logs'
  | 'settings'
  | 'help'
  | 'about';

export const ROUTES: Array<{
  id: Route;
  icon: IconName;
  group: 'main' | 'library' | 'app';
}> = [
  { id: 'browse', icon: 'compass', group: 'main' },
  { id: 'downloads', icon: 'queue', group: 'main' },
  { id: 'library', icon: 'thumbnails', group: 'library' },
  { id: 'history', icon: 'history', group: 'library' },
  { id: 'watchlist', icon: 'eye', group: 'library' },
  { id: 'favorites', icon: 'starOutline', group: 'library' },
  { id: 'stats', icon: 'database', group: 'library' },
  { id: 'tools', icon: 'tools', group: 'library' },
  { id: 'logs', icon: 'logs', group: 'app' },
  { id: 'settings', icon: 'settings', group: 'app' },
  { id: 'help', icon: 'book', group: 'app' },
  { id: 'about', icon: 'info', group: 'app' },
];

function fromHash(): Route {
  const id = location.hash.replace('#', '').split('/')[0] as Route;
  return ROUTES.some((r) => r.id === id) ? id : 'browse';
}

const sectionOf = () => location.hash.split('/')[1] ?? '';

export const router = $state({ route: fromHash() as Route, section: sectionOf() });

/** `replace` takes the place of the current history entry (an open sheet). */
export function go(route: Route, section = '', replace = false): void {
  const hash = section ? `#${route}/${section}` : `#${route}`;
  if (replace) history.replaceState(null, '', hash);
  // The app starts on Browse without a hash: that is the same page.
  else if ((location.hash || '#browse') !== hash) history.pushState(null, '', hash);
  router.route = route;
  router.section = section;
}

window.addEventListener('popstate', () => {
  router.route = fromHash();
  router.section = sectionOf();
});

declare global {
  interface Window {
    /** Android's Back button asks this first; true when the page went back itself. */
    pdlBack?: () => boolean;
  }
}

/** What Browse should show; set by links, history, favorites and the watchlist. */
export const browse = $state({ input: '', nonce: 0 });

export function openLink(url: string): void {
  browse.input = url;
  browse.nonce += 1;
  go('browse');
}

/** What "Show in Library" asked for; the Library takes it once. */
export const libraryAsked = { creator: null as string | null, post: null as string | null };

/** The Library with what there is of a creator, at one of their posts if given. */
export function openLibrary(
  service: string,
  creatorId: string,
  postId: string | null = null,
): void {
  const creator = `${service}:${creatorId}`;
  Object.assign(libraryAsked, { creator, post: postId && `${creator}:${postId}` });
  go('library');
}
