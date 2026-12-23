<script lang="ts">
  /**
   * An image that fits its box and can be zoomed and moved: the wheel zooms
   * toward the pointer, dragging moves a zoomed image, a double click
   * switches between fitting and actual size, and + - 0 1 on the keyboard
   * do the same as the bar at the bottom. On a touch screen two fingers
   * pinch to zoom, one moves a zoomed image, and a swipe across an image
   * that fits moves to the next or previous one (onswipe).
   */
  import { onDestroy } from 'svelte';
  import { whileShown } from '../../lib/media';
  import { t } from '../state/app.svelte';
  import Icon from './Icon.svelte';

  interface Props {
    src: string;
    alt: string;
    /** Listen to + - 0 1 (only while this image is on show). */
    keys?: boolean;
    onload?: () => void;
    onerror?: () => void;
    /** A swipe across the fitted image: 1 for the next one, -1 for the previous. */
    onswipe?: (direction: 1 | -1) => void;
  }

  let { src, alt, keys = true, onload, onerror, onswipe }: Props = $props();

  const MAX = 10;
  let box: HTMLDivElement;
  let img: HTMLImageElement;
  let loaded = $state(false);
  let zoom = $state(1);
  let x = $state(0);
  let y = $state(0);
  let dragging = $state(false);
  /** Two fingers on the image: it follows them without easing. */
  let pinching = $state(false);
  let drag: { px: number; py: number; x: number; y: number; moved: boolean } | null = null;
  /** Fingers on the image, for pinching. */
  const fingers = new Map<number, { x: number; y: number }>();
  let pinch: { distance: number; zoom: number } | null = null;
  let swipe: { px: number; py: number } | null = null;

  $effect(() => {
    void src;
    loaded = false;
    reset();
  });

  function reset() {
    zoom = 1;
    x = 0;
    y = 0;
  }

  /**
   * How much bigger than fitted the image is at one image pixel per screen
   * pixel (1 when it fits as is). A CSS pixel is several screen pixels on a
   * phone or a high-resolution display.
   */
  function actualScale(): number {
    return (img.naturalWidth * zoom) / (img.getBoundingClientRect().width * devicePixelRatio);
  }

  /** Keeps a zoomed image covering the box instead of drifting off. */
  function clamp() {
    const b = box.getBoundingClientRect();
    const { width: w, height: h } = img.getBoundingClientRect();
    const maxX = Math.max(0, (w - b.width) / 2);
    const maxY = Math.max(0, (h - b.height) / 2);
    x = Math.min(maxX, Math.max(-maxX, x));
    y = Math.min(maxY, Math.max(-maxY, y));
  }

  /** Zooms to `next`, keeping the point under (cx, cy) where it is. */
  function zoomTo(next: number, cx?: number, cy?: number) {
    const target = Math.min(MAX, Math.max(1, next));
    const b = box.getBoundingClientRect();
    const px = (cx ?? b.left + b.width / 2) - (b.left + b.width / 2);
    const py = (cy ?? b.top + b.height / 2) - (b.top + b.height / 2);
    const ratio = target / zoom;
    x = px - (px - x) * ratio;
    y = py - (py - y) * ratio;
    zoom = target;
    if (zoom === 1) {
      x = 0;
      y = 0;
    }
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(clamp);
  }
  let frame = 0;
  onDestroy(() => cancelAnimationFrame(frame));

  function onwheel(e: WheelEvent) {
    if (!loaded) return;
    e.preventDefault();
    zoomTo(zoom * Math.pow(1.0015, -e.deltaY), e.clientX, e.clientY);
  }

  /** The distance between two fingers and the point between them. */
  function spread() {
    const [a = { x: 0, y: 0 }, b = a] = [...fingers.values()];
    return {
      distance: Math.hypot(a.x - b.x, a.y - b.y),
      cx: (a.x + b.x) / 2,
      cy: (a.y + b.y) / 2,
    };
  }

  function onpointerdown(e: PointerEvent) {
    if (e.pointerType === 'touch') {
      fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (fingers.size === 2) {
        // A second finger: pinch instead of moving or swiping.
        drag = null;
        dragging = false;
        swipe = null;
        if (loaded) {
          pinch = { distance: spread().distance, zoom };
          pinching = true;
        }
        return;
      }
      if (fingers.size === 1 && zoom <= 1) swipe = { px: e.clientX, py: e.clientY };
    }
    if (e.button !== 0 || zoom <= 1) return;
    drag = { px: e.clientX, py: e.clientY, x, y, moved: false };
    dragging = true;
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onpointermove(e: PointerEvent) {
    if (fingers.has(e.pointerId)) fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pinch && fingers.size >= 2) {
      const now = spread();
      if (pinch.distance > 0) zoomTo((pinch.zoom * now.distance) / pinch.distance, now.cx, now.cy);
      return;
    }
    if (!drag) return;
    x = drag.x + e.clientX - drag.px;
    y = drag.y + e.clientY - drag.py;
    drag.moved ||= Math.abs(e.clientX - drag.px) + Math.abs(e.clientY - drag.py) > 3;
    clamp();
  }
  function onpointerup(e: PointerEvent) {
    if (swipe && fingers.size === 1 && zoom <= 1) {
      const dx = e.clientX - swipe.px;
      const dy = e.clientY - swipe.py;
      // Clearly sideways and far enough to be meant.
      if (Math.abs(dx) > 60 && Math.abs(dx) > 1.5 * Math.abs(dy)) onswipe?.(dx < 0 ? 1 : -1);
    }
    release(e);
  }
  function release(e: PointerEvent) {
    fingers.delete(e.pointerId);
    if (fingers.size < 2) {
      pinch = null;
      pinching = false;
    }
    swipe = null;
    drag = null;
    dragging = false;
  }

  function ondblclick(e: MouseEvent) {
    if (!loaded) return;
    if (zoom > 1) zoomTo(1);
    else zoomTo(Math.max(2, actualScale()), e.clientX, e.clientY);
  }

  function onkeydown(e: KeyboardEvent) {
    if (!keys || !loaded || e.altKey || e.ctrlKey || e.metaKey) return;
    if (!box.checkVisibility()) return;
    if (e.key === '+' || e.key === '=') zoomTo(zoom * 1.4);
    else if (e.key === '-') zoomTo(zoom / 1.4);
    else if (e.key === '0') zoomTo(1);
    else if (e.key === '1') zoomTo(actualScale());
    else return;
    e.preventDefault();
  }

  const percent = $derived(Math.round(zoom * 100));
