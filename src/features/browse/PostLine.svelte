<script lang="ts">
  /** A post as a line of the table. */
  import { siteSrc } from '../../lib/media';
  import type { Post } from '../../lib/types';
  import { CATEGORY_ICON } from '../../lib/text';
  import { fmt, t } from '../../ui/state/app.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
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
  const previews = $derived(post.files.filter((f) => f.previewOnly).length);
  const thumb = $derived(post.files.find((f) => f.thumbnailUrl)?.thumbnailUrl ?? null);
  const kinds = $derived([...new Set(post.files.map((f) => f.category))].slice(0, 3));
  let failed = $state(false);
</script>

<div
  class="row line columns"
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
  <span class="thumb">
    {#if thumb && !failed}
      <img
        src={siteSrc(thumb)}
        alt=""
        loading="lazy"
        decoding="async"
        onerror={() => (failed = true)}
      />
    {/if}
  </span>
  <span class="truncate" class:seen>
    {post.title || t('common.untitled')}
    {#if showCreator}<span class="by">{post.creatorId}</span>{/if}
  </span>
  <span class="dim mono-num">{post.published ? fmt.date(post.published) : '-'}</span>
  <span class="num mono-num">{post.files.length}</span>
  <span class="kinds dim">
    {#each kinds as kind (kind)}<Icon name={CATEGORY_ICON[kind]} />{/each}
  </span>
  <span class="state truncate">
    {#if downloaded}<span class="saved">{t('file.downloaded')}</span>
    {:else if previews}<span class="preview" data-tip={t('file.previewHint')}>
        {t('file.preview')}
        {previews}
      </span>{/if}
  </span>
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
  .line {
    height: 100%;
    align-items: center;
    outline: none;
    cursor: pointer;
    font-size: var(--fs-sm);
  }
  .line:hover {
    background: var(--bg-hover);
  }
  .line:focus-visible {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .selected,
  .selected:hover {
    background: var(--accent-softer);
  }
  .check {
    display: flex;
    pointer-events: none;
  }
  .thumb {
    width: 38px;
    height: 28px;
    border-radius: 3px;
    overflow: hidden;
    background: var(--bg-elev-2);
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .seen,
  .dim {
    color: var(--text-dim);
  }
  .dim {
    white-space: nowrap;
  }
  .num {
    text-align: right;
  }
  .kinds {
    display: flex;
    gap: 2px;
  }
  .by {
    margin-left: 14px;
    color: var(--text-dim);
  }
  .preview {
    color: var(--warning);
  }
  .saved {
    color: var(--success);
  }
</style>
