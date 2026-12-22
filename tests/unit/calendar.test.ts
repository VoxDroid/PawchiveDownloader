import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  addDays,
  addMonths,
  firstWeekday,
  monthDays,
  today,
  within,
  writeDay,
} from '../../src/lib/calendar';

describe('the calendar', () => {
  afterEach(() => vi.restoreAllMocks());

  it('knows today by the local clock', () => {
    expect(today(new Date(2026, 0, 5, 23, 59))).toBe('2026-01-05');
    expect(today()).toMatch(/^\d{4}-\d\d-\d\d$/);
  });

  it('counts days and months across their ends', () => {
    expect(addDays('2026-03-01', -1)).toBe('2026-02-28');
    expect(addDays('2024-02-28', 1)).toBe('2024-02-29');
    expect(addMonths('2026-05-31', 1)).toBe('2026-06-30');
    expect(addMonths('2024-02-29', -12)).toBe('2023-02-28');
    expect(addMonths('2026-01-15', -1)).toBe('2025-12-15');
  });

  it('keeps a day between the first and the last', () => {
    expect(within('2026-05-05')).toBe('2026-05-05');
    expect(within('2026-05-05', '2026-05-06')).toBe('2026-05-06');
    expect(within('2026-05-05', '', '2026-05-04')).toBe('2026-05-04');
    expect(within('2026-05-05', '2026-05-01', '2026-05-09')).toBe('2026-05-05');
  });

  it('starts the week as people do there, in every engine', () => {
    const stub = (info: object) =>
      vi.spyOn(Intl, 'Locale').mockImplementation(function () {
        return info as Intl.Locale;
      } as never);
    stub({ getWeekInfo: () => ({ firstDay: 7 }) });
    expect(firstWeekday('en')).toBe(7);
    stub({ weekInfo: { firstDay: 6 } });
    expect(firstWeekday('ar')).toBe(6);
    stub({});
    expect(firstWeekday('de')).toBe(1);
  });

  it('shows six whole weeks around the month', () => {
    // February 2026 starts on a Sunday.
    expect(monthDays('2026-02-14', 7)[0]).toBe('2026-02-01');
    const monday = monthDays('2026-02-14', 1);
    expect(monday).toHaveLength(42);
    expect(monday[0]).toBe('2026-01-26');
    expect(monday[41]).toBe('2026-03-08');
  });

  it('writes a day in the language, whatever the time zone', () => {
    expect(writeDay('2026-02-14', 'en-US')).toBe('Feb 14, 2026');
    expect(writeDay('2026-02-14', 'de', { month: 'long' })).toBe('Februar');
  });
});
