<script module lang="ts">
  /** What was on show, for coming back from another page. */
  const last = {
    creator: 'all',
    kind: 'all',
    query: '',
    limit: 16,
    scroll: 0,
    /** The first post on show, after a jump down the list. */
    anchor: null as string | null,
  };
  /** What the app found in the texts and tags of the posts, for `query`. */
  type Hits = { query: string; words: Map<string, Set<string>>; tags: string[] };
  let lastHits: Hits | null = null;
  /** What was saved after this is new: when the Library was last left. */
  let seenUntil: number | null = null;
</script>

<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api, on } from '../../lib/api';
  import { mediaSrc } from '../../lib/media';
  import {
    CREATOR_ORDERS,
    SORTS,
    creatorsBy,
    foundFiles,
    hasWords,
    months,
    sorted,
    type CreatorOrder,
    type Sort,
  } from '../../lib/posts';
  import { comicPlaces } from '../../lib/resume';
  import type {
    FoundIn,
    Gallery,
    MediaCreator,
    MediaFile,
    MediaPost,
    WordHits,
  } from '../../lib/types';
  import { fold, tagNames, tagWords } from '../../lib/tags';
  import { pageUrls, watchKey } from '../../lib/urls';
  import { tagsShown } from '../../ui/state/addons.svelte';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { go, libraryAsked, openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Select from '../../ui/components/Select.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { openPdf } from '../pdf/start';
  import { freshListing, keptListing } from './listing';
  import LibraryViewer, { type ViewerItem } from './LibraryViewer.svelte';
  import VideoThumb from './VideoThumb.svelte';

  type Kind = 'all' | 'image' | 'video';
  type Size = 's' | 'm' | 'l';
  const SIZES: Record<Size, number> = { s: 120, m: 170, l: 240 };
  const PAGE = 16;
  /** (The app looks through as many.) */
  const MOST_ENTRIES = 500_000;

  const recall = (key: string) => {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  };
  const remembered = <T extends string>(key: string, fallback: T, allowed: readonly T[]): T => {
    const value = recall(key) as T | null;
    return value && allowed.includes(value) ? value : fallback;
  };
  const remember = (key: string, value: string) => {
    try {
      localStorage.setItem(key, value);
    } catch {
      // Only a convenience.
    }
  };

  // "Show in Library", from elsewhere: that creator, from the top.
  const { creator: askedCreator, post: askedPost } = libraryAsked;
  Object.assign(libraryAsked, { creator: null, post: null });
  if (askedCreator) {
    const fresh = { creator: askedCreator, kind: 'all', query: '', limit: PAGE, scroll: 0 };
    Object.assign(last, fresh, { anchor: null });
  }

  // (Not watched to the last file: there can be hundreds of thousands.)
  let gallery = $state.raw<Gallery | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  /** The disk has been looked at since the page was opened. */
  let looked = $state(false);
  let creator = $state<string>(last.creator);
  let kind = $state<Kind>(last.kind as Kind);
  let sort = $state<Sort>(remembered('pdl.library.sort', 'newest', SORTS));
  let size = $state<Size>(remembered('pdl.library.size', 'm', ['s', 'm', 'l']));
  let creatorOrder = $state<CreatorOrder>(
    remembered('pdl.library.creators', 'recent', CREATOR_ORDERS),
  );
  let query = $state(last.query);
  let limit = $state(last.limit);
  let anchor = $state(last.anchor);
  /** Only posts with something new. */
  let onlyNew = $state(false);
  /** The file open in the viewer, by its path: by position, it would turn
   *  into another file when the list changes (a download finishing while
   *  the viewer is open puts new posts first). */
  let viewingPath = $state<string | null>(null);
  let sentinel = $state<HTMLElement>();
  /** The page was left. */
  let gone = false;

  /** Asked to read again while reading: done once this read ends. */
  let again: string[] | 'all' | null = null;
  /** Reads the library; after downloads (`jobs`) only where they saved. */
  async function load(jobs?: string[]) {
    if (loading) {
      again = !jobs || again === 'all' ? 'all' : [...(again ?? []), ...jobs];
      return;
    }
    loading = true;
    const begun = Date.now();
    try {
      const next = await freshListing(jobs);
      error = null;
      loaded = begun;
      // A new post can have the words, too.
      if (next !== gallery && query.trim()) read += 1;
      gallery = next;
      look();
    } catch (e) {
      error = describeError(e);
    } finally {
      loading = false;
      looked = true;
    }
    if (again) {
      const more = again;
      again = null;
      await load(more === 'all' ? undefined : more);
    }
  }
  // New is what came since the page was left the last time; the first time,
  // nothing is.
  const SEEN = 'pdl.library.seen';
  if (seenUntil === null) seenUntil = Number(recall(SEEN)) || Date.now();
  const since: number = seenUntil;
  const isNew = (post: MediaPost) => post.at > since;
  /** When what is on show was read. Kept as soon as somebody sees it: the app
   *  can be closed on this page, too. */
  let loaded = 0;
  const look = () => {
    if (loaded && !document.hidden) remember(SEEN, String(loaded));
  };
  onMount(() => {
    document.addEventListener('visibilitychange', look);
    return () => {
      document.removeEventListener('visibilitychange', look);
      if (loaded) seenUntil = loaded;
    };
  });

  onMount(() => {
    const main = document.querySelector('main')!;
    const { scroll } = last;
    const keep = () => (last.scroll = main.scrollTop);
    let placed = false;
    const place = async () => {
      if (placed || !gallery) return;
      placed = true;
      await tick();
      if (gone) return;
      if (!askedPost) main.scrollTop = scroll;
      main.addEventListener('scroll', keep, { passive: true });
    };
    void (async () => {
      // The listing of the last time at once, then what is on the disk now.
      const before = await keptListing();
      if (gone) return;
      if (before?.posts.length) {
        gallery ??= before;
        await place();
      }
      await load();
      await place();
    })();
    return () => {
      gone = true;
      main.removeEventListener('scroll', keep);
    };
  });

  // Files saved (or found already there) while the page is open show up by
  // themselves: the page reads the library again when a download finishes.
  const finished = $derived(
    app.jobs
      .filter((j) => j.status === 'done' || j.status === 'failed')
      .map((j) => `${j.id}:${j.finishedAt ?? 0}`)
      .join(','),
  );
  let seenFinished: Set<string> | null = null;
  $effect(() => {
    const now = finished ? finished.split(',') : [];
    untrack(() => {
      const ended = seenFinished && now.filter((job) => !seenFinished!.has(job));
      if (ended?.length) void load(ended.map((job) => job.slice(0, job.lastIndexOf(':'))));
      seenFinished = new Set(now);
    });
  });

  /** (The app looks for as many.) */
  const MOST_WORDS = 12;
  const words = $derived(fold(query).split(/\s+/).filter(Boolean).slice(0, MOST_WORDS));
  // (Those of the last time at once, so the list is as long as it was left.)
  let hits = $state.raw<Hits | null>(lastHits?.query === last.query.trim() ? lastHits : null);
  $effect(() => void (lastHits = hits));
  let found = $state<Record<string, FoundIn>>({});
  /** Whether the tags the computer found count, too. */
  const tagged = $derived(tagsShown());
  async function search(asked: string) {
    // What each word stands for among the tags, in this language or English.
    const stand = tagged ? tagWords(words, app.locale) : {};
    const tags = [...new Set(Object.values(stand).flat())];
    let said: WordHits = { words: [], posts: [] };
    try {
      said = await api.librarySearch(asked, tags.length ? stand : undefined);
    } catch {
      // Then only the names are searched.
    }
    if (asked !== query.trim()) return;
    hits = {
      query: asked,
      words: new Map(said.words.map((w, i) => [w, new Set(said.posts[i])])),
      tags,
    };
    found = {};
  }
  let read = $state(0);
  onMount(() => {
    const off = on('library-words', () => (read += 1));
    return () => void off.then((stop) => stop());
  });
  $effect(() => {
    // (Asked again, too, when the tags go or come, or their names change.)
    void [read, tagged, app.locale];
    const asked = query.trim();
    if (!asked) {
      hits = null;
      return;
    }
    const timer = setTimeout(() => void search(asked), 150);
    return () => clearTimeout(timer);
  });
  const matches = (post: MediaPost) =>
    hasWords(post, words, (w) => !!hits?.words.get(w)?.has(post.key));

  /** The posts of all creators that are asked for. */
  const wanted = $derived(gallery!.posts.filter((p) => (!onlyNew || isNew(p)) && matches(p)));
  /** The posts on show, with only the files of the chosen kind. */
  const posts = $derived.by(() => {
    const list = wanted
      .filter((p) => creator === 'all' || p.creatorKey === creator)
      .map((p) => (kind === 'all' ? p : { ...p, files: p.files.filter((f) => f.kind === kind) }))
      .filter((p) => p.files.length > 0);
    return sorted(list, sort);
  });
  const first = $derived(
    anchor === null
      ? 0
      : Math.max(
          0,
          posts.findIndex((p) => p.key === anchor),
        ),
  );
  const shown = $derived(posts.slice(first, first + limit));

  /** Jumping down the list: what is above is not drawn until asked for. */
  const reached = $derived(months(posts, sort));
  let month = $state('');
  const monthName = (key: string) => {
    const [y, m] = key.split('-').map(Number);
    return new Date(y!, m! - 1, 1).toLocaleDateString(app.locale.replace('_', '-'), {
      month: 'long',
      year: 'numeric',
    });
  };
  const startAt = (index: number) => {
    anchor = index > 0 ? posts[index]!.key : null;
  };
  function earlier() {
    const from = Math.max(0, first - PAGE);
    limit += first - from;
    startAt(from);
  }
  const onPage = (what: string, is: (el: HTMLElement) => boolean) =>
    [...document.querySelectorAll<HTMLElement>(what)].find(is);
  /** Draws the post at `index` and gives its place on the page. */
  async function bringUp(index: number) {
    if (index < first || index >= first + limit + 3 * PAGE) {
      startAt(index);
      limit = PAGE;
    } else if (index >= first + limit) limit = index - first + 1;
    await tick();
    const key = posts[index]!.key;
    return onPage('.posts article', (el) => el.dataset.key === key);
  }
  async function jump(key: string) {
    month = key;
    const index = reached.find((m) => m.key === key)!.at;
    startAt(index);
    limit = PAGE;
    const post = await bringUp(index);
    post?.scrollIntoView({ block: 'start' });
    month = '';
  }
  // The post asked for, as soon as it is listed (it can be a new one).
  let seek = askedPost;
  $effect(() => {
    const index = seek === null || !gallery ? -1 : posts.findIndex((p) => p.key === seek);
    if (index < 0) return;
    seek = null;
    untrack(() => void bringUp(index).then((post) => post?.scrollIntoView({ block: 'start' })));
  });
  const fresh = $derived(gallery!.posts.filter(isNew).length);
  /** Which of the posts on show have the words elsewhere than in their names. */
  $effect(() => {
    // (Those of the last time are here before the posts are.)
    if (!hits || !gallery) return;
    const { query: asked, tags } = hits;
    const open = shown.map((p) => p.key).filter((key) => !untrack(() => found[key]));
    if (!open.length) return;
    const asking = hits;
    api.libraryFoundIn(asked, open, tags.length ? tags : undefined).then(
      (more) => {
        if (hits === asking) found = { ...found, ...more };
      },
      () => undefined,
    );
  });
  /** Every file on show, in order, for moving through them in the viewer. */
  const items = $derived<ViewerItem[]>(
    posts.flatMap((post) => post.files.map((file) => ({ file, post }))),
  );
  const indexOf = $derived(new Map(items.map((item, i) => [item.file.path, i])));
  // Gone from the list (deleted, or filtered out): the viewer closes.
  const viewing = $derived(viewingPath === null ? null : (indexOf.get(viewingPath) ?? null));

  /** Where the comics were left, as of the last time the viewer closed. */
  let places = $state.raw(comicPlaces());
  /** The picture to go on with, and its number. */
  const goOn = (post: MediaPost) => {
    const pictures = post.files.filter((f) => f.kind === 'image');
    const at = pictures.findIndex((f) => f.path === places.get(post.key));
    return at < 0 ? null : { path: pictures[at]!.path, number: at + 1 };
  };

  /** The file the viewer was opened at. */
  let openedPath: string | null = null;
  const view = (path: string) => (openedPath = viewingPath = path);
  /** Closed somewhere else than it was opened: the list goes there. */
  async function showTile(path: string) {
    const key = items[indexOf.get(path)!]!.post.key;
    await bringUp(posts.findIndex((p) => p.key === key));
    // (The page can have been left meanwhile: then there is no such tile.)
    const tile = onPage('.posts .tile', (el) => el.dataset.path === path);
    tile?.scrollIntoView({ block: 'center' });
    tile?.focus({ preventScroll: true });
  }
  function onindex(index: number | null) {
    if (index !== null) {
      viewingPath = items[index]!.file.path;
      return;
    }
    const left = viewingPath!;
    viewingPath = null;
    places = comicPlaces();
    if (left !== openedPath) void showTile(left);
  }

  const creators = $derived.by(() => {
    let list = gallery!.creators;
    if (words.length || onlyNew) {
      const have = new Set(wanted.map((p) => p.creatorKey));
      list = list.filter((c) => have.has(c.key) || creator === c.key);
    }
    return creatorsBy(list, creatorOrder);
  });
  const current = $derived(gallery?.creators.find((c) => c.key === creator) ?? null);

  // A new filter starts at the top of the list.
  let started = false;
  $effect(() => {
    void [creator, kind, sort, query, onlyNew];
    if (started) {
      limit = PAGE;
      anchor = null;
    }
    started = true;
  });
  $effect(() => void Object.assign(last, { creator, kind, query, limit, anchor }));
  $effect(() => remember('pdl.library.sort', sort));
  $effect(() => remember('pdl.library.size', size));
  $effect(() => remember('pdl.library.creators', creatorOrder));

  // More posts as the end of the list comes into view.
  $effect(() => {
    const el = sentinel;
    if (!el) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && first + limit < posts.length) limit += PAGE;
      },
      { rootMargin: '600px' },
    );
    io.observe(el);
    return () => io.disconnect();
  });

  const siteName = (site: string) => site.charAt(0).toUpperCase() + site.slice(1);

  // Following the creator from here.
  let watched = $state.raw(new Set<string>());
  onMount(() => {
    api.listWatch().then(
      (entries) => (watched = new Set(entries.map((e) => e.key))),
      () => undefined,
    );
  });
  async function watch(c: MediaCreator) {
    try {
      await api.addWatch(c.service, c.creatorId, c.name);
      watched = new Set([...watched, watchKey(c.service, c.creatorId)]);
      toast(t('watch.added', { name: c.name }), 'success');
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }
  let checking = $state(false);
  async function checkNew(c: MediaCreator) {
    checking = true;
    try {
      const { found, failed } = await api.checkWatch([watchKey(c.service, c.creatorId)]);
      const open = { label: t('nav.watchlist'), run: () => go('watchlist') };
      if (found) toast(t('watch.foundNew', { count: found }), 'success', { action: open });
      if (failed) toast(t('watch.checkFailed', { count: failed }), 'warning');
      else if (!found) toast(t('watch.nothingNew'), 'info');
    } catch (e) {
      toast(describeError(e), 'error');
    }
    checking = false;
  }

  /** The folders that cannot be reached, for saying so. */
  const away = $derived(gallery?.unreachable?.join(', ') ?? '');

  async function showFolder(post: MediaPost) {
    try {
      await api.openPath(post.folder);
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  const facts = $derived(
    gallery && gallery.images + gallery.videos > 0
      ? [
          { value: fmt.number(gallery.images), label: t('category.image') },
          { value: fmt.number(gallery.videos), label: t('category.video') },
          { value: fmt.bytes(gallery.bytes), label: '' },
        ]
      : undefined,
  );
</script>

<PageHeader title={t('library.title')} {facts}>
  {#snippet actions()}
    <Button variant="ghost" icon="retry" {loading} onclick={() => load()}>
      {t('library.refresh')}
    </Button>
  {/snippet}
</PageHeader>

{#if error}
  <Empty icon="error" title={t('library.failed')} body={error}>
    <Button icon="retry" onclick={() => load()}>{t('common.retry')}</Button>
  </Empty>
{:else if !gallery}
  <div class="loading"><Spinner size={22} /></div>
{:else if gallery.posts.length === 0 && away}
  <!-- Not empty: the drive is not there. -->
  <Empty icon="cloudOff" title={t('library.unreachableTitle')} body={t('library.unreachableHint')}>
    <div class="folders">
      <span class="selectable">{away}</span>
      <Button icon="retry" {loading} onclick={() => load()}>{t('common.retry')}</Button>
    </div>
  </Empty>
{:else if gallery.posts.length === 0}
  {@render missingLine()}
  <Empty icon="thumbnails" title={t('library.emptyTitle')} body={t('library.emptyBody')}>
    <Button variant="primary" icon="compass" onclick={() => go('browse')}>{t('nav.browse')}</Button>
  </Empty>
{:else}
  {#if away}
    <p class="away" role="alert">
      <strong class="selectable">{t('library.unreachable', { folders: away })}</strong>
      <span>{t('library.unreachableHint')}</span>
    </p>
  {/if}
  {#if gallery.cut}
    <p class="away" role="alert">
      <strong>{t('library.cut', { count: fmt.number(MOST_ENTRIES) })}</strong>
    </p>
  {/if}
  {@render missingLine()}

  <div class="toolbar">
    <div class="search">
      <TextInput
        label={t('library.search')}
        placeholder={t('library.search')}
        icon="search"
        clearable
        bind:value={query}
      />
    </div>
    <Segmented
      label={t('library.kind')}
      size="sm"
      bind:value={kind}
      options={[
        { value: 'all', label: t('library.kindAll') },
        { value: 'image', label: t('library.kindImages') },
        { value: 'video', label: t('library.kindVideos') },
      ]}
    />
    {#if fresh || onlyNew}
      <Chip
        label={t('library.new')}
        count={fresh}
        active={onlyNew}
        onclick={() => (onlyNew = !onlyNew)}
      />
    {/if}
    <Select
      label={t('library.sort')}
      value={sort}
      onchange={(v) => (sort = v as Sort)}
      options={[
        { value: 'newest', label: t('library.sortNewest') },
        { value: 'oldest', label: t('library.sortOldest') },
        { value: 'posted', label: t('library.sortPosted') },
        { value: 'postedOldest', label: t('library.sortPostedOldest') },
        { value: 'title', label: t('library.sortTitle') },
        { value: 'size', label: t('library.sortSize') },
      ]}
    />
    {#if reached.length > 1}
      <Select
        label={t('library.jump')}
        value={month}
        onchange={(key) => jump(key)}
        options={[
          { value: '', label: t('library.jump') },
          ...reached.map((m) => ({ value: m.key, label: monthName(m.key) })),
        ]}
      />
    {/if}
    <Segmented
      label={t('library.size')}
      size="sm"
      bind:value={size}
      options={[
        { value: 's', label: 'S' },
        { value: 'm', label: 'M' },
        { value: 'l', label: 'L' },
      ]}
    />
  </div>

  <div class="layout">
    <aside class="creators" aria-label={t('library.creators')}>
      {#if gallery.creators.length > 1}
        <!-- (Said in sight, too: the posts' order beside it reads the same.) -->
        <div class="order">
          <span class="faint">{t('library.creatorOrder')}</span>
          <Select
            label={t('library.creatorOrder')}
            value={creatorOrder}
            onchange={(v) => (creatorOrder = v as CreatorOrder)}
            options={[
              { value: 'recent', label: t('library.byRecent') },
              { value: 'name', label: t('library.byName') },
              { value: 'size', label: t('library.sortSize') },
              { value: 'files', label: t('library.byFiles') },
            ]}
          />
        </div>
      {/if}
      <button
        class="creator"
        class:on={creator === 'all'}
        aria-pressed={creator === 'all'}
        onclick={() => (creator = 'all')}
      >
        <span class="who">
          <strong>{t('library.allCreators')}</strong>
          <span class="faint">{t('library.posts', { count: gallery.posts.length })}</span>
        </span>
      </button>
      {#each creators as c (c.key)}
        {@render creatorRow(c)}
      {/each}
    </aside>

    <section class="posts" style:--tile="{SIZES[size]}px">
      {#if current}
        <header class="current" in:fade={{ duration: 140 }}>
          <div>
            <h2>{current.name}</h2>
            <span class="faint">
              {[
                siteName(current.site),
                t('library.posts', { count: current.posts }),
                fmt.bytes(current.bytes),
              ]
                .filter(Boolean)
                .join(', ')}
            </span>
          </div>
          <div class="do">
            {#if current.images}
              <Button size="sm" icon="document" onclick={() => openPdf(current.key)}>
                {t('pdf.title')}
              </Button>
            {/if}
            {#if current.creatorId}
              {#if watched.has(watchKey(current.service, current.creatorId))}
                <Button size="sm" variant="subtle" icon="bellRing" onclick={() => go('watchlist')}>
                  {t('creator.watching')}
                </Button>
                <Button size="sm" icon="sync" loading={checking} onclick={() => checkNew(current)}>
                  {t('library.checkNew')}
                </Button>
              {:else}
                <Button size="sm" icon="bell" onclick={() => watch(current)}>
                  {t('creator.watch')}
                </Button>
              {/if}
            {/if}
            {#if current.creatorId}
              <Button
                size="sm"
                variant="secondary"
                icon="compass"
                onclick={() => openLink(pageUrls.creator(current.service, current.creatorId))}
              >
                {t('common.openInBrowse')}
              </Button>
            {/if}
          </div>
        </header>
      {/if}

      {#if creator !== 'all' && !current}
        <!-- (A new creator is not in the listing of the last time.) -->
        {#if loading || !looked}
          <div class="loading"><Spinner size={22} /></div>
        {:else}
          <Empty
            compact
            icon="thumbnails"
            title={t('library.nothingOfTitle')}
            body={t('library.nothingOfBody')}
          >
            <Button onclick={() => (creator = 'all')}>{t('library.showAll')}</Button>
          </Empty>
        {/if}
      {:else if posts.length === 0}
        <Empty compact icon="search" title={t('library.noMatch')} body={t('library.noMatchBody')} />
      {/if}

      {#if first > 0}
        <div class="more">
          <Button variant="ghost" icon="arrowUp" onclick={earlier}>{t('library.earlier')}</Button>
        </div>
      {/if}
      {#each shown as post (post.key)}
        {@const named = words.length ? foundFiles(post, words) : []}
        {@const left = goOn(post)}
        <article class="post" data-key={post.key}>
          <header>
            <div class="title">
              <div class="named">
                {#if isNew(post)}<span class="new">{t('library.new')}</span>{/if}
                <h3 class="truncate selectable">{post.title}</h3>
              </div>
              <span class="faint truncate details">
                {[
                  creator === 'all' ? post.creatorName : '',
                  siteName(post.site),
                  sort.startsWith('posted') && post.posted
                    ? t('library.postedOn', { date: fmt.day(post.posted) })
                    : fmt.date(post.at),
                  t('library.files', { count: post.files.length }),
                ]
                  .filter(Boolean)
                  .join(', ')}
              </span>
              {#if hits && found[post.key]}
                {@render where(found[post.key]!)}
              {/if}
              {#if named.length}
                <span class="truncate details">
                  {t('library.inFiles', {
                    names: `${named.slice(0, 3).join(', ')}${named.length > 3 ? ', …' : ''}`,
                  })}
                </span>
              {/if}
              {#if left}
                <div class="go-on">
                  <Button size="sm" icon="play" onclick={() => view(left.path)}>
                    {t('library.continuePage', { number: fmt.number(left.number) })}
                  </Button>
                </div>
              {/if}
            </div>
            {#if post.files.some((f) => f.kind === 'image')}
              <IconButton
                icon="document"
                label={t('pdf.title')}
                onclick={() => openPdf(post.creatorKey, post.key)}
              />
            {/if}
            {#if post.creatorId && post.postId}
              <IconButton
                icon="compass"
                label={t('common.openInBrowse')}
                onclick={() => openLink(pageUrls.post(post.service, post.creatorId, post.postId))}
              />
            {/if}
            <IconButton
              icon="folderOpen"
              label={t('library.showFolder')}
              tipSide="left"
              onclick={() => showFolder(post)}
            />
          </header>
          <div class="grid">
            {#each post.files as file, i (`${file.path}:${i}`)}
              {@render tile(file)}
            {/each}
          </div>
        </article>
      {/each}
      {#if first + shown.length < posts.length}
        <div class="more" bind:this={sentinel}>
          <Button variant="ghost" onclick={() => (limit += PAGE)}>{t('library.more')}</Button>
        </div>
      {/if}
    </section>
  </div>

  <LibraryViewer {items} index={viewing} {onindex} />
{/if}

{#snippet missingLine()}
  {#if gallery!.missing}
    <button class="missing" onclick={() => go('stats')} data-tip={t('library.missingHint')}>
      {t('library.gone', { count: gallery!.missing })}
    </button>
  {/if}
{/snippet}

{#snippet where(place: FoundIn)}
  {@const computer = tagged ? tagNames(place.seen, app.locale) : []}
  {#if place.tags.length}
    <span class="truncate details">{t('library.inTags', { tags: place.tags.join(', ') })}</span>
  {/if}
  {#if computer.length}
    <span class="truncate details">{t('library.foundTags', { tags: computer.join(', ') })}</span>
  {/if}
  {#if place.text}<span class="truncate details">{place.text}</span>{/if}
{/snippet}

{#snippet creatorRow(c: MediaCreator)}
  <button
    class="creator"
    class:on={creator === c.key}
    aria-pressed={creator === c.key}
    onclick={() => (creator = c.key)}
  >
    <!-- Only a picture that was saved: looking at one's files asks no site. -->
    <Avatar
      kept
      src={c.creatorId ? pageUrls.icon(c.service, c.creatorId) : null}
      name={c.name}
      size={48}
      radius="99px"
    />
    <span class="who">
      <strong class="truncate">{c.name}</strong>
      <span class="faint truncate">
        {[siteName(c.site), t('library.files', { count: c.images + c.videos })]
          .filter(Boolean)
          .join(', ')}
      </span>
    </span>
  </button>
{/snippet}

{#snippet tile(file: MediaFile)}
  <button
    class="tile"
    class:video={file.kind === 'video'}
    aria-label={file.name}
    data-path={file.path}
    onclick={() => view(file.path)}
  >
    {#if file.kind === 'image'}
      <img src={mediaSrc(file, true)} alt="" loading="lazy" decoding="async" />
    {:else}
      <VideoThumb src={mediaSrc(file)} still={mediaSrc(file, true)} />
      <span class="badge"><Icon name="play" size={14} />{t('library.video')}</span>
    {/if}
    <span class="name truncate">{file.name}</span>
  </button>
{/snippet}

<style>
  /* What is off the screen takes no work on a phone. */
  :global(html.android) .post {
    content-visibility: auto;
    contain-intrinsic-height: auto 420px;
  }
  .loading {
    display: grid;
    place-items: center;
    padding: 80px 0;
  }
  .missing {
    margin: -12px 0 22px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--warning);
    font-weight: 700;
    text-decoration: underline 2px;
    text-underline-offset: 6px;
  }
  .missing:hover {
    color: var(--text);
  }
  .away {
    display: grid;
    gap: 2px;
    margin: -12px 0 22px;
    color: var(--warning);
    overflow-wrap: anywhere;
  }
  .away span {
    color: var(--text-dim);
  }
  .folders {
    display: grid;
    justify-items: center;
    gap: 12px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .order {
    display: grid;
    gap: 2px;
    font-size: var(--fs-sm);
    padding: 0 12px 6px var(--pad, 0px);
  }
  .order :global(select) {
    width: 100%;
  }
  .go-on {
    margin-top: 6px;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px 18px;
    margin-bottom: 24px;
  }
  .search {
    flex: 1;
    min-width: 220px;
    max-width: 380px;
  }
  .post .title .new {
    flex: none;
    padding: 1px 8px 2px;
    background: var(--text);
    color: var(--bg);
    font-size: var(--fs-sm);
    font-weight: 700;
  }
  .layout {
    display: grid;
    grid-template-columns: 260px minmax(0, 1fr);
    gap: 28px;
    align-items: start;
  }
  .creators {
    position: sticky;
    top: 0;
    display: grid;
    gap: 3px;
    max-height: calc(100vh - 120px);
    overflow-y: auto;
    margin-left: calc(-1 * var(--pad, 0px));
  }
  /* No room beside: above the posts, and it scrolls away with the page. */
  @media (max-width: 980px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    .creators {
      position: static;
      max-height: 220px;
      margin-right: calc(-1 * var(--pad, 0px));
    }
  }
  .creator {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    min-height: 48px;
    padding: 0 12px 0 var(--pad, 0px);
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
    font: inherit;
    transition: background-color var(--dur-fast) var(--ease);
  }
  .creator:hover {
    background: var(--bg-elev-2);
  }
  .creator.on {
    background: var(--text);
    color: var(--bg);
  }
  .creator.on span {
    color: inherit;
  }
  .who {
    display: grid;
    gap: 1px;
    min-width: 0;
  }
  .who strong {
    font-size: var(--fs-md);
  }
  .who span {
    font-size: var(--fs-sm);
  }
  .posts {
    display: grid;
    gap: 40px;
    min-width: 0;
    margin-right: calc(-1 * var(--pad, 0px));
  }
  .current {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding-right: var(--pad, 0px);
  }
  .do {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 10px;
  }
  .current h2 {
    font-size: var(--fs-xl);
    font-weight: 700;
  }
  .current span {
    font-size: var(--fs-sm);
  }
  .post header {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 12px;
    padding-right: var(--pad, 0px);
  }
  .post .title {
    display: grid;
    gap: 2px;
    flex: 1;
    min-width: 0;
  }
  .named {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .post h3 {
    min-width: 0;
    font-size: 20px;
    letter-spacing: -0.02em;
    font-weight: 700;
  }
  .post .title span {
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(var(--tile), 1fr));
    gap: 3px;
  }
  .tile {
    position: relative;
    aspect-ratio: 1;
    padding: 0;
    overflow: hidden;
    border: 0;
    background: var(--bg-elev-2);
    cursor: zoom-in;
  }
  .tile:hover::after,
  .tile:focus-visible::after {
    content: '';
    position: absolute;
    inset: 0;
    border: 6px solid var(--second);
  }
  .tile img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .badge {
    position: absolute;
    top: 0;
    left: 0;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px 6px 9px;
    background: rgb(14 12 19 / 0.88);
    color: #fff;
    font-size: var(--fs-sm);
    font-weight: 600;
    pointer-events: none;
  }
  .name {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    padding: 10px 12px;
    background: rgb(14 12 19 / 0.88);
    color: #fff;
    font-size: var(--fs-sm);
    text-align: left;
    opacity: 0;
    transition: opacity var(--dur-fast) var(--ease);
    pointer-events: none;
  }
  .tile:hover .name,
  .tile:focus-visible .name {
    opacity: 1;
  }
  .more {
    display: grid;
    place-items: center;
    padding: 10px 0 30px;
  }
  /* Phones: a post's details wrap instead of losing their end. */
  @media (max-width: 760px) {
    .details {
      white-space: normal;
    }
  }
</style>
