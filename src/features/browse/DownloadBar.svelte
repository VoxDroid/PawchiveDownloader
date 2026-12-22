<script lang="ts">
  import type { Snippet } from 'svelte';
  import { pickFolder } from '../../lib/api';
  import {
    isFilterEmpty,
    type DownloadMode,
    type JobOverrides,
    type PostFilter,
  } from '../../lib/types';
  import { app, isAndroid, t } from '../../ui/state/app.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import FilterEditor from '../../ui/layout/FilterEditor.svelte';

  interface Props {
    label: string;
    disabled?: boolean;
    busy?: boolean;
    summary?: string;
    ondownload: (options: JobOverrides) => void;
    extra?: Snippet;
    /** Offer filters; `posts` adds the post rules (creator downloads). */
    filters?: 'files' | 'posts';
    /** In the column beside the posts instead of below them. */
    panel?: boolean;
  }

  let {
    label,
    disabled = false,
    busy = false,
    summary,
    ondownload,
    extra,
    filters,
    panel = false,
  }: Props = $props();

  let filter = $state<PostFilter>(structuredClone($state.snapshot(app.settings.filter)));
  let filterOpen = $state(false);
  let optionsOpen = $state(false);
  /** The bar's height, kept free under the page on phones (see .space). */
  let barHeight = $state(0);
  const activeRules = $derived(
    filter.keywords.length +
      filter.skipWords.length +
      filter.fileSkipWords.length +
      filter.extensions.length +
      filter.skipExtensions.length +
      (filter.maxPosts ? 1 : 0),
  );

  let mode = $state<DownloadMode>(app.settings.downloadMode);
  let saveText = $state(app.settings.saveContent !== 'none');
  let skipDownloaded = $state(app.settings.skipDownloaded);
  let outside = $state(app.settings.downloadOutsideLinks);
  let folder = $state<string | null>(null);

  // Browse keeps pages open: when a default changes in Settings, the bar of
  // a page opened before follows it. A choice made here stays otherwise,
  // also when some other setting changes.
  let defaults = {
    mode: app.settings.downloadMode,
    saveText: app.settings.saveContent !== 'none',
    skipDownloaded: app.settings.skipDownloaded,
    outside: app.settings.downloadOutsideLinks,
    filter: JSON.stringify(app.settings.filter),
  };
  $effect(() => {
    const s = app.settings;
    const next = {
      mode: s.downloadMode,
      saveText: s.saveContent !== 'none',
      skipDownloaded: s.skipDownloaded,
      outside: s.downloadOutsideLinks,
      filter: JSON.stringify(s.filter),
    };
    if (next.mode !== defaults.mode) mode = next.mode;
    if (next.saveText !== defaults.saveText) saveText = next.saveText;
    if (next.skipDownloaded !== defaults.skipDownloaded) skipDownloaded = next.skipDownloaded;
    if (next.outside !== defaults.outside) outside = next.outside;
    if (next.filter !== defaults.filter) filter = structuredClone($state.snapshot(s.filter));
    defaults = next;
  });

  const destination = $derived(folder ?? app.settings.downloadDir);
  const shortDestination = $derived(
    destination.length > 42 ? `...${destination.slice(-40)}` : destination,
  );

  async function chooseFolder() {
    const picked = await pickFolder(t('settings.downloadDir'), destination);
    if (picked) folder = picked;
  }

  function submit() {
    ondownload({
      mode,
      saveContent: saveText
        ? app.settings.saveContent === 'none'
          ? 'txt'
          : app.settings.saveContent
        : 'none',
      skipDownloaded,
      downloadLinks: outside,
      ...(folder ? { downloadDir: folder } : {}),
      ...(filters ? { filter: $state.snapshot(filter) } : {}),
    });
  }
</script>

