/**
 * The supported sites and their page URLs (the Rust side builds the same
 * ones). A service is bare on Pawchive (`patreon`) and carries its site
 * elsewhere (`patreon@kemono`), exactly as the Rust side stores it.
 */

export type SiteId = 'pawchive' | 'kemono' | 'coomer';

export const SITES: ReadonlyArray<{ id: SiteId; name: string; host: string }> = [
  { id: 'pawchive', name: 'Pawchive', host: 'pawchive.pw' },
  { id: 'kemono', name: 'Kemono', host: 'kemono.cr' },
  { id: 'coomer', name: 'Coomer', host: 'coomer.st' },
];

/** Every domain a site used; old links still open. */
const DOMAINS: Record<SiteId, readonly string[]> = {
  pawchive: ['pawchive.pw'],
  kemono: ['kemono.cr', 'kemono.su', 'kemono.party'],
  coomer: ['coomer.st', 'coomer.su', 'coomer.party'],
};

/** True when the text mentions a supported site (for paste and drop). */
export function mentionsSite(text: string): boolean {
  return /(?:pawchive\.pw|kemono\.(?:cr|su|party)|coomer\.(?:st|su|party))\//i.test(text);
}

/** The endings of the files the app knows (the Rust side goes by their kind). */
const ENDINGS =
  'jpe?g|png|gif|webp|avif|bmp|tiff?|jfif|heic|psd|clip|svg|mp4|m4v|webm|mkv|mov|avi|wmv|flv|mpe?g|ts|mp3|wav|flac|og[ga]|m4a|aac|opus|wma|zip|rar|7z|tar|gz|tgz|bz2|xz|zst|lzh|cbz|pdf|docx?|xlsx?|pptx?|odt|epub|rtf|txt|csv|srt|ass|vtt';
// (Not what this computer serves: a picture of the app's own, dragged.)
const FILE_LINK = new RegExp(
  `\\bhttps?://(?![^/\\s]*(?:localhost|127\\.0\\.0\\.1))[^/\\s?#]+/[^\\s?#]*\\.(?:${ENDINGS})(?=[?#.,;:!)\\]>]*(?:\\s|$)|[?#])`,
  'i',
);

/** True when the text has a link straight to a file, on any server. */
export function mentionsFile(text: string): boolean {
  return FILE_LINK.test(text) || /\bcatbox\.moe\//i.test(text);
}

/** True when the text has a link the app opens: of a site, of a host whose
 *  shares it downloads, or straight to a file (for paste and drop). */
export function mentionsLink(text: string): boolean {
  return (
    mentionsSite(text) ||
    mentionsFile(text) ||
    /\b(?:mega\.nz|mega\.co\.nz|mega\.io|drive\.google\.com|docs\.google\.com|dropbox\.com|pixeldrain\.com|mediafire\.com)\//i.test(
      text,
    )
  );
}

export function siteOf(host: string): SiteId | null {
  const h = host.toLowerCase().replace(/\.$/, '');
  for (const [id, domains] of Object.entries(DOMAINS) as Array<[SiteId, readonly string[]]>) {
    if (domains.some((d) => h === d || h.endsWith(`.${d}`))) return id;
  }
  return null;
}

