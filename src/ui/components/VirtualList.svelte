<script lang="ts" generics="T">
  import type { Snippet } from 'svelte';

  /**
   * Renders only the part of a long list around the view, so lists with
   * thousands of posts scroll as smoothly as short ones. Rows have a fixed
   * height.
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
    key: (item: T) => string;
    row: Snippet<[T, number]>;
    empty?: Snippet;
  }

  let { items, rowHeight, key, row, empty }: Props = $props();

  const BLOCK = 50;

  let viewport = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let height = $state(400);

  const blockHeight = $derived(BLOCK * rowHeight);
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

  $effect(() => {
    if (!viewport) return;
    const observer = new ResizeObserver(() => (height = viewport?.clientHeight ?? height));
    observer.observe(viewport);
    return () => observer.disconnect();
  });

  // Keep the scroll position valid when the list shrinks (e.g. filtering).
  $effect(() => {
    const max = Math.max(0, items.length * rowHeight - height);
    if (viewport && scrollTop > max) viewport.scrollTop = max;
  });

  export function scrollToIndex(index: number) {
    viewport?.scrollTo({ top: index * rowHeight, behavior: 'smooth' });
  }
</script>

<div class="viewport" bind:this={viewport} onscroll={() => (scrollTop = viewport?.scrollTop ?? 0)}>
  {#if items.length === 0 && empty}
    {@render empty()}
  {:else}
    <div class="spacer" style="height:{items.length * rowHeight}px">
      {#each blocks as block (block.start)}
        <div
          class="block"
          style="top:{block.start * rowHeight}px;height:{block.rows.length * rowHeight}px"
        >
          {#each block.rows as entry, i (entry.id)}
            <div class="row" style="height:{rowHeight}px">
              {@render row(entry.item, block.start + i)}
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
    overscroll-behavior: contain;
    height: 100%;
    min-height: 0;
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
