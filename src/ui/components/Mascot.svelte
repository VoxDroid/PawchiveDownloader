<script lang="ts">
  /** The Pawchive cat, waving, drawn in a hand-drawn look. */
  import { MASCOT_BOX, mascotSketch, type HandLook } from '../looks/looks';

  let { look, size = 104 }: { look: HandLook; size?: number } = $props();

  const layers = $derived(mascotSketch(look));
  const [x, y, w, h] = MASCOT_BOX;
</script>

<svg
  class="mascot"
  viewBox="{x} {y} {w} {h}"
  width={size}
  height={(size * h) / w}
  aria-hidden="true"
  focusable="false"
>
  {#each layers as layer, i (i)}
    <path
      d={layer.d}
      style:fill={layer.fill ?? 'none'}
      style:stroke={layer.stroke}
      style:stroke-width={layer.width}
      style:opacity={layer.opacity}
    />
  {/each}
</svg>

<style>
  .mascot {
    display: block;
    overflow: visible;
    stroke-linecap: round;
    stroke-linejoin: round;
    margin-bottom: 4px;
  }
</style>
