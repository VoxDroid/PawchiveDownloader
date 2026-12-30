<script lang="ts">
  import IconButton from '../../ui/components/IconButton.svelte';
  import { t } from '../../ui/state/app.svelte';
  import { isDiscord, withTag } from '../../lib/urls';
  import { toggleFavorite, toggleWatch, type Who } from './follow.svelte';
  import { hideCreator, isHidden, showCreator } from './hidden.svelte';

  let {
    who,
    watched,
    favorite,
    onchange,
    /** A post page has a star of its own: the creator's is another sign. */
    post = false,
  }: {
    who: Who;
    watched: boolean;
    favorite: boolean;
    onchange: (next: { watched: boolean; favorite: boolean }) => void;
    post?: boolean;
  } = $props();

  const name = $derived(withTag(who.name, who.tag));
  const hidden = $derived(isHidden(who.service, who.creatorId));
  const watchLabel = $derived(t(watched ? 'follow.unwatch' : 'follow.watch', { name }));
  const starLabel = $derived(t(favorite ? 'follow.unstar' : 'follow.star', { name }));
  /** A second press while the first is under way does nothing. */
  let busy = false;

  async function watch() {
    if (busy) return;
    busy = true;
    onchange({ watched: await toggleWatch(who, watched), favorite });
    busy = false;
  }

  async function star() {
    if (busy) return;
    busy = true;
    onchange({ watched, favorite: await toggleFavorite(who, favorite) });
    busy = false;
  }
</script>

<span class="follow">
  <!-- A whole server of Discord cannot be watched, only a channel. -->
  {#if who.tag || !isDiscord(who.service)}
    <IconButton
      icon={watched ? 'bellRing' : 'bell'}
      active={watched}
      label={watchLabel}
      onclick={watch}
    />
  {/if}
  <IconButton
    icon={post ? 'account' : favorite ? 'star' : 'starOutline'}
    active={favorite}
    label={starLabel}
    onclick={star}
  />
  <IconButton
    icon={hidden ? 'eye' : 'eyeOff'}
    label={t(hidden ? 'follow.show' : 'follow.hide', { name })}
    tipSide="left"
    onclick={() => (hidden ? showCreator(who.service, who.creatorId) : hideCreator(who))}
  />
</span>

<style>
  .follow {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
</style>
