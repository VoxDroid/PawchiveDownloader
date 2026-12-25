<script lang="ts">
  import type { Snippet } from 'svelte';
  import { pickFolder } from '../../lib/api';
  import {
    isFilterEmpty,
    type DownloadMode,
    type JobOverrides,
    type PostFilter,
  } from '../../lib/types';
  import { keep, kept } from '../../lib/remember';
  import { currentPreset } from '../../ui/state/layout.svelte';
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
  /** The filter as it was when its dialog opened; null while it is closed. */
  let filterBefore = $state<PostFilter | null>(null);
  let optionsOpen = $state(false);
  /** The bar's height, kept free under the page on phones (see .space). */
  let barHeight = $state(0);
  const activeRules = $derived(
    filter.keywords.length +
      filter.skipWords.length +
      filter.fileSkipWords.length +
      filter.extensions.length +
      filter.skipExtensions.length +
      (filter.minSizeKb || filter.maxSizeKb ? 1 : 0) +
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

  // The two choices made most are in sight, the rest behind one word; how it
  // was left is remembered. The Power layout starts with all of them.
  const MORE_KEY = 'pdl.options';
  let more = $state(kept(MORE_KEY, currentPreset() === 'power' && innerWidth >= 1200));
  function toggleMore() {
    more = !more;
    keep(MORE_KEY, more);
  }
  const MODES = [
    { value: 'individual', label: 'options.individual' },
    { value: 'zip', label: 'options.zip' },
    { value: 'cbz', label: 'options.comic' },
    { value: 'thumbnails', label: 'options.thumbnails' },
    { value: 'links', label: 'options.linkList' },
  ] as const;
  const HINTS: Partial<Record<DownloadMode, string>> = {
    cbz: 'options.comicHint',
    links: 'options.linkListHint',
  };
  const modeHint = $derived(HINTS[mode]);
  /** What is set behind the word, said while it is folded. */
  const hiddenChoices = $derived(
    [
      mode !== 'individual' ? t(MODES.find((m) => m.value === mode)!.label) : '',
      outside ? t('options.outsideLinks') : '',
      folder && !panel ? shortDestination : '',
      filters && !isFilterEmpty(filter) ? t('filter.panel') : '',
    ].filter(Boolean),
  );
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
  <div class="options" class:more>
    <Checkbox bind:checked={saveText}>{t('options.saveText')}</Checkbox>
    <Checkbox bind:checked={skipDownloaded}>{t('options.skipDownloaded')}</Checkbox>
    <button type="button" class="word rest" aria-expanded={more} onclick={toggleMore}>
      {t('options.more')}{#if !more && hiddenChoices.length}<span class="set">
          {hiddenChoices.join(', ')}
        </span>{/if}
    </button>
    <div class="extra">
      <Segmented
        label={t('options.mode')}
        size="sm"
        pairs={panel ? 'always' : 'narrow'}
        bind:value={mode}
        options={MODES.map((m) => ({ value: m.value, label: t(m.label) }))}
      />
      {#if modeHint}<p class="mode-hint">{t(modeHint)}</p>{/if}
      <Checkbox bind:checked={outside}>{t('options.outsideLinks')}</Checkbox>
      {#if filters}
        <button
          type="button"
          class="word"
          class:on={!isFilterEmpty(filter)}
          onclick={() => (filterBefore = $state.snapshot(filter))}
        >
          <span>{t('filter.panel')}</span>
          {#if activeRules}<span class="count mono-num">{activeRules}</span>{/if}
        </button>
      {/if}
    </div>
    <!-- Android has no folder picker: downloads go to the folder in Settings. -->
    {#if !isAndroid()}
      <button
        type="button"
        class="folder"
        onclick={chooseFolder}
        data-tip={`${t('browse.changeFolder')}: ${destination}`}
      >
        <span class="truncate">{shortDestination}</span>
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
    open={filterBefore !== null}
    title={t('filter.title')}
    width={560}
    confirmLabel={t('common.apply')}
    onconfirm={() => (filterBefore = null)}
    oncancel={() => {
      filter = filterBefore!;
      filterBefore = null;
    }}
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
    margin: 18px calc(-1 * var(--pad, 16px)) 0;
    padding: 18px var(--pad, 16px);
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px 20px;
    background: var(--bg-elev);
    z-index: 5;
  }
  /* Beside the posts: one option a line, the button at the bottom. */
  .bar.panel {
    position: static;
    flex: 0 1 auto;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto;
    align-items: stretch;
    gap: 16px;
    margin: 0;
    padding: 0;
    background: none;
  }
  .panel .options {
    flex-direction: column;
    align-items: flex-start;
    flex-wrap: nowrap;
    gap: 13px;
    padding: 0 22px;
    overflow-y: auto;
  }
  .panel .options > :global(*) {
    flex: none;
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
    grid-template-columns: minmax(0, 1fr);
    margin: 0;
  }
  .panel .go :global(.label) {
    white-space: normal;
    line-height: 1.15;
  }
  .panel .summary {
    display: none;
  }
  .panel .go :global(.btn) {
    --h: 68px;
    width: 100%;
    font-size: var(--fs-lg);
  }
  .panel .extra {
    width: 100%;
    display: grid;
    justify-items: start;
    gap: 13px;
  }
  /* Low windows: less room between them. (What still does not fit scrolls.) */
  @media (max-height: 720px) {
    .bar.panel {
      gap: 12px;
    }
    .panel .options,
    .panel .extra {
      gap: 8px;
    }
    .panel .go :global(.btn) {
      --h: 58px;
    }
  }
  /* Where the bar folds as a whole, everything is in it. */
  @media (max-width: 760px), (max-height: 600px) {
    .rest {
      display: none;
    }
  }
  /* The button shares the last row of options when there is room for it. */
  @media (min-width: 761px) and (min-height: 601px) {
    .options:not(.more) .extra,
    .bar:not(.panel) .options:not(.more) .folder {
      display: none;
    }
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
  .extra {
    display: contents;
  }
  .mode-hint {
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .word {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    padding: 4px 0;
    border: 0;
    background: none;
    color: var(--text);
    font-weight: 700;
    transition: color var(--dur-fast) linear;
  }
  .word:hover,
  .word.on {
    color: var(--second);
  }
  .set {
    color: var(--second);
    font-weight: 500;
  }
  .folder {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    max-width: min(100%, 420px);
    padding: 4px 0;
    border: 0;
    background: none;
    color: var(--text-dim);
    font-size: var(--fs-sm);
    transition: color var(--dur-fast) linear;
  }
  .folder:hover {
    color: var(--second);
  }
  .count {
    font-weight: 700;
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
  /* The keyboard is up on a phone held sideways: the field first. */
  @media (max-height: 300px) {
    .bar,
    :global(.phone) .bar {
      position: static;
    }
  }
  /* Phones: the gear alone, so the download button keeps its words. */
  @media (max-width: 480px) {
    .bar .toggle {
      min-width: 48px;
      justify-content: center;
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
      margin-top: 12px;
      padding-block: 12px;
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
      min-height: 48px;
      padding: 0 16px;
      border: 0;
      border-radius: var(--radius-md);
      background: var(--bg-elev-3);
      color: var(--text);
      font-size: var(--fs-md);
      font-weight: 600;
    }
    .open .toggle {
      background: var(--text);
      color: var(--bg);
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
  /* The small window: the options as words, then one wide button. */
  :global(.compact) .bar {
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    padding-block: 10px 14px;
  }
  :global(.compact) .bar .toggle {
    justify-self: start;
    min-height: 32px;
    padding: 0;
    background: none;
    color: var(--text);
    font-size: var(--fs-md);
  }
  :global(.compact) .bar .toggle-label {
    display: inline;
  }
  :global(.compact) .bar .options {
    order: 0;
    padding-bottom: 6px;
  }
  :global(.compact) .bar .go {
    align-items: stretch;
  }
  :global(.compact) .bar .go :global(.btn.primary) {
    height: auto;
    min-height: 54px;
    padding-block: 6px;
    font-size: var(--fs-lg);
  }
  :global(.compact) .bar .go :global(.btn.primary .label) {
    white-space: normal;
    line-height: 1.15;
  }
</style>
