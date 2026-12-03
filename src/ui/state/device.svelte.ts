import { api, inTauri } from '../../lib/api';
import { isAndroid } from './app.svelte';

/**
 * What Android allows the app (always everything elsewhere). Checked again
 * whenever the app comes back to the front, since all of it is changed in
 * the system settings.
 */
export const device = $state({
  /** May write to shared storage, where downloads go. */
  storage: true,
  /** May show notifications (Android 13 and later ask). */
  notifications: true,
  /** Links of the supported sites open the app (Android 12 and later ask). */
  links: true,
});

async function notificationsGranted(): Promise<boolean> {
  if (!inTauri) return true;
  const { isPermissionGranted } = await import('@tauri-apps/plugin-notification');
  return isPermissionGranted();
}

export async function refreshDevice(): Promise<void> {
  if (!isAndroid()) return;
  const [storage, notifications, links] = await Promise.all([
    api.storageAccess().catch(() => true),
    notificationsGranted().catch(() => true),
    api.linkAccess().catch(() => true),
  ]);
  device.storage = storage;
  device.notifications = notifications;
  device.links = links;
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

/** Reads what Android allows, then keeps it current. */
export async function startDevice(): Promise<void> {
  if (!isAndroid()) return;
  await refreshDevice();
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') void refreshDevice();
  });
}
