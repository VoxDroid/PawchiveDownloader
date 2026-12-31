import type { SiteId } from './urls';
/**
 * Shapes shared with the Rust side (serde, camelCase). Keep in step with
 * src-tauri/src/**.
 */

export type FileCategory = 'image' | 'video' | 'audio' | 'archive' | 'document' | 'text' | 'other';
export type FileRole = 'file' | 'attachment' | 'inline';

export interface PostFile {
  index: number;
  role: FileRole;
  name: string;
  ext: string;
  hash: string | null;
  path: string;
  url: string | null;
  thumbnailUrl: string | null;
  previewOnly: boolean;
  category: FileCategory;
}

export interface Post {
  id: string;
  service: string;
  creatorId: string;
  title: string;
  contentHtml: string;
  published: string | null;
  added: string | null;
  edited: string | null;
  tags: string[];
  files: PostFile[];
  url: string;
  nextId: string | null;
  prevId: string | null;
  incomplete?: boolean;
  /** Links to outside file hosts (Mega, Google Drive...) in the text. */
  links?: string[];
  /** Archive passwords found in the text. */
  passwords?: string[];
}

/** Where a file on this computer comes from. */
export interface FileSource {
  /** The app downloaded this very file. */
  saved: {
    service: string;
    creatorId: string;
    postId: string;
    path: string;
    /** Whether it is still there. */
    there: boolean;
  } | null;
  /** The site that knows it, and its posts that have it. */
  site: SiteId | null;
  posts: Array<{ post: Post; creatorName: string | null }>;
  /** Sites that did not answer. */
  silent: SiteId[];
}

/** One creator in the site-wide creator search. */
export interface CreatorHit {
  id: string;
  name: string;
  service: string;
  publicId: string | null;
  favorited: number;
  /** Epoch ms of the newest import, 0 when unknown. */
  updated: number;
  url: string;
  iconUrl: string;
}

export type CreatorSort = 'relevance' | 'favorited' | 'updated' | 'name';

export interface CreatorSearchResult {
  creators: CreatorHit[];
  total: number;
  size: number;
  fetchedAt: number;
  /** Sites asked for whose list could not be had. */
  failed?: SiteId[];
  /** Sites whose list is still to be fetched, when only what is there was asked. */
  pending?: SiteId[];
}

/** A creator left out of the lists of the sites. */
export interface HiddenCreator {
  service: string;
  creatorId: string;
  name: string;
  at: number;
}

export interface Creator {
  id: string;
  service: string;
  name: string;
  publicId: string | null;
  url: string;
  iconUrl: string;
  bannerUrl: string;
  updated: string | null;
  postCount: number | null;
  /** The channels of a Discord server. */
  channels?: Array<{ id: string; name: string }>;
}

export type PageRef =
  | { kind: 'post'; service: string; creatorId: string; postId: string }
  | {
      kind: 'creator';
      service: string;
      creatorId: string;
      offset: number;
      query: string | null;
      /** Only the posts with this tag. */
      tag?: string | null;
    }
  | { kind: 'listing'; offset: number; query: string | null; site?: SiteId }
  /** A share on an outside host (Mega, Google Drive...), by itself. */
  | { kind: 'share' }
  | { kind: 'other' };

export interface ParsedLink {
  url: string;
  ref: PageRef;
}

export interface PostView {
  post: Post;
  creator: Creator | null;
  known: string[];
  favorite: boolean;
  /** Whether the site can have older versions of it. */
  mayHaveOlder: boolean;
  /** The outside links the app can download from. */
  downloadable: string[];
}

/** A file behind a shared link, to pick from. */
export interface LinkFile {
  id: string;
  /** With its folders; empty when the host only says it with the file. */
  name: string;
  size: number | null;
  /** Whether the file filters of the settings let it through. */
  wanted: boolean;
}

export interface LinkListing {
  host: string;
  title: string | null;
  files: LinkFile[];
  /** It has more than could be listed. */
  cut: boolean;
  /** A Dropbox folder comes as one ZIP. */
  zipped: boolean;
  /** What a locked link gave when it was opened. */
  opened: string | null;
}

