/** Why files failed, sorted into the few reasons that need different help. */
export type FailureKind =
  | 'gone'
  | 'denied'
  | 'busy'
  | 'connection'
  | 'damaged'
  | 'full'
  | 'folder'
  | 'megaQuota'
  | 'megaKey'
  | 'onlyBrowser'
  | 'other';

export interface FailureGroup {
  kind: FailureKind;
  count: number;
  /** The first message of the group, as the app reported it. */
  error: string;
}

/** What an archive that could not get all its files says: why, and which. */
export function archiveLacks(message: string): { reason: string; files: string } | null {
  const found = /^(.*?) \(missing: (.*)\)$/s.exec(message);
  return found && { reason: found[1]!, files: found[2]! };
}

/** The messages come from the Rust side (FetchError in transfer.rs). */
export function failureKind(message: string): FailureKind {
  const error = archiveLacks(message)?.reason ?? message;
  const status = Number(/^HTTP (\d{3})$/.exec(error)?.[1] ?? 0);
  if (status === 404 || status === 410) return 'gone';
  if (status === 401 || status === 403) return 'denied';
  if (status === 429 || status >= 500) return 'busy';
  if (error === 'got a web page instead of the file') return 'denied';
  if (error.includes('media servers are not answering')) return 'busy';
  if (['no connection', 'timed out', 'could not connect', 'connection dropped'].includes(error))
    return 'connection';
  if (error === 'the file does not match its checksum') return 'damaged';
  if (error === 'the disk is full') return 'full';
  if (error === 'permission denied' || error.startsWith('folder-unwritable')) return 'folder';
  if (error.startsWith("Mega's free transfer quota is used up")) return 'megaQuota';
  if (error === 'the key in the Mega link does not open its files') return 'megaKey';
  if (error === 'the host gives this file only to a browser') return 'onlyBrowser';
  return 'other';
}

/** The reasons behind the failed items, the most frequent first. */
export function failureGroups(
  items: Array<{ status: string; error?: string | null }>,
): FailureGroup[] {
  const groups = new Map<FailureKind, FailureGroup>();
  for (const item of items) {
    if (item.status !== 'failed') continue;
    const error = (item.error ?? '').trim();
    const kind = failureKind(error);
    const group = groups.get(kind);
    if (group) group.count += 1;
    else groups.set(kind, { kind, count: 1, error });
  }
  return [...groups.values()].sort((a, b) => b.count - a.count);
}

/** Trying again gives the same answer. */
export const HOPELESS: ReadonlySet<FailureKind> = new Set(['gone', 'megaKey', 'onlyBrowser']);
