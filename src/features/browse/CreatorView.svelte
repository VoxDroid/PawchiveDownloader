<script lang="ts">
  import { siteSrc } from '../../lib/media';
  import { serviceLabel } from '../../lib/urls';
  import { describeError } from '../../ui/state/errors';
  import { fade } from 'svelte/transition';
  import { api, openUrl } from '../../lib/api';
  import type { Creator, CreatorView, JobOverrides, Post } from '../../lib/types';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { shell } from '../../ui/state/layout.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import DateField from '../../ui/components/DateField.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import DownloadBar from './DownloadBar.svelte';
  import { queueJob, sampleFile } from './queue';
  import PostDetails from './PostDetails.svelte';
  import PostList from './PostList.svelte';
  import { rememberRecent } from './batch.svelte';

  interface Props {
    service: string;
    creatorId: string;
    initialQuery: string | null;
    /** Called with the creator's name once it is known. */
    ontitle?: (title: string) => void;
  }

  let { service, creatorId, initialQuery, ontitle }: Props = $props();
  const PAGE = 50;

  let view = $state<CreatorView | null>(null);
  let error = $state<string | null>(null);
  let posts = $state<Post[]>([]);
  let downloaded = $state(new Set<string>());
  let opened = $state(new Set<string>());
  let selected = $state(new Set<string>());
  let offset = $state(0);
  let end = $state(false);
  let loading = $state(false);
  let loadingAll = $state(false);
  let stopAll = false;
  let query = $state('');
  let appliedQuery = $state<string | null>(null);
  let titleFilter = $state('');
  let from = $state('');
  let to = $state('');
  let onlyFiles = $state(false);
  let hideDownloaded = $state(false);
  let busy = $state(false);
  let linked = $state<Creator[]>([]);
  /** The post picked last, shown beside the others. */
  let focused = $state<Post | null>(null);
  let room = $state(0);
  const beside = $derived(app.settings.detailsPanel && !shell.narrow && room >= 760);

  const shown = $derived(
    posts.filter((p) => {
      const date = (p.published ?? '').slice(0, 10);
      if (from && date && date < from) return false;
      if (to && date && date > to) return false;
      if (onlyFiles && p.files.length === 0) return false;
      if (hideDownloaded && downloaded.has(p.id)) return false;
      const needle = titleFilter.trim().toLowerCase();
      if (needle && !p.title.toLowerCase().includes(needle) && !p.id.includes(needle)) return false;
      return true;
    }),
  );
  const selectedFiles = $derived(
    posts.filter((p) => selected.has(p.id)).reduce((n, p) => n + p.files.length, 0),
  );
  const filtered = $derived(
    Boolean(from || to || onlyFiles || hideDownloaded || titleFilter.trim()),
  );
  /** Phones: the filters fold behind one button, so posts start higher. */
  let filtersOpen = $state(false);
  const activeFilters = $derived(
    [from || to, onlyFiles, hideDownloaded, titleFilter.trim()].filter(Boolean).length,
  );

  // Bumped when the page starts over (another creator, a new search): an
  // answer for the earlier one that arrives late is dropped.
  let generation = 0;

  async function loadCreator() {
    const current = ++generation;
    stopAll = true;
    loading = false;
    error = null;
    view = null;
    posts = [];
    offset = 0;
    end = false;
    selected = new Set();
    focused = null;
    linked = [];
    query = initialQuery ?? '';
    appliedQuery = initialQuery;
    try {
      const found = await api.getCreator(service, creatorId);
      if (current !== generation) return;
      view = found;
      rememberRecent({
        url: view.creator.url,
        title: view.creator.name,
        kind: 'creator',
        at: Date.now(),
      });
      ontitle?.(view.creator.name);
      await loadMore();
      // Other accounts of the same creator; quietly absent when unavailable.
      void api
        .linkedAccounts(service, creatorId)
        .then((list) => {
          if (current === generation) linked = list;
        })
        .catch(() => {});
    } catch (e) {
      if (current === generation) error = describeError(e);
    }
  }

  $effect(() => {
    void [service, creatorId, initialQuery];
    void loadCreator();
  });

  async function loadMore(): Promise<boolean> {
    if (loading || end) return false;
    const current = generation;
    loading = true;
    try {
      const page = await api.getCreatorPosts(service, creatorId, offset, appliedQuery);
      if (current !== generation) return false;
      const seen = new Set(posts.map((p) => p.id));
      posts = [...posts, ...page.posts.filter((p) => !seen.has(p.id))];
      downloaded = new Set([...downloaded, ...page.downloaded]);
      opened = new Set([...opened, ...(page.seen ?? [])]);
      offset += PAGE;
      // `full` says the site sent a whole page even when broken entries
      // were dropped; older backends leave it out.
      if (!(page.full ?? page.posts.length >= PAGE)) end = true;
      return true;
    } catch (e) {
      if (current === generation) toast(describeError(e), 'error');
      return false;
    } finally {
      if (current === generation) loading = false;
    }
  }

  async function loadAll() {
    loadingAll = true;
    stopAll = false;
    while (!end && !stopAll) {
      if (!(await loadMore())) break;
    }
    loadingAll = false;
  }

  async function search() {
    generation += 1;
    loading = false;
    stopAll = true;
    appliedQuery = query.trim() || null;
    posts = [];
    offset = 0;
    end = false;
    selected = new Set();
    await loadMore();
  }

  function selectShown(on: boolean) {
    const next = new Set(selected);
    for (const p of shown) {
      if (on) next.add(p.id);
      else next.delete(p.id);
    }
    selected = next;
  }

  async function toggleWatch(view: CreatorView) {
    try {
      if (view.watched) {
        await api.removeWatch([`${service}:${creatorId}`]);
        view.watched = false;
        toast(t('watch.removed', { name: view.creator.name }), 'info');
      } else {
        await api.addWatch(service, creatorId, view.creator.name);
        view.watched = true;
        toast(t('watch.added', { name: view.creator.name }), 'success');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  async function toggleFavorite(view: CreatorView) {
    try {
      if (view.favorite) {
        await api.removeFavorites([`c:${service}:${creatorId}`]);
        view.favorite = false;
        toast(t('favorites.removed'), 'info');
      } else {
        await api.addFavorite({ service, creatorId, title: view.creator.name });
        view.favorite = true;
        toast(t('favorites.added'), 'success');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  async function download(view: CreatorView, options: JobOverrides) {
    busy = true;
    const clientFiltered = onlyFiles || hideDownloaded || Boolean(titleFilter.trim());
    const ids = selected.size
      ? posts.filter((p) => selected.has(p.id)).map((p) => p.id)
      : clientFiltered
        ? shown.map((p) => p.id)
        : null;
    if (ids && ids.length === 0) {
      busy = false;
      toast(t('creator.noMatches'), 'warning');
      return;
    }
    const queued = await queueJob(
      {
        kind: 'creator',
        service,
        creatorId,
        query: appliedQuery,
        postIds: ids ?? undefined,
        since: !ids && from ? `${from}T00:00:00` : null,
        until: !ids && to ? `${to}T23:59:59` : null,
        options,
      },
      ids
        ? t('toast.queuedPosts', { count: ids.length })
        : t('toast.queuedCreator', { name: view.creator.name }),
      sampleFile(ids ? posts.filter((p) => ids.includes(p.id)) : posts),
    );
    if (queued) selected = new Set();
    busy = false;
  }
</script>

{#if error}
  <LoadError title={t('creator.loadFailed')} {error} onretry={loadCreator} />
{:else if !view}
  <div class="loading"><Spinner size={22} /><span>{t('common.loading')}</span></div>
{:else}
  {@const loaded = view}
  {@const creator = view.creator}
  <section class="creator" class:beside in:fade={{ duration: 200 }} bind:clientWidth={room}>
    <header class="hero">
      <img
        class="banner"
        src={siteSrc(creator.bannerUrl)}
        alt=""
        onerror={(e) => ((e.currentTarget as HTMLImageElement).style.opacity = '0')}
      />
      <div class="hero-row">
        <span class="avatar">
          <Avatar src={creator.iconUrl} name={creator.name} size={52} radius="13px 9px 14px 8px" />
        </span>
        <div class="who">
          <h2 class="selectable">{creator.name}</h2>
          <p>
            {serviceLabel(creator.service)}<span class="sep">/</span><span class="mono-num">
              {creator.id}
            </span>
            {#if creator.updated}<span class="sep">/</span>{t('creator.updated', {
                date: fmt.date(creator.updated),
              })}{/if}
            {#if creator.postCount}<span class="sep">/</span>{t('creator.postCount', {
                count: creator.postCount,
              })}{/if}
          </p>
          {#if linked.length}
            <div class="linked">
              <span class="faint">{t('creator.alsoOn')}</span>
              {#each linked as other, i (`${other.service}:${other.id}:${i}`)}
                <button class="link-chip" onclick={() => openLink(other.url)} title={other.url}>
                  <Avatar src={other.iconUrl} name={other.name} size={20} radius="99px" />
                  <span class="truncate">{other.name}</span>
                  <span class="faint">{serviceLabel(other.service)}</span>
                </button>
              {/each}
            </div>
          {/if}
        </div>
        <div class="hero-actions">
          <Button
            size="sm"
            variant={view.watched ? 'subtle' : 'secondary'}
            icon={view.watched ? 'bellRing' : 'bell'}
            onclick={() => toggleWatch(loaded)}
          >
            {view.watched ? t('creator.watching') : t('creator.watch')}
          </Button>
          <IconButton
            icon={view.favorite ? 'star' : 'starOutline'}
            active={view.favorite}
            label={view.favorite ? t('favorites.remove') : t('favorites.add')}
            onclick={() => toggleFavorite(loaded)}
          />
          <IconButton
            icon="external"
            label={t('browse.openSite')}
            tipSide="left"
            onclick={() => openUrl(creator.url)}
          />
        </div>
      </div>
    </header>

    <div class="toolbar">
      <form
        class="search"
        onsubmit={(e) => {
          e.preventDefault();
          void search();
        }}
      >
        <TextInput
          label={t('creator.searchSite')}
          placeholder={t('creator.searchSite')}
          icon="search"
          bind:value={query}
          clearable
        />
        <Button size="sm" type="submit">{t('common.search')}</Button>
      </form>
      <div class="range wide">
        <DateField label={t('creator.from')} bind:value={from} max={to} />
        <span class="faint">-</span>
        <DateField label={t('creator.to')} bind:value={to} min={from} />
      </div>
    </div>

    <div class="filters">
      <span class="fold-toggle">
        <Chip
          icon="filter"
          label={t('creator.filters')}
          count={activeFilters || undefined}
          active={filtersOpen}
          onclick={() => (filtersOpen = !filtersOpen)}
        />
      </span>
      <!-- On computers its contents sit in this row (display: contents); on
           phones it opens under the button, with the dates. -->
      <div class="fold" class:open={filtersOpen}>
        <div class="range narrow">
          <DateField label={t('creator.from')} bind:value={from} max={to} />
          <span class="faint">-</span>
          <DateField label={t('creator.to')} bind:value={to} min={from} />
        </div>
        <div class="title-filter">
          <TextInput
            label={t('creator.search')}
            placeholder={t('creator.search')}
            icon="filter"
            bind:value={titleFilter}
            clearable
          />
        </div>
        <Chip
          icon="file"
          label={t('creator.onlyFiles')}
          active={onlyFiles}
          onclick={() => (onlyFiles = !onlyFiles)}
        />
        {#if downloaded.size}
          <Chip
            icon="eyeOff"
            label={t('creator.hideDownloaded')}
            count={downloaded.size}
            active={hideDownloaded}
            onclick={() => (hideDownloaded = !hideDownloaded)}
          />
        {/if}
      </div>
      <span class="spacer"></span>
      <!-- Together, so a narrow window wraps them as one. -->
      <span class="tally">
        <span class="mono-num faint count">
          {t('creator.loaded', { shown: shown.length, total: posts.length })}
        </span>
        <IconButton
          size="sm"
          icon="selectAll"
          label={t('common.selectAll')}
          onclick={() => selectShown(true)}
        />
        <IconButton
          size="sm"
          icon="selectNone"
          label={t('common.selectNone')}
          tipSide="left"
          onclick={() => selectShown(false)}
        />
      </span>
    </div>

    <PostList
      posts={shown}
      {selected}
      {downloaded}
      seen={opened}
      onfocus={(post) => (focused = post)}
      onchange={(next) => (selected = next)}
    />

    <div class="more">
      {#if loadingAll}
        <span class="faint mono-num">
          <Spinner size={14} />
          {t('creator.loadingAll', { count: posts.length })}
        </span>
        <Button size="sm" variant="ghost" icon="stop" onclick={() => (stopAll = true)}>
          {t('common.stop')}
        </Button>
      {:else if !end}
        <Button size="sm" icon="plus" {loading} onclick={loadMore}>{t('creator.loadMore')}</Button>
        <Button size="sm" variant="ghost" icon="downloadMultiple" onclick={loadAll}>
          {t('creator.loadAll')}
        </Button>
      {:else}
        <span class="faint">
          <Icon name="checkAll" />
          {t('creator.allLoaded', { count: posts.length })}
        </span>
      {/if}
    </div>

    <div class="side">
      {#if beside}
        <PostDetails
          post={focused ?? shown[0] ?? null}
          count={selected.size}
          files={selectedFiles}
        />
      {/if}

      <DownloadBar
        panel={beside}
        filters="posts"
        label={selected.size
          ? t('creator.download', { count: selected.size })
          : filtered || appliedQuery
            ? t('creator.downloadMatching')
            : t('creator.downloadAll')}
        summary={selected.size ? t('creator.selectedFiles', { count: selectedFiles }) : undefined}
        {busy}
        ondownload={(options) => download(loaded, options)}
      />
    </div>
    {#if !selected.size && !end && (onlyFiles || hideDownloaded || titleFilter.trim())}
      <p class="hint faint"><Icon name="info" /> {t('creator.filterHint')}</p>
    {/if}
  </section>
{/if}

<style>
  .linked {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 6px;
    font-size: var(--fs-sm);
  }
  .link-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 240px;
    height: 26px;
    padding: 0 10px 0 3px;
    border-radius: 99px;
    border: 1px solid var(--border);
    background: var(--bg-elev-2);
    color: var(--text);
    font-size: var(--fs-sm);
    transition: border-color var(--dur-fast) var(--ease);
  }
  .link-chip:hover {
    border-color: var(--accent);
  }
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 80px 0;
    color: var(--text-dim);
  }
  /* Fills the page: the posts take the room that is left and scroll. */
  .creator {
    display: grid;
    /* One column no wider than the window, whatever a row would like. */
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto auto auto minmax(280px, 1fr);
    gap: 12px;
    height: 100%;
  }
  .creator > :global(.posts) {
    height: 100%;
  }
  /* The preview and the download options in a column of their own. */
  .beside {
    grid-template-columns: minmax(0, 1fr) 304px;
    column-gap: 24px;
  }
  .beside > :global(:not(.side)) {
    grid-column: 1;
  }
  .side {
    display: contents;
  }
  .beside > .side {
    grid-column: 2;
    grid-row: 1 / span 6;
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-height: 0;
  }
  .beside > .more {
    padding-bottom: 12px;
  }
  .hero {
    position: relative;
  }
  /* The creator's banner is a faint backdrop that ends in the page. */
  .banner {
    position: absolute;
    inset: -24px 0 auto;
    display: block;
    width: 100%;
    height: 132px;
    object-fit: cover;
    opacity: 0.32;
    mask:
      linear-gradient(90deg, transparent, #000 45%, #000 70%, transparent),
      linear-gradient(transparent, #000 45%, transparent);
    mask-composite: intersect;
    pointer-events: none;
    transition: opacity var(--dur) var(--ease);
  }
  .hero-row {
    display: flex;
    align-items: center;
    gap: 14px;
    position: relative;
  }
  .avatar {
    flex: none;
    display: block;
    line-height: 0;
  }
  .who {
    flex: 1;
    min-width: 0;
  }
  .who h2 {
    font-size: var(--fs-xl);
    font-weight: 700;
  }
  .who p {
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .sep {
    margin: 0 7px;
    color: var(--text-faint);
  }
  .hero-actions {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .toolbar {
    display: flex;
    gap: 12px;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
  }
  .search {
    display: flex;
    gap: 8px;
    align-items: center;
    flex: 1;
    min-width: 280px;
    max-width: 520px;
  }
  .search :global(> :first-child) {
    flex: 1;
  }
  .range {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .filters {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .fold {
    display: contents;
  }
  .fold-toggle,
  .range.narrow {
    display: none;
  }
  .title-filter {
    width: 240px;
  }
  .spacer {
    flex: 1;
  }
  .tally {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .count {
    font-size: var(--fs-sm);
    margin-right: 4px;
  }
  /* Phones: the picture and the buttons on one line, the name and details
     below at full width; search, dates and filter each take a line. */
  @media (max-width: 760px) {
    .hero-row {
      flex-wrap: wrap;
      gap: 8px 12px;
    }
    .hero-actions {
      margin-left: auto;
    }
    .who {
      order: 1;
      flex-basis: 100%;
    }
    .who h2 {
      overflow-wrap: anywhere;
    }
    .search {
      flex-basis: 100%;
      min-width: 0;
      max-width: none;
    }
    .range.wide {
      display: none;
    }
    .fold-toggle {
      display: inline-flex;
    }
    .fold {
      display: none;
    }
    .fold.open {
      order: 1;
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      flex-basis: 100%;
    }
    .range.narrow {
      display: flex;
      flex: 1 1 100%;
    }
    .range :global(> :not(.faint)) {
      flex: 1;
      min-width: 0;
    }
    .title-filter {
      width: 100%;
    }
    .tally {
      margin-left: auto;
    }
  }
  .more {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 10px;
    font-size: var(--fs-sm);
  }
  .more span {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .hint {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: var(--fs-xs);
    margin-top: -8px;
  }
</style>
