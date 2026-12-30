<script lang="ts">
  import { siteSrc } from '../../lib/media';
  import { isDiscord, pageUrls, serviceLabel, watchKey, withTag } from '../../lib/urls';
  import { describeError } from '../../ui/state/errors';
  import { onDestroy, onMount } from 'svelte';
  import { fade, slide } from 'svelte/transition';
  import { api, openUrl } from '../../lib/api';
  import type { Creator, CreatorView, JobOverrides, Post } from '../../lib/types';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { keep, kept } from '../../lib/remember';
  import { isPhone, shell } from '../../ui/state/layout.svelte';
  import { marksOf, onListsChange, onStale } from './marks.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { openLibrary, openLink } from '../../ui/state/router.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import DateField from '../../ui/components/DateField.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Select from '../../ui/components/Select.svelte';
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
    /** Only the posts with this tag. */
    tag?: string | null;
    /** Called with the creator's name once it is known. */
    ontitle?: (title: string) => void;
    /** It is the page on top, not one kept for going back. */
    active?: boolean;
  }

  let {
    service,
    creatorId,
    initialQuery,
    tag: asked = null,
    ontitle,
    active = true,
  }: Props = $props();
  const PAGE = 50;

  let view = $state<CreatorView | null>(null);
  /** Links have the id of a Discord channel, people know its name. */
  const tag = $derived(view?.creator.channels?.find((c) => c.id === asked)?.name ?? asked);
  const watchLabel = $derived(
    isDiscord(service) ? 'creator.watchChannel' : tag ? 'creator.watchTag' : 'creator.watch',
  );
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
  const beside = $derived(app.settings.detailsPanel && !shell.narrow && room >= 940);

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
  /** Picked before a search and not in what it found: still picked. */
  let pickedBefore = $state<Post[]>([]);
  const picked = $derived.by(() => {
    const here = new Set(posts.map((p) => p.id));
    return [...pickedBefore.filter((p) => !here.has(p.id)), ...posts].filter((p) =>
      selected.has(p.id),
    );
  });
  const selectedFiles = $derived(picked.reduce((n, p) => n + p.files.length, 0));
  const filtered = $derived(
    Boolean(from || to || onlyFiles || hideDownloaded || titleFilter.trim()),
  );
  /** Not every post of the creator, also when the site did the search. */
  const narrowed = $derived(filtered || Boolean(appliedQuery || tag));
  /** The filters fold behind one button, so posts start higher. */
  let filtersOpen = $state(kept('pdl.creatorFilters', false));
  const activeFilters = $derived(
    [from || to, onlyFiles, hideDownloaded, titleFilter.trim()].filter(Boolean).length,
  );

  // Bumped by a new search: a late answer for the one before is dropped.
  let generation = 0;

  async function loadCreator() {
    error = null;
    query = initialQuery ?? '';
    appliedQuery = initialQuery;
    try {
      view = await api.getCreator(service, creatorId, asked);
      const title = withTag(view.creator.name, tag);
      rememberRecent({
        url: tag ? pageUrls.creator(service, creatorId, tag) : view.creator.url,
        title,
        kind: 'creator',
        at: Date.now(),
      });
      ontitle?.(title);
      await loadMore();
      // Other accounts of the same creator; quietly absent when unavailable.
      void api
        .linkedAccounts(service, creatorId)
        .then((list) => (linked = list))
        .catch(() => {});
    } catch (e) {
      error = describeError(e);
    }
  }

  onMount(loadCreator);

  onListsChange(({ watched, favorites }) => {
    if (!view) return;
    view.watched = watched.has(watchKey(service, creatorId, tag));
    view.favorite = favorites.has(`c:${service}:${creatorId}`);
  });

  onStale(
    () => active,
    async () => {
      const marks = await marksOf(posts);
      if (!marks) return;
      downloaded = marks.downloaded(downloaded);
      opened = marks.opened(opened);
    },
  );

  async function loadMore(): Promise<boolean> {
    const current = generation;
    loading = true;
    try {
      // A page can hold nothing of what is wanted (a channel full of chat):
      // a few more are looked at.
      for (let n = 0, found = 0; n < 5 && !end && !found; n += 1) {
        const page = await api.getCreatorPosts(service, creatorId, offset, appliedQuery, tag);
        if (current !== generation) return false;
        found = page.posts.length;
        const seen = new Set(posts.map((p) => p.id));
        posts = [...posts, ...page.posts.filter((p) => !seen.has(p.id))];
        downloaded = new Set([...downloaded, ...page.downloaded]);
        opened = new Set([...opened, ...(page.seen ?? [])]);
        offset += PAGE;
        // `full` says the site sent a whole page even when broken entries
        // were dropped; older backends leave it out.
        if (!(page.full ?? page.posts.length >= PAGE)) end = true;
      }
      return true;
    } catch (e) {
      if (current === generation) toast(describeError(e), 'error');
      return false;
    } finally {
      if (current === generation) loading = false;
    }
  }

  // (The page was left.)
  onDestroy(() => (stopAll = true));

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
    pickedBefore = picked;
    posts = [];
    offset = 0;
    end = false;
    await loadMore();
  }

  const selectShown = () => (selected = new Set([...selected, ...shown.map((p) => p.id)]));

  /** Follows the creator, or with a tag on show only that tag. */
  async function toggleWatch(view: CreatorView) {
    const name = withTag(view.creator.name, tag);
    try {
      if (view.watched) {
        await api.removeWatch([watchKey(service, creatorId, tag)]);
        view.watched = false;
        toast(t('watch.removed', { name }), 'info');
      } else {
        await api.addWatch(service, creatorId, view.creator.name, tag);
        view.watched = true;
        toast(t('watch.added', { name }), 'success');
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
    const chosen = selected.size ? picked : clientFiltered ? shown : null;
    const ids = chosen?.map((p) => p.id);
    // Nothing matches: neither here nor, with every page read, on the site.
    if (chosen ? !chosen.length : narrowed && end && !shown.length) {
      busy = false;
      toast(t('creator.noMatches'), 'warning');
      return;
    }
    const queued = await queueJob(
      {
        kind: 'creator',
        service,
        creatorId,
        // Picks from before this search are not in what it finds.
        query: picked.every((p) => posts.includes(p)) ? appliedQuery : null,
        tag,
        postIds: ids,
        since: !ids && from ? `${from}T00:00:00` : null,
        until: !ids && to ? `${to}T23:59:59` : null,
        options,
      },
      ids
        ? t('toast.queuedPosts', { count: ids.length })
        : t(narrowed ? 'toast.queuedMatching' : 'toast.queuedCreator', {
            name: view.creator.name,
          }),
      sampleFile(chosen ?? posts),
      // The picked posts and their files, or all the creator has, as the site
      // counts them. How many a narrowed download finds is not known before.
      chosen
        ? { posts: chosen.length, files: chosen.reduce((n, p) => n + p.files.length, 0) }
        : narrowed
          ? {}
          : { posts: view.creator.postCount ?? posts.length },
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
          <Avatar src={creator.iconUrl} name={creator.name} size={92} radius="13px 9px 14px 8px" />
        </span>
        <div class="who">
          <h2 class="selectable">{creator.name}</h2>
          <p>
            <span data-tip={creator.id}>{serviceLabel(creator.service)}</span>
            {#if creator.postCount}
              <span
                data-tip={creator.updated
                  ? t('creator.updated', { date: fmt.date(creator.updated) })
                  : undefined}
              >
                {t('creator.postCount', { count: creator.postCount })}
              </span>
            {/if}
            {#if creator.updated}
              <span class="when">{t('creator.updated', { date: fmt.date(creator.updated) })}</span>
            {/if}
          </p>
          {#if linked.length}
            <div class="linked">
              <span>{t('creator.alsoOn')}</span>
              {#each linked as other, i (`${other.service}:${other.id}:${i}`)}
                <button
                  class="link-chip"
                  onclick={() => openLink(other.url)}
                  data-tip={`${serviceLabel(other.service)}, ${other.url}`}
                >
                  <span class="truncate">{other.name}</span>
                </button>
              {/each}
            </div>
          {/if}
        </div>
        <div class="hero-actions">
          <IconButton
            icon="thumbnails"
            label={t('library.show')}
            onclick={() => openLibrary(service, creatorId)}
          />
          {#if tag || !isDiscord(service)}
            <Button
              variant={view.watched ? 'subtle' : 'secondary'}
              icon={view.watched ? 'bellRing' : 'bell'}
              title={view.watched ? t('creator.unwatch') : undefined}
              onclick={() => toggleWatch(loaded)}
            >
              {view.watched ? t('creator.watching') : t(watchLabel)}
            </Button>
          {/if}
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
      {#if creator.channels}
        <!-- Another channel opens as a page of its own: this one goes on
             saying what it lists. -->
        <Select
          label={t('creator.channel')}
          bind:value={
            () => tag ?? '', (name) => openLink(pageUrls.creator(service, creatorId, name))
          }
          options={[
            { value: '', label: t('creator.allChannels') },
            ...creator.channels.map(({ name }) => ({ value: name, label: name })),
          ]}
        />
      {:else if tag}
        <p class="tagged">
          <span>{t('creator.tagged', { tag })}</span>
          <Button size="sm" onclick={() => openLink(pageUrls.creator(service, creatorId))}>
            {t('creator.showAll')}
          </Button>
        </p>
      {/if}
      <form
        class="search"
        onsubmit={(e) => {
          e.preventDefault();
          void search();
        }}
      >
        <TextInput
          icon="search"
          label={t('creator.searchSite')}
          placeholder={t('creator.searchSite')}
          bind:value={query}
          clearable
        />
        {#if query.trim() || appliedQuery}
          <Button type="submit">{t('common.search')}</Button>
        {/if}
      </form>
      <Chip
        label={t('creator.filters')}
        count={activeFilters || undefined}
        active={filtersOpen}
        onclick={() => {
          filtersOpen = !filtersOpen;
          keep('pdl.creatorFilters', filtersOpen);
        }}
      />
      <span class="pick">
        <!-- Its place is kept: posts that move under the mouse miss the second click. -->
        <span class:none={!selected.size}>
          <Button size="sm" variant="ghost" onclick={() => (selected = new Set())}>
            {t('common.selectNone')}
          </Button>
        </span>
        <Button size="sm" variant="ghost" onclick={selectShown}>
          {t('common.selectAll')}
        </Button>
      </span>
      {#if filtersOpen}
        <div
          class="filters"
          transition:slide={{ duration: 220 }}
          onintroend={(e) =>
            e.currentTarget.scrollIntoView({ block: 'nearest', behavior: 'smooth' })}
        >
          <div class="title-filter">
            <TextInput
              label={t('creator.search')}
              placeholder={t('creator.search')}
              bind:value={titleFilter}
              clearable
            />
          </div>
          <div class="range">
            <DateField label={t('creator.from')} bind:value={from} max={to} />
            <DateField label={t('creator.to')} bind:value={to} min={from} />
          </div>
          <Chip
            label={t('creator.onlyFiles')}
            active={onlyFiles}
            onclick={() => (onlyFiles = !onlyFiles)}
          />
          {#if downloaded.size || hideDownloaded}
            <Chip
              label={t('creator.hideDownloaded')}
              count={downloaded.size}
              active={hideDownloaded}
              onclick={() => (hideDownloaded = !hideDownloaded)}
            />
          {/if}
        </div>
      {/if}
    </div>

    <PostList
      posts={shown}
      {selected}
      {downloaded}
      seen={opened}
      loading={loading && posts.length === 0}
      none={filtered || appliedQuery ? 'creator.noMatches' : 'posts.none'}
      onopen={(post) => (opened = new Set([...opened, post.id]))}
      onfocus={(post) => (focused = post)}
      onchange={(next) => (selected = next)}
      fixed={beside}
    />

    <div class="more">
      {#if !end || filtered}
        <span class="mono-num count">
          {#if (narrowed || !creator.postCount) && !filtered}
            <!-- How many there are is only known at the end. -->
            {t('creator.loadedSoFar', { count: posts.length })}
          {:else}
            {t('creator.loaded', {
              shown: shown.length,
              // Without a filter the question is how many there are at all.
              total: narrowed ? posts.length : Math.max(creator.postCount!, posts.length),
            })}
          {/if}
        </span>
      {/if}
      {#if loadingAll}
        <span class="faint mono-num">
          <Spinner size={14} />
          {t('creator.loadingAll', { count: posts.length })}
        </span>
        <Button size="sm" variant="ghost" icon="stop" onclick={() => (stopAll = true)}>
          {t('common.stop')}
        </Button>
      {:else if !end}
        <Button size="sm" {loading} onclick={loadMore}>{t('creator.loadMore')}</Button>
        <Button
          size="sm"
          variant="ghost"
          icon="downloadMultiple"
          disabled={loading}
          onclick={loadAll}
        >
          {t('creator.loadAll')}
        </Button>
      {:else}
        <span class="faint">
          <Icon name="checkAll" />
          {t('creator.allLoaded', { count: posts.length })}
        </span>
      {/if}
    </div>

    {#if !selected.size && !end && (onlyFiles || hideDownloaded || titleFilter.trim())}
      <p class="hint faint"><Icon name="info" /><span>{t('creator.filterHint')}</span></p>
    {/if}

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
          : narrowed
            ? t('creator.downloadMatching')
            : creator.postCount
              ? t('creator.downloadAllCount', { count: creator.postCount })
              : t('creator.downloadAll')}
        summary={selected.size
          ? t('creator.selectedFiles', { count: selectedFiles })
          : isPhone()
            ? undefined
            : t('details.hint')}
        disabled={end && !posts.length}
        {busy}
        ondownload={(options) => download(loaded, options)}
      />
    </div>
  </section>
{/if}

<style>
  .linked {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 4px 10px;
    margin-top: 4px;
  }
  .link-chip {
    display: inline-flex;
    gap: 6px;
    max-width: 260px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font-weight: 600;
    text-decoration: underline 2px var(--second);
    text-underline-offset: 5px;
  }
  .link-chip:hover {
    color: var(--second);
  }
  .tagged {
    flex: 1 0 100%;
    display: flex;
    align-items: center;
    gap: 16px;
    min-width: 0;
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: 700;
    /* A long tag goes on in the next line. */
    overflow-wrap: anywhere;
  }
  .tagged :global(.btn) {
    flex: none;
  }
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 80px 0;
    color: var(--text-dim);
  }
  /* Everything scrolls together, with the download bar at the bottom. */
  .creator {
    /* How far the page reaches over the trail above it. */
    --up: calc(-1 * var(--lift, 24px));
    --out: calc(-1 * var(--pad));
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }
  .creator > :global(.posts) {
    margin: 0 var(--out);
  }
  .side {
    display: contents;
  }
  .creator:not(.beside) > .side > :global(.bar) {
    margin-top: auto;
  }
  /* The preview and the download options in a column of their own; the posts
     take the room that is left and scroll. */
  .beside {
    display: grid;
    height: 100%;
    grid-template-columns: minmax(0, 1fr) 340px;
    /* A low window takes from the posts, never from the download button. */
    grid-template-rows: auto auto minmax(96px, 1fr);
    column-gap: 24px;
  }
  .beside > :global(.posts) {
    min-height: 0;
    margin-right: -24px;
  }
  .beside > :global(:not(.side)) {
    grid-column: 1;
  }
  /* From the title bar to the bottom and to the edge of the window. */
  .beside > .side {
    grid-column: 2;
    grid-row: 1 / span 6;
    display: flex;
    flex-direction: column;
    gap: 18px;
    min-height: 0;
    margin: var(--up) var(--out) 0 0;
    background: var(--bg-elev);
    position: relative;
    z-index: 2;
  }
  .hero {
    position: relative;
    margin: var(--up) var(--out) 0;
    padding: calc(var(--lift, 24px) + 6px) var(--pad) 22px;
    overflow: hidden;
    background: var(--bg-elev-2);
  }
  .beside > .hero {
    margin-right: -24px;
  }
  .banner {
    position: absolute;
    /* Below the trail, whose words could not be read on a light picture. */
    inset: calc((var(--lift, 24px) - 24px) * 1.4) 0 0 auto;
    display: block;
    width: 42%;
    height: calc(100% - (var(--lift, 24px) - 24px) * 1.4);
    object-fit: cover;
    clip-path: polygon(64px 0, 100% 0, 100% 100%, 0 100%);
    pointer-events: none;
    transition: opacity var(--dur) var(--ease);
  }
  .hero-row {
    display: flex;
    align-items: center;
    gap: 20px;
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
    font-size: var(--fs-2xl, 28px);
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
  }
  .who p {
    color: var(--text);
  }
  .who p {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 18px;
  }
  .hero {
    container-type: inline-size;
  }
  @container (max-width: 780px) {
    .when {
      display: none;
    }
  }
  .hero-actions {
    display: flex;
    margin-left: auto;
    gap: 6px;
    align-items: center;
  }
  /* They stand on the picture. */
  .hero-actions :global(.icon-btn:not(:hover)) {
    background: var(--bg) !important;
  }
  /* The words keep off it: they start after the avatar. */
  .who {
    max-width: calc(58cqw - 112px);
  }
  /* Too narrow for both side by side: the picture is a strip on top. */
  @container (max-width: 560px) {
    .banner {
      inset: 0 0 auto;
      width: 100%;
      height: 44px;
      clip-path: none;
    }
    .hero-row {
      margin-top: 32px;
    }
    .who {
      max-width: none;
    }
  }
  /* The table: a line for the creator, the rest for the posts. */
  :global([data-dense='on']) .creator {
    row-gap: 6px;
  }
  :global([data-dense='on']) .beside {
    grid-template-columns: minmax(0, 1fr) 320px;
  }
  :global([data-dense='on']) .hero {
    padding-block: calc(var(--lift, 24px) - 14px) 8px;
  }
  :global([data-dense='on']) .hero-row {
    gap: 14px;
  }
  :global([data-dense='on']) .avatar :global(.avatar) {
    --size: 44px !important;
  }
  :global([data-dense='on']) .who {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 0 20px;
  }
  :global([data-dense='on']) .who h2 {
    font-size: 22px;
  }
  :global([data-dense='on']) .linked {
    margin: 0;
  }
  :global([data-dense='on']) .more {
    padding-bottom: 4px;
  }
  .toolbar {
    display: flex;
    gap: 12px 18px;
    flex-wrap: wrap;
    align-items: center;
  }
  .search {
    display: flex;
    gap: 10px;
    align-items: center;
    flex: 1 1 260px;
    min-width: 240px;
    max-width: 520px;
  }
  .search :global(> :first-child) {
    flex: 1;
  }
  .range {
    display: flex;
    gap: 14px;
    align-items: center;
  }
  .filters {
    flex-basis: 100%;
    /* Clear of the download bar pinned to the bottom of a small window. */
    scroll-margin: 12px 0 190px;
    display: flex;
    gap: 12px 18px;
    align-items: center;
    flex-wrap: wrap;
  }
  .title-filter {
    width: 240px;
  }
  .count {
    color: var(--text-dim);
  }
  /* Low windows: the posts get the height. */
  @media (max-height: 860px) {
    .hero {
      padding-bottom: 14px;
    }
    .avatar :global(.avatar) {
      --size: 72px !important;
    }
  }
  /* Phones: the picture and the name on one line, the buttons
     below; search, dates and filter each take a line. */
  @media (max-width: 760px) {
    .hero-row {
      display: grid;
      grid-template-columns: auto minmax(0, 1fr);
      gap: 14px 16px;
    }
    .hero-actions {
      grid-column: 1 / -1;
    }
    .hero-actions :global(.btn) {
      flex: 1;
    }
    .who h2 {
      overflow-wrap: anywhere;
    }
    .search {
      flex-basis: 200px;
      min-width: 0;
      max-width: none;
    }
    .range {
      flex: 1 1 100%;
    }
    .range :global(> *) {
      flex: 1;
      min-width: 0;
    }
    .title-filter {
      width: 100%;
    }
  }
  .more {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 18px;
    padding-bottom: 14px;
  }
  .more span {
    display: inline-flex;
    align-items: center;
    gap: 10px;
  }
  .none {
    visibility: hidden;
  }
  .pick {
    display: flex;
    gap: 14px;
    margin-left: auto;
  }
  .hint {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: var(--fs-sm);
  }
</style>
