import { afterEach, describe, expect, it, vi } from 'vitest';
import { keep, keepChoice, kept, keptChoice } from '../../src/lib/remember';

describe('small choices kept on this computer', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    localStorage.clear();
  });

  it('start as told and come back as left', () => {
    expect(kept('test.fold', true)).toBe(true);
    keep('test.fold', false);
    expect(kept('test.fold', true)).toBe(false);
    keep('test.fold', true);
    expect(kept('test.fold', false)).toBe(true);
  });

  it('come back as chosen among several, unless that is gone', () => {
    const among = ['all', 'kemono'] as const;
    expect(keptChoice('test.site', among, 'all')).toBe('all');
    keepChoice('test.site', 'kemono');
    expect(keptChoice('test.site', among, 'all')).toBe('kemono');
    keepChoice('test.site', 'gone');
    expect(keptChoice('test.site', among, 'all')).toBe('all');
  });

  it('still work where nothing can be kept', () => {
    const refuse = () => {
      throw new Error('denied');
    };
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(refuse);
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse);
    expect(() => keep('test.fold', true)).not.toThrow();
    expect(kept('test.fold', false)).toBe(false);
    expect(() => keepChoice('test.site', 'all')).not.toThrow();
    expect(keptChoice('test.site', ['all', 'x'], 'x')).toBe('x');
  });
});
