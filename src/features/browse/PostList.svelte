<script lang="ts">
  import { untrack } from 'svelte';
  import type { Post } from '../../lib/types';
  import {
    chunk,
    gridColumns,
    nextSort,
    sortPosts,
    type Sort,
    type SortKey,
  } from '../../lib/layout';
  import { app, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import { shell } from '../../ui/state/layout.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import VirtualList from '../../ui/components/VirtualList.svelte';
  import PostLine from './PostLine.svelte';
  import PostRow from './PostRow.svelte';
  import PostTile from './PostTile.svelte';

  interface Props {
    posts: Post[];
    selected: Set<string>;
    downloaded: Set<string>;
    /** Posts opened before. */
    seen: Set<string>;
    /** Whose a post is, where there are posts of several. */
    nameOf?: (post: Post) => string;
    /** The first posts are on their way, so none does not mean none match. */
    loading?: boolean;
    /** What an empty list says. */
    none?: string;
    /** What selection is keyed by: the post id, or more where ids repeat. */
    keyOf?: (post: Post) => string;
    onchange: (next: Set<string>) => void;
    /** Told which post is being opened. */
    onopen?: (post: Post) => void;
    /** Told which post was picked or reached last, for the details beside. */
    onfocus?: (post: Post) => void;
    /** Scrolls by itself beside other things, instead of with the page. */
    fixed?: boolean;
  }

  let {
    posts,
    selected,
    downloaded,
    seen,
    nameOf,
    loading = false,
    none = 'creator.noMatches',
    keyOf = (p: Post) => p.id,
    onchange,
    onopen,
    onfocus,
    fixed = false,
  }: Props = $props();
  let last: string | null = null;

  let list = $state<HTMLElement>();
  let width = $state(0);
  // A table has no room in a window as narrow as a phone: a list there.
  const kind = $derived(
    app.settings.postView === 'table' && shell.narrow ? 'list' : app.settings.postView,
  );
  let sort = $state<Sort | null>(null);
  const shown = $derived(
    kind === 'table' ? sortPosts(posts, sort, app.locale.replace('_', '-')) : posts,
  );
  // Recent posts mix services, and two services can use the same post id.
  const id = (p: Post) => `${p.service}:${p.creatorId}:${p.id}`;

  const GAP = 3;
  /** The line under a picture. */
  const NAME = 40;
  const columns = $derived(gridColumns(width));
  const side = $derived(Math.max(80, Math.floor((width + GAP) / columns)));
  const tiles = $derived(chunk(posts, columns));

  const COLUMNS: Array<[SortKey, string]> = [
    ['title', 'table.post'],
    ['published', 'table.posted'],
    ['files', 'table.files'],
  ];

  function select(post: Post, event: MouseEvent | KeyboardEvent) {
    const key = keyOf(post);
    const next = new Set(selected);
    // The last one clicked may be filtered out by now: then it is a click.
    const a = shown.findIndex((p) => keyOf(p) === last);
    if (event.shiftKey && a >= 0) {
      const b = shown.findIndex((p) => keyOf(p) === key);
      const [from, to] = a < b ? [a, b] : [b, a];
      const on = !selected.has(key);
      for (const p of shown.slice(from, to + 1)) {
        if (on) next.add(keyOf(p));
        else next.delete(keyOf(p));
      }
    } else if (next.has(key)) next.delete(key);
    else next.add(key);
    last = key;
    onfocus?.(post);
    onchange(next);
  }

  function open(post: Post) {
    onopen?.(post);
    openLink(post.url);
  }

  /** The arrow keys move from post to post, in every way of showing them. */
  function move(event: KeyboardEvent) {
    const across = kind === 'grid' ? columns : 1;
    const steps: Record<string, number> = {
      ArrowDown: across,
      ArrowUp: -across,
      ...(kind === 'grid' ? { ArrowRight: 1, ArrowLeft: -1 } : {}),
    };
    const step = steps[event.key];
    if (!step || event.altKey || event.ctrlKey || event.metaKey) return;
    const all = [...list!.querySelectorAll<HTMLElement>('[role="option"]')];
    const at = all.indexOf(event.target as HTMLElement);
    if (at < 0) return;
    event.preventDefault();
    const next = all[at + step];
    if (!next) return;
    next.focus();
    next.scrollIntoView({ block: 'nearest' });
    if (!event.shiftKey) return;
    // Selecting on the way; going back over them takes them out again.
    const here = all[at]!;
    const on = (el: HTMLElement) => el.getAttribute('aria-selected') === 'true';
    if (on(here) && on(next)) here.click();
    else for (const el of [here, next]) if (!on(el)) el.click();
  }

  /** The keys that work without a post in focus, for the list on show. */
  function onkeydown(event: KeyboardEvent) {
    const busy = (event.target instanceof Element ? event.target : document.body).closest(
      'input, textarea, select, [contenteditable], dialog, [role="dialog"], [role="listbox"]',
    );
    if (!list?.offsetParent || (busy && busy !== list)) return;
    if (document.querySelector('[role="dialog"]')) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'a') {
      event.preventDefault();
      onchange(new Set([...selected, ...shown.map(keyOf)]));
    } else if (event.key === 'ArrowDown' && (event.target as HTMLElement).matches('body, .view')) {
      event.preventDefault();
      list.querySelector<HTMLElement>('[role="option"]')?.focus();
    }
  }

  // Another way of showing them, or a new width, starts at a fresh list.
  const layout = $derived(`${kind === 'grid' ? `grid${columns}` : kind} ${fixed}`);
  $effect(() => {
    void layout;
    untrack(() => (last = null));
  });
