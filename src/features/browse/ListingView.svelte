<script lang="ts">
  import { describeError } from '../../ui/state/errors';
  import { onDestroy, onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { pageUrls, siteName, SITES, type SiteId } from '../../lib/urls';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import type { JobOverrides, Post } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import DownloadBar from './DownloadBar.svelte';
  import { queueJob, sampleFile } from './queue';
  import PostFilters from './PostFilters.svelte';
  import { activeCount, noFilter, passes } from './postFilter';
  import PostList from './PostList.svelte';
  import { hidden, isHidden, loadHidden } from './hidden.svelte';
  import { keep, kept } from '../../lib/remember';
  import { marksOf, onStale } from './marks.svelte';

  let {
    initialQuery,
    initialSite = 'pawchive',
    onaddress,
    active = true,
  }: {
    initialQuery: string | null;
    initialSite?: SiteId;
    /** What the list shows now: its address for the link bar, and the search
        and site it takes to show it again. */
    onaddress?: (url: string, query: string | null, site: SiteId) => void;
    /** It is the page on top, not one kept for going back. */
    active?: boolean;
  } = $props();

  let site = $state<SiteId>('pawchive');
  const PAGE = 50;

  let posts = $state<Post[]>([]);
  let downloaded = $state(new Set<string>());
  let opened = $state(new Set<string>());
  let selected = $state(new Set<string>());
  // Recent posts mix services, and two of them can share a post id.
  const keyOf = (p: Post) => `${p.service}:${p.creatorId}:${p.id}`;
  /** The creators' names, as far as they are known. */
  let names = $state<Record<string, string>>({});
  const nameOf = (p: Post) => names[`${p.service}:${p.creatorId}`] ?? p.creatorId;
  let offset = $state(0);
  let end = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let query = $state('');
  let applied = $state<string | null>(null);
  let busy = $state(false);
  /** How many posts the search finds in all, where the site says it. */
  let total = $state<number | null>(null);
  /** The first results of a search can be downloaded without picking them:
   * how, while it is asked how many. */
  let asked = $state<{ query: string; options: JobOverrides } | null>(null);
  const LIMITS = [50, 100, 250, 500, 1000];
  /** No more than it takes to have them all. */
  const limits = $derived(LIMITS.filter((_, i) => !total || total > (LIMITS[i - 1] ?? 0)));
  let wanted = $state(100);
  const limit = $derived(Math.min(wanted, limits.at(-1)!));
  /** What of the loaded posts is shown. */
  let filter = $state(noFilter());
  let filtersOpen = $state(kept('pdl.listingFilters', false));
  const activeFilters = $derived(activeCount(filter));
  /** Without the posts of hidden creators. */
  const visible = $derived(posts.filter((p) => !isHidden(p.service, p.creatorId)));
  const shown = $derived(visible.filter((p) => passes(filter, p, downloaded)));
  /** The ticked ones that can be downloaded: a creator may have been hidden
   * since, and the button must count what it takes. */
  const picked = $derived(visible.filter((p) => selected.has(keyOf(p))));
  let loadingAll = $state(false);
  let stopAll = false;
  // Bumped when the list starts over: an answer for an earlier site or
  // query that arrives late is dropped.
  let generation = 0;

  onStale(
    () => active,
    async () => {
      const marks = await marksOf(posts);
      if (!marks) return;
      downloaded = marks.downloaded(downloaded);
      opened = marks.opened(opened);
    },
  );

  /** False when it did not come, or the list started over meanwhile. */
  async function loadMore(): Promise<boolean> {
    const current = generation;
    loading = true;
    error = null;
    try {
      const page = await api.getRecentPosts(offset, applied, site);
      if (current !== generation) return false;
      const seen = new Set(posts.map(keyOf));
      posts = [...posts, ...page.posts.filter((p) => !seen.has(keyOf(p)))];
      downloaded = new Set([...downloaded, ...page.downloaded]);
      opened = new Set([...opened, ...(page.seen ?? [])]);
      offset += PAGE;
      total = page.total ?? null;
      names = { ...names, ...page.names };
      // `full` says the site sent a whole page even when broken entries
      // were dropped; older backends leave it out.
      if (!(page.full ?? page.posts.length >= PAGE)) end = true;
      return true;
    } catch (e) {
      if (current !== generation) return false;
      // With posts on screen already they stay, and a note says it.
      if (posts.length) toast(describeError(e), 'error');
      else error = describeError(e);
      return false;
    } finally {
      if (current === generation) loading = false;
    }
  }

  // (The page was left.)
  onDestroy(() => (stopAll = true));

  /** Every result of a search, a page at a time. */
  async function loadAll() {
    loadingAll = true;
    stopAll = false;
    while (!end && !stopAll) {
      if (!(await loadMore())) break;
    }
    loadingAll = false;
  }

  function reset(q: string | null) {
    generation += 1;
    loading = false;
    stopAll = true;
    applied = q;
    query = q ?? '';
    posts = [];
    offset = 0;
    end = false;
    selected = new Set();
    const url = pageUrls.recent(site) + (q ? `?q=${encodeURIComponent(q)}` : '');
    onaddress?.(url, q, site);
    void loadMore();
  }

  /** Nothing is picked and nothing filtered out: the button is for what the
   * search finds. */
  const found = $derived(posts.length && !picked.length && !activeFilters ? applied : null);
  /** Nothing is picked: the button is for what the filters leave. */
  const matching = $derived(!picked.length && activeFilters > 0 && shown.length > 0);

  onMount(() => {
    void loadHidden();
    site = initialSite;
    reset(initialQuery);
  });

  async function downloadFound({ query, options }: { query: string; options: JobOverrides }) {
    asked = null;
    busy = true;
    const request = { kind: 'search', site, query, limit, options } as const;
    await queueJob(request, t('toast.queuedSearch', { query }), sampleFile(posts));
    busy = false;
  }

  async function download(options: JobOverrides) {
    busy = true;
    const chosen = picked.length ? picked : shown;
    const refs = chosen.map((p) => ({ service: p.service, creatorId: p.creatorId, postId: p.id }));
    const queued = await queueJob(
      { kind: 'refs', title: t('selection.jobTitle', { count: refs.length }), refs, options },
      t('toast.queuedPosts', { count: refs.length }),
      sampleFile(chosen),
    );
    if (queued) selected = new Set();
    busy = false;
  }
</script>

<section class="listing" in:fade|global={{ duration: 200 }}>
  <header>
    <div>
      <h2>{applied ? t('listing.searchTitle', { query: applied }) : t('listing.recentTitle')}</h2>
      <p class="faint">
        {t('listing.body', { site: SITES.find((s) => s.id === site)!.name })}
      </p>
    </div>
    <Segmented
      size="sm"
      label={t('search.site')}
      bind:value={site}
      onchange={() => {
        const typed = query;
        reset(applied);
        query = typed;
      }}
      options={SITES.map((s) => ({ value: s.id, label: s.name }))}
    />
    <form
      onsubmit={(e) => {
        e.preventDefault();
        reset(query.trim() || null);
      }}
    >
      <TextInput
        label={t('listing.search')}
        placeholder={t('listing.search')}
        icon="search"
        bind:value={query}
        clearable
      />
      <Button size="sm" type="submit">{t('common.search')}</Button>
    </form>
  </header>

  {#if error}
    <LoadError title={t('listing.loadFailed')} {error} onretry={loadMore} />
  {:else if loading && !posts.length}
    <div class="loading"><Spinner size={22} /><span>{t('common.loading')}</span></div>
  {:else}
    <div class="bar">
      <span class="faint mono-num">
        {activeFilters
          ? t('creator.loaded', { shown: shown.length, total: posts.length })
          : end || total
            ? t('creator.loaded', {
                shown: posts.length,
                total: end ? posts.length : total!,
              })
            : t('creator.loadedSoFar', { count: posts.length })}
      </span>
      <Chip
        label={t('creator.filters')}
        count={activeFilters || undefined}
        active={filtersOpen}
        onclick={() => {
          filtersOpen = !filtersOpen;
          keep('pdl.listingFilters', filtersOpen);
        }}
      />
      <span class="pick">
        {#if posts.length}
          <Button
            size="sm"
            variant="ghost"
            onclick={() => (selected = new Set([...selected, ...shown.map(keyOf)]))}
          >
            {t('common.selectAll')}
          </Button>
        {/if}
        {#if selected.size}
          <Button size="sm" variant="ghost" onclick={() => (selected = new Set())}>
            {t('common.selectNone')}
          </Button>
        {/if}
      </span>
      {#if filtersOpen}
        <PostFilters
          value={filter}
          downloaded={downloaded.size}
          onchange={(next) => (filter = next)}
        />
      {/if}
    </div>
    {#if visible.length < posts.length}
      <p class="faint left-out">
        {t('hidden.postsLeftOut', { count: posts.length - visible.length })}
      </p>
    {/if}
    <PostList
      posts={shown}
      {selected}
      {downloaded}
      seen={opened}
      onopen={(post) => (opened = new Set([...opened, post.id]))}
      {nameOf}
      {keyOf}
      none={activeFilters ? 'creator.noMatches' : applied ? 'posts.notFound' : 'posts.none'}
      onchange={(next) => (selected = next)}
    />
    {#if !end}
      <div class="more">
        {#if loadingAll}
          <span class="faint mono-num">
            <Spinner size={14} />
            {t('creator.loadingAll', { count: posts.length })}
          </span>
          <Button size="sm" variant="ghost" icon="stop" onclick={() => (stopAll = true)}>
            {t('common.stop')}
          </Button>
        {:else}
          <Button size="sm" icon="plus" {loading} onclick={loadMore}>
            {t('creator.loadMore')}
          </Button>
          <!-- The newest posts of a whole site have no end. -->
          {#if applied}
            <Button
              size="sm"
              variant="ghost"
              icon="downloadMultiple"
              disabled={loading}
              onclick={loadAll}
            >
              {t('creator.loadAll')}
            </Button>
          {/if}
        {/if}
      </div>
    {/if}
  {/if}
  <!-- Outside of what a search replaces: the folder, the format and the
       filters chosen in it stay. -->
  <DownloadBar
    filters={found ? 'posts' : 'files'}
    label={found
      ? t('listing.downloadAll')
      : matching
        ? t('creator.downloadMatching')
        : t('selection.download', { count: picked.length })}
    disabled={!found && !matching && !picked.length}
    {busy}
    ondownload={(options) => (found ? (asked = { query: found, options }) : download(options))}
  />
  {#if asked}
    {@const what = asked}
    <Dialog
      open
      title={t('listing.allTitle', { query: what.query })}
      width={560}
      confirmLabel={t('listing.allGo', { count: fmt.number(limit) })}
      onconfirm={() => downloadFound(what)}
      oncancel={() => (asked = null)}
    >
      <p>{t('listing.allBody', { site: siteName(site) })}</p>
      {#if hidden.creators.length}<p>{t('listing.allHidden')}</p>{/if}
      {#if total}<p>{t('listing.allTotal', { count: total })}</p>{/if}
      <Segmented
        label={t('listing.allCount')}
        value={limit}
        onchange={(n) => (wanted = n)}
        options={limits.map((n) => ({ value: n, label: fmt.number(n) }))}
      />
      <p>{t('listing.allSlow')}</p>
    </Dialog>
  {/if}
</section>

<style>
  .listing {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: flex-end;
    gap: 16px;
    flex-wrap: wrap;
  }
  h2 {
    font-size: var(--fs-2xl, 28px);
    font-weight: 800;
    letter-spacing: -0.03em;
  }
  form {
    display: flex;
    gap: 8px;
    align-items: center;
    min-width: min(320px, 100%);
  }
  form :global(> :first-child) {
    flex: 1;
    min-width: 0;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: 10px 18px;
  }
  .pick {
    display: inline-flex;
    gap: 18px;
    margin-left: auto;
  }
  .listing > :global(.posts) {
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 80px 0;
    color: var(--text-dim);
  }
  .more {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    align-items: center;
    gap: 6px 18px;
  }
  .more span {
    display: inline-flex;
    align-items: center;
    gap: 10px;
  }
  @media (max-width: 760px) {
    form {
      flex: 1 1 100%;
    }
  }
</style>
