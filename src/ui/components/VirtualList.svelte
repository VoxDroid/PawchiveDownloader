<script lang="ts" generics="T">
  import { onMount, type Snippet } from 'svelte';

  /**
   * Renders only the part of a long list around the view, so lists with
   * thousands of posts scroll as smoothly as short ones. Rows have a fixed
   * height, more where the system makes the words larger (Android).
   *
   * Rows come in blocks of BLOCK: the block in view and one on each side.
   * Scrolling then adds and removes a whole block once in a while instead of
   * a row for every row passed, which made a phone repaint the list on
   * nearly every frame of a fling; a list of up to three blocks is never
   * rebuilt while it scrolls.
   */
  interface Props {
    items: T[];
    rowHeight: number;
    /** The part of a row that is words, when not all of it. */
    words?: number;
    key: (item: T) => string;
    row: Snippet<[T]>;
    empty?: Snippet;
    /** Part of the page and scrolled with it, instead of scrolling by itself. */
    flow?: boolean;
  }

  let { items, rowHeight, words, key, row, empty, flow = false }: Props = $props();

  const BLOCK = 50;

  let viewport: HTMLDivElement;
  let scrollTop = $state(0);
  let height = $state(400);
  /** A line of words that should be 100 px high. */
  let line: HTMLElement;
  let larger = $state(1);

  const tall = $derived(Math.round(rowHeight + (words ?? rowHeight) * (larger - 1)));
  const blockHeight = $derived(BLOCK * tall);
  const lastBlock = $derived(Math.max(0, Math.ceil(items.length / BLOCK) - 1));
  const from = $derived(Math.max(0, Math.floor(scrollTop / blockHeight) - 1));
  const to = $derived(Math.min(lastBlock, Math.floor((scrollTop + height) / blockHeight) + 1));
  const blocks = $derived(
    Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => {
      const start = (from + i) * BLOCK;
      // A key seen twice in a block would stop Svelte; the later row gets
      // its position added so a doubled item from the site still shows.
      const seen = new Set<string>();
      const rows = items.slice(start, start + BLOCK).map((item, n) => {
        let id = key(item);
        if (seen.has(id)) id = `${id}#${start + n}`;
        seen.add(id);
        return { item, id };
      });
      return { start, rows };
    }),
  );

  onMount(() => {
    const scroller = flow ? viewport.closest('main')! : viewport;
    const look = () => {
      height = scroller.clientHeight;
      scrollTop = flow
        ? Math.max(0, scroller.getBoundingClientRect().top - viewport.getBoundingClientRect().top)
        : viewport.scrollTop;
    };
    const measure = () => (larger = Math.max(1, line.offsetHeight / 100));
    const sizes = new ResizeObserver(measure);
    sizes.observe(line);
    const observer = new ResizeObserver(look);
    observer.observe(viewport);
    observer.observe(scroller);
    scroller.addEventListener('scroll', look, { passive: true });
    return () => {
      sizes.disconnect();
      observer.disconnect();
      scroller.removeEventListener('scroll', look);
    };
  });

  export function scrollToIndex(index: number) {
    viewport.scrollTo({ top: index * tall, behavior: 'smooth' });
  }
</script>

<div class="viewport" class:flow bind:this={viewport}>
  <span class="ruler" aria-hidden="true" bind:this={line}></span>
  {#if items.length === 0 && empty}
    {@render empty()}
  {:else}
    <div class="spacer" style="height:{items.length * tall}px">
      {#each blocks as block (block.start)}
        <div class="block" style="top:{block.start * tall}px;height:{block.rows.length * tall}px">
          {#each block.rows as entry (entry.id)}
            <div class="row" style={`height:${tall}px`}>
              {@render row(entry.item)}
            </div>
          {/each}
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .viewport {
    position: relative;
    overflow-y: auto;
    height: 100%;
    min-height: 0;
  }
  .ruler {
    position: absolute;
    visibility: hidden;
    pointer-events: none;
    font-size: 100px;
    line-height: 1;
  }
  .ruler::before {
    content: 'x';
  }
  .flow {
    height: auto;
    overflow: visible;
  }
  .spacer {
    position: relative;
    width: 100%;
  }
  /* A block out of view is not painted. */
  .block {
    position: absolute;
    left: 0;
    right: 0;
    content-visibility: auto;
  }
</style>
