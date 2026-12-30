<script lang="ts">
  import { fade } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { SITES, siteName, splitService, type SiteId } from '../../lib/urls';
  import type { CreatorHit, CreatorSearchResult, CreatorSort } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import { describeError } from '../../ui/state/errors';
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

  interface Props {
    query: string;
    /** Looks for another name; without it the field in the title bar does. */
    onsearch?: (query: string) => void;
  }
  let { query, onsearch }: Props = $props();
  let typed = $derived(query);

  let site = $state<SiteId>('pawchive');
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
  let sort = $state<CreatorSort>('relevance');
  let result = $state<CreatorSearchResult | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let refreshing = $state(false);
  let run = 0;

  async function search(refresh = false) {
    const id = ++run;
    loading = true;
    error = null;
    try {
      const found = await api.searchCreators(query, {
        site,
        service: service || null,
        sort,
        limit: 120,
        refresh,
      });
      if (id === run) result = found;
    } catch (e) {
      if (id === run) error = describeError(e);
    } finally {
      if (id === run) loading = false;
    }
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

  const hidden = $derived(Math.max(0, result!.total - result!.creators.length));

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
          {t('search.popular', { site: siteName(site) })}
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
        onchange={() => (service = '')}
        options={SITES.map((s) => ({ value: s.id, label: s.name }))}
      />
      <Select
        label={t('search.service')}
        bind:value={service}
        options={[
          { value: '', label: t('search.allServices') },
          ...SITE_SERVICES[site].map((s) => ({ value: s, label: nameOf(s) })),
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

  {#if error}
    <LoadError title={t('search.failed')} {error} onretry={() => search()} />
  {:else if !result}
    <div class="loading">
      <Spinner />
      <span class="faint">{t('search.loadingList')}</span>
    </div>
  {:else if result.creators.length === 0}
    <Empty icon="account" title={t('search.none')} body={t('search.noneHint')} />
  {:else}
    <ul class="list" class:dim={loading}>
      {#each result.creators as c, i (`${c.service}:${c.id}:${i}`)}
        <li>
          <button class="row" onclick={() => open(c)} data-tip={c.url}>
            <Avatar src={c.iconUrl} name={c.name} size={64} radius="10px" />
            <span class="who">
              <span class="name truncate">{c.name}</span>
              <span class="meta faint truncate">
                {nameOf(splitService(c.service).service)}
                <span class="sep">/</span> <span class="mono-num">{c.id}</span>
                {#if c.publicId && c.publicId !== c.name}<span class="sep">/</span>
                  {c.publicId}{/if}
              </span>
            </span>
            <span
              class="stat mono-num"
              data-tip={t('search.favorited', { site: siteName(splitService(c.service).site) })}
            >
              <Icon name="heart" />{fmt.number(c.favorited)}
            </span>
            <span class="stat updated faint">
              {c.updated ? fmt.relative(c.updated) : ''}
            </span>
          </button>
        </li>
      {/each}
    </ul>
    {#if hidden}
      <p class="more faint">{t('search.more', { count: hidden })}</p>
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
  .row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 0 var(--pad, 0px);
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
  }
  .row:hover {
    background: var(--bg-elev-2);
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
    text-align: center;
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    .updated {
      display: none;
    }
  }
</style>
