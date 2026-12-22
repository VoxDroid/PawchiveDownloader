import { convertFileSrc } from '@tauri-apps/api/core';
import { inTauri } from './api';
import type { MediaFile } from './types';

/**
 * Where the window loads a picture or video of the sites from: the app, which
 * fetches it with the proxy in Settings. The window itself may not connect to
 * any site (see the content security policy in tauri.conf.json).
 */
export function siteSrc(url: string): string;
export function siteSrc(url: string | null | undefined): string | null;
export function siteSrc(url: string | null | undefined): string | null {
  if (!url) return null;
  if (!inTauri || !url.startsWith('https:')) return url;
  return `${convertFileSrc('', 'pdl-site')}?u=${encodeURIComponent(url)}`;
}

/**
 * Where the window loads a Library file from: the app's `pdl-media`
 * protocol, which serves recorded files by hash only (see gallery.rs).
 */
export function mediaSrc(file: MediaFile, thumb = false): string {
  if (!inTauri) return (thumb ? file.demo?.thumb : file.demo?.src) ?? '';
  const url = convertFileSrc(file.hash, 'pdl-media');
  return thumb ? `${url}?thumb=1` : url;
}
