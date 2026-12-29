import { api, errorText, on } from '../../lib/api';
import type { AddonInfo } from '../../lib/types';
import { isAndroid, t } from './app.svelte';
import { describeError } from './errors';

/** The optional extras of the app, as the core says where they stand. */
export const addons = $state({ list: [] as AddonInfo[] });

let started: Promise<void> | null = null;

/** Reads them once and follows their changes. A failure leaves the list empty. */
export function startAddons(): Promise<void> {
  started ??= (async () => {
    let heard = false;
    await on<AddonInfo[]>('addons', (list) => {
      heard = true;
      addons.list = list;
    });
    const list = await api.addonsList();
    // (What was sent meanwhile is newer.)
    if (!heard) addons.list = list;
  })().catch(() => undefined);
  return started;
}

/** Whether the Library shows the tags the computer found. */
export function tagsShown(): boolean {
  if (isAndroid()) return false;
  return addons.list.some((a) => a.id === 'ai-tags' && a.on && a.kept && a.state !== 'removing');
}

/** Switched at once; put back when the core says no. */
export async function setAddonOn(id: string, value: boolean): Promise<void> {
  const set = (to: boolean) => {
    addons.list = addons.list.map((a) => (a.id === id ? { ...a, on: to } : a));
  };
  set(value);
  try {
    await api.addonSetOn(id, value);
  } catch (error) {
    set(!value);
    throw error;
  }
}

/** Why a button of an add-on did not work, in plain words. */
export function addonError(error: unknown): string {
  const raw = errorText(error);
  if (raw === 'unknown-addon') return t('addons.error.unknown');
  if (raw === 'not-supported') return t('addons.notHere');
  if (raw === 'busy') return t('addons.error.busy');
  if (raw === 'remove-failed') return t('addons.stuck');
  // What the demo in a browser says to Get.
  if (raw === 'demo-only') return t('addons.demo');
  return describeError(error);
}