/** A file behind the link of a download, as it stands. */
export interface SharedFile {
  id: string;
  name: string;
  size: number | null;
  state: 'waiting' | 'active' | 'done' | 'saved' | 'left-out' | 'exists' | 'failed' | 'not-tried';
  error?: string | null;
  /** Left out by the user. */
  skipped: boolean;
}

/** An earlier state of a post that was edited or taken in again. */
export interface OlderPost {
  /** The site's number for it. */
  id: string;
  post: Post;
  known: string[];
}

export interface CreatorView {
  creator: Creator;
  watched: boolean;
  favorite: boolean;
}

export interface PostPage {
  posts: Post[];
  downloaded: string[];
  /** Ids of posts opened before. */
  seen?: string[];
  /** The site sent a full page (more may follow), even if broken entries were dropped. */
  full?: boolean;
  /** How many posts a search finds in all, where the site says it. */
  total?: number | null;
  /** The names of the creators (`service:id`), as far as they are known. */
  names?: Record<string, string>;
}

// ------------------------------------------------------------------ settings

export const LOCALES = [
  'en',
  'ja',
  'ko',
  'zh_CN',
  'zh_TW',
  'es',
  'pt_BR',
  'ru',
  'de',
  'fr',
  'it',
  'fil',
  'id',
  'vi',
  'th',
] as const;
export type Locale = (typeof LOCALES)[number];
export const THEMES = [
  'midnight',
  'graphite',
  'plum',
  'forest',
  'ember',
  'ocean',
  'cherry',
  'pitch',
  'light',
  'paper',
  'mint',
] as const;
export type Theme = (typeof THEMES)[number];
/** The themes with dark text on a light background. */
export const LIGHT_THEMES: readonly string[] = ['light', 'paper', 'mint'];
/** Hand-drawn looks. Any look but 'standard' brings its own colors. */
export const LOOKS = [
  'standard',
  'ink',
  'sketchbook',
  'riso',
  'blueprint',
  'neon',
  'sticker',
] as const;
export type Look = (typeof LOOKS)[number];
export const ACCENTS = ['#8b7cf6', '#5aa9ff', '#3ccf91', '#f5a524', '#ff6b8b', '#22d3ee'] as const;
export const FILE_CATEGORIES: readonly FileCategory[] = [
  'image',
  'video',
  'audio',
  'archive',
  'document',
  'text',
  'other',
];
export const TEXT_SIZES = [100, 115, 130, 150, 175, 200] as const;

export const WATCH_INTERVALS = [0, 60, 180, 360, 720, 1440] as const;
export const MAX_CONCURRENCY = 5;

/** `links` downloads nothing: it writes a list of the files' addresses. */
export type DownloadMode = 'individual' | 'zip' | 'cbz' | 'thumbnails' | 'links';
export type ConflictAction = 'uniquify' | 'overwrite' | 'skip';
export type PreviewOnlyAction = 'relay' | 'thumbnail' | 'skip';
export type ContentFormat = 'none' | 'txt' | 'html' | 'both';
export type ProxyMode = 'system' | 'none' | 'custom' | 'tor';
export type NotificationLevel = 'all' | 'errors' | 'none';
/** What the connection check found out about a site. */
export interface SiteCheck {
  site: SiteId;
  ms: number;
  problem: 'proxy' | 'login' | 'timeout' | 'connect' | 'refused' | 'busy' | null;
}
export interface ConnectionReport {
  sites: SiteCheck[];
  /** Windows picks its proxy with a script, which the app cannot run. */
  script: boolean;
}
/** A proxy running on this computer. */
export interface FoundProxy {
  port: number;
  url: string;
}
export const POST_VIEWS = ['grid', 'list', 'table'] as const;
export type PostViewKind = (typeof POST_VIEWS)[number];
export type LogLevel = 'debug' | 'info' | 'warn' | 'error';

export type FilterScope = 'title' | 'all';

/** Which posts and files a download takes; see src-tauri/src/jobs/filter.rs. */
export interface PostFilter {
  keywords: string[];
  /** A post needs all of the keywords, not just one. */
  allKeywords: boolean;
  skipWords: string[];
  scope: FilterScope;
  fileSkipWords: string[];
  extensions: string[];
  skipExtensions: string[];
  /** Files smaller or larger than this are skipped (KB); 0 is any size. */
  minSizeKb: number;
  maxSizeKb: number;
  /** Newest posts a creator scan takes; 0 is no limit. */
  maxPosts: number;
}

