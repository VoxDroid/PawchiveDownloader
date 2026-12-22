import { inTauri } from './api';

/**
 * The buttons of the app's own title bar. A plain browser (the demo,
 * development) has no window to act on: there Maximize only changes its look.
 */
export type WindowAction = 'minimize' | 'toggleMaximize' | 'close';

const current = async () => (await import('@tauri-apps/api/window')).getCurrentWindow();

export async function windowAction(action: WindowAction): Promise<void> {
  if (!inTauri) {
    if (action === 'toggleMaximize') told((pretended = !pretended));
    return;
  }
  await (await current())[action]();
}

let pretended = false;
let told: (on: boolean) => void = () => undefined;

/**
 * Calls back with whether the window is maximized, now and on every change,
 * until the returned function is called. When the window cannot be asked,
 * the button just stays Maximize.
 */
export function watchMaximized(tell: (on: boolean) => void): () => void {
  if (!inTauri) {
    told = tell;
    return () => undefined;
  }
  const off = current().then(async (win) => {
    const ask = async () => tell(await win.isMaximized());
    await ask();
    return win.onResized(() => void ask());
  });
  off.catch(() => undefined);
  return () => void off.then((stop) => stop()).catch(() => undefined);
}
