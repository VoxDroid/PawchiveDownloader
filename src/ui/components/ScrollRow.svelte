<script lang="ts">
  /**
   * Items that may not all fit side by side. The mouse wheel moves them, an
   * arrow at each end shows that there is more and goes there, and the current
   * one (`aria-current`) stays in view. Where there is room, or a parent stacks
   * them (`--row: grid`), nothing of this shows.
   */
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  interface Props {
    /** What is current: when it changes, that item comes into view. */
    current: string;
    children: Snippet;
  }

  let { current, children }: Props = $props();

  let row: HTMLElement;
  let before = $state(false);
  let after = $state(false);

  function look(row: HTMLElement) {
    before = row.scrollLeft > 1;
    after = row.scrollLeft < row.scrollWidth - row.clientWidth - 1;
  }

  function follow() {
    const item = row.querySelector<HTMLElement>('[aria-current]')!;
    row.scrollTo({ left: item.offsetLeft - (row.clientWidth - item.offsetWidth) / 2 });
  }

  $effect(() => {
    void current;
    follow();
  });

  $effect(() => {
    // Its own width changes with the window, its content's with the language
    // and once the font is there.
    const observer = new ResizeObserver(() => {
      follow();
      look(row);
    });
    observer.observe(row);
    observer.observe(row.firstElementChild!);
    return () => observer.disconnect();
  });

  const page = (way: 1 | -1) => row.scrollBy({ left: way * row.clientWidth * 0.7 });

  // Turning on before the last turn has arrived adds to it.
  let goal = 0;
  let turned = -Infinity;
  function onwheel(event: WheelEvent) {
    const room = row.scrollWidth - row.clientWidth;
    // Sideways already (a touchpad, a tilting wheel): the browser does it.
    if (room < 1 || event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
    event.preventDefault();
    const from = event.timeStamp - turned < 200 ? goal : row.scrollLeft;
    turned = event.timeStamp;
    goal = Math.min(room, Math.max(0, from + event.deltaY));
    row.scrollTo({ left: goal });
  }
</script>

<div class="scroll-row">
  <!-- (A last scroll can be told after the row is gone from here.) -->
  <div class="row" bind:this={row} onscroll={(e) => look(e.currentTarget)} {onwheel}>
    <div class="items">{@render children()}</div>
  </div>
  <!-- For the mouse only: the keyboard and screen readers go to the items. -->
  {#if before}
    <button
      class="end before"
      type="button"
      tabindex="-1"
      aria-hidden="true"
      onclick={() => page(-1)}
    >
      <Icon name="chevronLeft" />
    </button>
  {/if}
  {#if after}
    <button
      class="end after"
      type="button"
      tabindex="-1"
      aria-hidden="true"
      onclick={() => page(1)}
    >
      <Icon name="chevronRight" />
    </button>
  {/if}
</div>

<style>
  .scroll-row {
    position: relative;
    min-width: 0;
  }
  .row {
    position: relative;
    overflow-x: auto;
    overflow-y: hidden;
    overscroll-behavior-x: contain;
    scroll-behavior: smooth;
    scrollbar-width: none;
  }
  .row::-webkit-scrollbar {
    display: none;
  }
  .items {
    display: var(--row, flex);
    width: var(--row-width, max-content);
    padding: var(--row-pad, 0);
  }
  .end {
    position: absolute;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    width: 64px;
    padding: 0 8px;
    border: 0;
    color: var(--text);
    font-size: 17px;
    cursor: pointer;
  }
  .end:hover {
    color: var(--second);
  }
  /* The items fade out under the arrow instead of ending in half a word. */
  .before {
    left: 0;
    background: linear-gradient(to left, transparent, var(--row-bg, var(--bg)) 45%);
  }
  .after {
    right: 0;
    justify-content: flex-end;
    background: linear-gradient(to right, transparent, var(--row-bg, var(--bg)) 45%);
  }
  /* High contrast draws no fades: the arrows cover what is under them. */
  @media (forced-colors: active) {
    .end {
      background: Canvas;
    }
  }
</style>
