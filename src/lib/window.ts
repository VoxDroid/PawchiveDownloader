import { inTauri } from './api';

/**
 * The buttons of the app's own title bar. In a plain browser (development,
 * UI tests) there is no window to act on, so they do nothing there.
 */
export type WindowAction = 'minimize' | 'toggleMaximize' | 'close';

const current = async () => (await import('@tauri-apps/api/window')).getCurrentWindow();

export async function windowAction(action: WindowAction): Promise<void> {
  if (!inTauri) return;
  await (await current())[action]();
}

/** Calls back with whether the window is maximized, now and on every change. */
export async function watchMaximized(tell: (on: boolean) => void): Promise<() => void> {
  if (!inTauri) return () => undefined;
  const win = await current();
  const ask = async () => tell(await win.isMaximized());
  await ask();
  return win.onResized(() => void ask());
}
