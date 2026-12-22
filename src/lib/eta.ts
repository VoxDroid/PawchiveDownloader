import type { JobSummary } from './types';

/**
 * How long a download still takes, in milliseconds. `rough` when files that
 * have not started are counted as big as the ones so far. Null while there is
 * nothing to go by: not running, or too few files done to tell.
 */
export function timeLeft(job: JobSummary): { ms: number; rough: boolean } | null {
  const s = job.stats;
  if (job.status !== 'running' || job.speed <= 0) return null;
  const waiting = s.total - s.done - s.failed - s.skipped - s.cancelled - s.active;
  const known = Math.max(0, s.totalBytes - s.bytes);
  if (waiting <= 0) return known ? { ms: (known / job.speed) * 1000, rough: false } : null;
  if (s.done < 3) return null;
  const each = s.totalBytes / (s.done + s.active);
  return { ms: ((known + waiting * each) / job.speed) * 1000, rough: true };
}
