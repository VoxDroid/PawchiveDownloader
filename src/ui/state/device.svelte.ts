import { api, inTauri } from '../../lib/api';
import { isAndroid } from './app.svelte';

/**
 * What Android allows the app (always everything elsewhere). Checked again
 * whenever the app comes back to the front, since both are changed in the
 * system settings.
 */
export const device = $state({
  /** May write to shared storage, where downloads go. */
  storage: true,
  /** May show notifications (Android 13 and later ask). */
  notifications: true,
});

const NOTIFY_ASKED = 'pdl.notifyAsked';

async function notificationsGranted(): Promise<boolean> {
  if (!inTauri) return true;
  const { isPermissionGranted } = await import('@tauri-apps/plugin-notification');
  return isPermissionGranted();
}

export async function refreshDevice(): Promise<void> {
  if (!isAndroid()) return;
  const [storage, notifications] = await Promise.all([
    api.storageAccess().catch(() => true),
    notificationsGranted().catch(() => true),
  ]);
  device.storage = storage;
  device.notifications = notifications;
}

/** Android's "All files access" page (or its permission prompt before 11). */
export async function allowStorage(): Promise<boolean> {
  device.storage = await api.requestStorageAccess();
  return device.storage;
}

/**
 * The notification prompt. Once it was declined twice Android answers "no"
 * at once without showing it; the app's notification settings are opened
 * then instead.
 */
export async function allowNotifications(): Promise<boolean> {
  if (!inTauri) return true;
  const { requestPermission } = await import('@tauri-apps/plugin-notification');
  const asked = Date.now();
  const answer = await requestPermission();
  device.notifications = answer === 'granted';
  if (!device.notifications && Date.now() - asked < 600) {
    await api.openNotificationSettings().catch(() => undefined);
  }
  return device.notifications;
}

/**
 * Once, on the first start on Android: the notification prompt, so the
 * progress of downloads in the background can be seen.
 */
export function startDevice(): void {
  if (!isAndroid()) return;
  void refreshDevice().then(() => {
    let asked = true;
    try {
      asked = localStorage.getItem(NOTIFY_ASKED) === '1';
      localStorage.setItem(NOTIFY_ASKED, '1');
    } catch {
      // Not remembered: asking again next time is harmless.
    }
    if (!asked && !device.notifications && inTauri) {
      void import('@tauri-apps/plugin-notification')
        .then(({ requestPermission }) => requestPermission())
        .then((answer) => (device.notifications = answer === 'granted'))
        .catch(() => undefined);
    }
  });
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') void refreshDevice();
  });
}