</script>

<svelte:window {onkeydown} />

{#snippet empty()}
  {#if loading}
    <div class="loading"><Spinner size={22} /><span>{t('common.loading')}</span></div>
  {:else}
    <Empty compact icon="filter" title={t(none)} />
  {/if}
{/snippet}

<div class="posts {kind}" class:fixed>
  {#if kind === 'table'}
    <div class="head columns">
      <span></span>
      <span></span>
      {#each COLUMNS as [key, name] (key)}
        <button
          class:num={key === 'files'}
          aria-label={sort?.key === key
            ? `${t(name)}, ${t(sort.down ? 'table.down' : 'table.up')}`
            : t(name)}
          data-tip={t('table.sort')}
          onclick={() => (sort = nextSort(sort, key))}
        >
          {t(name)}
          {#if sort?.key === key}<Icon name={sort.down ? 'arrowDown' : 'arrowUp'} size={12} />{/if}
        </button>
      {/each}
      <span>{t('table.kind')}</span>
      <span>{t('table.state')}</span>
      <span></span>
    </div>
  {/if}
  <!-- svelte-ignore a11y_interactive_supports_focus (the posts in it take the focus) -->
  <div
    class="list"
    role="listbox"
    aria-multiselectable="true"
    bind:this={list}
    bind:clientWidth={width}
    onkeydown={move}
  >
    {#key layout}
      <div class="come">
        {#if kind === 'grid'}
          <VirtualList
            flow={!fixed}
            items={tiles}
            rowHeight={side + NAME}
            words={NAME}
            key={(row) => id(row[0]!)}
            {empty}
          >
            {#snippet row(posts)}
              <div class="tiles" style:gap="{GAP}px" style:--n={columns} style:--gap="{GAP}px">
                {#each posts as post, i (`${id(post)}#${i}`)}
                  <PostTile
                    {post}
                    by={nameOf?.(post)}
                    selected={selected.has(keyOf(post))}
                    seen={seen.has(post.id)}
                    downloaded={downloaded.has(post.id)}
                    onselect={(e) => select(post, e)}
                    onopen={() => open(post)}
                  />
                {/each}
              </div>
            {/snippet}
          </VirtualList>
        {:else if kind === 'table'}
          <VirtualList flow={!fixed} items={shown} rowHeight={38} key={id} {empty}>
            {#snippet row(post)}
              <PostLine
                {post}
                by={nameOf?.(post)}
                selected={selected.has(keyOf(post))}
                seen={seen.has(post.id)}
                downloaded={downloaded.has(post.id)}
                onselect={(e) => select(post, e)}
                onopen={() => open(post)}
              />
            {/snippet}
          </VirtualList>
        {:else}
          <VirtualList flow={!fixed} items={posts} rowHeight={76} key={id} {empty}>
            {#snippet row(post)}
              <PostRow
                {post}
                by={nameOf?.(post)}
                selected={selected.has(keyOf(post))}
                seen={seen.has(post.id)}
                downloaded={downloaded.has(post.id)}
                onselect={(e) => select(post, e)}
                onopen={() => open(post)}
              />
            {/snippet}
          </VirtualList>
        {/if}
      </div>
    {/key}
  </div>
</div>

<style>
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 56px 0;
    color: var(--text-dim);
  }
  .posts {
    container-type: inline-size;
  }
  .fixed {
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    min-height: 0;
    height: 100%;
  }
  .fixed.table {
    grid-template-rows: auto minmax(0, 1fr);
  }
  .fixed :is(.list, .come) {
    min-height: 0;
    height: 100%;
  }
  /* The keys never leave a post behind the download bar. */
  .posts :global([role='option']) {
    scroll-margin-block: 44px 120px;
  }
  .fixed :global([role='option']) {
    scroll-margin-block: 0;
  }
  .come {
    animation: come var(--dur-slow) var(--spring);
  }
  @keyframes come {
    from {
      opacity: 0;
      transform: translateY(12px);
    }
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
    /* As high as its row, however tall a picture is. */
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
    padding-bottom: var(--gap);
  }
  .posts :global(.columns) {
    display: grid;
    grid-template-columns: 20px 38px minmax(0, 1fr) 104px 44px 68px 84px 38px;
    gap: 12px;
    padding: 0 14px 0 var(--pad, 14px);
  }
  /* Less room: the title keeps it. */
  @container (max-width: 600px) {
    .posts :global(.columns) {
      grid-template-columns: 20px minmax(0, 1fr) 108px 44px 84px 40px;
    }
    .posts :global(.columns > :is(:nth-child(2), :nth-child(6))) {
      display: none;
    }
  }
  @container (max-width: 480px) {
    .posts :global(.columns) {
      grid-template-columns: 20px minmax(0, 1fr) 84px 40px;
    }
    .posts :global(.columns > :is(:nth-child(4), :nth-child(5))) {
      display: none;
    }
  }
  .head {
    position: sticky;
    top: 0;
    z-index: 2;
    background: var(--bg);
    align-items: center;
    height: 36px;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .head button {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 0;
    border: 0;
    background: none;
    color: inherit;
  }
  .head button:hover {
    color: var(--text);
  }
  .head .num {
    justify-content: flex-end;
  }
</style>
