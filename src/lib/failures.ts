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
  | 'password'
  | 'drivePrivate'
  | 'driveRefused'
  | 'dropboxPage'
  | 'cutShare'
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

/** What outside links say, by the words the Rust side uses (engine.rs). */
export const HOST_WORDS: Readonly<Record<string, FailureKind>> = {
  'the link needs a password': 'password',
  'Google Drive did not show the folder: it is private or empty': 'drivePrivate',
  'Google Drive does not give this file: it is not shared with everyone, or was downloaded too often today':
    'driveRefused',
  'Dropbox sent a page instead of the file: the link is gone or asks for a password': 'dropboxPage',
  'the shared folder has more than could be listed: not all of it was downloaded': 'cutShare',
};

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
  return Object.hasOwn(HOST_WORDS, error) ? HOST_WORDS[error]! : 'other';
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
export const HOPELESS: ReadonlySet<FailureKind> = new Set([
  'gone',
  'megaKey',
  'onlyBrowser',
  'password',
  'cutShare',
]);
