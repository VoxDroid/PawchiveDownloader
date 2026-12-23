import type { JobSummary } from './types';

/**
 * The job list comes as a whole several times a second. Jobs that did not
 * change stay the objects they were, so a list of thousands only redraws what
 * is new.
 */
export function jobRefresher(): (shown: JobSummary[], next: JobSummary[]) => JobSummary[] {
  let texts = new Map<string, string>();
  return (shown, next) => {
    const have = new Map(shown.map((job) => [job.id, job]));
    const before = texts;
    texts = new Map(next.map((job) => [job.id, JSON.stringify(job)]));
    return next.map((job) =>
      before.get(job.id) === texts.get(job.id) ? (have.get(job.id) ?? job) : job,
    );
  };
}
