import type {
  AddonInfo,
  FileSource,
  FoundProxy,
  ConnectionReport,
  AppInfo,
  BatchResult,
  BridgeStatus,
  CheckReport,
  Counts,
  Creator,
  CreatorSearchResult,
  CreatorSort,
  CreatorView,
  Favorite,
  HiddenCreator,
  FoundIn,
  LinkListing,
  SharedFile,
  Gallery,
  HistoryEntry,
  ItemView,
  JobAction,
  JobOverrides,
  JobRequest,
  JobSummary,
  LibraryCheck,
  LibraryStats,
  LogEntry,
  MissingPost,
  MovedCreators,
  OrganizeCreator,
  OrganizeFound,
  OrganizePreview,
  OrganizeStatus,
  RestoreReport,
  ParsedLink,
  PostMarks,
  PostPage,
  HealthStatus,
  PdfRequest,
  PdfStatus,
  OlderPost,
  PostView,
  QueueStatus,
  Settings,
  TemplatePreview,
  UpdateInfo,
  WatchEntry,
  WordHits,
  WatchOptions,
  WhenDone,
  UnpackStatus,
} from './types';
import type { SiteId } from './urls';

/**
 * The bridge to the Rust side. Inside the app every call goes through Tauri's
 * IPC; in a plain browser (development, UI tests, screenshots) a demo backend
 * with sample data answers instead.
 */

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export interface Backend {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
}

let backend: Promise<Backend> | null = null;

function getBackend(): Promise<Backend> {
  backend ??= inTauri
    ? (async () => {
        const [{ invoke }, { listen }] = await Promise.all([
          import('@tauri-apps/api/core'),
          import('@tauri-apps/api/event'),
        ]);
        return {
          invoke: (command, args) => invoke(command, args),
          listen: async (event, handler) => listen(event, (e) => handler(e.payload as never)),
        } satisfies Backend;
      })()
    : import('./mock').then((m) => m.createMockBackend());
  return backend;
}

/** For tests: replace the backend. */
export function setBackend(next: Backend): void {
  backend = Promise.resolve(next);
}

export async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const b = await getBackend();
  return b.invoke<T>(command, args);
}

export async function on<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  const b = await getBackend();
  return b.listen<T>(event, handler);
}

