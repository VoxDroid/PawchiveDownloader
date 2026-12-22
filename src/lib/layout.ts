import type { Settings } from './types';

/**
 * The layouts in Settings. A layout only says which parts of the window are
 * there and how posts are shown; every feature is in all of them.
 */
export type LayoutParts = Pick<Settings, 'sideMenu' | 'detailsPanel' | 'downloadList' | 'postView'>;

export type Preset = 'simple' | 'standard' | 'power' | 'gallery';

export const PRESETS: Readonly<Record<Preset, Readonly<LayoutParts>>> = Object.freeze({
  simple: { sideMenu: false, detailsPanel: false, downloadList: false, postView: 'grid' },
  standard: { sideMenu: true, detailsPanel: true, downloadList: false, postView: 'list' },
  power: { sideMenu: true, detailsPanel: true, downloadList: true, postView: 'table' },
  gallery: { sideMenu: true, detailsPanel: false, downloadList: false, postView: 'grid' },
});

export const PRESET_NAMES = Object.keys(PRESETS) as Preset[];

const PARTS = ['sideMenu', 'detailsPanel', 'downloadList', 'postView'] as const;

/** The preset these parts make up, or null for a mix of one's own. */
export function presetOf(parts: LayoutParts): Preset | null {
  return (
    PRESET_NAMES.find((name) => PARTS.every((part) => PRESETS[name][part] === parts[part])) ?? null
  );
}

export type SortKey = 'title' | 'published' | 'files';
export interface Sort {
  key: SortKey;
  down: boolean;
}

/** A click on a column: first its natural order, then the other way, then off. */
export function nextSort(now: Sort | null, key: SortKey): Sort | null {
  const first = key !== 'title';
  if (now?.key !== key) return { key, down: first };
  return now.down === first ? { key, down: !first } : null;
}

export function sortPosts<T extends { title: string; published: string | null; files: unknown[] }>(
  posts: readonly T[],
  sort: Sort | null,
  locale?: string,
): T[] {
  if (!sort) return [...posts];
  const names = new Intl.Collator(locale, { numeric: true, sensitivity: 'base' });
  const by: Record<SortKey, (a: T, b: T) => number> = {
    title: (a, b) => names.compare(a.title, b.title),
    published: (a, b) => (a.published ?? '').localeCompare(b.published ?? ''),
    files: (a, b) => a.files.length - b.files.length,
  };
  const order = by[sort.key];
  return [...posts].sort((a, b) => (sort.down ? order(b, a) : order(a, b)));
}

/** How many pictures fit side by side: at least three, about 170px each. */
export function gridColumns(width: number): number {
  return Math.max(3, Math.floor(width / 170));
}

export function chunk<T>(items: readonly T[], size: number): T[][] {
  const rows: T[][] = [];
  for (let i = 0; i < items.length; i += size) rows.push(items.slice(i, i + size));
  return rows;
}
