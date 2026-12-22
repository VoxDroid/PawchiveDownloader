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
