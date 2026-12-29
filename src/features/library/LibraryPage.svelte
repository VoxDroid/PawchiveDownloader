<script module lang="ts">
  /** What was on show, for coming back from another page. */
  const last = { creator: 'all', kind: 'all', query: '', limit: 16, scroll: 0 };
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
  import type {
    FoundIn,
    Gallery,
    MediaCreator,
    MediaFile,
    MediaPost,
    WordHits,
  } from '../../lib/types';
  import { fold, tagNames, tagWords } from '../../lib/tags';
  import { pageUrls } from '../../lib/urls';
  import { tagsShown } from '../../ui/state/addons.svelte';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { go, openLink } from '../../ui/state/router.svelte';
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
  import LibraryViewer, { type ViewerItem } from './LibraryViewer.svelte';
  import VideoThumb from './VideoThumb.svelte';

  type Kind = 'all' | 'image' | 'video';
  type Sort = 'newest' | 'oldest' | 'posted' | 'postedOldest' | 'title';
  const SORTS: Sort[] = ['newest', 'oldest', 'posted', 'postedOldest', 'title'];
  type Size = 's' | 'm' | 'l';
  const SIZES: Record<Size, number> = { s: 120, m: 170, l: 240 };
  const PAGE = 16;
  const NEVER = Number.MAX_SAFE_INTEGER;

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

  // (Not watched to the last file: there can be hundreds of thousands.)
  let gallery = $state.raw<Gallery | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let creator = $state<string>(last.creator);
  let kind = $state<Kind>(last.kind as Kind);
  let sort = $state<Sort>(remembered('pdl.library.sort', 'newest', SORTS));
  let size = $state<Size>(remembered('pdl.library.size', 'm', ['s', 'm', 'l']));
  let query = $state(last.query);
  let limit = $state(last.limit);
  /** Only posts with something new. */
  let onlyNew = $state(false);
  /** The file open in the viewer, by its path: by position, it would turn
   *  into another file when the list changes (a download finishing while
   *  the viewer is open puts new posts first). */
  let viewingPath = $state<string | null>(null);
  let sentinel = $state<HTMLElement>();

  /** Asked to read again while reading: done once this read ends. */
  let again = false;
  async function load() {
    if (loading) {
      again = true;
      return;
    }
    loading = true;
    const begun = Date.now();
    try {
      gallery = await api.libraryMedia();
      error = null;
      loaded = begun;
      look();
      // A new post can have the words, too.
      if (query.trim()) read += 1;
    } catch (e) {
      error = describeError(e);
    } finally {
      loading = false;
    }
    if (again) {
      again = false;
      await load();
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
    let gone = false;
    void load().then(async () => {
      await tick();
      if (gone) return;
      main.scrollTop = scroll;
      main.addEventListener('scroll', keep, { passive: true });
    });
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
  let seenFinished: string | null = null;
  $effect(() => {
    const now = finished;
    untrack(() => {
      if (seenFinished !== null && now !== seenFinished) void load();
      seenFinished = now;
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
  const matches = (post: MediaPost) => {
    const text = fold(`${post.title} ${post.creatorName}`);
    const said = (w: string) => hits?.words.get(w)?.has(post.key);
    return words.every((w) => text.includes(w) || said(w));
  };

  /** The posts of all creators that are asked for. */
  const wanted = $derived(gallery!.posts.filter((p) => (!onlyNew || isNew(p)) && matches(p)));
  /** The posts on show, with only the files of the chosen kind. */
  const posts = $derived.by(() => {
    const list = wanted
      .filter((p) => creator === 'all' || p.creatorKey === creator)
      .map((p) => (kind === 'all' ? p : { ...p, files: p.files.filter((f) => f.kind === kind) }))
      .filter((p) => p.files.length > 0);
    if (sort === 'oldest') list.reverse();
    // (Those without a day come last.)
    else if (sort === 'posted') list.sort((a, b) => (b.posted ?? 0) - (a.posted ?? 0));
    else if (sort === 'postedOldest')
      list.sort((a, b) => (a.posted ?? NEVER) - (b.posted ?? NEVER));
    else if (sort === 'title') list.sort((a, b) => a.title.localeCompare(b.title));
    return list;
  });
  const shown = $derived(posts.slice(0, limit));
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
  const creators = $derived.by(() => {
    if (!words.length && !onlyNew) return gallery!.creators;
    const have = new Set(wanted.map((p) => p.creatorKey));
    return gallery!.creators.filter((c) => have.has(c.key) || creator === c.key);
  });
  const current = $derived(gallery?.creators.find((c) => c.key === creator) ?? null);

  // A new filter starts at the top of the list.
  let started = false;
  $effect(() => {
    void [creator, kind, sort, query, onlyNew];
    if (started) limit = PAGE;
    started = true;
  });
  $effect(() => void Object.assign(last, { creator, kind, query, limit }));
  $effect(() => remember('pdl.library.sort', sort));
  $effect(() => remember('pdl.library.size', size));

  // More posts as the end of the list comes into view.
  $effect(() => {
    const el = sentinel;
    if (!el) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && limit < posts.length) limit += PAGE;
      },
      { rootMargin: '600px' },
    );
    io.observe(el);
    return () => io.disconnect();
  });

  const siteName = (site: string) => site.charAt(0).toUpperCase() + site.slice(1);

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
    <Button variant="ghost" icon="retry" {loading} onclick={load}>
      {t('library.refresh')}
    </Button>
  {/snippet}
</PageHeader>

{#if error}
  <Empty icon="error" title={t('library.failed')} body={error}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if !gallery}
  <div class="loading"><Spinner size={22} /></div>
{:else if gallery.posts.length === 0}
  <Empty icon="thumbnails" title={t('library.emptyTitle')} body={t('library.emptyBody')}>
    <Button variant="primary" icon="compass" onclick={() => go('browse')}>{t('nav.browse')}</Button>
  </Empty>
{:else}
  {#if gallery.missing}
    <button class="missing" onclick={() => go('stats')} data-tip={t('library.missingHint')}>
      {t('library.gone', { count: gallery.missing })}
    </button>
  {/if}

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
      ]}
    />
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

      {#if posts.length === 0}
        <Empty compact icon="search" title={t('library.noMatch')} body={t('library.noMatchBody')} />
      {/if}

      {#each shown as post (post.key)}
        <article class="post">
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
      {#if shown.length < posts.length}
        <div class="more" bind:this={sentinel}>
          <Button variant="ghost" onclick={() => (limit += PAGE)}>{t('library.more')}</Button>
        </div>
      {/if}
    </section>
  </div>

  <LibraryViewer
    {items}
    index={viewing}
    onindex={(i) => (viewingPath = i === null ? null : items[i]!.file.path)}
  />
{/if}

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
    <Avatar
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
    onclick={() => (viewingPath = file.path)}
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