export const EMPTY_FILTER: Readonly<PostFilter> = Object.freeze({
  keywords: [],
  allKeywords: false,
  skipWords: [],
  scope: 'title',
  fileSkipWords: [],
  extensions: [],
  skipExtensions: [],
  minSizeKb: 0,
  maxSizeKb: 0,
  maxPosts: 0,
} satisfies PostFilter);

export function isFilterEmpty(f: PostFilter): boolean {
  return (
    !f.keywords.length &&
    !f.skipWords.length &&
    !f.fileSkipWords.length &&
    !f.extensions.length &&
    !f.skipExtensions.length &&
    !f.minSizeKb &&
    !f.maxSizeKb &&
    !f.maxPosts
  );
}

export interface Settings {
  language: 'auto' | Locale;
  theme: Theme | 'system';
  look: Look;
  accent: string;
  reduceMotion: 'auto' | 'on' | 'off';
  /** Text and controls in percent (computers; Android follows its system). */
  textSize: number;
  highContrast: boolean;
  /** The four parts of the layout; the presets are in lib/layout.ts. */
  sideMenu: boolean;
  /** Preview and download options beside the posts instead of below them. */
  detailsPanel: boolean;
  /** The downloads along the bottom of every page. */
  downloadList: boolean;
  postView: PostViewKind;
  downloadDir: string;
  downloadMode: DownloadMode;
  concurrency: number;
  requestIntervalMs: number;
  maxRetries: number;
  folderTemplate: string;
  fileTemplate: string;
  archiveTemplate: string;
  conflictAction: ConflictAction;
  skipDownloaded: boolean;
  verifyHashes: boolean;
  previewOnly: PreviewOnlyAction;
  thumbnailFallback: boolean;
  saveContent: ContentFormat;
  saveMetadata: boolean;
  saveLinks: boolean;
  saveComments: boolean;
  saveAnnouncements: boolean;
  /** Also what older versions of edited posts had. */
  saveOlder: boolean;
  stopAtKnown: boolean;
  completeFolders: boolean;
  /** Give files the date of their post. */
  postDates: boolean;
  categories: Record<FileCategory, boolean>;
  speedLimitKbps: number;
  keepAwake: boolean;
  /** Retry failed files after this many minutes (0 off), up to 3 times. */
  autoRetryMinutes: number;
  /** Blur thumbnails and previews until hovered. */
  blurPreviews: boolean;
  /** Notifications without titles or creator names. */
  privateNotifications: boolean;
  /** Offer to download links copied anywhere. */
  watchClipboard: boolean;
  /** Download what posts link to on Mega, Google Drive and other hosts. */
  downloadOutsideLinks: boolean;
  /** Look for such links and passwords in the comments, too. */
  linksInComments: boolean;
  /** Unpack downloaded archives: keep or delete them afterwards. */
  extractArchives: 'off' | 'keep' | 'delete';
  /** Let a paired browser extension hand downloads to the app. */
  bridgeEnabled: boolean;
  /** Hold new downloads below this much free space (MB); 0 is off. */
  minFreeSpaceMb: number;
  scheduleEnabled: boolean;
  /** `HH:MM`, local time. */
  scheduleStart: string;
  scheduleEnd: string;
  fastMode: boolean;
  zipMaxSizeMb: number;
  zipVideosSeparately: boolean;
  filter: PostFilter;
  /** Words taken out of post titles and file names. */
  nameRemove: string[];
  proxy: { mode: ProxyMode; url: string };
  notifications: NotificationLevel;
  watchIntervalMinutes: number;
  recordHistory: boolean;
  logLevel: LogLevel;
  closeToTray: boolean;
  startMinimized: boolean;
  launchAtLogin: boolean;
  checkUpdates: boolean;
  confirmLargeJobs: boolean;
  onboarded: boolean;
}

