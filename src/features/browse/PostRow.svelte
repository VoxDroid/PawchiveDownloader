<script lang="ts">
  import { siteSrc } from '../../lib/media';
  import type { Post } from '../../lib/types';
  import { fitText } from '../../ui/actions/fitText';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';

  interface Props {
    post: Post;
    selected: boolean;
    downloaded: boolean;
    /** Opened before. */
    seen?: boolean;
    /** Whose post it is, where there are posts of several. */
    by?: string;
    onselect: (event: MouseEvent | KeyboardEvent) => void;
    onopen: () => void;
  }

  let { post, selected, downloaded, seen = false, by, onselect, onopen }: Props = $props();

  const thumb = $derived(post.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  const kinds = $derived([...new Set(post.files.map((f) => f.category))].slice(0, 4));
  const previews = $derived(post.files.filter((f) => f.previewOnly).length);
  let failed = $state(false);
</script>

<div
  class="row"
  class:selected
  role="option"
  aria-selected={selected}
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
  <span class="check" aria-hidden="true" inert>
    <Checkbox checked={selected} label={post.title || post.id} />
  </span>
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
      <Icon name={post.files.length ? 'image' : 'text'} />
    {/if}
    {#if previews}<span class="small-only" use:fitText={app.locale}>
        <span data-fit>{t('file.preview')}</span>
      </span>{/if}
  </div>
  <div class="main">
    <span class="title truncate" class:seen>
      {#if seen}<span class="seen-dot" data-tip={t('post.seen')}></span>{/if}
      {post.title || t('common.untitled')}
    </span>
    <span class="sub truncate mono-num">
      {#if by}<span class="creator">{by}</span>{/if}
      <span>{t('post.files', { count: post.files.length })}</span>
      {#if post.published}<span>{fmt.date(post.published)}</span>{/if}
      {#if kinds.length}<span class="kind truncate">
          {kinds.map((kind) => t(`category.${kind}`)).join(', ')}
        </span>{/if}
    </span>
  </div>
  <div class="badges">
    {#if downloaded}
      <span class="badge ok" data-tip={t('file.downloaded')}>
        <Icon name="check" /><span class="badge-label">{t('file.downloaded')}</span>
      </span>
    {/if}
    {#if previews}
      <span class="badge warn" data-tip={t('file.previewHint')}>
        <span class="badge-label">{t('file.preview')}</span>{previews}
      </span>
    {/if}
  </div>
  <IconButton
    size="sm"
    icon="chevronRight"
    label={t('creator.openPost')}
    tipSide="left"
    onclick={(e) => {
      e.stopPropagation();
      onopen();
    }}
  />
</div>

<style>
  .title.seen {
    color: var(--text-dim);
    font-weight: 500;
  }
  .seen-dot {
    display: inline-block;
    width: 6px;
    height: 6px;
    margin-right: 6px;
    border-radius: 99px;
    background: var(--text-faint);
    vertical-align: middle;
  }
  .row {
    height: 100%;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 var(--row-end, 14px) 0 var(--pad, 14px);
    cursor: default;
    outline: none;
    transition: background-color var(--dur-fast) linear;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row:focus-visible {
    box-shadow: inset 0 0 0 2px color-mix(in srgb, var(--accent) 60%, transparent);
  }
  .selected {
    background: var(--accent-softer);
  }
  .selected:hover {
    background: var(--accent-soft);
  }
  .check {
    pointer-events: none;
    display: flex;
  }
  .thumb {
    position: relative;
    width: 84px;
    height: calc(100% - 14px);
    flex: none;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--bg-elev-2);
    color: var(--text-faint);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    animation: pdl-fade-in var(--dur) var(--ease);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
  }
  .title {
    font-size: var(--fs-row, var(--fs-md));
    font-weight: 700;
  }
  .sub {
    display: flex;
    align-items: center;
    gap: 18px;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .badges {
    display: flex;
    gap: 16px;
    flex: none;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-sm);
    font-weight: 700;
  }
  .ok {
    color: var(--success);
  }
  .warn {
    color: var(--warning);
  }
  .small-only {
    display: none;
  }
  /* What is in it shows once it is looked at. */
  .kind {
    display: block;
  }
  @media (hover: hover) {
    .row:not(:hover, :focus-visible, :focus-within) :is(.kind, :global(.icon-btn)) {
      opacity: 0;
    }
  }
  /* Phones: the date and file count come first. The creator's number,
     the file kinds (the picture shows them) and the badge words give way. */
  @media (max-width: 760px) {
    .row {
      gap: 8px;
      padding-right: 4px;
    }
    .thumb {
      width: 76px;
    }
    .creator,
    .kind,
    .badge-label {
      display: none;
    }
    .badge.warn {
      display: none;
    }
    .small-only {
      display: block;
      position: absolute;
      left: 0;
      bottom: 0;
      max-width: 100%;
      padding: 1px;
      line-height: 1.2;
      text-align: center;
      background: #17120b;
      color: #ffc46b;
      font-size: 11px;
      font-weight: 700;
    }
    .small-only > span {
      display: block;
      word-break: keep-all;
    }
    .sub {
      gap: 10px;
    }
    .title {
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      line-height: 1.25;
      white-space: normal;
    }
  }
  /* The date to its last digit. */
  @media (max-width: 380px) {
    .thumb {
      width: 60px;
    }
    .sub {
      gap: 7px;
      font-size: 12px;
      letter-spacing: -0.045em;
    }
  }
</style>
