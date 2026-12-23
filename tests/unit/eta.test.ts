import { describe, expect, it } from 'vitest';
import { timeLeft } from '../../src/lib/eta';
import type { JobSummary } from '../../src/lib/types';

const job = (stats: Partial<JobSummary['stats']>, more: Partial<JobSummary> = {}) =>
  ({
    status: 'running',
    speed: 100,
    stats: {
      total: 0,
      done: 0,
      failed: 0,
      skipped: 0,
      cancelled: 0,
      active: 0,
      bytes: 0,
      totalBytes: 0,
      ...stats,
    },
    ...more,
  }) as JobSummary;

describe('timeLeft', () => {
  it('counts what is left of the files under way once none are waiting', () => {
    const last = { total: 3, done: 2, active: 1, bytes: 600, totalBytes: 1000 };
    expect(timeLeft(job(last))).toEqual({ ms: 4000, rough: false });
  });

  it('takes waiting files to be as big as the ones so far', () => {
    const half = { total: 10, done: 4, active: 1, bytes: 450, totalBytes: 500 };
    expect(timeLeft(job(half))).toEqual({ ms: 5500, rough: true });
  });

  it('says nothing with too little to go by', () => {
    expect(timeLeft(job({ total: 10, done: 2, bytes: 5, totalBytes: 9 }))).toBeNull();
    expect(timeLeft(job({ total: 1, active: 1 }))).toBeNull();
    expect(timeLeft(job({ total: 9, done: 5, bytes: 5, totalBytes: 9 }, { speed: 0 }))).toBeNull();
    expect(timeLeft(job({ total: 9, done: 5 }, { status: 'paused' }))).toBeNull();
  });
});
