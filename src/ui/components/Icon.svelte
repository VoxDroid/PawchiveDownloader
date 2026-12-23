<script lang="ts">
  /**
   * An icon from the app's own set (icons.ts). A hand-drawn look draws the
   * same shape again in its own style (looks/looks.ts).
   */
  import { ICONS, type IconName } from '../icons';
  import { iconSketch, isHandLook } from '../looks/looks';
  import { activeLook } from '../state/app.svelte';

  let {
    name,
    size,
    class: className = '',
  }: { name: IconName; size?: number; class?: string } = $props();

  const look = $derived(activeLook());
  const layers = $derived(isHandLook(look) ? iconSketch(name, look) : null);
  const shape = $derived(ICONS[name]);
</script>

<span class="icon {className}" aria-hidden="true" style:font-size={size ? `${size}px` : undefined}>
  <svg
    viewBox="0 0 32 32"
    width="1em"
    height="1em"
    focusable="false"
    class:hand={layers}
    class:cut={look === 'riso' || look === 'blueprint'}
  >
    {#if layers}
      {#each layers as layer, i (i)}
        <path
          d={layer.d}
          style:fill={layer.fill ?? 'none'}
          style:stroke={layer.stroke}
          style:stroke-width={layer.width}
          style:opacity={layer.opacity}
        />
      {/each}
    {:else}
      {#if shape.t}<path class="tone" d={shape.t} />{/if}
      {#if shape.s}<path class="line" d={shape.s} style:stroke-width={shape.w} />{/if}
      {#if shape.f}<path d={shape.f} />{/if}
    {/if}
  </svg>
</span>

<style>
  svg {
    display: block;
    flex: none;
    fill: currentColor;
    fill-rule: evenodd;
  }
  .hand {
    overflow: visible;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .hand.cut {
    stroke-linecap: butt;
    stroke-linejoin: miter;
  }
  .tone {
    opacity: 0.24;
  }
  .line {
    fill: none;
    stroke: currentColor;
    stroke-width: 2.6;
    stroke-linecap: butt;
    stroke-linejoin: miter;
  }
</style>
