/** Small choices about the interface, kept on this computer. */
export function kept(key: string, otherwise: boolean): boolean {
  try {
    const value = localStorage.getItem(key);
    return value === null ? otherwise : value === '1';
  } catch {
    return otherwise;
  }
}

export function keep(key: string, on: boolean): void {
  try {
    localStorage.setItem(key, on ? '1' : '0');
  } catch {
    // Not saved; it still works for this session.
  }
}

/** A kept choice of several; `otherwise` when it is none of them (any more). */
export function keptChoice<T extends string>(key: string, among: readonly T[], otherwise: T): T {
  try {
    const value = localStorage.getItem(key) as T | null;
    return value !== null && among.includes(value) ? value : otherwise;
  } catch {
    return otherwise;
  }
}

export function keepChoice(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Not saved; it still works for this session.
  }
}
