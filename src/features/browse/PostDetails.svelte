<script lang="ts">
  /** The post picked last, large, beside the others. */
  import { siteSrc } from '../../lib/media';
  import { fade } from 'svelte/transition';
  import type { Post } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';

  let { post, count, files }: { post: Post | null; count: number; files: number } = $props();
  const picture = $derived(post?.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  let failed = $state<string | null>(null);
</script>

<aside aria-label={t('details.title')}>
  {#if post}
    <div class="thumb picture">
      {#key post.id}
        {#if picture && failed !== picture}
          <img
            src={siteSrc(picture)}
            alt=""
            in:fade|global={{ duration: 220 }}
            onerror={() => (failed = picture)}
          />
        {:else}
          <Icon name={post.files.length ? 'image' : 'text'} size={34} />
        {/if}
      {/key}
    </div>
    <div class="about">
      <strong class="selectable">{post.title || t('common.untitled')}</strong>
      <span class="muted mono-num">
        {post.published ? `${fmt.date(post.published)}, ` : ''}{t('post.files', {
          count: post.files.length,
        })}
      </span>
      <Button size="sm" variant="ghost" iconRight="chevronRight" onclick={() => openLink(post.url)}>
        {t('creator.openPost')}
      </Button>
    </div>
  {/if}
  <div class="picked" aria-live="polite">
    <strong>{count ? t('details.picked', { count }) : t('details.none')}</strong>
    <span class="muted">
      {count ? t('creator.selectedFiles', { count: files }) : t('details.hint')}
    </span>
  </div>
</aside>

<style>
  aside {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-height: 0;
    overflow: hidden;
    container-type: size;
  }
  .picture {
    flex: 0 1 264px;
    min-height: 60px;
    display: grid;
    place-items: center;
    overflow: hidden;
    border-radius: 6px;
    background: var(--bg-elev-2);
    color: var(--text-faint);
  }
  img {
    grid-area: 1 / 1;
    width: 100%;
    height: 100%;
    min-height: 0;
    object-fit: cover;
  }
  .about,
  .picked {
    display: grid;
    gap: 3px;
    flex: none;
  }
  .about strong {
    font-weight: 600;
  }
  .about span,
  .picked span {
    font-size: var(--fs-sm);
  }
  .about :global(.btn) {
    justify-self: start;
    margin-left: -10px;
  }
  .picked {
    margin-top: auto;
    padding-bottom: 4px;
  }
  .picked strong {
    font-size: var(--fs-lg);
  }
  /* Low windows: first the picture goes, then the words about the post. */
  @container (max-height: 224px) {
    .picture {
      display: none;
    }
  }
  @container (max-height: 146px) {
    .about {
      display: none;
    }
  }
</style>