/** The site's page that lists its creators, with what it is searched for. */
export function creatorListOf(text: string): { site: SiteId; query: string } | null {
  const found = /^(?:https?:\/\/)?(?:www\.)?([^/?#]+)\/artists\/?(\?[^#]*)?(?:#|$)/i.exec(text);
  const site = found && siteOf(found[1]!);
  if (!found || !site) return null;
  return { site, query: new URLSearchParams(found[2]).get('q')?.trim() ?? '' };
}

export function splitService(service: string): { site: SiteId; service: string } {
  const at = service.lastIndexOf('@');
  if (at < 0) return { site: 'pawchive', service };
  const site = service.slice(at + 1) as SiteId;
  return {
    site: SITES.some((s) => s.id === site) ? site : 'pawchive',
    service: service.slice(0, at),
  };
}

export function siteName(site: SiteId): string {
  return SITES.find((s) => s.id === site)?.name ?? 'Pawchive';
}

export function siteOrigin(site: SiteId): string {
  return `https://${SITES.find((s) => s.id === site)?.host ?? 'pawchive.pw'}`;
}

/** "patreon" or "patreon on Kemono", for showing a service to people. */
export function serviceLabel(service: string): string {
  const s = splitService(service);
  return s.site === 'pawchive' ? s.service : `${s.service} / ${siteName(s.site)}`;
}

const e = encodeURIComponent;

/** Discord servers are shown as creators, and their channels as tags. */
export const isDiscord = (service: string) => splitService(service).service === 'discord';

/** The watchlist's key of a creator, or of one of their tags. */
export function watchKey(service: string, creatorId: string, tag?: string | null): string {
  const creator = `${service}:${creatorId}`;
  return tag ? `${creator}?${tag.toLowerCase()}` : creator;
}

/** A creator's name, with the tag their posts are narrowed to. */
export const withTag = (name: string, tag?: string | null) => (tag ? `${name} #${tag}` : name);

/** The page a download came from: its post, else its creator. */
export function browseUrlOf(
  creator: { service: string; id: string } | null | undefined,
  refs: ReadonlyArray<{ service: string; creatorId: string; postId: string }>,
): string | null {
  const [only] = refs;
  if (refs.length === 1 && only) return pageUrls.post(only.service, only.creatorId, only.postId);
  if (creator) return pageUrls.creator(creator.service, creator.id);
  const first = refs[0];
  if (first && refs.every((r) => r.service === first.service && r.creatorId === first.creatorId)) {
    return pageUrls.creator(first.service, first.creatorId);
  }
  return null;
}

/** Whose page an address of `pageUrls` is, and of which post; null for any other. */
export function refOfPage(
  url: string | null | undefined,
): { service: string; creatorId: string; postId: string | null } | null {
  const found =
    /^https:\/\/([^/]+)\/([^/]+)\/(?:user|server)\/([^/?#]+)(?:\/post\/([^/?#]+))?/.exec(url ?? '');
  const site = found && siteOf(found[1]!);
  if (!found || !site) return null;
  const service = decodeURIComponent(found[2]!);
  return {
    service: site === 'pawchive' ? service : `${service}@${site}`,
    creatorId: decodeURIComponent(found[3]!),
    postId: found[4] ? decodeURIComponent(found[4]) : null,
  };
}

export const pageUrls = {
  post: (service: string, creatorId: string, postId: string) => {
    const s = splitService(service);
    if (s.service === 'discord') {
      const [channel = '', message = ''] = postId.split('-');
      return `${pageUrls.creator(service, creatorId)}/${e(channel)}#${e(message)}`;
    }
    return `${siteOrigin(s.site)}/${e(s.service)}/user/${e(creatorId)}/post/${e(postId)}`;
  },
  /** The creator's posts, or only those with a tag. */
  creator: (service: string, creatorId: string, tag?: string | null): string => {
    const s = splitService(service);
    const kind = s.service === 'discord' ? 'server' : 'user';
    const page = `${siteOrigin(s.site)}/${e(s.service)}/${kind}/${e(creatorId)}`;
    return tag ? `${page}?tag=${e(tag)}` : page;
  },
  /**
   * A creator's picture. Null in the website's live demo (built with
   * `--mode demo`), so a visitor's browser never asks the real sites for one.
   */
  icon: (service: string, creatorId: string): string | null => {
    if (import.meta.env.MODE === 'demo') return null;
    const s = splitService(service);
    const origin =
      s.site === 'pawchive' ? siteOrigin(s.site) : `https://img.${siteOrigin(s.site).slice(8)}`;
    return `${origin}/icons/${e(s.service)}/${e(creatorId)}`;
  },
  recent: (site: SiteId) => `${siteOrigin(site)}/posts`,
};
