<script lang="ts">
  /**
   * One tooltip for the whole app. Any element with `data-tip="..."` gets it
   * (and `data-tip-side` for a side other than above). It floats above every
   * container, points at its element, shows keys as keys, and stays inside
   * the window. The first one waits a moment; after that the next ones come
   * at once, and glide over from the one before.
   */
  import { tick } from 'svelte';
  import { placeTip, splitTip, type TipSide } from '../../lib/tips';

  const DELAY_MS = 400;
  /** For so long after a tip the next one needs no wait. */
  const WARM_MS = 500;

  let text = $state('');
  let visible = $state(false);
  let x = $state(0);
  let y = $state(0);
  let side = $state<TipSide>('top');
  let arrow = $state(0);
  let glide = $state(false);
  const parts = $derived(splitTip(text));
  let tip: HTMLDivElement;
  let target: HTMLElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last = -Infinity;

  /** Words that are cut off, with dots or after some lines. */
  function isCut(el: HTMLElement): boolean {
    const style = getComputedStyle(el);
    return (
      (style.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth) ||
      (style.webkitLineClamp !== 'none' && el.scrollHeight > el.clientHeight + 2)
    );
  }

  function anchorOf(node: EventTarget | null): HTMLElement | null {
    if (!(node instanceof HTMLElement)) node = node instanceof Element ? node.parentElement : null;
    if (!(node instanceof HTMLElement)) return null;
    const told = node.closest<HTMLElement>('[data-tip]:not([data-tip=""])');
    if (told) return told;
    // What is cut off says itself in full.
    return [node, node.parentElement].find((el) => el && isCut(el)) ?? null;
  }

  function place(target: HTMLElement) {
    // The size before any scaling: the tip is still small when it is placed.
    const size = { width: tip.offsetWidth, height: tip.offsetHeight };
    const top = parseFloat(getComputedStyle(tip).getPropertyValue('--frame-h'));
    const wanted = target.dataset.tipSide as TipSide | undefined;
    // What is in the title bar has no room above it.
    const inBar = target.getBoundingClientRect().top < top;
    const at = placeTip(
      target.getBoundingClientRect(),
      size,
      { width: innerWidth, height: innerHeight, top: inBar ? 0 : top },
      wanted,
    );
    ({ x, y, side, arrow } = at);
  }

  function show(el: HTMLElement) {
    const label = el.dataset.tip || el.innerText.trim();
    target = el;
    clearTimeout(timer);
    const warm = visible || performance.now() - last < WARM_MS;
    timer = setTimeout(
      () => {
        text = label;
        glide = visible;
        // Measure with the new text in place, then show it.
        void tick().then(() => {
          place(el);
          visible = true;
        });
      },
      warm ? 0 : DELAY_MS,
    );
  }

  function hide() {
    clearTimeout(timer);
    target = null;
    if (!visible) return;
    visible = false;
    last = performance.now();
  }

  function onpointerover(e: Event) {
    const el = anchorOf(e.target);
    if (el && el !== target) show(el);
    else if (!el) hide();
  }
  function onpointerout(e: PointerEvent) {
    // To another one with a tip, that one takes over.
    if (!anchorOf(e.relatedTarget)) hide();
  }
  /** A finger has no pointer to rest on it: a tap on cut words says them. */
  function onclick(e: MouseEvent) {
    if ((e as PointerEvent).pointerType !== 'touch') return;
    const el = anchorOf(e.target);
    // (What does something of its own when tapped does only that.)
    if (
      el &&
      !(e.target as Element).closest(
        'button, a, input, label, summary, [role="button"], [role="option"]',
      )
    )
      show(el);
  }
  function onfocusin(e: FocusEvent) {
    const el = anchorOf(e.target);
    if (el && (e.target as HTMLElement).matches(':focus-visible')) show(el);
  }
</script>

<!-- Removing a focused element fires focusout while Svelte is still taking
     the page apart, where state must not change: hide right after instead. -->
<svelte:document
  {onpointerover}
  {onpointerout}
  {onfocusin}
  {onclick}
  onfocusout={() => queueMicrotask(hide)}
  onpointerdowncapture={hide}
  onscrollcapture={hide}
/>
<svelte:window onblur={hide} onresize={hide} />

<div
  bind:this={tip}
  class="tooltip {side}"
  class:visible
  class:glide
  role="tooltip"
  aria-hidden={!visible}
  style:left="{x}px"
  style:top="{y}px"
  style:--at="{arrow}px"
>
  <span>{parts.words}</span>
  {#if parts.keys.length}
    <span class="keys">
      {#each parts.keys as key, i (i)}<kbd>{key}</kbd>{/each}
    </span>
  {/if}
</div>

<style>
  .tooltip {
    --from: translateY(5px);
    position: fixed;
    /* Above dialogs and the lists that open in them. */
    z-index: 1200;
    display: flex;
    align-items: center;
    gap: 9px;
    width: max-content;
    max-width: min(320px, calc(100vw - 16px));
    padding: 6px 10px;
    border-radius: 8px 6px 9px 6px;
    background: var(--text);
    color: var(--bg);
    font-size: var(--fs-xs);
    font-weight: 600;
    line-height: 1.4;
    overflow-wrap: anywhere;
    box-shadow: var(--shadow-md);
    pointer-events: none;
    opacity: 0;
    transform: var(--from) scale(0.9);
    transform-origin: var(--at) 100%;
    transition:
      opacity var(--dur-fast) var(--ease),
      transform var(--dur-fast) var(--ease);
  }
  .bottom {
    --from: translateY(-5px);
    transform-origin: var(--at) 0;
  }
  .left {
    --from: translateX(5px);
    transform-origin: 100% var(--at);
  }
  .right {
    --from: translateX(-5px);
    transform-origin: 0 var(--at);
  }
  .visible {
    opacity: 1;
    transform: none;
    transition:
      opacity var(--dur-fast) var(--ease),
      transform var(--dur-slow) var(--spring);
  }
  /* From one element to the next without going away in between. */
  .visible.glide {
    transition:
      left var(--dur-slow) var(--spring),
      top var(--dur-slow) var(--spring);
  }
  .tooltip::after {
    content: '';
    position: absolute;
    width: 9px;
    height: 9px;
    background: inherit;
    border-radius: 2px;
    rotate: 45deg;
  }
  .top::after,
  .bottom::after {
    left: calc(var(--at) - 4.5px);
  }
  .top::after {
    bottom: -3.5px;
  }
  .bottom::after {
    top: -3.5px;
  }
  .left::after,
  .right::after {
    top: calc(var(--at) - 4.5px);
  }
  .left::after {
    right: -3.5px;
  }
  .right::after {
    left: -3.5px;
  }
  .keys {
    display: flex;
    flex: none;
    gap: 3px;
  }
  kbd {
    min-width: 18px;
    padding: 0 5px;
    border: 0;
    border-radius: 4px;
    background: color-mix(in srgb, var(--bg) 22%, transparent);
    box-shadow: inset 0 -1.5px 0 color-mix(in srgb, var(--bg) 26%, transparent);
    color: inherit;
    font: inherit;
    text-align: center;
  }
  @media (forced-colors: active) {
    .tooltip {
      border: 1px solid;
    }
    .tooltip::after {
      display: none;
    }
  }
</style>
