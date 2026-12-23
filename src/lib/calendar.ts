/**
 * Days as `YYYY-MM-DD`, the way the date filters keep them. The arithmetic is
 * done in UTC, so no change of the clocks can skip or repeat a day.
 */
const at = (day: string) => new Date(`${day}T00:00:00Z`);
const iso = (date: Date) => date.toISOString().slice(0, 10);

/** Today where the computer is. */
export function today(now = new Date()): string {
  const two = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

export function addDays(day: string, n: number): string {
  const date = at(day);
  date.setUTCDate(date.getUTCDate() + n);
  return iso(date);
}

/** The same day some months later, or that month's last: 31 May, 30 June. */
export function addMonths(day: string, n: number): string {
  const date = at(day);
  const wanted = date.getUTCDate();
  date.setUTCDate(1);
  date.setUTCMonth(date.getUTCMonth() + n);
  const last = new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)).getUTCDate();
  date.setUTCDate(Math.min(wanted, last));
  return iso(date);
}

/** Keeps a day between two others, either of which may be missing. */
export function within(day: string, min = '', max = ''): string {
  if (min && day < min) return min;
  return max && day > max ? max : day;
}

/** The day a week starts with here: 1 is Monday, 7 is Sunday. */
export function firstWeekday(locale: string): number {
  // Newer engines have the function, older ones the property, others neither.
  type Week = { firstDay: number };
  const known = new Intl.Locale(locale) as { getWeekInfo?: () => Week; weekInfo?: Week };
  return (known.getWeekInfo?.() ?? known.weekInfo)?.firstDay ?? 1;
}

/** Six weeks that hold the day's month, from the first day of a week. */
export function monthDays(day: string, weekStart: number): string[] {
  const first = `${day.slice(0, 7)}-01`;
  const before = (at(first).getUTCDay() - (weekStart % 7) + 7) % 7;
  return Array.from({ length: 42 }, (_, i) => addDays(first, i - before));
}

/** Writes a day in the person's language. */
export function writeDay(
  day: string,
  locale: string,
  options: Intl.DateTimeFormatOptions = { dateStyle: 'medium' },
): string {
  return new Intl.DateTimeFormat(locale, { ...options, timeZone: 'UTC' }).format(at(day));
}
