<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { SITES, siteName, splitService, type SiteId } from '../../lib/urls';
  import type { CreatorHit, CreatorSearchResult, CreatorSort } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Select from '../../ui/components/Select.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import { keepChoice, keptChoice } from '../../lib/remember';
  import { watchKey } from '../../lib/urls';
  import FollowButtons from './FollowButtons.svelte';
  import { favoriteKeyOf, followed } from './follow.svelte';
  import { isHidden, loadHidden } from './hidden.svelte';
  import { onListsChange } from './marks.svelte';

  interface Props {
    query: string;
    /** The site asked for, where one was. */
    initialSite?: SiteId;
    /** Looks for another name; without it the field in the title bar does. */
    onsearch?: (query: string) => void;
  }
  let { query, initialSite, onsearch }: Props = $props();
  let typed = $derived(query);

  const PAGE = 120;
  const CHOICES = ['all', ...SITES.map((s) => s.id)] as const;
  const SITE_KEY = 'pdl.searchSite';
  let site = $state<SiteId | 'all'>(
    untrack(() => initialSite) ?? keptChoice(SITE_KEY, CHOICES, 'all'),
  );
  let service = $state('');
  /** The services each site archives. */
  const SITE_SERVICES: Record<SiteId, string[]> = {
    pawchive: ['patreon', 'fanbox'],
    kemono: [
      'patreon',
      'fanbox',
      'fantia',
      'gumroad',
      'subscribestar',
      'dlsite',
      'discord',
      'afdian',
      'boosty',
    ],
    coomer: ['onlyfans', 'fansly', 'candfans'],
  };
  const NAMES: Record<string, string> = {
    patreon: 'Patreon',
    fanbox: 'Fanbox',
    fantia: 'Fantia',
    gumroad: 'Gumroad',
    subscribestar: 'SubscribeStar',
    dlsite: 'DLsite',
    discord: 'Discord',
    afdian: 'Afdian',
    boosty: 'Boosty',
    onlyfans: 'OnlyFans',
    fansly: 'Fansly',
    candfans: 'CandFans',
  };
  const nameOf = (service: string) => NAMES[service] ?? service;
  const services = $derived(
    site === 'all' ? [...new Set(Object.values(SITE_SERVICES).flat())] : SITE_SERVICES[site],
  );
  let sort = $state<CreatorSort>('relevance');
  let result = $state<CreatorSearchResult | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let refreshing = $state(false);
  let run = 0;

  const ask = (offset: number, refresh: boolean) =>
    api.searchCreators(query, {
      // Of all sites, the lists that are there: none is waited for.
      ...(site === 'all' ? { all: true, ready: true } : { site }),
      service: service || null,
      sort,
      limit: PAGE,
      offset,
      refresh,
    });
  let loadingMore = $state(false);
  /** Lists of some sites are still on the way. */
  let coming = $state(false);

  /** What is there is shown at once, and the other sites are added as their
   * lists arrive. */
  async function everySite(id: number, refresh: boolean) {
    let late: SiteId[] = SITES.map((s) => s.id);
    if (!refresh) {
      const first = await ask(0, false);
      if (id !== run) return;
      late = first.pending ?? [];
      // (Without any list yet there is nothing to show.)
      if (first.size || !late.length) result = first;
    }
    coming = late.length > 0;
    let waiting = late.length;
    let asked = 0;
    await Promise.all(
      late.map(async (one) => {
        // Asked for alone, to have its list: it is searched with the others.
        await api.searchCreators('', { site: one, limit: 1, refresh }).catch(() => {});
        waiting -= 1;
        if (id !== run) return;
        const turn = ++asked;
        try {
          const next = await ask(0, false);
          if (id === run && turn === asked && (next.size || !waiting)) result = next;
        } catch (e) {
          // Only the last one can say that no list came at all.
          if (turn === asked && !waiting) throw e;
        }
      }),
    );
  }

  async function search(refresh = false) {
    const id = ++run;
    loading = true;
    loadingMore = false;
    coming = false;
    error = null;
    try {
      if (site === 'all') await everySite(id, refresh);
      else {
        const found = await ask(0, refresh);
        if (id === run) result = found;
      }
    } catch (e) {
      if (id === run) error = describeError(e);
    } finally {
      if (id === run) loading = coming = false;
    }
  }

  const keyOf = (c: CreatorHit) => `${c.service}:${c.id}`;
  /** Without those hidden since they were found. */
  // (Both are read only once there is a result.)
  const shown = $derived(result!.creators.filter((c) => !isHidden(c.service, c.id)));

  async function loadMore() {
    const id = run;
    loadingMore = true;
    try {
      const next = await ask(shown.length, false);
      if (id !== run) return;
      const have = new Set(result!.creators.map(keyOf));
      const fresh = next.creators.filter((c) => !have.has(keyOf(c)));
      // (Nothing new: the list changed meanwhile, and there is no more.)
      const total = fresh.length ? next.total : result!.creators.length;
      result = { ...next, total, creators: [...result!.creators, ...fresh] };
    } catch (e) {
      if (id === run) toast(describeError(e), 'error');
    }
    if (id === run) loadingMore = false;
  }

  let marks = $state({ watched: new Set<string>(), favorites: new Set<string>() });
  onListsChange((next) => (marks = next));
  onMount(async () => {
    void loadHidden();
    marks = await followed();
  });

  function toggled(c: CreatorHit, next: { watched: boolean; favorite: boolean }) {
    const who = { service: c.service, creatorId: c.id, name: c.name };
    const set = (keys: Set<string>, key: string, on: boolean) => {
      const out = new Set(keys);
      if (on) out.add(key);
      else out.delete(key);
      return out;
    };
    marks = {
      watched: set(marks.watched, watchKey(c.service, c.id), next.watched),
      favorites: set(marks.favorites, favoriteKeyOf(who), next.favorite),
    };
  }

  $effect(() => {
    // Searches again whenever the query, the service or the order changes.
    void [query, site, service, sort];
    void search();
  });

  async function refresh() {
    refreshing = true;
    await search(true);
    refreshing = false;
  }

  const left = $derived(Math.max(0, result!.total - result!.creators.length));

  function open(c: CreatorHit) {
    openLink(c.url);
  }