export const DEFAULT_SETTINGS: Readonly<Settings> = Object.freeze({
  language: 'auto',
  theme: 'midnight',
  look: 'standard',
  accent: ACCENTS[0],
  reduceMotion: 'auto',
  textSize: 100,
  highContrast: false,
  sideMenu: false,
  detailsPanel: false,
  downloadList: false,
  postView: 'grid',
  downloadDir: '',
  downloadMode: 'individual',
  concurrency: 3,
  requestIntervalMs: 1000,
  maxRetries: 5,
  folderTemplate: '{site}/{creator} ({service})/{published:YYYY-MM-DD} {title} [{post_id}]',
  fileTemplate: '{index:2}_{filename}',
  archiveTemplate: '{creator} - {published:YYYY-MM-DD} {title} [{post_id}]',
  conflictAction: 'skip',
  skipDownloaded: true,
  verifyHashes: true,
  previewOnly: 'relay',
  thumbnailFallback: false,
  saveContent: 'txt',
  saveMetadata: false,
  saveLinks: true,
  saveComments: false,
  saveAnnouncements: false,
  saveOlder: false,
  stopAtKnown: false,
  completeFolders: false,
  postDates: false,
  categories: Object.fromEntries(FILE_CATEGORIES.map((c) => [c, true])) as Record<
    FileCategory,
    boolean
  >,
  speedLimitKbps: 0,
  keepAwake: true,
  autoRetryMinutes: 30,
  blurPreviews: false,
  privateNotifications: false,
  watchClipboard: false,
  downloadOutsideLinks: false,
  linksInComments: false,
  extractArchives: 'off',
  bridgeEnabled: false,
  minFreeSpaceMb: 1024,
  scheduleEnabled: false,
  scheduleStart: '01:00',
  scheduleEnd: '07:00',
  fastMode: false,
  zipMaxSizeMb: 0,
  zipVideosSeparately: false,
  filter: EMPTY_FILTER,
  nameRemove: [],
  proxy: { mode: 'system', url: '' },
  notifications: 'all',
  watchIntervalMinutes: 360,
  recordHistory: true,
  logLevel: 'info',
  closeToTray: true,
  startMinimized: false,
  launchAtLogin: false,
  checkUpdates: true,
  confirmLargeJobs: true,
  onboarded: false,
} satisfies Settings);

/** Maps a system UI language (`pt-BR`, `zh-Hans-CN`, `en-US`) to a locale. */
export function resolveLocale(preference: Settings['language'], uiLanguage: string): Locale {
  if (preference !== 'auto') {
    // A language from an old or edited settings file that the app lacks.
    return (LOCALES as readonly string[]).includes(preference) ? preference : 'en';
  }
  const [base = '', ...rest] = uiLanguage.toLowerCase().split(/[-_]/);
  // (The script says more than the place: `zh-Hans-HK` is simplified.)
  const traditional = rest.includes('hant') || rest.some((r) => ['tw', 'hk', 'mo'].includes(r));
  if (base === 'zh') return traditional && !rest.includes('hans') ? 'zh_TW' : 'zh_CN';
  if (base === 'pt') return 'pt_BR';
  // Older names of the same languages.
  if (base === 'tl') return 'fil';
  if (base === 'in') return 'id';
  return (LOCALES as readonly string[]).includes(base) ? (base as Locale) : 'en';
}

// ---------------------------------------------------------------------- jobs

export type JobStatus =
  'resolving' | 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'cancelled';
export type ItemStatus = 'pending' | 'active' | 'done' | 'failed' | 'skipped' | 'cancelled';
export type SkipReason =
  | 'duplicate'
  | 'preview-only'
  | 'no-relay'
  | 'exists'
  | 'empty'
  | 'size'
  | 'gone'
  | 'left-out'
  | 'browser';
export type JobAction =
  'pause' | 'resume' | 'cancel' | 'retry' | 'redownload' | 'remove' | 'top' | 'up' | 'down';

export type WhenDone = 'nothing' | 'quit' | 'sleep' | 'shutdown';

/** Why new transfers do not start although downloads are queued. */
export type Hold =
  | { kind: 'schedule'; opensAt: number }
  | { kind: 'disk'; free: number; need: number; folder: string; others?: boolean }
  | { kind: 'organizing' };