/** Error messages from the Rust side arrive as plain strings. */
export function errorText(error: unknown): string {
  if (typeof error === 'string') return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

export const api = {
  appInfo: () => call<AppInfo>('app_info'),
  uiReady: () => call<void>('ui_ready'),
  quit: () => call<void>('quit_app'),
  /** The window at the size its layout needs (computers only). */
  fitWindow: (small: boolean, animate: boolean) => call<void>('fit_window', { small, animate }),

  getSettings: () => call<Settings>('get_settings'),
  updateSettings: (patch: Partial<Settings>) => call<Settings>('update_settings', { patch }),
  resetSettings: () => call<Settings>('reset_settings'),
  exportSettings: (path: string) => call<void>('export_settings', { path }),
  importSettings: (path: string) => call<Settings>('import_settings', { path }),
  previewTemplates: (folder: string, file: string, archive: string) =>
    call<TemplatePreview>('preview_templates', { folder, file, archive }),
  checkProxyUrl: (url: string) => call<string | null>('check_proxy_url', { url }),
  /** Can the sites be reached, as set up now or with this proxy? */
  checkConnection: (proxy?: Settings['proxy']) =>
    call<ConnectionReport>('check_connection', { proxy: proxy ?? null }),
  findProxies: () => call<FoundProxy[]>('find_proxies'),

  parseLinks: (text: string) => call<ParsedLink[]>('parse_links', { text }),
  getPost: (service: string, creatorId: string, postId: string) =>
    call<PostView>('get_post', { service, creatorId, postId }),
  /** The older versions the site has of a post, newest first. */
  getOlderPosts: (service: string, creatorId: string, postId: string) =>
    call<OlderPost[]>('get_older_posts', { service, creatorId, postId }),
  /** The posts that have a file, by its SHA-256. */
  findFileSource: (hash: string) => call<FileSource>('find_file_source', { hash }),
  /** `watched` is about the tag, when one is given. */
  getCreator: (service: string, creatorId: string, tag: string | null = null) =>
    call<CreatorView>('get_creator', { service, creatorId, tag }),
  linkedAccounts: (service: string, creatorId: string) =>
    call<Creator[]>('get_linked_accounts', { service, creatorId }),
  searchCreators: (
    query: string,
    options: {
      site?: SiteId;
      service?: string | null;
      sort?: CreatorSort;
      limit?: number;
      offset?: number;
      refresh?: boolean;
      /** Every site instead of `site`. */
      all?: boolean;
      /** With `all`: only the lists that are there already. */
      ready?: boolean;
    } = {},
  ) =>
    call<CreatorSearchResult>('search_creators', {
      query,
      service: options.service ?? null,
      sort: options.sort ?? null,
      limit: options.limit ?? null,
      offset: options.offset ?? null,
      refresh: options.refresh ?? null,
      site: options.site ?? null,
      all: options.all ?? null,
      ready: options.ready ?? null,
    }),
  listHidden: () => call<HiddenCreator[]>('list_hidden'),
  hideCreator: (service: string, creatorId: string, name: string) =>
    call<void>('hide_creator', { service, creatorId, name }),
  showCreator: (service: string, creatorId: string) =>
    call<void>('show_creator', { service, creatorId }),
  getCreatorPosts: (
    service: string,
    creatorId: string,
    offset: number,
    query: string | null,
    tag: string | null = null,
  ) => call<PostPage>('get_creator_posts', { service, creatorId, offset, query, tag }),
  /** The marks of posts and files on show as they are now; asks no site. */
  postMarks: (keys: string[], hashes: string[]) => call<PostMarks>('post_marks', { keys, hashes }),
  getRecentPosts: (offset: number, query: string | null, site: SiteId = 'pawchive') =>
    call<PostPage>('get_recent_posts', { offset, query, site }),

  createJob: (request: JobRequest) =>
    call<{ jobId: string; duplicate: boolean }>('create_job', { request }),
  queueLinks: (text: string, options?: JobOverrides) =>
    call<BatchResult[]>('queue_links', { text, options: options ?? null }),
  listJobs: () => call<JobSummary[]>('list_jobs'),
  jobItems: (jobId: string) => call<ItemView[]>('job_items', { jobId }),
  jobAction: (jobId: string, action: JobAction) => call<void>('job_action', { jobId, action }),
  jobsActionAll: (action: 'pause' | 'resume' | 'retry') =>
    call<void>('jobs_action_all', { action }),
  queueStatus: () => call<QueueStatus>('queue_status'),
  exportBackup: (path: string) =>
    call<{ outside: number; gone: number }>('export_backup', { path }),
  bridgeStatus: () => call<BridgeStatus>('bridge_status'),
  checkMedia: (url: string) => call<{ reachable: boolean; host: string }>('check_media', { url }),
  bridgePair: () => call<BridgeStatus>('bridge_pair'),
  bridgeCancelPairing: () => call<BridgeStatus>('bridge_cancel_pairing'),
  bridgeRevoke: (id: string) => call<BridgeStatus>('bridge_revoke', { id }),
  peekBackup: (path: string) => call<RestoreReport>('peek_backup', { path }),
  importBackup: (path: string) => call<RestoreReport>('import_backup', { path }),
  libraryStats: () => call<LibraryStats>('library_stats'),
  checkLibrary: () => call<LibraryCheck>('check_library'),
  repairLibrary: (posts: MissingPost[], redownload: boolean) =>
    call<string | null>('repair_library', { posts, redownload }),
  /** Starts reading every saved file; `healthStatus` follows it. */
  healthCheck: () => call<void>('health_check'),
  healthStatus: () => call<HealthStatus>('health_status'),
  healthStop: () => call<void>('health_stop'),
  /** Starts making PDFs of saved pictures; `pdfStatus` follows it. */
  pdfMake: (request: PdfRequest) => call<string>('pdf_make', { request }),
  pdfStatus: () => call<PdfStatus>('pdf_status'),
  pdfStop: () => call<void>('pdf_stop'),
  /** Sets the damaged files aside and downloads them again. */
  healthRepair: () => call<{ again: number; left: number }>('health_repair'),
  /** Which creators another site has too; with `apply` they are moved there. */
  moveCreators: (from: SiteId, to: SiteId, apply: boolean) =>
    call<MovedCreators>('move_creators', { from, to, apply }),
  organizeFind: (source: string | null) => call<OrganizeFound>('organize_find', { source }),
  organizeScan: (source: string | null, creators: OrganizeCreator[]) =>
    call<void>('organize_scan', { source, creators }),
  organizeStatus: () => call<OrganizeStatus>('organize_status'),
  organizePreview: () => call<OrganizePreview | null>('organize_preview'),
  organizeCancel: () => call<void>('organize_cancel'),
  organizeApply: () => call<void>('organize_apply'),
  organizeRemember: () => call<void>('organize_remember'),
  organizeUndo: () => call<void>('organize_undo'),
  setWatchOptions: (key: string, options: WatchOptions) =>
    call<void>('set_watch_options', { key, options }),
  setWhenDone: (action: WhenDone) => call<void>('set_when_done', { action }),
  cancelWhenDone: () => call<void>('cancel_when_done'),
  clearFinished: () => call<void>('clear_finished'),
  retryItem: (jobId: string, itemId: string) => call<void>('retry_item', { jobId, itemId }),
  /** What is behind a shared link. The password is used and not kept. */
  listLink: (url: string, password: string | null, passwords: string[], id: number) =>
    call<LinkListing>('list_link', { url, password, passwords, id }),
  cancelListing: (id: number) => call<void>('cancel_listing', { id }),
  itemFiles: (jobId: string, itemId: string) => call<SharedFile[]>('item_files', { jobId, itemId }),
  skipFile: (jobId: string, itemId: string, fileId: string) =>
    call<void>('skip_file', { jobId, itemId, fileId }),
  retryFile: (jobId: string, itemId: string, fileId: string) =>
    call<void>('retry_file', { jobId, itemId, fileId }),
  unlockItem: (jobId: string, itemId: string, password: string) =>
    call<void>('unlock_item', { jobId, itemId, password }),
  /** Unpacks again what is left packed, with a typed password or those known. */
  unpackItem: (jobId: string, itemId: string, password: string | null, remember: boolean) =>
    call<void>('unpack_item', { jobId, itemId, password, remember }),
  stopUnpacking: (jobId: string, itemId: string) => call<void>('stop_unpacking', { jobId, itemId }),
  archivePasswords: () => call<string[]>('archive_passwords'),
  addArchivePassword: (password: string) => call<void>('add_archive_password', { password }),
  removeArchivePassword: (password: string) => call<void>('remove_archive_password', { password }),
  /** Looks for archives; without paths, in the download folder. */
  unpackFind: (paths: string[]) => call<void>('unpack_find', { paths }),
  unpackStatus: () => call<UnpackStatus>('unpack_status'),
  unpackStart: (ids: number[], password: string | null, remember: boolean, recycle: boolean) =>
    call<void>('unpack_start', { ids, password, remember, recycle }),
  unpackStop: () => call<void>('unpack_stop'),

  listHistory: () => call<HistoryEntry[]>('list_history'),
  removeHistory: (ids: string[]) => call<void>('remove_history', { ids }),
  clearHistory: (alsoKnownFiles: boolean) => call<void>('clear_history', { alsoKnownFiles }),
  redownload: (id: string) => call<string>('redownload', { id }),
  counts: () => call<Counts>('library_counts'),
  forgetKnown: () => call<void>('forget_known'),

  listWatch: () => call<WatchEntry[]>('list_watch'),
  /** Follows a creator, or only their posts with a tag. */
  addWatch: (service: string, creatorId: string, name: string, tag: string | null = null) =>
    call<boolean>('add_watch', { service, creatorId, tag, name }),
  removeWatch: (keys: string[]) => call<void>('remove_watch', { keys }),
  setWatchAuto: (key: string, on: boolean) => call<void>('set_watch_auto', { key, on }),
  markWatchSeen: (key: string | null, ids?: string[]) =>
    call<void>('mark_watch_seen', { key, ids: ids ?? null }),
  checkWatch: (keys?: string[]) => call<CheckReport>('check_watch', { keys: keys ?? null }),
  queueWatchNew: (key: string, ids?: string[]) =>
    call<string | null>('queue_watch_new', { key, ids: ids ?? null }),
  /** The new posts of several creators, by creator: those shown. */
  queueWatchAll: (seen: Record<string, string[]>) => call<number>('queue_watch_all', { seen }),
  markWatchSeenAll: (seen: Record<string, string[]>) => call<void>('mark_watch_seen_all', { seen }),
  /** Takes the posts from a day on (`2026-11-30`) as new again. */
  checkWatchSince: (key: string, day: string) =>
    call<{ found: number; more: boolean }>('check_watch_since', { key, day }),

  listFavorites: () => call<Favorite[]>('list_favorites'),
  addFavorite: (input: {
    service: string;
    creatorId: string;
    postId?: string | null;
    /** Of a creator: only the posts with this tag. */
    tag?: string | null;
    title: string;
    creatorName?: string | null;
  }) => call<Favorite>('add_favorite', { input }),
  updateFavorite: (key: string, title: string, note: string) =>
    call<void>('update_favorite', { key, title, note }),
  removeFavorites: (keys: string[]) => call<void>('remove_favorites', { keys }),
  queueFavorites: (keys: string[]) => call<string[]>('queue_favorites', { keys }),
  exportFavorites: (path: string) => call<number>('export_favorites', { path }),
  importFavorites: (path: string) => call<number>('import_favorites', { path }),

  getLogs: () => call<LogEntry[]>('get_logs'),
  clearLogs: () => call<void>('clear_logs'),
  exportLogs: (path: string) => call<void>('export_logs', { path }),

  openPath: (path: string) => call<void>('open_path', { path }),
  /** The listing read last, without looking at the disk. */
  libraryKept: () => call<Gallery | null>('library_kept'),
  /**
   * The Library as it is on disk now; after downloads (`jobs`) only the
   * folders they saved to are looked at again. Null when it is as `have`.
   */
  libraryMedia: (jobs?: string[], have?: string) =>
    call<Gallery | null>('library_media', { jobs: jobs ?? null, have: have ?? null }),
  thumbnailsSize: () => call<number>('thumbnails_size'),
  clearThumbnails: () => call<void>('clear_thumbnails'),
  /** `tags`: the tags found by the computer that each word of `query` stands for. */
  librarySearch: (query: string, tags?: Record<string, string[]>) =>
    call<WordHits>('library_search', { query, tags }),
  libraryFoundIn: (query: string, posts: string[], tags?: string[]) =>
    call<Record<string, FoundIn>>('library_found_in', { query, posts, tags }),

  addonsList: () => call<AddonInfo[]>('addons_list'),
  /** Also resumes a download, repairs and updates. */
  addonGet: (id: string) => call<void>('addon_get', { id }),
  addonPause: (id: string) => call<void>('addon_pause', { id }),
  addonSetOn: (id: string, on: boolean) => call<void>('addon_set_on', { id, on }),
  /** Also stops a download. */
  addonRemove: (id: string) => call<void>('addon_remove', { id }),
  addonWorkPause: (id: string, paused: boolean) => call<void>('addon_work_pause', { id, paused }),
  /** The tags the computer found in these pictures, by file id. */
  aiTags: (ids: string[]) => call<Record<string, string[]>>('ai_tags', { ids }),
  openMedia: (hash: string) => call<void>('open_media', { hash }),
  revealPath: (path: string) => call<boolean>('reveal_path', { path }),
  pathExists: (path: string) => call<boolean>('path_exists', { path }),
  ensureDir: (path: string) => call<void>('ensure_dir', { path }),
  readTextFile: (path: string) => call<string>('read_text_file', { path }),

  // Android: links shared to the app, access to shared storage, the "Open
  // by default" settings and the colors of the system bars. Harmless
  // elsewhere (storage is always allowed, the bars do not exist).
  takeOpenedLinks: () => call<string[]>('take_opened_links'),
  finishSetup: () => call<void>('finish_setup'),
  storageAccess: () => call<boolean>('storage_access'),
  requestStorageAccess: () => call<boolean>('request_storage_access'),
  linkAccess: () => call<boolean>('link_access'),
  openLinkSettings: () => call<void>('open_link_settings'),
  openNotificationSettings: () => call<void>('open_notification_settings'),
  setSystemBars: (dark: boolean, color: string) => call<void>('set_system_bars', { dark, color }),
  setImmersive: (on: boolean) => call<void>('set_immersive', { on }),
  copiedText: () => call<string>('copied_text'),

  checkUpdates: () => call<UpdateInfo>('check_updates'),
  ackCrash: () => call<void>('ack_crash'),
};

// --------------------------------------------------------------- native bits

/** Opens a web page in the default browser. */
export async function openUrl(url: string): Promise<void> {
  // Links come from posts too: only web pages and mail, never a file, a
  // script or another program's scheme. The opener's scope refuses those
  // as well; this keeps it so should that scope ever be widened.
  if (!/^(https?:\/\/|mailto:)/i.test(url.trim())) return;
  if (!inTauri) {
    window.open(url, '_blank', 'noopener');
    return;
  }
  const { openUrl: open } = await import('@tauri-apps/plugin-opener');
  await open(url);
}

/** The demo has no file dialogs; a UI test can say what one would answer. */
function demoPick(): string | null {
  return (globalThis as { __demo?: { pick?: string } }).__demo?.pick ?? null;
}

export async function pickFolder(title: string, defaultPath?: string): Promise<string | null> {
  if (!inTauri) return demoPick();
  const { open } = await import('@tauri-apps/plugin-dialog');
  const result = await open({ directory: true, multiple: false, title, defaultPath });
  return typeof result === 'string' ? result : null;
}

/** Several files at once. */
export async function pickFiles(
  title: string,
  filters: Array<{ name: string; extensions: string[] }>,
): Promise<string[]> {
  if (!inTauri) return demoPick()?.split('|') ?? [];
  const { open } = await import('@tauri-apps/plugin-dialog');
  const result = await open({ multiple: true, directory: false, title, filters });
  return Array.isArray(result) ? result : [];
}

export async function pickFile(
  title: string,
  filters: Array<{ name: string; extensions: string[] }>,
): Promise<string | null> {
  if (!inTauri) return demoPick();
  const { open } = await import('@tauri-apps/plugin-dialog');
  const result = await open({ multiple: false, directory: false, title, filters });
  return typeof result === 'string' ? result : null;
}

export async function pickSavePath(
  title: string,
  defaultPath: string,
  filters: Array<{ name: string; extensions: string[] }>,
): Promise<string | null> {
  if (!inTauri) return demoPick();
  const { save } = await import('@tauri-apps/plugin-dialog');
  return (await save({ title, defaultPath, filters })) ?? null;
}

export async function copyText(text: string): Promise<void> {
  await navigator.clipboard.writeText(text);
}
