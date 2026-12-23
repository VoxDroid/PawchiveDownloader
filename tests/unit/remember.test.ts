import { afterEach, describe, expect, it, vi } from 'vitest';
import { keep, kept } from '../../src/lib/remember';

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

  it('still work where nothing can be kept', () => {
    const refuse = () => {
      throw new Error('denied');
    };
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(refuse);
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse);
    expect(() => keep('test.fold', true)).not.toThrow();
    expect(kept('test.fold', false)).toBe(false);
  });
});
