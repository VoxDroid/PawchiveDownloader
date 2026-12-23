/** Outside links the interface points to, in one place. */
export const LINKS = {
  kofi: 'https://ko-fi.com/izeno',
  repo: 'https://github.com/VoxDroid/PawchiveDownloader',
  releases: 'https://github.com/VoxDroid/PawchiveDownloader/releases',
  issues: 'https://github.com/VoxDroid/PawchiveDownloader/issues/new/choose',
  extension: 'https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension',
  kemonoDownloader: 'https://github.com/VoxDroid/KemonoDownloader',
  site: 'https://pawchive.pw',
} as const;

/** Finished downloads before the app says thanks after a big one. */
export const SUPPORT_PROMPT_AFTER = 5;
/** A download of this many files is a big one. */
export const BIG_DOWNLOAD = 50;