/** An image or video in the Library (files the app downloaded). */
export interface MediaFile {
  hash: string;
  name: string;
  kind: 'image' | 'video';
  size: number;
  path: string;
  at: number;
  /** The ZIP or comic it is in. */
  archive?: string;
  /** Demo backend only: where to show it from. */
  demo?: { src: string; thumb: string };
}

export interface MediaPost {
  /** `service:creator:post`. */
  key: string;
  service: string;
  site: SiteId;
  creatorId: string;
  postId: string;
  title: string;
  creatorName: string;
  /** `service:creator`, or a stand-in for creators known only by a folder. */
  creatorKey: string;
  folder: string;
  /** When its newest file was saved. */
  at: number;
  /** When it was posted, where its folder or files are named with the day. */
  posted: number | null;
  files: MediaFile[];
}

export interface MediaCreator {
  key: string;
  service: string;
  site: SiteId;
  creatorId: string;
  name: string;
  posts: number;
  images: number;
  videos: number;
  bytes: number;
  at: number;
}

export interface Gallery {
  creators: MediaCreator[];
  posts: MediaPost[];
  images: number;
  videos: number;
  bytes: number;
  missing: number;
  /** Folders of files that cannot be reached: a drive that is not there. */
  unreachable?: string[];
  /** The folders held more than the app looks through. */
  cut?: boolean;
  /** Changes when anything else here does. */
  revision?: string;
}

/** For each word asked for, the posts that have it in their texts or tags. */
export interface WordHits {
  words: string[];
  posts: string[][];
}

/** Where in a post the words were found. */
export interface FoundIn {
  tags: string[];
  text: string | null;
  /** Tags the computer found in its pictures, as ids (`aiTag.<id>`). */
  seen: string[];
}

/** Why a download of an add-on stopped. */
export type AddonWhy = 'full' | 'cannotWrite' | 'network' | 'checksum' | 'gone';
export type AddonDamage = 'files' | 'missing';
/** Why an add-on's work in the background waits. */
export type AddonWait = 'paused' | 'downloads' | 'battery' | 'busy' | 'trouble';

export type AddonState =
  | { state: 'notHere' }
  | { state: 'absent' }
  | { state: 'fetching'; done: number; total: number; offline: boolean }
  | { state: 'paused'; done: number; total: number; why: AddonWhy | null }
  | { state: 'checking' }
  | { state: 'ready' }
  | { state: 'updateThere' }
  | { state: 'damaged'; why: AddonDamage }
  | { state: 'removing'; stuck: boolean };

export interface AddonWork {
  done: number;
  total: number;
  failed: number;
  waiting: AddonWait | null;
}

/** An optional extra of the app, and where it stands. */
export type AddonInfo = AddonState & {
  id: string;
  version: number;
  /** Bytes still to fetch. */
  download: number;
  /** Bytes on disk now, the tags it found included. */
  installed: number;
  license: string;
  /** The host it is downloaded from. */
  source: string;
  on: boolean;
  /** An installed version or found tags exist. */
  kept: boolean;
  work: AddonWork | null;
};

export interface BridgePairing {
  id: string;
  name: string;
  createdAt: number;
  lastUsedAt: number | null;
}

export interface BridgeStatus {
  running: boolean;
  port: number | null;
  pairings: BridgePairing[];
  code: string | null;
  codeExpiresAt: number | null;
  /** Why the bridge is not running although it is on, when the backend says. */
  error?: string | null;
}

export interface QueueStatus {
  hold: Hold | null;
  whenDone: WhenDone;
  /** When the when-done action fires (epoch ms), during its countdown. */
  actionAt: number | null;
  awake: boolean;
  /** Media hosts that are not answering (only thumbnails work). */
  downSites: string[];
  /** Something waits for the network. */
  offline?: boolean;
}

export interface CreatorInfo {
  service: string;
  id: string;
  name: string;
}

export interface PostRef {
  service: string;
  creatorId: string;
  postId: string;
}

