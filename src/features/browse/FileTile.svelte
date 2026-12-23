<script lang="ts">
  import { siteSrc } from '../../lib/media';
  import { openUrl } from '../../lib/api';
  import type { PostFile } from '../../lib/types';
  import type { IconName } from '../../ui/icons';
  import Icon from '../../ui/components/Icon.svelte';
  import { t } from '../../ui/state/app.svelte';

  interface Props {
    file: PostFile;
    selected: boolean;
    /** Others are picked: not being one of them shows. */
    dim?: boolean;
    downloaded: boolean;
    relay: boolean;
    onselect: (event: MouseEvent) => void;
    /** Opens the image in the viewer. */
    onpreview?: () => void;
  }

  let { file, selected, dim = false, downloaded, relay, onselect, onpreview }: Props = $props();

  const CATEGORY_ICON: Record<PostFile['category'], IconName> = {
    image: 'image',
    video: 'video',
    audio: 'audio',
    archive: 'archive',
    document: 'document',
    text: 'text',
    other: 'file',
  };

  let loaded = $state(false);
  let failed = $state(false);
  const link = $derived(file.url ?? file.thumbnailUrl);
  /** A video the viewer can play from the site. */
  const playable = $derived(file.category === 'video' && !!file.url && !file.previewOnly);
  const viewable = $derived(!!onpreview && (!!file.thumbnailUrl || playable));
</script>

<div
  class="tile"
  class:selected
  class:dim={dim && !selected}
  role="option"
  aria-selected={selected}
  tabindex="0"
  data-tip={file.name}
  onclick={onselect}
  ondblclick={() => onpreview?.()}
  onkeydown={(e) => {
    // The keys of the buttons in it are theirs.
    if (e.target !== e.currentTarget) return;
    if (e.key === ' ' || e.key === 'Enter') {
      e.preventDefault();
      onselect(e as unknown as MouseEvent);
    }
  }}
