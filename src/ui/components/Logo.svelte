<script lang="ts">
  import { logoColors, logoMatrix } from '../logo';
  import { activeLook, app, themeAttributes } from '../state/app.svelte';
  import { DEFAULT_SETTINGS } from '../../lib/types';

  let { size = 28 }: { size?: number } = $props();
  const id = $props.id();

  // The hand-drawn icon. Small logos use the bolder small-size drawing. The
  // base keeps it working when the interface is served from a subfolder (the
  // website's live demo).
  const base = import.meta.env.BASE_URL;
  const src = $derived(size <= 40 ? `${base}icon/48.png` : `${base}icon/128.png`);
  const srcset = $derived(size <= 40 ? `${base}icon/48.png 1x, ${base}icon/128.png 2x` : undefined);

  // The same picture everywhere, in the colors of the theme or look in use.
  const colors = $derived(
    logoColors(
      activeLook(),
      themeAttributes().theme,
      app.settings.accent,
      app.settings.accent === DEFAULT_SETTINGS.accent,
    ),
  );
</script>

{#if colors}
  <svg width="0" height="0" aria-hidden="true">
    <filter {id} color-interpolation-filters="sRGB">
      <feColorMatrix values={logoMatrix(colors)} />
    </filter>
  </svg>
{/if}
<img
  class="logo"
  {src}
  {srcset}
  width={size}
  height={size}
  style:filter={colors ? `url(#${id})` : undefined}
  alt=""
  draggable="false"
/>

<style>
  svg {
    position: absolute;
  }
  .logo {
    flex: none;
    display: block;
    object-fit: contain;
    user-select: none;
  }
</style>