export interface JobOverrides {
  mode?: DownloadMode;
  categories?: FileCategory[];
  saveContent?: ContentFormat;
  saveMetadata?: boolean;
  saveComments?: boolean;
  saveAnnouncements?: boolean;
  saveOlder?: boolean;
  downloadLinks?: boolean;
  linksInComments?: boolean;
  previewOnly?: PreviewOnlyAction;
  skipDownloaded?: boolean;
  downloadDir?: string;
  /** Replaces the filter from the settings. */
  filter?: PostFilter;
  /** Only these of the posts' outside links. */
  onlyLinks?: string[];
  /** Only these files behind them, picked by hand. */
  linkFiles?: string[];
  /** What a locked link gave when its password was typed. */
  openedLink?: string;
}

export type JobRequest =
  | {
      kind: 'link';
      url: string;
      /** What the share is called, when it is known. */
      title?: string | null;
      options?: JobOverrides;
    }
  | {
      kind: 'search';
      site: SiteId;
      query: string;
      /** How many of the results are looked at. */
      limit: number;
      options?: JobOverrides;
    }
  | {
      kind: 'posts';
      title?: string;
      creator?: CreatorInfo | null;
      posts: Array<{ post: Post; fileIndexes?: number[] }>;
      options?: JobOverrides;
    }
  | {
      kind: 'refs';
      title?: string;
      creator?: CreatorInfo | null;
      refs: PostRef[];
      options?: JobOverrides;
    }
  | {
      kind: 'creator';
      service: string;
      creatorId: string;
      query?: string | null;
      /** Only posts with this tag. */
      tag?: string | null;
      postIds?: string[];
      since?: string | null;
      until?: string | null;
      options?: JobOverrides;
    };

export interface JobStats {
  total: number;
  done: number;
  failed: number;
  skipped: number;
  /** Skipped because they were downloaded before and are still there. */
  already?: number;
  /** Links only a web browser can open (counted as skipped, too). */
  browser?: number;
  /** Items with an archive that is still packed. */
  packed?: number;
  cancelled: number;
  active: number;
  bytes: number;
  totalBytes: number;
  partial: number;
}

/** What the library knows now about posts and files on show. */
export interface PostMarks {
  /** Keys (`service:creator:post`) of the posts downloaded completely. */
  downloaded: string[];
  /** Keys of the posts opened before. */
  seen: string[];
  /** Hashes of the files downloaded and still there. */
  known: string[];
}

export interface JobSummary {
  id: string;
  title: string;
  subtitle: string;
  creator: CreatorInfo | null;
  status: JobStatus;
  mode: DownloadMode;
  createdAt: number;
  startedAt: number | null;
  finishedAt: number | null;
  postCount: number;
  stats: JobStats;
  scan: { pages: number; posts: number; matched: number } | null;
  /** Ended before all its posts were looked up; a retry goes on with them. */
  lookupLeft?: boolean;
  error: string | null;
  speed: number;
  current: string[];
  folder: string;
  /** The page it came from, to open in Browse again. */
  browseUrl?: string | null;
}

export interface ItemView {
  id: string;
  kind: 'file' | 'text' | 'zip' | 'link' | 'browser';
  label: string;
  path: string;
  target: string | null;
  status: ItemStatus;
  bytes: number;
  totalBytes: number;
  attempts: number;
  error: string | null;
  skipReason: SkipReason | null;
  fallback: boolean;
  service: string;
  creatorId: string;
  postId: string;
  building: boolean;
  /** The outside link it is for. */
  link?: string | null;
  /** How the files behind that link are. */
  files?: { total: number; done: number; failed: number } | null;
  /** An archive of it is being unpacked. */
  unpacking?: boolean;
  /** The first of its archives that is still packed. */
  left?: Left | null;
}

/** Why an archive is still packed. */
export type LeftWhy =
  'locked' | 'wrongPassword' | 'missing' | 'damaged' | 'noRoom' | 'stopped' | 'notWritten' | 'gone';

export interface Left {
  path: string;
  why: LeftWhy;
  /** The part that is not there. */
  part?: string | null;
}

/** An archive the Unpack tool found, whole or in parts. */
export interface FoundArchive {
  id: number;
  name: string;
  path: string;
  size: number;
  parts: number;
  locked: boolean;
  damaged: boolean;
  /** Its folder is there already. */
  unpacked: boolean;
  missing: string | null;
  step: 'listed' | 'waiting' | 'unpacking' | 'done' | 'failed';
  why: LeftWhy | null;
  /** It was to go to the Recycle Bin and could not. */
  kept: boolean;
}