>
  <div class="thumb">
    {#if file.thumbnailUrl && !failed}
      <img
        src={siteSrc(file.thumbnailUrl)}
        alt=""
        loading="lazy"
        decoding="async"
        class:loaded
        onload={() => (loaded = true)}
        onerror={() => (failed = true)}
      />
    {/if}
    {#if (!file.thumbnailUrl || failed || !loaded) && !playable}
      <span class="placeholder"><Icon name={CATEGORY_ICON[file.category]} size={34} /></span>
    {/if}
    <span class="check" aria-hidden="true">
      <svg viewBox="0 0 16 16"><path d="M2.500 8.500l4 4 7-8.500" /></svg>
    </span>
    {#if file.ext}<span class="ext">{file.ext}</span>{/if}
    {#if playable}
      <span class="play" aria-hidden="true"><Icon name="play" size={18} /></span>
    {/if}
    {#if viewable || link}
      <span class="toolbar" role="group">
        {#if viewable}
          <button
            type="button"
            class="tool"
            aria-label={playable ? t('file.play') : t('file.view')}
            data-tip={playable ? t('file.play') : t('file.view')}
            onclick={(e) => {
              e.stopPropagation();
              onpreview?.();
            }}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5" />
            </svg>
          </button>
        {/if}
        {#if link}
          <a
            class="tool"
            href={link}
            target="_blank"
            rel="noreferrer noopener"
            aria-label={t('file.open')}
            data-tip={t('file.open')}
            onclick={(e) => {
              e.preventDefault();
              e.stopPropagation();
              void openUrl(link);
            }}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M10 5H4v15h15v-6M14 3h7v7M21 3L11 13" />
            </svg>
          </a>
        {/if}
      </span>
    {/if}
  </div>
  <div class="name">{file.name}</div>
  <div class="tags">
    {#if downloaded}
      <span class="tag ok" data-tip={t('file.downloadedHint')}>
        {t('file.downloaded')}
      </span>
    {/if}
    {#if file.previewOnly}
      {#if relay}
        <span class="tag relay" data-tip={t('file.relayHint')}>
          {t('file.relay')}
        </span>
      {:else}
        <span class="tag warn" data-tip={t('file.previewHint')}>
          {t('file.preview')}
        </span>
      {/if}
    {/if}
  </div>
</div>

<style>
  .tile {
    display: grid;
    grid-template-rows: auto auto 1fr;
    background: var(--bg-elev);
    cursor: default;
    user-select: none;
    transition: transform var(--dur) var(--spring);
    min-width: 0;
    outline: none;
  }
  .tile:hover {
    background: var(--bg-elev-2);
  }
  .tile:active {
    transform: scale(0.97);
  }
  .tile:focus-visible {
    box-shadow: var(--focus-ring);
  }
  .thumb {
    position: relative;
    aspect-ratio: 1;
    overflow: hidden;
    background: var(--bg-elev-2);
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    opacity: 0;
    transform: scale(1.04);
    transition:
      opacity var(--dur-slow) var(--ease),
      transform 600ms var(--ease-out);
  }
  img.loaded {
    opacity: 1;
    transform: none;
  }
  .placeholder {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    color: var(--text-faint);
  }
  /* Once something is picked, what is not steps back. */
  .dim img.loaded,
  .dim .placeholder {
    opacity: 0.35;
  }
  /* A video that can be played in the viewer. */
  .play {
    position: absolute;
    top: 50%;
    left: 50%;
    display: grid;
    place-items: center;
    width: 56px;
    height: 56px;
    margin: -28px 0 0 -28px;
    background: rgb(14 12 19 / 0.8);
    color: #fff;
    pointer-events: none;
  }
  .check {
    position: absolute;
    z-index: 1;
    top: 0;
    left: 0;
    width: 40px;
    height: 40px;
    display: grid;
    place-items: center;
    background: rgb(14 12 19 / 0.6);
    transition: background-color var(--dur-fast) linear;
  }
  .selected .check {
    background: var(--act);
  }
  .check svg {
    width: 24px;
    height: 24px;
    fill: none;
    stroke: var(--act-text, #fff);
    stroke-width: 2.4;
    stroke-dasharray: 18;
    stroke-dashoffset: 18;
    transition: stroke-dashoffset var(--dur) var(--ease-out);
  }
  .selected .check svg {
    stroke-dashoffset: 0;
  }
  .ext {
    position: absolute;
    z-index: 1;
    bottom: 0;
    left: 0;
    padding: 0 9px;
    background: rgb(14 12 19 / 0.82);
    color: #fff;
    font-size: 12px;
    font-weight: 700;
    line-height: 24px;
    text-transform: uppercase;
  }
  /* View and open: one small toolbar in the top-right corner. The icons
     are drawn, so both sit exactly centered whatever the font does. */
  .toolbar {
    position: absolute;
    z-index: 1;
    top: 0;
    right: 0;
    display: flex;
    align-items: stretch;
    background: rgb(14 12 19 / 0.88);
    opacity: 0;
    transform: translateY(-2px);
    transition:
      opacity var(--dur-fast) var(--ease),
      transform var(--dur-fast) var(--ease);
  }
  .tile:hover .toolbar,
  .toolbar:focus-within {
    opacity: 1;
    transform: none;
  }
  /* Touch screens have no pointer to reveal it with. */
  @media (hover: none) {
    .toolbar {
      opacity: 1;
      transform: none;
    }
  }
  .tool {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    margin: 0;
    padding: 0;
    border: 0;
    background: transparent;
    color: #fff;
    text-decoration: none;
    cursor: default;
    transition: background-color var(--dur-fast) var(--ease);
  }
  .tool:hover {
    background: #fff;
    color: #0e0c13;
  }
  .tool:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .tool svg {
    width: 20px;
    height: 20px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
  }
  .name {
    padding: 9px 12px 0;
    font-size: var(--fs-sm);
    line-height: 1.35;
    color: var(--text);
    display: -webkit-box;
    -webkit-line-clamp: 1;
    line-clamp: 1;
    -webkit-box-orient: vertical;
    overflow: hidden;
    word-break: break-all;
  }
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 12px;
    padding: 2px 12px 10px;
  }
  .tag {
    font-size: var(--fs-xs);
    font-weight: 700;
  }
  .ok {
    color: var(--success);
  }
  .warn {
    color: var(--warning);
  }
  .relay {
    color: var(--info);
  }
</style>
