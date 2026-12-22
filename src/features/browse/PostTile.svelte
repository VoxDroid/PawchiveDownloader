<script lang="ts">
  /** A post as a picture. A click picks it, a double click opens it. */
  import { siteSrc } from '../../lib/media';
  import type { Post } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';

  interface Props {
    post: Post;
    selected: boolean;
    downloaded: boolean;
    seen?: boolean;
    showCreator?: boolean;
    onselect: (event: MouseEvent | KeyboardEvent) => void;
    onopen: () => void;
  }

  let {
    post,
    selected,
    downloaded,
    seen = false,
    showCreator = false,
    onselect,
    onopen,
  }: Props = $props();
  const thumb = $derived(post.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  const title = $derived(post.title || t('common.untitled'));
  const previews = $derived(post.files.filter((f) => f.previewOnly).length);
  let failed = $state(false);
</script>

<div
  class="row post pic"
  class:selected
  class:plain={!thumb || failed}
  role="option"
  aria-selected={selected}
  aria-label={title}
  tabindex="0"
  onclick={onselect}
  ondblclick={onopen}
  onkeydown={(e) => {
    // The keys of the button in it are the button's.
    if (e.target !== e.currentTarget) return;
    if (e.key === ' ') {
      e.preventDefault();
      onselect(e);
    } else if (e.key === 'Enter') onopen();
  }}
>
  <div class="thumb">
    {#if thumb && !failed}
      <img
        src={siteSrc(thumb)}
        alt=""
        loading="lazy"
        decoding="async"
        onerror={() => (failed = true)}
      />
    {:else}
      <Icon name={post.files.length ? 'image' : 'text'} size={26} />
    {/if}
  </div>
  <span class="title" class:seen>
    <span class="truncate" {title}>{title}</span>
    <span class="under truncate">
      {[showCreator ? post.creatorId : '', post.published ? fmt.date(post.published) : '']
        .filter(Boolean)
        .join(', ')}
    </span>
  </span>
  {#if selected}
    <span class="ring"></span>
    <span class="tick" aria-hidden="true">
      <svg viewBox="0 0 22 22"><path d="M4 11.500l4.500 5L19 4" /></svg>
    </span>
  {/if}
  {#if downloaded}
    <span class="mark">{t('file.downloaded')}</span>
  {:else if previews}
    <span class="mark preview" data-tip={t('file.previewHint')}>
      {t('file.preview')}
      {previews}
    </span>
  {/if}
  <span class="open">
    <IconButton
      size="sm"
      variant="solid"
      icon="chevronRight"
      label={t('creator.openPost')}
      onclick={(e) => {
        e.stopPropagation();
        onopen();
      }}
    />
  </span>
</div>

<style>
  .pic {
    position: relative;
    height: 100%;
    display: grid;
    grid-template-rows: minmax(0, 1fr) 40px;
    min-width: 0;
    outline: none;
    cursor: pointer;
    transition: transform var(--dur) var(--spring);
  }
  .pic:active {
    transform: scale(0.95);
  }
  .pic:focus-visible {
    box-shadow: 0 0 0 3px var(--accent);
  }
  .thumb {
    min-height: 0;
    overflow: hidden;
    background: var(--bg-elev-2);
    display: grid;
    place-items: center;
    color: var(--text-faint);
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    animation: pdl-fade-in var(--dur) var(--ease);
  }
  .title {
    display: grid;
    align-content: center;
    min-width: 0;
    padding: 0 4px;
    font-size: 13px;
    font-weight: 700;
    line-height: 1.25;
  }
  .under {
    font-weight: 500;
    color: var(--text-dim);
  }
  .title.seen {
    font-weight: 500;
  }
  .ring {
    position: absolute;
    inset: 0 0 40px;
    border: 6px solid var(--act);
    border-radius: inherit;
    pointer-events: none;
  }
  .tick {
    position: absolute;
    top: 0;
    right: 0;
    width: 40px;
    height: 40px;
    display: grid;
    place-items: center;
    background: var(--act);
    animation: tick var(--dur-slow) var(--spring);
  }
  @keyframes tick {
    from {
      transform: scale(0.4);
      opacity: 0;
    }
  }
  .tick svg {
    width: 22px;
    fill: none;
    stroke: var(--act-text, #fff);
    stroke-width: 3.4;
    stroke-linejoin: miter;
  }
  .mark {
    position: absolute;
    top: 0;
    left: 0;
    padding: 3px 8px;
    background: var(--bg);
    color: var(--success);
    font-size: 13px;
    font-weight: 700;
  }
  .preview {
    color: var(--warning);
  }
  .open {
    position: absolute;
    right: 6px;
    bottom: 46px;
    opacity: 0;
    transition: opacity var(--dur-fast) var(--ease);
  }
  .pic:hover .open,
  .pic:focus-within .open {
    opacity: 1;
  }
  /* A finger cannot hover: what opens a post is always there. */
  @media (hover: none) {
    .open {
      opacity: 1;
    }
  }
</style>
