<script lang="ts">
  import { serviceLabel } from '../../lib/urls';
  import { describeError } from '../../ui/state/errors';
  import { flip } from 'svelte/animate';
  import { slide } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { api } from '../../lib/api';
  import { openTextFile, saveTextFile, stamp } from '../../lib/files';
  import type { WatchEntry } from '../../lib/types';
  import { pageUrls } from '../../lib/urls';
  import { openLink } from '../../ui/state/router.svelte';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Switch from '../../ui/components/Switch.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import WatchOptionsDialog from './WatchOptionsDialog.svelte';

  let entries = $state<WatchEntry[] | null>(null);
  let checking = $state<string | null>(null);
  let link = $state('');
  let adding = $state(false);
  let importing = $state(false);
  // Creators whose new posts are being queued, so a second click waits.
  let queueing = $state(new Set<string>());
  let loadError = $state<string | null>(null);
  let expanded = $state<string | null>(null);
  let optionsFor = $state<WatchEntry | null>(null);
  const customized = (e: WatchEntry) =>
    Boolean(e.options?.downloadDir || e.options?.mode || e.options?.filter);

  const sorted = $derived(
    [...(entries ?? [])].sort(
      (a, b) => b.newPosts.length - a.newPosts.length || a.name.localeCompare(b.name),
    ),
  );
  const interval = $derived(app.settings.watchIntervalMinutes);

  async function load() {
    try {
      entries = await api.listWatch();
      loadError = null;
    } catch (e) {
      // The first read shows an error state; later ones keep the list shown.
      if (entries === null) loadError = describeError(e);
      else toast(describeError(e), 'error');
    }
  }

  /** Watches every creator linked in the text (post links count for their creator). */
  async function addLinks(text: string): Promise<number> {
    const links = await api.parseLinks(text).catch(() => []);
    const creators = new Map<string, { service: string; creatorId: string }>();
    // Creators already followed are not looked up again: an import of a
    // long list would otherwise ask the site for every one of them.
    const watched = new Set((entries ?? []).map((e) => e.key));
    for (const { ref } of links) {
      if (
        (ref.kind === 'creator' || ref.kind === 'post') &&
        !watched.has(`${ref.service}:${ref.creatorId}`)
      )
        creators.set(`${ref.service}:${ref.creatorId}`, {
          service: ref.service,
          creatorId: ref.creatorId,
        });
    }
    let added = 0;
    for (const { service, creatorId } of creators.values()) {
      const name = await api
        .getCreator(service, creatorId)
        .then((v) => v.creator.name)
        .catch(() => creatorId);
      if (await api.addWatch(service, creatorId, name).catch(() => false)) added += 1;
    }
    return added;
  }

  // Runs once on open, then whenever new posts are found.
  $effect(() => {
    void app.watchNew;
    void load();
  });

  async function check(key?: string) {
    if (checking !== null) return;
    checking = key ?? 'all';
    try {
      const { found, failed } = await api.checkWatch(key ? [key] : undefined);
      if (found > 0) toast(t('watch.foundNew', { count: found }), 'success');
      // Offline every check fails: that is not "nothing new".
      if (failed > 0) toast(t('watch.checkFailed', { count: failed }), 'warning');
      else if (found === 0) toast(t('watch.nothingNew'), 'info');
      await load();
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      checking = null;
    }
  }

  async function add() {
    if (adding || !link.trim()) return;
    adding = true;
    try {
      const added = await addLinks(link);
      if (added) {
        toast(t('watch.addedCount', { count: added }), 'success');
        link = '';
        await load();
      } else toast(t('watch.addInvalid'), 'warning');
    } finally {
      adding = false;
    }
  }

  async function downloadNew(entry: WatchEntry) {
    if (queueing.has(entry.key)) return;
    queueing = new Set([...queueing, entry.key]);
    try {
      const result = await api.queueWatchNew(entry.key);
      if (result) toast(t('toast.queuedPosts', { count: entry.newPosts.length }), 'success');
    } catch (e) {
      toast(t('toast.queueFailed', { error: describeError(e) }), 'error');
    } finally {
      queueing = new Set([...queueing].filter((k) => k !== entry.key));
    }
    await load();
  }

  async function importList() {
    if (importing) return;
    importing = true;
    try {
      let text: string | null = null;
      try {
        text = await openTextFile(t('common.import'));
      } catch (e) {
        toast(describeError(e), 'error');
      }
      if (!text) return;
      const added = await addLinks(text);
      toast(t('watch.addedCount', { count: added }), added ? 'success' : 'info');
      await load();
    } finally {
      importing = false;
    }
  }

  const showError = (e: unknown) => toast(describeError(e), 'error');

  function exportList() {
    void saveTextFile(
      `pawchive-watchlist-${stamp()}.txt`,
      `${(entries ?? []).map((e) => pageUrls.creator(e.service, e.creatorId)).join('\n')}\n`,
      t('common.export'),
    );
  }
