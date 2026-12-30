<script lang="ts">
  import { browseUrlOf, refOfPage } from '../../lib/urls';
  import { describeError, describeFailure, describeUnshown } from '../../ui/state/errors';
  import { onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { stamp } from '../../lib/files';
  import type { HistoryEntry } from '../../lib/types';
  import { pageUrls } from '../../lib/urls';
  import { go, openLibrary, openLink } from '../../ui/state/router.svelte';
  import { app, fmt, t, updateSettings } from '../../ui/state/app.svelte';
  import { exportText } from '../../ui/state/save';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { forgetListing } from '../library/listing';
  import { confirmLarge } from '../../ui/state/largeJob.svelte';

  let entries = $state<HistoryEntry[] | null>(null);
  let loadError = $state<string | null>(null);

  function historyToCsv(list: HistoryEntry[]): string {
    const header =
      'finished,title,creator,service,status,mode,posts,files_done,files_failed,files_skipped,bytes,folder';
    const esc = (v: unknown) => {
      // (A spreadsheet would work out a title that begins like a formula.)
      const text = String(v).replace(/^[=+\-@\t\r]/, "'$&");
      return /[",\n\r]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
    };
    const rows = list.map((e) =>
      [
        new Date(e.finishedAt).toISOString(),
        e.title,
        e.creator?.name ?? '',
        e.creator?.service ?? '',
        e.status,
        e.mode,
        e.postCount,
        e.files.done,
        e.files.failed,
        e.files.skipped,
        e.bytes,
        e.folder,
      ]
        .map(esc)
        .join(','),
    );
    // (The mark in front tells Excel that it is UTF-8.)
    return `\uFEFF${[header, ...rows].join('\r\n')}\r\n`;
  }
  let stats = $state({ files: 0, posts: 0, history: 0, watch: 0, favorites: 0 });
  let query = $state('');
  let status = $state<'all' | 'done' | 'problems'>('all');
  let clearOpen = $state(false);
  /** The row about to be removed; the Statistics count it. */
  let removing = $state<HistoryEntry | null>(null);
  let forgetFiles = $state(false);
  let clearing = $state(false);
  let limit = $state(60);

  const filtered = $derived(
    (entries ?? []).filter((e) => {
      const q = query.trim().toLowerCase();
      if (q && !`${e.title} ${e.creator?.name ?? ''} ${e.folder}`.toLowerCase().includes(q))
        return false;
      if (status === 'done') return e.status === 'done' && e.files.failed === 0;
      if (status === 'problems') return e.status !== 'done' || e.files.failed > 0;
      return true;
    }),
  );
  // Group rows by day for a calmer, scannable list.
  const groups = $derived.by(() => {
    const result: Array<{ day: string; items: HistoryEntry[] }> = [];
    for (const entry of filtered.slice(0, limit)) {
      const day = fmt.date(entry.finishedAt);
      const last = result[result.length - 1];
      if (last?.day === day) last.items.push(entry);
      else result.push({ day, items: [entry] });
    }
    return result;
  });

  async function load() {
    try {
      [entries, stats] = await Promise.all([api.listHistory(), api.counts()]);
      loadError = null;
    } catch (e) {
      // The first read shows an error state; later ones keep the list shown.
      if (entries === null) loadError = describeError(e);
      else toast(describeError(e), 'error');
    }
  }

  onMount(load);

  // New entries appear as jobs finish.
  let lastFinished = 0;
  $effect(() => {
    const finished = app.jobs.filter((j) => j.finishedAt).length;
    if (finished > lastFinished && entries) void load();
    lastFinished = finished;
  });

  async function requeue(entry: HistoryEntry) {
    const { done, failed, skipped } = entry.files;
    const size = { posts: entry.postCount, files: done + failed + skipped, bytes: entry.bytes };
    if (!(await confirmLarge(size))) return;
    let result;
    try {
      result = await api.redownload(entry.id);
    } catch (e) {
      toast(describeError(e), 'error');
      return;
    }
    if (result)
      toast(t('history.requeued', { title: entry.title }), 'success', {
        action: { label: t('nav.downloads'), run: () => go('downloads') },
      });
    else toast(t('history.requeueFailed'), 'error');
  }

  async function reveal(entry: HistoryEntry) {
    const target = entry.firstFile ?? entry.folder;
    const lost = t('history.folderMissing');
    let why = lost;
    try {
      if (target && (await api.revealPath(target))) return;
    } catch (e) {
      why = describeUnshown(e, lost);
    }
    toast(why, 'warning', {
      action: {
        label: t('history.openDownloads'),
        run: () => void api.openPath(app.settings.downloadDir).catch(() => undefined),
      },
    });
  }

  async function remove() {
    const entry = removing!;
    removing = null;
    try {
      await api.removeHistory([entry.id]);
      entries = entries!.filter((e) => e.id !== entry.id);
      stats = await api.counts();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  async function clearAll() {
    clearing = true;
    let ok = false;
    try {
      await api.clearHistory(forgetFiles);
      if (forgetFiles) forgetListing();
      ok = true;
    } catch (e) {
      toast(describeError(e), 'error');
    }
    clearing = false;
    clearOpen = false;
    forgetFiles = false;
    await load();
    if (ok) toast(t('history.cleared'), 'success');
  }

  const showError = (e: unknown) => toast(describeError(e), 'error');

  function exportCsv() {
    void exportText(`pawchive-history-${stamp()}.csv`, historyToCsv(filtered));
  }

  function exportJson() {
    void exportText(`pawchive-history-${stamp()}.json`, `${JSON.stringify(filtered, null, 2)}\n`);
  }

  const facts = $derived(
    stats.history
      ? [
          {
            value: fmt.number(stats.history),
            label: t('history.jobsOf', { count: stats.history }),
          },
          { value: fmt.number(stats.posts), label: t('history.postsOf', { count: stats.posts }) },
          { value: fmt.number(stats.files), label: t('history.filesOf', { count: stats.files }) },
          { value: fmt.bytes(entries!.reduce((sum, e) => sum + e.bytes, 0)), label: '' },
        ]
      : undefined,
  );
</script>

<PageHeader title={t('nav.history')} {facts}>
  {#snippet actions()}
    <Button icon="export" disabled={!filtered.length} onclick={exportCsv}>CSV</Button>
    <Button icon="json" disabled={!filtered.length} onclick={exportJson}>JSON</Button>
    <Button
      variant="danger"
      icon="trash"
      disabled={!entries?.length && stats.files === 0}
      onclick={() => (clearOpen = true)}
    >
      {t('history.clear')}
    </Button>
  {/snippet}
</PageHeader>

{#if !app.settings.recordHistory}
  <div class="banner" in:fade>
    <span>{t('history.recordingOff')}</span>
    <Button
      size="sm"
      variant="subtle"
      onclick={() => updateSettings({ recordHistory: true }).catch(showError)}
    >
      {t('history.turnOn')}
    </Button>
  </div>
{/if}

<div class="toolbar">
  <TextInput
    label={t('history.search')}
    placeholder={t('history.search')}
    icon="search"
    type="search"
    clearable
    bind:value={query}
  />
  <Segmented
    label={t('history.status')}
    size="sm"
    bind:value={status}
    options={[
      { value: 'all', label: t('history.all') },
      { value: 'done', label: t('history.ok') },
      { value: 'problems', label: t('history.problems') },
    ]}
  />
</div>

{#if entries === null && loadError}
  <Empty icon="error" title={t('common.loadFailed')} body={loadError}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if entries === null}
  <p class="muted">{t('common.loading')}</p>
{:else if filtered.length === 0}
  <Empty
    icon="history"
    title={entries.length ? t('history.noMatches') : t('history.emptyTitle')}
    body={entries.length ? undefined : t('history.emptyBody')}
  />
{:else}
  {#each groups as group (group.day)}
    <h2 class="day">{group.day}</h2>
    <div class="rows">
      {#each group.items as entry (entry.id)}
        <article class="row" class:bad={entry.status !== 'done' || entry.files.failed > 0}>
          <div class="main">
            <span class="title truncate">{entry.title || t('common.untitled')}</span>
            <span class="meta">
              <!-- That it went well goes without saying. -->
              {#if entry.status !== 'done' || entry.files.failed}
                <span class="status">
                  {entry.files.failed && entry.files.done && entry.status !== 'cancelled'
                    ? t('status.partial')
                    : t(`status.${entry.status}`)}
                </span>
              {/if}
              {#if entry.creator}
                {@const url = pageUrls.creator(entry.creator.service, entry.creator.id)}
                <a
                  href={url}
                  onclick={(e) => {
                    e.preventDefault();
                    openLink(url);
                  }}
                  target="_blank"
                  rel="noreferrer"
                >
                  {entry.creator.name}
                </a>
              {/if}
              <span class="mono-num">{t('history.rowFiles', { count: entry.files.done })}</span>
              {#if entry.files.failed}
                <span class="fail mono-num">
                  {t('jobs.failed', { count: entry.files.failed })}
                </span>{/if}
              {#if entry.files.skipped}
                <span class="mono-num">
                  {t('jobs.skipped', { count: entry.files.skipped })}
                </span>{/if}
              <span class="mono-num">{fmt.bytes(entry.bytes)}</span>
              {#if entry.startedAt}<span class="mono-num">
                  {fmt.duration(entry.finishedAt - entry.startedAt)}
                </span>{/if}
            </span>
            {#if entry.errors.length}
              <details>
                <summary>{t('history.showErrors', { count: entry.errors.length })}</summary>
                <ul>
                  {#each entry.errors.map(describeFailure) as error, i (i)}
                    <li>{error}</li>
                  {/each}
                </ul>
              </details>
            {/if}
          </div>
          <div class="actions quiet">
            {#if entry.mode !== 'links' && entry.files.done + entry.files.skipped > 0}
              {@const saved = refOfPage(browseUrlOf(entry.creator, entry.refs))}
              {#if saved}
                <IconButton
                  icon="thumbnails"
                  label={t('library.show')}
                  onclick={() => openLibrary(saved.service, saved.creatorId, saved.postId)}
                />
              {/if}
            {/if}
            {#if browseUrlOf(entry.creator, entry.refs)}
              <IconButton
                icon="compass"
                label={t('common.openInBrowse')}
                onclick={() => openLink(browseUrlOf(entry.creator, entry.refs) as string)}
              />
            {/if}
            <IconButton
              icon="folderOpen"
              label={t('history.showFolder')}
              onclick={() => reveal(entry)}
            />
            <IconButton
              icon="retry"
              label={t('history.again')}
              disabled={!entry.refs.length}
              onclick={() => requeue(entry)}
            />
            <IconButton
              icon="trash"
              label={t('common.remove')}
              tipSide="left"
              onclick={() => (removing = entry)}
            />
          </div>
          <span class="time faint mono-num" data-tip={fmt.date(entry.finishedAt, true)}>
            {fmt.relative(entry.finishedAt)}
          </span>
        </article>
      {/each}
    </div>
  {/each}
  {#if filtered.length > limit}
    <div class="more">
      <Button variant="ghost" onclick={() => (limit += 100)}>
        {t('history.more', { count: filtered.length - limit })}
      </Button>
    </div>
  {/if}
{/if}

<Dialog
  open={removing !== null}
  title={t('history.removeTitle')}
  confirmLabel={t('common.remove')}
  danger
  onconfirm={remove}
  oncancel={() => (removing = null)}
>
  <p class="selectable">{removing?.title || t('common.untitled')}</p>
  <p>{t('history.removeBody')}</p>
</Dialog>

<Dialog
  open={clearOpen}
  title={t('history.clearTitle')}
  confirmLabel={t('history.clear')}
  danger
  busy={clearing}
  onconfirm={clearAll}
  oncancel={() => (clearOpen = forgetFiles = false)}
>
  <p>{t('history.clearBody')}</p>
  <Checkbox bind:checked={forgetFiles}>{t('history.forgetFiles')}</Checkbox>
</Dialog>

<style>
  .banner {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: -28px calc(-1 * var(--pad, 0px)) 26px;
    padding: 12px var(--pad, 0px);
    background: var(--warning);
    color: #1b0a02;
    font-weight: 700;
  }
  .banner span {
    flex: 1;
  }
  .toolbar {
    display: flex;
    gap: 12px;
    margin-bottom: 16px;
    align-items: center;
  }
  .toolbar > :global(.field) {
    flex: 1;
  }
  .toolbar > :global(.segmented) {
    width: 300px;
  }
  .day {
    margin: 34px 0 8px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .rows {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  .row {
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 12px var(--pad, 0px);
    transition: background-color var(--dur-fast) var(--ease);
    animation: pdl-fade-in var(--dur) var(--ease);
  }
  .row:hover {
    background: var(--bg-elev);
  }
  .status {
    color: var(--success);
    font-weight: 700;
  }
  .bad .status {
    color: var(--warning);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    overflow-wrap: anywhere;
    gap: 2px;
  }
  .title {
    font-size: var(--fs-lg);
    font-weight: 700;
  }
  .meta a {
    color: inherit;
  }
  .meta a:hover {
    color: var(--second);
  }
  .meta {
    color: var(--text-dim);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: 16px;
  }
  .fail {
    color: var(--danger);
  }
  details {
    font-size: var(--fs-sm);
    color: var(--text-dim);
    margin-top: 4px;
  }
  summary {
    cursor: default;
    color: var(--danger);
  }
  details ul {
    margin: 6px 0 0;
    padding-left: 16px;
    display: grid;
    gap: 2px;
  }
  .time {
    min-width: 118px;
    color: var(--text-dim);
    text-align: right;
    white-space: nowrap;
  }
  .actions {
    display: flex;
    gap: 2px;
  }
  .more {
    display: flex;
    justify-content: center;
    margin-top: 16px;
  }
  /* Phones: the time and the buttons on a line of their own. */
  @media (max-width: 760px) {
    /* The search gets the whole width, the status filter its own line. */
    .toolbar {
      flex-wrap: wrap;
    }
    .toolbar > :global(.field) {
      flex-basis: 100%;
    }
    .toolbar > :global(.segmented) {
      width: 100%;
    }
    .row {
      flex-wrap: wrap;
      gap: 6px 12px;
      padding-block: 12px;
    }
    .main {
      flex: 1 1 100%;
    }
    .time {
      min-width: 0;
    }
    .actions {
      order: 1;
      margin-left: auto;
    }
  }
</style>
