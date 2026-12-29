import { api } from '../../lib/api';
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
  const next = await api.libraryMedia(jobs, kept?.revision);
  return (kept = next ?? kept!);
}