</script>

<section class="search" in:fade|global={{ duration: 160 }}>
  <header class="head">
    <div class="title">
      <h2>
        {#if query.trim()}
          {t('search.resultsFor', { query: query.trim() })}
        {:else}
          {site === 'all' ? t('search.popularAll') : t('search.popular', { site: siteName(site) })}
        {/if}
      </h2>
      {#if result}
        <p class="faint mono-num">
          {t('search.count', { count: result.total })}
          {#if result.fetchedAt}
            <span class="sep">/</span>
            {t('search.listAge', {
              when: fmt.relative(result.fetchedAt),
              size: fmt.number(result.size),
            })}
          {/if}
        </p>
      {/if}
    </div>
    <div class="controls">
      <Segmented
        size="sm"
        label={t('search.site')}
        bind:value={site}
        onchange={() => {
          service = '';
          keepChoice(SITE_KEY, site);
        }}
        options={[
          { value: 'all', label: t('search.allSites') },
          ...SITES.map((s) => ({ value: s.id, label: s.name })),
        ]}
      />
      <Select
        label={t('search.service')}
        bind:value={service}
        options={[
          { value: '', label: t('search.allServices') },
          ...services.map((s) => ({ value: s, label: nameOf(s) })),
        ]}
      />
      <Select
        label={t('search.sort')}
        bind:value={sort}
        options={[
          { value: 'relevance', label: t('search.sortRelevance') },
          { value: 'favorited', label: t('search.sortFavorited') },
          { value: 'updated', label: t('search.sortUpdated') },
          { value: 'name', label: t('search.sortName') },
        ]}
      />
      <IconButton
        icon="sync"
        label={t('search.refresh')}
        tipSide="left"
        disabled={refreshing}
        onclick={refresh}
      />
    </div>
  </header>

  {#if onsearch}
    <form
      class="name"
      onsubmit={(e) => {
        e.preventDefault();
        onsearch(typed.trim());
      }}
    >
      <TextInput
        icon="search"
        label={t('search.byName')}
        placeholder={t('search.byName')}
        bind:value={typed}
        clearable
      />
      <Button type="submit">{t('common.search')}</Button>
    </form>
  {/if}

  {#if result?.failed?.length && !error}
    <p class="notice" role="status">
      <Icon name="info" />
      <span>{t('search.failedSites', { sites: result.failed.map(siteName).join(', ') })}</span>
    </p>
  {/if}

  {#if coming && result}
    <p class="faint coming" role="status">
      <Spinner size={14} />
      <span>{t('search.loadingList')}</span>
    </p>
  {/if}

  {#if error}
    <!-- (Asking for the lists again: a failed one is remembered for a while.) -->
    <LoadError title={t('search.failed')} {error} onretry={() => search(true)} />
  {:else if !result}
    <div class="loading">
      <Spinner />
      <span class="faint">{t('search.loadingList')}</span>
    </div>
  {:else if shown.length === 0}
    <!-- (Not "no one" while a list that may have them is on the way.) -->
    {#if !coming}
      <Empty icon="account" title={t('search.none')} body={t('search.noneHint')} />
    {/if}
  {:else}
    <ul class="list" class:dim={loading}>
      {#each shown as c, i (`${c.service}:${c.id}:${i}`)}
        {@const from = splitService(c.service)}
        <li>
          <button class="row" onclick={() => open(c)} data-tip={c.url}>
            <Avatar src={c.iconUrl} name={c.name} size={64} radius="10px" />
            <span class="who">
              <span class="name truncate">{c.name}</span>
              <span class="meta faint truncate">
                {nameOf(from.service)}
                {#if site === 'all'}<span class="sep">/</span>
                  <span class="on">{siteName(from.site)}</span>{/if}
                <span class="sep">/</span> <span class="mono-num">{c.id}</span>
                {#if c.publicId && c.publicId !== c.name}<span class="sep">/</span>
                  {c.publicId}{/if}
              </span>
            </span>
            <span
              class="stat mono-num"
              data-tip={t('search.favorited', { site: siteName(from.site) })}
            >
              <Icon name="heart" />{fmt.number(c.favorited)}
            </span>
            <span class="stat updated faint">
              {c.updated ? fmt.relative(c.updated) : ''}
            </span>
          </button>
          <FollowButtons
            who={{ service: c.service, creatorId: c.id, name: c.name }}
            watched={marks.watched.has(watchKey(c.service, c.id))}
            favorite={marks.favorites.has(`c:${c.service}:${c.id}`)}
            onchange={(next) => toggled(c, next)}
          />
        </li>
      {/each}
    </ul>
    {#if left && !coming}
      <div class="more">
        <Button size="sm" icon="plus" loading={loadingMore} onclick={loadMore}>
          {t('search.loadMore', { count: fmt.number(left) })}
        </Button>
      </div>
    {/if}
  {/if}
</section>

<style>
  .search {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    padding-top: 8px;
  }
  .name {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 10px;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: 12px 20px;
  }
  .title,
  .controls {
    min-width: 0;
  }
  .title h2 {
    margin: 0;
    font-size: var(--fs-2xl, 28px);
    font-weight: 800;
    letter-spacing: -0.03em;
  }
  .title p {
    margin: 4px 0 0;
    font-size: var(--fs-sm);
  }
  .sep {
    opacity: 0.5;
  }
  .controls {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 60px 0;
  }
  .list {
    list-style: none;
    padding: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 2px;
    margin: 0 calc(-1 * var(--pad, 0px));
    transition: opacity var(--dur) var(--ease);
  }
  .list.dim {
    opacity: 0.6;
  }
  .list li {
    display: flex;
    align-items: center;
    gap: 0 8px;
  }
  .list li:hover {
    background: var(--bg-elev-2);
  }
  .list li :global(.follow) {
    flex: none;
    margin-right: var(--pad, 0px);
  }
  .coming {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .notice {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    color: var(--warning);
  }
  .row {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 0 var(--pad, 0px);
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
  }
  .who {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
  }
  .name {
    font-size: var(--fs-lg);
    font-weight: 700;
  }
  .meta {
    font-size: var(--fs-sm);
  }
  .stat {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .updated {
    width: 110px;
    justify-content: flex-end;
  }
  .more {
    display: flex;
    justify-content: center;
  }
  @media (max-width: 640px) {
    .updated {
      display: none;
    }
    /* What can be done goes under who it is. */
    .list li {
      flex-wrap: wrap;
    }
    .row {
      flex-basis: 100%;
    }
    .list li :global(.follow) {
      margin-left: auto;
    }
  }
</style>
