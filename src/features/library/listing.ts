import { api } from '../../lib/api';
import { forgetPlaces } from '../../lib/resume';
import type { Gallery } from '../../lib/types';

/** The listing read last: there at once on the next visit. */
let kept: Gallery | null = null;

/** The last listing there is, without looking at the disk; null if none. */
export async function keptListing(): Promise<Gallery | null> {
  if (!kept) {
    // (Without one the page waits for the look at the disk, as it must.)
    const disk = await api.libraryKept().catch(() => null);
    kept ??= disk;
  }
  return kept;
}

/**
 * Looks at the disk again; after downloads (`jobs`) only where they saved. The
 * same object as before when nothing changed.
 */
export async function freshListing(jobs?: string[]): Promise<Gallery> {
  // (It can be forgotten while the disk is read.)
  const before = kept;
  const next = await api.libraryMedia(jobs, before?.revision);
  return (kept = next ?? before!);
}

/**
 * The record of downloaded files was forgotten: what the window holds of it
 * goes too. (The app removes what it keeps on disk.)
 */
export function forgetListing(): void {
  kept = null;
  forgetPlaces();
}