<footer class="bar" class:panel class:open={optionsOpen} bind:offsetHeight={barHeight}>
  <!-- Phones: the options fold away behind this, leaving one row. -->
  <button
    type="button"
    class="toggle"
    aria-expanded={optionsOpen}
    aria-label={t('watch.options')}
    data-tip={t('watch.options')}
    onclick={() => (optionsOpen = !optionsOpen)}
  >
    <Icon name={optionsOpen ? 'chevronDown' : 'settings'} />
    <span class="toggle-label">{t('watch.options')}</span>
  </button>
  <div class="options">
    <Segmented
      label={t('options.mode')}
      size="sm"
      bind:value={mode}
      options={[
        { value: 'individual', label: t('options.individual'), icon: 'layers' },
        { value: 'zip', label: t('options.zip'), icon: 'folderZip' },
        { value: 'thumbnails', label: t('options.thumbnails'), icon: 'thumbnails' },
      ]}
    />
    <Checkbox bind:checked={saveText}>{t('options.saveText')}</Checkbox>
    <Checkbox bind:checked={skipDownloaded}>{t('options.skipDownloaded')}</Checkbox>
    <Checkbox bind:checked={outside}>{t('options.outsideLinks')}</Checkbox>
    {#if filters}
      <button
        type="button"
        class="folder"
        class:on={!isFilterEmpty(filter)}
        onclick={() => (filterOpen = true)}
        data-tip={t('filter.title')}
      >
        <Icon name="filter" /><span>{t('filter.button')}</span>
        {#if activeRules}<span class="count mono-num">{activeRules}</span>{/if}
      </button>
    {/if}
    <!-- Android has no folder picker: downloads go to the folder in Settings. -->
    {#if !isAndroid()}
      <button
        type="button"
        class="folder"
        onclick={chooseFolder}
        data-tip={t('browse.changeFolder')}
        title={destination}
      >
        <Icon name="folder" /><span class="truncate">{shortDestination}</span>
      </button>
    {/if}
  </div>
  <div class="go">
    {#if summary}<span class="summary mono-num">{summary}</span>{/if}
    {#if extra}{@render extra()}{/if}
    <Button variant="primary" icon="download" loading={busy} {disabled} onclick={submit}>
      {label}
    </Button>
  </div>
</footer>
<!-- Phones: the bar is pinned above the tabs; this keeps the end of the
     page from staying under it. -->
<div class="space" style:height="{barHeight}px" aria-hidden="true"></div>

{#if filters}
  <Dialog
    open={filterOpen}
    title={t('filter.title')}
    width={560}
    confirmLabel={t('common.close')}
    onconfirm={() => (filterOpen = false)}
    oncancel={() => (filterOpen = false)}
  >
    <p class="note">{t(filters === 'posts' ? 'filter.dialogHint' : 'filter.dialogHintFiles')}</p>
    <FilterEditor posts={filters === 'posts'} value={filter} onchange={(v) => (filter = v)} />
    <div class="reset">
      <Button
        size="sm"
        variant="ghost"
        icon="restore"
        onclick={() => (filter = structuredClone($state.snapshot(app.settings.filter)))}
      >
        {t('filter.useSettings')}
      </Button>
    </div>
  </Dialog>
{/if}

<style>
  .bar {
    position: sticky;
    bottom: 0;
    margin: 18px -16px 0;
    padding: 14px 16px 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px 20px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    backdrop-filter: blur(10px);
    border-top: 1px solid var(--border);
    z-index: 5;
  }
  /* Beside the posts: one option a line, the button at the bottom. */
  .bar.panel {
    position: static;
    flex: none;
    display: grid;
    gap: 16px;
    margin: 0;
    padding: 0 0 18px;
    border: 0;
    background: none;
    backdrop-filter: none;
  }
  .panel .options {
    flex-direction: column;
    align-items: flex-start;
    gap: 11px;
  }
  .panel .options :global(.segmented) {
    width: 100%;
  }
  .panel .options :global(.segmented .icon) {
    display: none;
  }
  .panel .options :global(.segmented button) {
    padding: 0 2px;
  }
  .panel .go {
    display: grid;
    margin: 0;
  }
  .panel .summary {
    display: none;
  }
  .panel .go :global(.btn) {
    --h: 48px;
    width: 100%;
  }
  /* The button shares the last row of options when there is room for it. */
  @media (min-width: 761px) and (min-height: 601px) {
    .bar:not(.panel) {
      justify-content: flex-start;
      gap: 10px 18px;
    }
    .bar:not(.panel) .options {
      display: contents;
    }
  }
  .options {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px 18px;
    min-width: 0;
  }
  .go {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-left: auto;
  }
  .summary {
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .folder {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 280px;
    padding: 5px 10px;
    border-radius: 99px;
    border: 1px dashed var(--border-strong);
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    transition:
      color var(--dur-fast) var(--ease),
      border-color var(--dur-fast) var(--ease);
  }
  .folder:hover {
    color: var(--text);
    border-color: var(--accent);
  }
  .folder.on {
    border-style: solid;
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
    color: var(--text);
  }
  .count {
    padding: 0 6px;
    border-radius: 99px;
    background: var(--accent-soft);
    font-size: var(--fs-xs);
  }
  .note {
    margin: 0 0 14px;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .reset {
    margin-top: 12px;
    display: flex;
    justify-content: flex-end;
  }
  .toggle {
    display: none;
  }
  .space {
    display: none;
  }
  /* Phones: always at the bottom, just above the tabs, however short the
     page is. */
  :global(.phone) .bar {
    position: fixed;
    left: 0;
    right: 0;
    bottom: var(--tabs-h, 66px);
    margin: 0;
    padding: 12px 14px;
  }
  :global(.phone) .space {
    display: block;
  }
  /* Narrow phones: the gear alone, so the download button keeps its words. */
  @media (max-width: 399px) {
    .bar .toggle {
      padding: 8px;
    }
    .toggle-label {
      display: none;
    }
  }
  :global(.tight) .bar .toggle {
    padding: 8px;
  }
  :global(.tight) .toggle-label {
    display: none;
  }
  @media (max-width: 760px) {
    .bar {
      margin: 12px -14px 0;
      padding: 10px 14px 12px;
    }
  }
  /* Phones, and short screens such as a phone held sideways: the options
     fold behind one button, so the bar takes a single row. */
  @media (max-width: 760px), (max-height: 600px) {
    .bar {
      display: grid;
      grid-template-columns: auto minmax(0, 1fr);
      align-items: end;
      gap: 10px;
    }
    .toggle {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      padding: 6px 10px;
      border-radius: 99px;
      border: 1px solid var(--border-strong);
      background: transparent;
      color: var(--text-dim);
      font-size: var(--fs-sm);
      font-weight: 600;
    }
    .open .toggle {
      color: var(--text);
      border-color: var(--accent);
    }
    .options {
      display: none;
      order: 3;
      grid-column: 1 / -1;
      gap: 10px 14px;
    }
    .open .options {
      display: flex;
    }
    /* The count goes above the button rather than beside it, so the
       button keeps its words. */
    /* Room for the words of the button. */
    .go :global(.btn .icon) {
      display: none;
    }
    .go {
      min-width: 0;
      margin-left: 0;
      flex-direction: column;
      align-items: flex-end;
      gap: 4px;
    }
    .summary {
      font-size: var(--fs-xs);
    }
    .go :global(.btn) {
      max-width: 100%;
    }
    .go :global(.btn) {
      min-width: 0;
      flex-shrink: 1;
    }
    .go :global(.btn .label) {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
  }
</style>