</script>

<svelte:window {onkeydown} />

<div
  bind:this={box}
  class="zoom"
  class:zoomed={zoom > 1}
  class:dragging
  class:pinching
  role="img"
  aria-label={alt}
  {onwheel}
  {onpointerdown}
  {onpointermove}
  {onpointerup}
  onpointercancel={release}
  {ondblclick}
>
  <img
    bind:this={img}
    {src}
    {alt}
    class:hidden={!loaded}
    draggable="false"
    style:transform="translate({x}px, {y}px) scale({zoom})"
    onload={whileShown(() => {
      loaded = true;
      onload?.();
    })}
    onerror={whileShown(() => onerror?.())}
  />
</div>

{#if loaded}
  <div class="bar" role="toolbar" aria-label={t('zoom.label')}>
    <button
      aria-label={t('zoom.out')}
      data-tip={t('zoom.out')}
      disabled={zoom <= 1}
      onclick={() => zoomTo(zoom / 1.4)}
    >
      <Icon name="minus" />
    </button>
    <button class="pct mono-num" data-tip={t('zoom.fit')} onclick={() => zoomTo(1)}>
      {percent}%
    </button>
    <button
      aria-label={t('zoom.in')}
      data-tip={t('zoom.in')}
      disabled={zoom >= MAX}
      onclick={() => zoomTo(zoom * 1.4)}
    >
      <Icon name="plus" />
    </button>
    <span class="sep"></span>
    <button class="word" data-tip={t('zoom.fitHint')} onclick={() => zoomTo(1)}>
      {t('zoom.fitShort')}
    </button>
    <button class="word" data-tip={t('zoom.actualHint')} onclick={() => zoomTo(actualScale())}>
      1:1
    </button>
  </div>
{/if}

<style>
  .zoom {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    touch-action: none;
    cursor: zoom-in;
    /* Clicks beside the picture reach the backdrop, which closes the viewer. */
    pointer-events: none;
  }
  .zoom.zoomed {
    cursor: grab;
  }
  .zoom.dragging {
    cursor: grabbing;
  }
  img {
    pointer-events: auto;
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    border-radius: 6px;
    box-shadow: var(--shadow-lg);
    user-select: none;
    transform-origin: center;
    transition: transform 120ms var(--ease);
    will-change: transform;
  }
  /* The easing of the buttons and keys would trail behind a finger. */
  .dragging img,
  .pinching img {
    transition: none;
  }
  img.hidden {
    visibility: hidden;
  }
  .bar {
    position: absolute;
    left: 50%;
    bottom: 10px;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    border-radius: 99px;
    transform: translateX(-50%);
    background: rgb(12 14 20 / 0.78);
    border: 1px solid rgb(255 255 255 / 0.14);
    backdrop-filter: blur(8px);
    color: #fff;
    /* Viewers turn pointer events off around the picture; the bar needs them. */
    pointer-events: auto;
  }
  .bar button {
    display: grid;
    place-items: center;
    min-width: 30px;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: 99px;
    background: none;
    color: inherit;
    font: inherit;
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  .bar button:hover:not(:disabled) {
    background: rgb(255 255 255 / 0.12);
  }
  .bar button:disabled {
    opacity: 0.4;
  }
  .pct {
    min-width: 52px !important;
  }
  .sep {
    width: 1px;
    height: 16px;
    margin: 0 4px;
    background: rgb(255 255 255 / 0.2);
  }
</style>
