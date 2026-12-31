import { errorText } from '../../lib/api';
import { archiveLacks, HOST_WORDS } from '../../lib/failures';
import { t } from './app.svelte';

const HOST_ERRORS: Record<string, string> = {
  password: 'error.needsPassword',
  drivePrivate: 'error.drivePrivate',
  driveRefused: 'error.driveRefused',
  dropboxPage: 'error.dropboxPage',
  cutShare: 'error.cutShare',
};

/** A line of the history, "file: error", with the error in plain words. */
export function describeFailure(line: string): string {
  // (A name can have the same characters in it.)
  for (let at = line.indexOf(': '); at >= 0; at = line.indexOf(': ', at + 1)) {
    const error = line.slice(at + 2);
    const words = describeError(error);
    if (words !== error) return `${line.slice(0, at)}: ${words}`;
  }
  return line;
}

/**
 * Why a file or folder could not be shown: `lost` when nothing of it is left
 * ("missing"), else the error itself, as the files may well be there.
 */
export function describeUnshown(error: unknown, lost: string): string {
  return errorText(error) === 'missing' ? lost : describeError(error);
}

/** Messages the Rust side sends as they are, and the text that says them. */
const SAID: Record<string, string> = {
  // Hosts of outside links.
  'Mega is busy, try later': 'error.megaBusy',
  'access denied': 'error.hostDenied',
  'bad Mega key': 'error.megaKey',
  'the file from Mega is damaged (its check does not match)': 'error.megaDamaged',
  // Downloads.
  'unexpected answer': 'error.unexpected',
  'unexpected answer from the site': 'error.unexpected',
  'resume refused, starting over': 'error.resumeRefused',
  'could not start': 'error.couldNotStart',
  'no file of this post could be fetched': 'error.nothingFetched',
  // Why the Organize tool left a file where it is.
  'changed or gone since the scan': 'organize.why.changed',
  'changed or gone since': 'organize.why.changed',
  'its name has characters that cannot be written down': 'organize.why.name',
  'its drive or folder is not there now': 'organize.why.away',
  'no name free for the copy': 'organize.why.noName',
  'the copy is incomplete': 'organize.why.copy',
  'not a file': 'organize.why.notFile',
};

/**
 * Turns the short error codes and messages the Rust side sends into text for
 * people. Unknown messages are shown as they are.
 */
export function describeError(error: unknown): string {
  const raw = errorText(error).trim();
  const lacks = archiveLacks(raw);
  if (lacks) return t('error.lacks', { ...lacks, reason: describeError(lacks.reason) });
  if (raw === 'unsupported') return t('error.unsupported');
  if (raw === 'not-found') return t('error.notFound');
  if (raw.startsWith('folder-unwritable')) return t('error.folderUnwritable');
  if (raw === 'files-back') return t('error.filesBack');
  // Android: no access to shared storage yet; nothing can open a file.
  if (raw === 'storage-access') return t('error.storageAccess');
  if (raw === 'no-app') return t('error.noApp');
  // Android: the app's own folders are closed to other apps.
  if (raw === 'not-in-storage') return t('error.notInStorage');
  if (raw === 'too-large') return t('error.tooLarge');
  if (raw === 'not-text') return t('error.notText');
  if (raw === 'file-type') return t('error.fileType');
  if (raw === 'no connection') return t('error.offline');
  if (raw === 'got a web page instead of the file') return t('error.notAFile');
  if (raw === 'the file does not match its checksum') return t('error.checksum');
  if (raw === 'the key in the Mega link does not open its files') return t('error.megaKey');
  if (raw === 'the host gives this file only to a browser') return t('error.onlyBrowser');
  if (raw.startsWith("Mega's free transfer quota is used up")) return t('error.megaQuota');
  if (Object.hasOwn(HOST_WORDS, raw)) return t(HOST_ERRORS[HOST_WORDS[raw]!]!);
  if (raw === 'password-needed') return t('error.needsPassword');
  if (raw === 'password-wrong') return t('error.passwordWrong');
  if (raw === 'link-gone') return t('error.linkGone');
  if (Object.hasOwn(SAID, raw)) return t(SAID[raw]!);
  // (What follows is the system's own word for it.)
  if (raw.startsWith('the undo log could not be written')) return t('organize.why.log');
  const mega = /^Mega error (-?\d+)$/.exec(raw);
  if (mega) return t('error.megaCode', { code: mega[1]! });
  if (raw === 'unpack-busy') return t('error.unpackBusy');
  if (raw === 'organizing') return t('error.unpackOrganizing');
  if (raw === 'folder-missing') return t('error.folderMissing');
  if (raw === 'too-many-passwords') return t('error.tooManyPasswords');
  if (raw.startsWith('internal error')) return t('error.internal');
  if (raw === 'timed out') return t('error.timeout');
  if (raw === 'could not connect') return t('error.unreachable');
  if (raw === 'the disk is full') return t('why.full');
  if (raw === 'permission denied') return t('why.folder');
  if (raw.includes('media servers are not answering')) return t('why.busy');
  if (raw === 'connection dropped') return t('error.connection');
  const http = /^HTTP (\d{3})$/.exec(raw);
  if (http) {
    const status = Number(http[1]);
    if (status === 404 || status === 410) return t('error.http404', { status });
    if (status === 401 || status === 403) return t('error.http403', { status });
    if (status === 429) return t('error.http429', { status });
    if (status >= 500) return t('error.http5xx', { status });
    return t('error.http', { status });
  }
  return raw;
}
