<script lang="ts">
  /** A post as a picture. A click picks it, a double click opens it. */
  import { siteSrc } from '../../lib/media';
  import type { Post } from '../../lib/types';
  import { t } from '../../ui/state/app.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';

  interface Props {
    post: Post;
    selected: boolean;
    downloaded: boolean;
    seen?: boolean;
    onselect: (event: MouseEvent | KeyboardEvent) => void;
    onopen: () => void;
  }

  let { post, selected, downloaded, seen = false, onselect, onopen }: Props = $props();
  const thumb = $derived(post.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  const title = $derived(post.title || t('common.untitled'));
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
  <span class="title" class:seen>{title}</span>
  {#if selected}
    <span class="ring"></span>
    <span class="tick" aria-hidden="true">
      <svg viewBox="0 0 22 22"><path d="M4 11.500l4.500 5L19 4" /></svg>
    </span>
  {/if}
  {#if downloaded}
    <span class="saved" data-tip={t('file.downloaded')}><Icon name="check" size={13} /></span>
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
    overflow: hidden;
    border-radius: 5px;
    background: var(--bg-elev-2);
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
    width: 100%;
    height: 100%;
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
    position: absolute;
    inset: auto 0 0;
    padding: 22px 34px 7px 8px;
    font-size: var(--fs-xs);
    font-weight: 600;
    line-height: 1.3;
    color: #fff;
    background: linear-gradient(transparent, rgb(6 7 12 / 0.86));
    opacity: 0;
    transition: opacity var(--dur) var(--ease);
  }
  .pic:hover .title,
  .pic:focus-visible .title,
  .plain .title {
    opacity: 1;
  }
  .plain .title {
    color: var(--text);
    background: none;
  }
  .title.seen {
    font-weight: 500;
  }
  .ring {
    position: absolute;
    inset: 0;
    border: 4px solid var(--accent);
    border-radius: inherit;
    pointer-events: none;
  }
  .tick {
    position: absolute;
    top: 7px;
    right: 7px;
    width: 28px;
    height: 28px;
    display: grid;
    place-items: center;
    border-radius: 7px 5px 8px 4px;
    background: var(--stroke);
    animation: tick var(--dur-slow) var(--spring);
  }
  @keyframes tick {
    from {
      transform: scale(0.4);
      opacity: 0;
    }
  }
  .tick svg {
    width: 18px;
    fill: none;
    stroke: var(--second);
    stroke-width: 3.4;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .saved {
    position: absolute;
    top: 7px;
    left: 7px;
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border-radius: 5px;
    background: var(--bg);
    color: var(--success);
  }
  .open {
    position: absolute;
    right: 6px;
    bottom: 6px;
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