export interface UnpackStatus {
  phase: 'idle' | 'looking' | 'ready' | 'working';
  archives: FoundArchive[];
  /** Bytes written of the archive at work, and all it has (0: not known). */
  done: number;
  total: number;
  /** There are more archives than are listed. */
  more: boolean;
}

export interface BatchResult {
  url: string;
  jobId: string | null;
  error: string | null;
  duplicate: boolean;
}

// ------------------------------------------------------------------- library

export interface HistoryEntry {
  id: string;
  title: string;
  subtitle: string;
  creator: CreatorInfo | null;
  mode: DownloadMode;
  status: JobStatus;
  createdAt: number;
  startedAt: number | null;
  finishedAt: number;
  postCount: number;
  files: { done: number; failed: number; skipped: number };
  bytes: number;
  folder: string;
  firstFile: string | null;
  refs: PostRef[];
  errors: string[];
}

export interface NewPost {
  id: string;
  title: string;
  published: string | null;
  files: number;
}

export interface WatchEntry {
  key: string;
  service: string;
  creatorId: string;
  /** Only the posts with this tag. */
  tag?: string | null;
  /** The id of a Discord channel, once known: names change. */
  channel?: string | null;
  /** The creator's name. */
  name: string;
  addedAt: number;
  lastCheckedAt: number | null;
  newPosts: NewPost[];
  error: string | null;
  autoDownload: boolean;
  options?: WatchOptions;
}

/** Per-creator watchlist choices; empty fields use the settings. */
export interface WatchOptions {
  downloadDir?: string | null;
  mode?: DownloadMode | null;
  filter?: PostFilter | null;
  /** Only these kinds of files; without it the ones Settings name. */
  categories?: FileCategory[] | null;
}

export interface LibraryStats {
  downloads: number;
  files: number;
  failed: number;
  skipped: number;
  bytes: number;
  posts: number;
  creators: number;
  knownFiles: number;
  firstAt: number | null;
  lastAt: number | null;
  topCreators: Array<{
    service: string;
    id: string;
    name: string;
    files: number;
    bytes: number;
    downloads: number;
  }>;
  months: Array<{ month: string; files: number; bytes: number }>;
  categories: Partial<Record<FileCategory, number>>;
}

export interface MissingPost {
  post: string;
  hashes: string[];
  example: string;
  count: number;
}

// ------------------------------------------------------------------ organize

/** A creator to look at when organizing. */
export interface OrganizeCreator {
  service: string;
  id: string;
  name: string;
}

/** A creator the files in the folder point to. */
export interface OrganizeCandidate extends OrganizeCreator {
  files: number;
  /** Recorded by the app when it downloaded them (else read from folder names). */
  recorded: boolean;
}

export interface OrganizeFound {
  source: string;
  target: string;
  files: number;
  creators: OrganizeCandidate[];
  /** Folder names that look like a creator's but match none. */
  unmatched: string[];
}

export type OrganizePhase =
  | 'idle'
  | 'posts'
  | 'hashing'
  | 'ready'
  | 'applying'
  | 'remembering'
  | 'undoing'
  | 'done'
  | 'failed'
  | 'cancelled';

/** Files and posts the library did not know before. */
export interface Remembered {
  files: number;
  posts: number;
}

export interface OrganizeReport {
  moved: number;
  /** [path, reason] of files that could not be moved (the first ones). */
  failed: Array<[string, string]>;
  /** How many could not be moved. */
  failedCount: number;
  /** The run moved files back (an undo). */
  undo: boolean;
  remembered: Remembered;
  /** The run only remembered files: nothing was to be moved. */
  rememberOnly: boolean;
}

export interface OrganizeStatus {
  phase: OrganizePhase;
  done: number;
  total: number;
  current: string;
  error: string | null;
  report: OrganizeReport | null;
  /** The last run that can be undone. */
  undo: { at: number; files: number } | null;
}

export interface OrganizeMove {
  from: string;
  to: string;
  title: string;
  creator: string;
  /** Not recognised itself; goes along with its post's folder. */
  companion: boolean;
  /** Its name was taken: it gets a number. */
  numbered: boolean;
}

