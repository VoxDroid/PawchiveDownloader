<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText } from '../../lib/api';
  import { pageUrls, serviceLabel } from '../../lib/urls';
  import type { LibraryCheck, LibraryStats } from '../../lib/types';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { go, openLibrary, openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import Button from '../../ui/components/Button.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Numbers from '../../ui/components/Numbers.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { confirmLarge } from '../../ui/state/largeJob.svelte';

  let stats = $state<LibraryStats | null>(null);
  let report = $state<LibraryCheck | null>(null);
  let checking = $state(false);
  let repairing = $state(false);
  let hovered = $state<number | null>(null);
  let loadError = $state<string | null>(null);

  // A failed read shows why and a retry instead of spinning forever.
  async function load() {
    loadError = null;
    try {
      stats = await api.libraryStats();
    } catch (e) {
      loadError = describeError(e);
    }
  }
  onMount(() => void load());

  // These are read only once the figures are there.
  const peak = $derived(Math.max(1, ...stats!.months.map((m) => m.bytes)));
  const kinds = $derived(
    Object.entries(stats!.categories)
      .filter(([, n]) => n > 0)
      .sort((a, b) => b[1] - a[1]),
  );
  const kindPeak = $derived(Math.max(1, ...kinds.map(([, n]) => n)));
  const monthLabel = (month: string, length: 'short' | 'narrow' = 'short') => {
    const [y, m] = month.split('-').map(Number);
    return new Date(y!, m! - 1, 1).toLocaleDateString(app.locale.replace('_', '-'), {
      month: length,
    });
  };

  async function check() {
    checking = true;
    try {
      report = await api.checkLibrary();
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      checking = false;
    }
  }

  /** The folders that cannot be reached, for saying so. */
  const away = $derived(report?.unreachable?.join(', ') ?? '');
  /** What is asked to be confirmed: forgetting, or downloading again. */
  let asked = $state<'forget' | 'again' | null>(null);
  /** How many files the question is about. */
  let files = $state(0);
  // Forgetting asks first; downloading again only while a folder is away, as
  // the files may well still be in it.
  const ask = (redownload: boolean) => {
    if (redownload && !away) void repair(true);
    else {
      files = report!.missingFiles;
      asked = redownload ? 'again' : 'forget';
    }
  };

  async function repair(redownload: boolean) {
    asked = null;
    const posts = report!.posts;
    const files = posts.reduce((n, p) => n + p.count, 0);
    repairing = true;
    if (redownload && !(await confirmLarge({ posts: posts.length, files }))) {
      repairing = false;
      return;
    }
    try {
      const jobId = await api.repairLibrary(report!.posts, redownload);
      toast(
        redownload ? t('library.requeued') : t('library.forgotten'),
        'success',
        jobId ? { action: { label: t('nav.downloads'), run: () => go('downloads') } } : {},
      );
      report = null;
      stats = await api.libraryStats();
    } catch (e) {
      toast(describeError(e), 'error');
      // The list is out of date: it is checked anew.
      if (errorText(e) === 'files-back') report = null;
    } finally {
      repairing = false;
    }
  }

  const postUrl = (key: string) => {
    const [service = '', creator = '', post = ''] = key.split(':');
    return pageUrls.post(service, creator, post);
  };
</script>

<PageHeader title={t('nav.stats')} />

{#if loadError && !stats}
  <Empty icon="error" title={t('common.loadFailed')} body={loadError}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if !stats}
  <div class="loading"><Spinner /></div>
{:else}
  <Numbers
    items={[
      { value: fmt.number(stats.files), label: t('stats.filesOf', { count: stats.files }) },
      { value: fmt.bytes(stats.bytes), label: t('stats.size') },
      { value: fmt.number(stats.posts), label: t('stats.postsOf', { count: stats.posts }) },
      {
        value: fmt.number(stats.creators),
        label: t('stats.creatorsOf', { count: stats.creators }),
      },
      {
        value: fmt.number(stats.downloads),
        label: t('stats.downloadsOf', { count: stats.downloads }),
      },
    ]}
  />
  {#if stats.firstAt}
    <p class="since">{`${t('stats.since')} ${fmt.date(stats.firstAt)}`}</p>
  {/if}

  {#if stats.downloads === 0}
    <Empty icon="database" title={t('stats.emptyTitle')} body={t('stats.emptyBody')} />
  {:else}
    <section class="card">
      <h3>{t('stats.byMonth')}</h3>
      <div class="chart" role="img" aria-label={t('stats.byMonth')}>
        {#each stats.months as m, i (m.month)}
          <div
            class="col"
            role="presentation"
            onmouseenter={() => (hovered = i)}
            onmouseleave={() => (hovered = null)}
          >
            {#if hovered === i}
              <span
                class="tip mono-num"
                class:first={i < 2}
                class:last={i > 1 && i >= stats.months.length - 2}
              >
                <strong>{monthLabel(m.month)} {m.month.slice(0, 4)}</strong>
                {fmt.bytes(m.bytes)}, {t('stats.filesCount', { count: m.files })}
              </span>
            {/if}
            <span
              class="bar"
              class:zero={m.bytes === 0}
              style:height="{Math.max(m.bytes ? 2 : 0, (m.bytes / peak) * 100)}%"
            ></span>
            <span class="axis">
              <span class="name">{monthLabel(m.month)}</span>
              <span class="letter" aria-hidden="true">{monthLabel(m.month, 'narrow')}</span>
            </span>
          </div>
        {/each}
      </div>
      <details class="table">
        <summary>{t('stats.showTable')}</summary>
        <table>
          <thead>
            <tr>
              <th>{t('stats.month')}</th><th>{t('stats.files')}</th><th>{t('stats.size')}</th>
            </tr>
          </thead>
          <tbody>
            {#each stats.months as m (m.month)}
              <tr>
                <td>{m.month}</td>
                <td class="mono-num">{fmt.number(m.files)}</td>
                <td class="mono-num">{fmt.bytes(m.bytes)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </details>
    </section>

    <div class="two">
      <section class="card">
        <h3>{t('stats.topCreators')}</h3>
        <ol class="rank">
          {#each stats.topCreators as c (`${c.service}:${c.id}`)}
            <li>
              <button onclick={() => openLink(pageUrls.creator(c.service, c.id))}>
                <span class="name truncate">{c.name}</span>
                <span class="faint">{serviceLabel(c.service)}</span>
                <span class="mono-num right">{fmt.bytes(c.bytes)}</span>
                <span class="mono-num faint">{t('stats.filesCount', { count: c.files })}</span>
              </button>
              <IconButton
                icon="thumbnails"
                label={t('library.show')}
                tipSide="left"
                onclick={() => openLibrary(c.service, c.id)}
              />
            </li>
          {/each}
        </ol>
      </section>
      <section class="card">
        <h3>{t('stats.byKind')}</h3>
        <ul class="kinds">
          {#each kinds as [kind, n] (kind)}
            <li>
              <span class="kind">{t(`category.${kind}` as never)}</span>
              <span class="track"><span style:width="{(n / kindPeak) * 100}%"></span></span>
              <span class="mono-num">{fmt.number(n)}</span>
            </li>
          {/each}
        </ul>
        <p class="faint note">{t('stats.knownFiles', { count: stats.knownFiles })}</p>
      </section>
    </div>
  {/if}

  <section class="card">
    <div class="check-head">
      <div>
        <h3>{t('library.checkTitle')}</h3>
        <p class="faint">{t('library.checkBody')}</p>
      </div>
      <Button icon="fileCheck" loading={checking} onclick={check}>{t('library.check')}</Button>
    </div>
    {#if report}
      {#if report.missingFiles === 0}
        <p class="ok">
          <Icon name="checkCircle" />{t('library.allThere', { count: report.checked })}
        </p>
      {:else}
        <p class="warn">
          <Icon name="warning" />{t('library.missing', {
            count: report.missingFiles,
            posts: t('library.posts', { count: report.posts.length }),
          })}
        </p>
        {#if away}
          <p class="warn away" role="alert">
            <Icon name="warning" />
            <span>
              <strong class="selectable">{t('library.unreachable', { folders: away })}</strong>
              {t('library.unreachableHint')}
            </span>
          </p>
        {/if}
        <ul class="missing">
          {#each report.posts.slice(0, 50) as p (p.post)}
            <li>
              <button
                class="truncate"
                data-tip={p.example}
                onclick={() => openLink(postUrl(p.post))}
              >
                {p.example}
              </button>
              <span class="faint mono-num">{p.count}</span>
            </li>
          {/each}
        </ul>
        <div class="actions">
          <Button variant="primary" icon="download" loading={repairing} onclick={() => ask(true)}>
            {t('library.redownload')}
          </Button>
          <Button variant="ghost" disabled={repairing} onclick={() => ask(false)}>
            {t('library.forget')}
          </Button>
        </div>
      {/if}
    {/if}
  </section>
{/if}

<Dialog
  open={asked !== null}
  title={asked === 'again'
    ? t('library.againAwayTitle')
    : t('library.forgetMissingTitle', { count: files })}
  confirmLabel={asked === 'again' ? t('library.redownload') : t('library.forget')}
  danger
  onconfirm={() => repair(asked === 'again')}
  oncancel={() => (asked = null)}
>
  {#if away}
    <p class="away">{t('library.unreachable', { folders: away })}</p>
    <p>{t('library.awayBody')}</p>
  {/if}
  <p>{asked === 'again' ? t('library.againAwayBody') : t('library.forgetMissingBody')}</p>
</Dialog>

<style>
  .loading {
    display: grid;
    place-items: center;
    padding: 60px 0;
  }
  .since {
    margin: -16px 0 0;
    color: var(--text-dim);
  }
  .card {
    margin-top: 48px;
  }
  .card h3 {
    margin: 0 0 18px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .chart {
    display: grid;
    grid-template-columns: repeat(12, 1fr);
    gap: 3px;
    height: 250px;
    padding: 34px 0 30px;
  }
  .col {
    position: relative;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    align-items: center;
    height: 100%;
    cursor: default;
  }
  .bar {
    width: 100%;
    background: var(--accent);
    transition: background-color var(--dur-fast) linear;
  }
  .col:hover .bar {
    background: var(--second);
  }
  .axis {
    position: absolute;
    inset: auto 0 -28px;
    text-align: center;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  /* A phone has room for their first letters. */
  .letter,
  :global(.phone) .axis .name {
    display: none;
  }
  :global(.phone) .axis .letter {
    display: inline;
  }
  .tip {
    position: absolute;
    bottom: 8px;
    z-index: 2;
    display: grid;
    gap: 2px;
    padding: 8px 12px;
    background: var(--text);
    color: var(--bg);
    font-size: var(--fs-sm);
    white-space: nowrap;
    pointer-events: none;
  }
  /* (Those of the outer months stay in the window.) */
  .tip.first {
    left: 0;
  }
  .tip.last {
    right: 0;
  }
  .table {
    margin-top: 12px;
    font-size: var(--fs-sm);
  }
  .table summary {
    cursor: default;
    color: var(--text-dim);
  }
  .table table {
    margin-top: 8px;
    border-collapse: collapse;
  }
  .table th,
  .table td {
    padding: 3px 16px 3px 0;
    text-align: left;
  }
  .two {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(380px, 100%), 1fr));
    gap: 0 64px;
  }
  .rank {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 2px;
  }
  .rank li {
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .rank li > button {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: 1fr auto auto auto;
    gap: 16px;
    align-items: center;
    padding: 9px 12px;
    margin-left: -12px;
    border: 0;
    background: transparent;
    color: var(--text);
    text-align: left;
  }
  .rank li > button:hover {
    background: var(--bg-elev);
  }
  .name {
    font-weight: 700;
  }
  .kinds {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 8px;
  }
  .kinds li {
    display: grid;
    grid-template-columns: 110px 1fr 70px;
    gap: 14px;
    align-items: center;
  }
  .kinds .mono-num {
    text-align: right;
  }
  .track {
    height: 22px;
    background: var(--bg-elev);
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .note {
    margin: 16px 0 0;
    color: var(--text-dim);
  }
  /* The button drops below the text when there is no room beside it. */
  .check-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px 16px;
  }
  .check-head > div {
    flex: 1 1 240px;
  }
  .check-head p {
    margin: -8px 0 0;
    color: var(--text-dim);
    max-width: 640px;
  }
  .ok,
  .warn {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 12px 0 0;
    font-size: var(--fs-sm);
  }
  .ok :global(.icon) {
    color: var(--success);
  }
  .warn :global(.icon) {
    color: var(--warning);
    flex: none;
  }
  .away {
    align-items: flex-start;
    overflow-wrap: anywhere;
  }
  .missing {
    margin: 10px 0 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 2px;
    max-height: 220px;
    overflow: auto;
  }
  .missing li {
    display: flex;
    gap: 10px;
    align-items: center;
  }
  .missing button {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--text-dim);
    text-align: left;
    font: inherit;
    padding: 2px 0;
  }
  .missing button:hover {
    color: var(--text);
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }
</style>
