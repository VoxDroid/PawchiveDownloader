import { api } from '../../lib/api';
import { PRESETS, presetOf, PRESET_NAMES, type LayoutParts, type Preset } from '../../lib/layout';
import { app, isAndroid, themeAttributes, updateSettings } from './app.svelte';

const LAST_FULL = 'pdl.lastFullLayout';

/** What the parts of the window share with each other. */
export const shell = $state({
  /** The window is as narrow as a phone. */
  narrow: false,
  /** A viewer has the whole screen: no title bar. */
  fullscreen: false,
  /** The list of all pages, where there is no side menu. */
  menuOpen: false,
  /** The title bar's place for the link field, while it is there. */
  barSlot: null as HTMLElement | null,
  /** Browse is showing its start, not a post or a creator. */
  atHome: true,
  /** One page back in Browse. */
  browseBack: null as (() => void) | null,
  /** Back to the start of Browse. */
  browseHome: () => {},
});

export function isPhone(): boolean {
  return isAndroid() && shell.narrow;
}

/** No side menu: turned off, or no room for it. Android tablets always have it. */
export function isCompact(): boolean {
  if (isPhone()) return false;
  return shell.narrow || (!app.settings.sideMenu && !isAndroid());
}

export function hasTitleBar(): boolean {
  // (Until the app has said where it runs, its web view tells.)
  const android = app.info ? isAndroid() : /Android/.test(navigator.userAgent);
  return !android && !shell.fullscreen;
}

export function currentPreset(): Preset | null {
  return presetOf(app.settings);
}

function lastFull(): Preset {
  try {
    const name = localStorage.getItem(LAST_FULL) as Preset;
    if (PRESET_NAMES.includes(name) && name !== 'simple') return name;
  } catch {
    // Not remembered: the usual one.
  }
  return 'standard';
}

/** Changes the layout, and the window with it where the new one needs that. */
export async function setLayout(parts: Partial<LayoutParts>): Promise<void> {
  const before = currentPreset();
  await updateSettings(parts);
  const now = currentPreset();
  if (now && now !== 'simple') {
    try {
      localStorage.setItem(LAST_FULL, now);
    } catch {
      // Only the shortcut back to it forgets.
    }
  }
  if (isAndroid() || (before === 'simple') === (now === 'simple')) return;
  await api.fitWindow(now === 'simple', themeAttributes().motion === 'full');
}

export function usePreset(preset: Preset): Promise<void> {
  return setLayout({ ...PRESETS[preset] });
}

/** The button in the title bar: the small window and back to the full one. */
export function toggleSmall(): Promise<void> {
  return usePreset(currentPreset() === 'simple' ? lastFull() : 'simple');
}