</script>

<PageHeader title={t('nav.watchlist')} description={t('watch.description')}>
  {#snippet actions()}
    <Button icon="import" loading={importing} onclick={importList}>{t('common.import')}</Button>
    <Button icon="export" disabled={!entries?.length} onclick={exportList}>
      {t('common.export')}
    </Button>
    <Button
      variant="primary"
      icon="sync"
      loading={checking === 'all'}
      disabled={!entries?.length}
      onclick={() => check()}
    >
      {t('watch.checkAll')}
    </Button>
  {/snippet}
</PageHeader>

<div class="add">
  <TextInput
    label={t('watch.addLabel')}
    placeholder="https://pawchive.pw/patreon/user/..., https://kemono.cr/..."
    icon="link"
    type="url"
    bind:value={link}
    onkeydown={(e) => e.key === 'Enter' && add()}
  />
  <Button icon="plus" loading={adding} disabled={!link.trim()} onclick={add}>
    {t('watch.add')}
  </Button>
</div>
<p class="schedule faint">
  <Icon name="clock" />
  {interval > 0
    ? t('watch.schedule', { interval: t(`interval.${interval}`) })
    : t('watch.scheduleOff')}
</p>

{#if entries === null && loadError}
  <Empty icon="error" title={t('common.loadFailed')} body={loadError}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if entries === null}
  <p class="muted">{t('common.loading')}</p>
{:else if entries.length === 0}
  <Empty icon="eye" title={t('watch.emptyTitle')} body={t('watch.emptyBody')} />
{:else}
  <div class="grid">
    {#each sorted as entry (entry.key)}
      <article
        class="card"
        class:fresh={entry.newPosts.length > 0}
        animate:flip={{ duration: 260, easing: cubicOut }}
      >
        <div class="top">
          <Avatar
            src={pageUrls.icon(entry.service, entry.creatorId)}
            name={entry.name}
            size={42}
            radius="12px"
          />
          <div class="who">
            <a
              class="name truncate"
              href={pageUrls.creator(entry.service, entry.creatorId)}
              onclick={(e) => {
                e.preventDefault();
                openLink(pageUrls.creator(entry.service, entry.creatorId));
              }}
            >
              {entry.name}
            </a>
            <span class="faint truncate checked">
              {serviceLabel(entry.service)}<span class="sep">/</span>{entry.lastCheckedAt
                ? t('watch.checked', { time: fmt.relative(entry.lastCheckedAt) })
                : t('watch.neverChecked')}
            </span>
          </div>
          {#if entry.newPosts.length}<span class="new mono-num">
              {t('watch.newCount', { count: entry.newPosts.length })}
            </span>{/if}
        </div>
        {#if entry.error}<p class="error">
            <Icon name="warning" />{describeError(entry.error)}
          </p>{/if}

        {#if entry.newPosts.length}
          <button
            type="button"
            class="expander"
            onclick={() => (expanded = expanded === entry.key ? null : entry.key)}
          >
            <Icon name={expanded === entry.key ? 'chevronUp' : 'chevronDown'} />
            {expanded === entry.key ? t('watch.hidePosts') : t('watch.showPosts')}
          </button>
          {#if expanded === entry.key}
            <ul class="posts" transition:slide={{ duration: 200 }}>
              {#each entry.newPosts as post, i (`${post.id}:${i}`)}
                <li>
                  <a
                    class="truncate"
                    href={pageUrls.post(entry.service, entry.creatorId, post.id)}
                    onclick={(e) => {
                      e.preventDefault();
                      openLink(pageUrls.post(entry.service, entry.creatorId, post.id));
                    }}
                  >
                    {post.title || post.id}
                  </a>
                  <span class="faint mono-num">{fmt.date(post.published)}</span>
                </li>
              {/each}
            </ul>
          {/if}
        {/if}

        <div class="bottom">
          <label class="auto">
            <Switch
              label={t('watch.auto')}
              checked={entry.autoDownload}
              onchange={(on) => api.setWatchAuto(entry.key, on).catch(showError).finally(load)}
            />
            <span>{t('watch.auto')}</span>
          </label>
          <div class="actions">
            {#if entry.newPosts.length}
              <IconButton
                icon="check"
                label={t('watch.markSeen')}
                onclick={() => api.markWatchSeen(entry.key).then(load).catch(showError)}
              />
            {/if}
            <IconButton
              icon="compass"
              label={t('common.openInBrowse')}
              onclick={() => openLink(pageUrls.creator(entry.service, entry.creatorId))}
            />
            <IconButton
              icon="filter"
              active={customized(entry)}
              label={t('watch.options')}
              onclick={() => (optionsFor = entry)}
            />
            <IconButton
              icon="sync"
              label={t('watch.checkNow')}
              disabled={checking !== null}
              onclick={() => check(entry.key)}
            />
            <IconButton
              icon="trash"
              label={t('common.remove')}
              tipSide="left"
              onclick={() => api.removeWatch([entry.key]).then(load).catch(showError)}
            />
          </div>
        </div>
        {#if entry.newPosts.length}
          <Button
            variant="primary"
            icon="download"
            block
            loading={queueing.has(entry.key)}
            onclick={() => downloadNew(entry)}
          >
            {t('watch.downloadNew', { count: entry.newPosts.length })}
          </Button>
        {/if}
      </article>
    {/each}
  </div>
{/if}

<WatchOptionsDialog
  entry={optionsFor}
  onclose={(saved) => {
    optionsFor = null;
    if (saved) void load();
  }}
/>

<style>
  .add {
    display: flex;
    gap: 8px;
  }
  .add > :global(.field) {
    flex: 1;
  }
  .schedule {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-xs);
    margin: 8px 2px 20px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(300px, 100%), 1fr));
    gap: 12px;
  }
  .card {
    display: grid;
    /* One column as wide as the card: long titles shorten, nothing spills. */
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    gap: 12px;
    align-content: start;
    padding: 14px;
    border-radius: var(--radius-lg);
    background: var(--bg-elev);
    border: 1px solid var(--border);
    transition: border-color var(--dur) var(--ease);
  }
  .card:hover {
    border-color: var(--border-strong);
  }
  .fresh {
    border-color: color-mix(in srgb, var(--success) 40%, transparent);
    background: linear-gradient(
      180deg,
      color-mix(in srgb, var(--success) 6%, var(--bg-elev)),
      var(--bg-elev)
    );
  }
  .top {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .who {
    flex: 1;
    display: grid;
    min-width: 0;
  }
  .name {
    font-weight: 700;
    color: var(--text);
  }
  .who span {
    font-size: var(--fs-xs);
  }
  .sep {
    margin: 0 6px;
  }
  .new {
    flex: none;
    padding: 2px 9px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--success) 18%, transparent);
    color: var(--success);
    font-size: var(--fs-xs);
    font-weight: 700;
    white-space: nowrap;
  }
  .error {
    display: flex;
    gap: 6px;
    font-size: var(--fs-xs);
    color: var(--warning);
  }
  .expander {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 0;
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    font-weight: 600;
    padding: 0;
    justify-self: start;
  }
  .expander:hover {
    color: var(--text);
  }
  .posts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 4px;
    max-height: 200px;
    overflow-y: auto;
    font-size: var(--fs-sm);
  }
  .posts li {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 10px;
    min-width: 0;
  }
  .posts a {
    flex: 1;
    min-width: 0;
  }
  .posts span {
    flex: none;
    font-size: var(--fs-xs);
    white-space: nowrap;
  }
  .bottom {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .auto {
    display: flex;
    align-items: center;
    gap: 8px;
    /* The buttons move to their own line before the label wraps. */
    flex: 1 1 230px;
    min-width: 0;
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }
  .actions {
    display: flex;
    flex: none;
    gap: 2px;
    margin-left: auto;
  }
  /* Phones: the details wrap instead of losing their end. */
  @media (max-width: 760px) {
    .checked {
      white-space: normal;
    }
  }
</style>
