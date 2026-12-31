<script lang="ts">
  /**
   * "Make a PDF": pictures of the Library as the pages of a PDF. Which posts
   * and pictures, in which order and on what paper is up to the user; the
   * files themselves are only read.
   */
  import { onDestroy, onMount } from 'svelte';
  import { slide } from 'svelte/transition';
  import { api, pickFolder } from '../../lib/api';
  import { mediaSrc } from '../../lib/media';
  import type { Gallery, MediaPost, PdfStatus } from '../../lib/types';
  import { app, fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { go } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Select from '../../ui/components/Select.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import Switch from '../../ui/components/Switch.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { drawCover } from './cover';
  import {
    chosen,
    documentsOf,
    draftsOf,
    keepOptions,
    movePage,
    putBack,
    readOptions,
    sums,
    usualFolder,
    type Draft,
    type Page,
  } from './plan';
  import { freshListing, keptListing } from '../library/listing';
  import PdfResult from './PdfResult.svelte';
  import { kept, start } from './start';

  const MORE = 40;
  /** From here on one PDF is a trouble for many programs. */
  const HUGE = 500 * 1024 * 1024;

  // (Not watched to the last file: there can be hundreds of thousands.)
  let gallery = $state.raw<Gallery | null>(null);
  let error = $state<string | null>(null);
  let creator = $state('');
  let drafts = $state<Draft[]>([]);
  let options = $state(readOptions());
  let query = $state('');
  let limit = $state(MORE);
  let status = $state<PdfStatus | null>(null);
  let asking = $state(false);
  /** The last result was put away. */
  let hidden = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** The page was left, maybe while a look at the work is on its way. */
  let left = false;

  const making = $derived(status?.phase === 'making');
  // (Only read once there is a gallery.)
  const creators = $derived(gallery!.creators.filter((c) => c.images > 0));
  const inOrder = $derived(options.newestFirst ? drafts.toReversed() : drafts);
  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const found = $derived(
    inOrder.filter((d) => words.every((w) => d.post.title.toLowerCase().includes(w))),
  );
  const shown = $derived(found.slice(0, limit));
  const allOn = $derived(found.length > 0 && found.every((d) => d.on));
  const sum = $derived(sums(inOrder, options));
  const huge = $derived(options.together && !options.split && sum.bytes > HUGE);
  const usual = $derived(usualFolder(app.settings.downloadDir));

  $effect(() => keepOptions(options));

  function choose(key: string, post: string | null = null) {
    creator = key;
    drafts = draftsOf(gallery!, key, post);
    query = '';
    // A post one came for is on show, however far down.
    limit = Math.max(MORE, inOrder.findIndex((d) => d.post.key === post) + 1);
  }

  /** The listing there is at once, then what is on the disk now. */
  async function load() {
    error = null;
    const before = await keptListing();
    // (Not where what one came for is missing from it: that is a new one.)
    const wanted = start.post ?? start.creator;
    const has = (g: Gallery) =>
      g.posts.some((p) => p.key === wanted || p.creatorKey === wanted) || wanted === null;
    if (before?.posts.length && has(before) && !left) show(before);
    try {
      const next = await freshListing();
      if (left || next === gallery) return;
      if (gallery) renew(next);
      else show(next);
    } catch (e) {
      error = describeError(e);
    }
  }

  /** The listing changed under the choices made: those are kept. */
  function renew(next: Gallery) {
    const picked = $state.snapshot(drafts);
    gallery = next;
    if (!creators.some((c) => c.key === creator)) choose(creators[0]?.key ?? '');
    else drafts = putBack(draftsOf(next, creator, null), picked);
  }

  function show(first: Gallery) {
    gallery = first;
    const known = creators.some((c) => c.key === start.creator);
    if (known) choose(start.creator!, start.post);
    else if (creators.some((c) => c.key === kept.creator)) {
      choose(kept.creator);
      drafts = putBack(drafts, kept.drafts);
      query = kept.query;
    } else if (creators.length) choose(creators[0]!.key);
    Object.assign(start, { creator: null, post: null });
  }

  async function refresh() {
    clearTimeout(timer);
    try {
      status = await api.pdfStatus();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    // A failed look is tried again while there is work.
    if (!left && status?.phase === 'making') timer = setTimeout(refresh, 400);
  }

  onMount(() => {
    void load();
    void refresh();
  });
  onDestroy(() => {
    left = true;
    clearTimeout(timer);
    if (gallery) Object.assign(kept, { creator, query, drafts: $state.snapshot(drafts) });
  });

  /** The day shown for a post: when it was posted, or else saved. */
  const dayText = (post: MediaPost) =>
    post.posted === null ? fmt.date(post.at) : fmt.day(post.posted);

  const cover = ({ post, pages }: Draft) =>
    drawCover(
      post.title,
      [
        post.creatorName,
        dayText(post),
        t('pdf.pictures', { count: pages.filter((p) => p.on).length }),
      ],
      options.paper,
    );

  async function run(step: () => Promise<unknown>) {
    asking = true;
    try {
      await step();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    asking = false;
    await refresh();
  }

  const make = () => {
    hidden = false;
    return run(async () => {
      const wanted = { ...options };
      await api.pdfMake({
        documents: await documentsOf($state.snapshot(inOrder), wanted, cover),
        folder: wanted.folder,
        paper: wanted.paper,
        smaller: wanted.smaller,
        split: wanted.split || null,
      });
    });
  };

  async function changeFolder() {
    const picked = await pickFolder(t('pdf.folder'), options.folder ?? usual);
    if (picked) options.folder = picked;
  }

  // Moving a picture with the mouse: it takes the place of the one under the
  // pointer. (On a touch screen that would be in the way of scrolling, and
  // for the keyboard there are buttons as well.)
  let held = $state<{ pages: Page[]; path: string; moved: boolean } | null>(null);
  function hold(event: PointerEvent, pages: Page[], page: Page) {
    if (event.pointerType === 'mouse' && event.button === 0)
      held = { pages, path: page.file.path, moved: false };
  }
  function over(pages: Page[], to: number) {
    if (held?.pages !== pages) return;
    const from = pages.findIndex((p) => p.file.path === held!.path);
    if (from === to) return;
    movePage(pages, from, to);
    held.moved = true;
  }
  /** The page a picture will be, among those of its post. */
  const numberOf = (pages: Page[], i: number) =>
    pages[i]!.on ? pages.slice(0, i + 1).filter((p) => p.on).length : '–';

  function toggle(page: Page) {
    // The click that ends a move is not one.
    if (!held?.moved) page.on = !page.on;
    held = null;
  }
</script>

<svelte:window onpointerup={() => setTimeout(() => (held = null))} />

<PageHeader title={t('pdf.title')}>
  {#snippet actions()}
    <Button variant="ghost" icon="chevronLeft" onclick={() => go('tools')}>{t('pdf.back')}</Button>
  {/snippet}
</PageHeader>

{#if error}
  <Empty icon="error" title={t('library.failed')} body={error}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if !gallery}
  <div class="loading"><Spinner size={22} /></div>
{:else if !creators.length}
  <Empty icon="image" title={t('pdf.emptyTitle')} body={t('pdf.emptyBody')}>
    <Button variant="primary" icon="compass" onclick={() => go('browse')}>{t('nav.browse')}</Button>
  </Empty>
{:else}
  <p class="lead">{t('pdf.lead')}</p>
  <div class="layout">
    <section class="what" aria-label={t('pdf.what')}>
      <div class="tools">
        <Select
          label={t('pdf.creator')}
          value={creator}
          onchange={(key) => choose(key)}
          options={creators.map((c) => ({ value: c.key, label: c.name }))}
        />
        <div class="search">
          <TextInput
            label={t('pdf.search')}
            placeholder={t('pdf.search')}
            icon="search"
            clearable
            bind:value={query}
            oninput={() => (limit = MORE)}
          />
        </div>
      </div>

      {#if found.length}
        <div class="all">
          <Checkbox
            checked={allOn}
            label={t('pdf.allPosts')}
            onchange={(on) => found.forEach((d) => (d.on = on))}
          >
            {t('pdf.allPosts')}
          </Checkbox>
          <span class="muted">
            {t('pdf.picked', { count: chosen(drafts).length, total: fmt.number(drafts.length) })}
          </span>
        </div>
      {:else}
        <Empty compact icon="search" title={t('library.noMatch')} body={t('library.noMatchBody')} />
      {/if}

      <ul class="posts">
        {#each shown as draft (draft.post.key)}
          {@const on = draft.pages.filter((p) => p.on).length}
          <li class:off={!draft.on}>
            <div class="post">
              <Checkbox bind:checked={draft.on} label={draft.post.title} />
              <button
                class="open"
                aria-expanded={draft.open}
                onclick={() => (draft.open = !draft.open)}
              >
                <strong class="truncate">{draft.post.title}</strong>
                <span class="muted">
                  {[
                    dayText(draft.post),
                    on === draft.pages.length
                      ? t('pdf.pictures', { count: on })
                      : t('pdf.some', { on: fmt.number(on), count: draft.pages.length }),
                  ].join(', ')}
                </span>
              </button>
              <IconButton
                icon={draft.open ? 'chevronUp' : 'chevronDown'}
                label={t(draft.open ? 'pdf.close' : 'pdf.open')}
                tipSide="left"
                onclick={() => (draft.open = !draft.open)}
              />
            </div>
            {#if draft.open}
              <div transition:slide={{ duration: 260, easing: spring }}>
                <p class="muted how">{t(isAndroid() ? 'pdf.howTouch' : 'pdf.how')}</p>
                <div class="grid">
                  {#each draft.pages as page, i (page.file.path)}
                    <div
                      class="sheet"
                      class:out={!page.on}
                      class:held={held?.path === page.file.path}
                      onpointerenter={() => over(draft.pages, i)}
                      role="group"
                      aria-label={page.file.name}
                    >
                      <button
                        class="picture"
                        aria-pressed={page.on}
                        aria-label={t('pdf.include', { name: page.file.name })}
                        onpointerdown={(e) => hold(e, draft.pages, page)}
                        onclick={() => toggle(page)}
                      >
                        <img
                          src={mediaSrc(page.file, true)}
                          alt=""
                          loading="lazy"
                          decoding="async"
                          draggable="false"
                        />
                        {#if !page.on}<span class="left">{t('pdf.leftOut')}</span>{/if}
                      </button>
                      <div class="move">
                        <IconButton
                          icon="chevronLeft"
                          size="sm"
                          label={t('pdf.earlier')}
                          disabled={i === 0}
                          onclick={() => movePage(draft.pages, i, i - 1)}
                        />
                        <span class="mono-num">{numberOf(draft.pages, i)}</span>
                        <IconButton
                          icon="chevronRight"
                          size="sm"
                          label={t('pdf.later')}
                          disabled={i === draft.pages.length - 1}
                          onclick={() => movePage(draft.pages, i, i + 1)}
                        />
                      </div>
                    </div>
                  {/each}
                </div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
      {#if shown.length < found.length}
        <Button variant="ghost" onclick={() => (limit += MORE)}>{t('library.more')}</Button>
      {/if}
    </section>

    <section class="how-it-looks" aria-label={t('pdf.options')}>
      <div class="choice">
        <h3>{t('pdf.files')}</h3>
        <Segmented
          label={t('pdf.files')}
          value={options.together ? 'one' : 'each'}
          onchange={(v) => (options.together = v === 'one')}
          options={[
            { value: 'each', label: t('pdf.each') },
            { value: 'one', label: t('pdf.one') },
          ]}
        />
      </div>
      <div class="choice">
        <h3>{t('pdf.paper')}</h3>
        <Segmented
          label={t('pdf.paper')}
          bind:value={options.paper}
          options={[
            { value: 'picture', label: t('pdf.paperPicture') },
            { value: 'a4', label: 'A4' },
            { value: 'letter', label: 'Letter' },
          ]}
        />
        <p class="muted">
          {t(options.paper === 'picture' ? 'pdf.paperPictureHint' : 'pdf.paperHint')}
        </p>
      </div>
      <div class="choice">
        <h3>{t('pdf.quality')}</h3>
        <Segmented
          label={t('pdf.quality')}
          value={options.smaller ? 'smaller' : 'original'}
          onchange={(v) => (options.smaller = v === 'smaller')}
          options={[
            { value: 'original', label: t('pdf.original') },
            { value: 'smaller', label: t('pdf.smaller') },
          ]}
        />
        <p class="muted">{t(options.smaller ? 'pdf.smallerHint' : 'pdf.originalHint')}</p>
      </div>
      <div class="line">
        <h3>{t('pdf.order')}</h3>
        <Select
          label={t('pdf.order')}
          value={options.newestFirst ? 'newest' : 'oldest'}
          onchange={(v) => (options.newestFirst = v === 'newest')}
          options={[
            { value: 'oldest', label: t('library.sortOldest') },
            { value: 'newest', label: t('library.sortNewest') },
          ]}
        />
      </div>
      <div class="line">
        <h3>{t('pdf.split')}</h3>
        <Select
          label={t('pdf.split')}
          bind:value={options.split}
          options={[0, 100, 200, 500].map((n) => ({
            value: n,
            label: n ? t('pdf.splitAfter', { count: n }) : t('pdf.splitOff'),
          }))}
        />
      </div>
      <div class="line">
        <div>
          <h3>{t('pdf.titles')}</h3>
          <p class="muted">{t('pdf.titlesHint')}</p>
        </div>
        <Switch label={t('pdf.titles')} bind:checked={options.titles} />
      </div>
      <div class="line">
        <div>
          <h3>{t('pdf.folder')}</h3>
          <p class="muted path selectable">{options.folder ?? usual}</p>
        </div>
        {#if !isAndroid()}
          <Button size="sm" icon="folder" onclick={changeFolder}>{t('settings.change')}</Button>
        {/if}
      </div>
    </section>
  </div>

  <div class="make">
    {#if status && status.phase !== 'idle' && !hidden}
      <PdfResult {status} onclose={() => (hidden = true)} />
    {/if}
    {#if huge}
      <div class="huge" transition:slide={{ duration: 260, easing: spring }}>
        <p>{t('pdf.huge')}</p>
        <Button size="sm" onclick={() => (options.split = 200)}>
          {t('pdf.splitAfter', { count: 200 })}
        </Button>
      </div>
    {/if}
    <div class="go">
      <p class="sum mono-num" aria-live="polite">
        <strong>{t('pdf.sumFiles', { count: sum.files })}</strong>
        <span>{t('pdf.pages', { count: sum.pages })}</span>
        <span>
          {t(options.smaller ? 'pdf.lessThan' : 'pdf.about', { size: fmt.bytes(sum.bytes) })}
        </span>
      </p>
      {#if making}
        <Button size="lg" icon="close" disabled={asking} onclick={() => run(api.pdfStop)}>
          {t('common.stop')}
        </Button>
      {:else}
        <Button
          size="lg"
          variant="primary"
          icon="document"
          loading={asking}
          disabled={!sum.pages || !status}
          onclick={make}
        >
          {t('pdf.make')}
        </Button>
      {/if}
    </div>
  </div>
{/if}

<style>
  .loading {
    display: grid;
    place-items: center;
    padding: 80px 0;
  }
  .lead {
    max-width: 680px;
    margin: -8px 0 28px;
    color: var(--text-dim);
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(300px, 380px);
    gap: 32px 56px;
    align-items: start;
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 18px;
  }
  .search {
    flex: 1 1 220px;
    min-width: 0;
  }
  .all {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 20px;
    min-height: 56px;
    margin-top: 14px;
    font-weight: 700;
  }
  .all .muted {
    font-size: var(--fs-sm);
    font-weight: 400;
  }
  ul {
    display: grid;
    gap: 4px;
    margin: 0 0 16px;
    padding: 0;
    list-style: none;
  }
  .post {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 64px;
  }
  .open {
    display: grid;
    flex: 1;
    gap: 3px;
    min-width: 0;
    padding: 8px 0;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
  }
  .open:hover strong {
    color: var(--accent);
  }
  .open span {
    font-size: var(--fs-sm);
  }
  .off .open strong {
    color: var(--text-dim);
    font-weight: 500;
  }
  .how {
    margin: 0 0 12px;
    font-size: var(--fs-sm);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(124px, 1fr));
    gap: 14px 6px;
    padding-bottom: 24px;
  }
  .picture {
    position: relative;
    display: block;
    width: 100%;
    aspect-ratio: 3 / 4;
    padding: 0;
    overflow: hidden;
    border: 0;
    background: var(--bg-elev-2);
  }
  .picture img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .picture:hover::after,
  .picture:focus-visible::after,
  .held .picture::after {
    content: '';
    position: absolute;
    inset: 0;
    border: 5px solid var(--second);
  }
  .out img {
    opacity: 0.22;
  }
  .left {
    position: absolute;
    inset: auto 0 0;
    padding: 8px 6px;
    background: var(--text);
    color: var(--bg);
    font-size: var(--fs-sm);
    font-weight: 700;
    text-align: center;
  }
  .move {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .how-it-looks {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 26px;
    min-width: 0;
  }
  .choice {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
    min-width: 0;
  }
  h3 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: 700;
  }
  .choice p,
  .line p {
    margin: 0;
    font-size: var(--fs-sm);
  }
  .line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px 20px;
  }
  .line > div:first-child {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .path {
    overflow-wrap: anywhere;
  }
  /* Always in view, however long the list is. */
  /* What has the focus comes out from under the bar. */
  .layout :global(:focus-visible) {
    scroll-margin-bottom: 140px;
  }
  .make {
    position: sticky;
    bottom: 0;
    z-index: 5;
    display: grid;
    gap: 16px;
    margin: 32px calc(-1 * var(--pad, 0px)) 0;
    padding: 18px var(--pad, 0px);
    background: var(--bg-elev);
  }
  @media (max-height: 420px) {
    .make {
      position: static;
    }
  }
  .go {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px 32px;
  }
  .go :global(button) {
    min-width: min(260px, 100%);
  }
  .sum {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 18px;
    margin: 0;
  }
  .sum strong {
    font-size: var(--fs-lg);
  }
  .huge {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px 20px;
  }
  .huge p {
    flex: 1 1 200px;
    margin: 0;
    color: var(--warning);
    font-size: var(--fs-sm);
  }
  @media (max-width: 760px) {
    .go :global(button) {
      width: 100%;
    }
  }
  /* No room beside: what goes in, then how it looks. */
  @media (max-width: 1080px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    .how-it-looks {
      max-width: 620px;
    }
  }
</style>
