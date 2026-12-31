/**
 * Asks before a very large download. Sites give no file sizes, so most often
 * only a number of files, posts or creators can be told.
 */
import { app } from './app.svelte';

export interface JobSize {
  files?: number;
  /** (Null where the site does not say.) */
  posts?: number | null;
  /** Whole creators, each with everything they posted. */
  creators?: number;
  /** Known only for what was downloaded before. */
  bytes?: number;
}

/** What counts as very large: any one of these. */
export const LARGE = { files: 500, posts: 500, creators: 10, bytes: 5 * 1024 ** 3 } as const;

export function isLarge(size: JobSize): boolean {
  return (Object.keys(LARGE) as Array<keyof JobSize>).some((k) => (size[k] ?? 0) >= LARGE[k]);
}

export const largeJob = $state({ size: null as JobSize | null });

let resolver: ((go: boolean) => void) | null = null;

/** True to go on: the download is not large, or the question is off or answered. */
export function confirmLarge(size: JobSize): Promise<boolean> {
  if (!app.settings.confirmLargeJobs || !isLarge(size)) return Promise.resolve(true);
  resolver?.(false);
  largeJob.size = size;
  return new Promise((resolve) => (resolver = resolve));
}

export function answerLarge(go: boolean): void {
  largeJob.size = null;
  resolver?.(go);
  resolver = null;
}
