import { api } from '../../lib/api';
import { app, isAndroid } from './app.svelte';
import { device, startDevice } from './device.svelte';

/** A page of the setup screen. */
export type SetupPage = 'language' | 'folder' | 'permissions';

/**
 * The setup screen before the app. A fresh install starts with it (the
 * language, then the download folder or, on Android, what the system must
 * allow); on Android the permissions come back while the app may not save
 * files.
 */
export const setup = $state({
  /** Whether the pages are known yet; the app waits for it. */
  ready: false,
  pages: [] as SetupPage[],
});

export function needsSetup(): boolean {
  return setup.pages.length > 0;
}

/** Decides which pages show, once the settings and permissions are known. */
export async function startSetup(): Promise<void> {
  await startDevice();
  const android = isAndroid();
  if (app.info?.setupPending) {
    setup.pages = ['language', android ? 'permissions' : 'folder'];
  } else if (android && !device.storage) {
    setup.pages = ['permissions'];
  }
  setup.ready = true;
}

/**
 * Leaves the setup screen. A fresh install never shows the language and
 * folder again; on Android the permissions come back at the next start
 * while access to files is missing.
 */
export async function finishSetup(): Promise<void> {
  setup.pages = [];
  if (!app.info?.setupPending) return;
  app.info = { ...app.info, setupPending: false };
  await api.finishSetup().catch(() => undefined);
}
