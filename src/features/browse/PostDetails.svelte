<script lang="ts">
  /** The post picked last, large, beside the others. */
  import { siteSrc } from '../../lib/media';
  import { fade } from 'svelte/transition';
  import type { Post } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import Icon from '../../ui/components/Icon.svelte';

  let { post, count, files }: { post: Post | null; count: number; files: number } = $props();
  const picture = $derived(post?.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  let failed = $state<string | null>(null);
</script>

<aside aria-label={t('details.title')}>
  {#if post}
    <button
      type="button"
      class="thumb picture"
      aria-label={t('creator.openPost')}
      data-tip={t('creator.openPost')}
      onclick={() => openLink(post.url)}
    >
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
    </button>
    <div class="about">
      <strong class="selectable">{post.title || t('common.untitled')}</strong>
      <span class="muted mono-num">
        {post.published ? `${fmt.date(post.published)}, ` : ''}{t('post.files', {
          count: post.files.length,
        })}
      </span>
    </div>
  {/if}
  <div class="picked" aria-live="polite">
    {#if count}<strong>{t('details.picked', { count })}</strong>{/if}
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
    /* The count stays, whatever the options below need. */
    min-height: 62px;
    overflow: hidden;
    container-type: size;
  }
  .picture {
    flex: 1 1 300px;
    max-height: 440px;
    min-height: 60px;
    width: 100%;
    padding: 0;
    border: 0;
    display: grid;
    place-items: center;
    overflow: hidden;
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
    gap: 4px;
    flex: none;
    padding: 0 22px;
  }
  .about strong {
    overflow-wrap: anywhere;
    font-size: var(--fs-lg);
    font-weight: 700;
    line-height: 1.3;
  }
  .about span,
  .picked span {
    color: var(--text-dim);
  }
  .about :global(.btn) {
    justify-self: start;
  }
  .picked {
    margin-top: auto;
  }
  .picked strong {
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  /* Low windows: first the picture goes, then the words about the post. */
  @container (max-height: 215px) {
    .picture {
      display: none;
    }
    .about {
      padding-top: 22px;
    }
  }
  @container (max-height: 150px) {
    .about {
      display: none;
    }
  }
</style>
