<script lang="ts">
  /**
   * An icon from the Nerd Font, drawn as SVG from the font's own outline
   * (scripts/icon-paths.py). As font text the glyphs sat off center in badges:
   * they are wider than their cell, placed differently each and snapped to
   * pixel rows. Each outline is centered on its own ink instead, at the same
   * size the font drew it (one em). A hand-drawn look redraws the outline in
   * its own style (looks/looks.ts).
   */
  import { ICON_PATHS } from '../icon-paths.generated';
  import type { IconName } from '../icons.generated';
  import { iconSketch, isHandLook } from '../looks/looks';
  import { activeLook } from '../state/app.svelte';

  let {
    name,
    size,
    class: className = '',
    spin = false,
  }: { name: IconName; size?: number; class?: string; spin?: boolean } = $props();

  const look = $derived(activeLook());
  const layers = $derived(isHandLook(look) ? iconSketch(name, look) : null);
</script>

<span
  class="icon {className}"
  class:spin
  aria-hidden="true"
  style:font-size={size ? `${size}px` : undefined}
>
  <svg viewBox="0 0 24 24" width="1em" height="1em" focusable="false" class:hand={layers}>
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
      <path d={ICON_PATHS[name]} />
    {/if}
  </svg>
</span>

<style>
  svg {
    display: block;
    flex: none;
    fill: currentColor;
  }
  .hand {
    overflow: visible;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .spin {
    animation: pdl-spin 0.9s linear infinite;
  }
</style>