export interface OrganizePreview {
  source: string;
  target: string;
  files: number;
  moves: OrganizeMove[];
  inPlace: number;
  duplicates: number;
  unknown: number;
  unknownExamples: string[];
  /** Files whose content a post of these creators has. */
  recognised: number;
  /** What only remembering them would add. */
  newFiles: number;
  newPosts: number;
  creators: Array<OrganizeCreator & { posts: number; error: string | null }>;
}

/** What restoring a backup added. */
export interface RestoreReport {
  watch: number;
  favorites: number;
  history: number;
  /** Downloaded files the backup names, and those found in the download folder. */
  files: number;
  found: number;
  /** Posts that count as downloaded now. */
  posts: number;
}

export interface LibraryCheck {
  checked: number;
  missingFiles: number;
  posts: MissingPost[];
  /** Folders of missing files that cannot be reached. */
  unreachable?: string[];
}

/** What reading every saved file found so far. */
export interface HealthStatus {
  phase: 'idle' | 'reading' | 'stopped' | 'done';
  total: number;
  done: number;
  bytes: number;
  healthy: number;
  damaged: number;
  /** The first of them; so with the others. */
  damagedFiles: string[];
  changed: number;
  changedFiles: string[];
  missing: number;
  unread: number;
  unreadFiles: string[];
}

export interface Favorite {
  key: string;
  kind: 'post' | 'creator';
  service: string;
  creatorId: string;
  postId: string | null;
  /** Of a creator: only the posts with this tag. */
  tag?: string | null;
  title: string;
  creatorName: string | null;
  note: string;
  addedAt: number;
  lastDownloadedAt: number | null;
}

export interface Counts {
  files: number;
  posts: number;
  history: number;
  watch: number;
  favorites: number;
}

export interface LogEntry {
  id: number;
  at: number;
  level: LogLevel;
  message: string;
  detail: string | null;
}

export interface UpdateInfo {
  current: string;
  latest: string | null;
  available: boolean;
  /** Where official builds are (Ko-fi). */
  url: string;
  sourceUrl: string;
  error: string | null;
}

export interface AppInfo {
  version: string;
  platform: string;
  arch: string;
  dataDir: string;
  logFile: string | null;
  userAgent: string;
  args: string[];
  channel: 'official' | 'source';
  /** A crash report from an earlier run that has not been shown yet. */
  lastCrash: string | null;
  /** Data is kept next to the program. */
  portable?: boolean;
  /** A fresh install: the setup screen comes first. */
  setupPending?: boolean;
  /** Where a library that could not be read was moved at start. */
  damagedLibrary?: string | null;
  /** Keeping awake, sleep and shut down can work (a Linux needs systemd). */
  powerControl?: boolean;
}

export interface TemplatePreview {
  file: string;
  archive: string;
  folderError: string | null;
  fileError: string | null;
  archiveError: string | null;
}

export interface CheckReport {
  checked: number;
  found: number;
  failed: number;
}

// ------------------------------------------------------------ make a PDF

/** Each page as large as its picture, or paper to print on. */
export type PdfPaper = 'picture' | 'a4' | 'letter';

export interface PdfChapter {
  title: string;
  /** A title page: a picture, base64. */
  cover?: string;
  /** Library ids of the pictures, in the order of the pages. */
  files: string[];
}

export interface PdfDocument {
  /** The file's, without its ending. */
  name: string;
  title: string;
  author: string;
  chapters: PdfChapter[];
}

export interface PdfRequest {
  documents: PdfDocument[];
  folder: string | null;
  paper: PdfPaper;
  smaller: boolean;
  /** A new file after so many pages. */
  split: number | null;
}

export interface PdfStatus {
  phase: 'idle' | 'making' | 'stopped' | 'failed' | 'done';
  /** Pictures. */
  total: number;
  done: number;
  folder: string;
  made: Array<{ path: string; pages: number; bytes: number }>;
  madeCount: number;
  bytes: number;
  leftOut: number;
  leftOutFiles: string[];
  error: string | null;
}

/** Names of followed or starred creators, by what moving them to another site does. */
export interface MovedCreators {
  ready: string[];
  already: string[];
  missing: string[];
}
