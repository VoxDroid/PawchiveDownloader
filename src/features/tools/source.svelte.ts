import { api } from '../../lib/api';
import { sha256 } from '../../lib/sha256';
import type { FileSource } from '../../lib/types';
import { t } from '../../ui/state/app.svelte';
import { describeError } from '../../ui/state/errors';

/** The file someone asked about and what is known of it, kept while the app runs. */
export const source = $state({
  file: null as { name: string; size: number } | null,
  phase: 'idle' as 'idle' | 'reading' | 'asking' | 'done',
  part: 0,
  found: null as FileSource | null,
  error: null as string | null,
});

let turn = 0;
let hash: string | null = null;

/** Works out the file's fingerprint and asks the sites for its posts. */
export async function findSource(file: File): Promise<void> {
  const mine = ++turn;
  hash = null;
  Object.assign(source, {
    file: { name: file.name, size: file.size },
    phase: 'reading',
    part: 0,
    found: null,
    error: null,
  });
  // (Many posts have an empty file.)
  if (!file.size) {
    Object.assign(source, { phase: 'done', error: t('source.empty') });
    return;
  }
  try {
    const sum = await sha256(file, (part) => {
      if (mine !== turn) return false;
      source.part = part;
      return true;
    });
    if (mine !== turn) return;
    hash = sum;
    await askAgain();
  } catch (e) {
    if (mine !== turn) return;
    source.error = describeError(e);
    source.phase = 'done';
  }
}

/** Asks for the same file once more, for a site that did not answer. */
export async function askAgain(): Promise<void> {
  const mine = ++turn;
  source.phase = 'asking';
  source.error = null;
  try {
    const found = await api.findFileSource(hash!);
    if (mine === turn) source.found = found;
  } catch (e) {
    if (mine === turn) source.error = describeError(e);
  }
  if (mine === turn) source.phase = 'done';
}

export function forgetSource(): void {
  turn++;
  Object.assign(source, { file: null, phase: 'idle', found: null, error: null });
}
