/**
 * Restoring a backup, from Settings and from the first start: what is in the
 * file is shown and asked about first, and what it found of the downloaded
 * files afterwards.
 */
import { api, errorText, pickFile } from '../../lib/api';
import type { RestoreReport } from '../../lib/types';
import { app, t } from './app.svelte';
import { describeError } from './errors';
import { toast } from './toasts.svelte';

export const restore = $state({
  /** The backup picked and what it holds, while the question is open. */
  asked: null as { path: string; inside: RestoreReport } | null,
  busy: false,
  /** What the last restore found of the downloaded files. */
  report: null as RestoreReport | null,
});

function failed(error: unknown): void {
  const why = errorText(error);
  const said =
    why === 'not-a-backup'
      ? t('settings.backupInvalid')
      : why === 'too-large'
        ? t('settings.backupTooLarge')
        : describeError(error);
  toast(said, 'error');
}

const pick = () => pickFile(t('settings.backupRestore'), [{ name: 'JSON', extensions: ['json'] }]);

async function apply(path: string): Promise<boolean> {
  restore.busy = true;
  try {
    const found = await api.importBackup(path);
    toast(t('settings.backupRestored', { ...found }), 'success');
    if (found.files) restore.report = found;
    return true;
  } catch (e) {
    failed(e);
    return false;
  } finally {
    restore.busy = false;
  }
}

/** Picks a backup and asks before it replaces what is here. */
export async function askRestore(): Promise<void> {
  const path = await pick();
  if (!path) return;
  restore.busy = true;
  try {
    restore.asked = { path, inside: await api.peekBackup(path) };
  } catch (e) {
    failed(e);
  } finally {
    restore.busy = false;
  }
}

export async function confirmRestore(): Promise<void> {
  const { path } = restore.asked!;
  restore.asked = null;
  await apply(path);
}

/**
 * A fresh install has nothing to replace: the backup is taken at once. It can
 * bring its own download folder in place of the one the setup showed, so that
 * is said, and stays until closed.
 */
export async function restoreFresh(): Promise<boolean> {
  const path = await pick();
  if (!path) return false;
  const shown = app.settings.downloadDir;
  if (!(await apply(path))) return false;
  const used = (await api.getSettings()).downloadDir;
  if (used !== shown) {
    toast(t('restore.folder', { folder: used }), 'warning', { duration: 0 });
  }
  return true;
}
