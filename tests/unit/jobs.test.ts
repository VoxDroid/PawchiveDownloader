import { describe, expect, it } from 'vitest';
import { jobRefresher } from '../../src/lib/jobs';
import type { JobSummary } from '../../src/lib/types';

const job = (id: string, speed = 0) => ({ id, speed }) as JobSummary;

describe('the job list', () => {
  it('keeps the jobs that did not change as they are', () => {
    const refreshed = jobRefresher();
    const first = refreshed([], [job('a'), job('b')]);
    const next = refreshed(first, [job('b', 5), job('a'), job('c')]);
    expect(next).toEqual([job('b', 5), job('a'), job('c')]);
    expect(next[1]).toBe(first[0]);
    expect(next[0]).not.toBe(first[1]);
  });

  it('takes a job anew that is not shown any more', () => {
    const refreshed = jobRefresher();
    refreshed([], [job('a')]);
    expect(refreshed([], [job('a')])).toEqual([job('a')]);
  });
});
