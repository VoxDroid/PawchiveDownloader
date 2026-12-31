<script lang="ts">
  import { describeError } from '../../ui/state/errors';
  import { flip } from 'svelte/animate';
  import { slide } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { api } from '../../lib/api';
  import { openTextFile, stamp } from '../../lib/files';
  import type { WatchEntry } from '../../lib/types';
  import { pageUrls, serviceLabel, watchKey, withTag } from '../../lib/urls';
  import { openLink } from '../../ui/state/router.svelte';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { exportText } from '../../ui/state/save';
  import { toast } from '../../ui/state/toasts.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Switch from '../../ui/components/Switch.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import WatchOptionsDialog from './WatchOptionsDialog.svelte';
  import { confirmLarge } from '../../ui/state/largeJob.svelte';

  let entries = $state<WatchEntry[] | null>(null);
  let checking = $state<string | null>(null);
  let checkingAll = $state(false);
  let link = $state('');
  let adding = $state(false);
  let importing = $state(false);
  // Creators whose new posts are being queued, so a second click waits.
  let queueing = $state(new Set<string>());
  let loadError = $state<string | null>(null);
  let expanded = $state<string | null>(null);
  let optionsFor = $state<WatchEntry | null>(null);
  /** Asked before it is removed, with its filters and settings. */
  let removing = $state<WatchEntry | null>(null);
  const title = (e: WatchEntry) => withTag(e.name, e.tag);
  const pageOf = (e: WatchEntry) => pageUrls.creator(e.service, e.creatorId, e.channel ?? e.tag);
  const customized = (e: WatchEntry) => Object.values(e.options ?? {}).some(Boolean);

  const sorted = $derived(
    [...entries!].sort(
      (a, b) => b.newPosts.length - a.newPosts.length || title(a).localeCompare(title(b)),
    ),
  );
  let query = $state('');
  let onlyNew = $state(false);
  const withNew = $derived(sorted.filter((e) => e.newPosts.length).length);
  const shown = $derived.by(() => {
    const word = query.trim().toLowerCase();
    return sorted.filter(
      (e) =>
        (!onlyNew || e.newPosts.length > 0) &&
        (!word || `${title(e)} ${serviceLabel(e.service)}`.toLowerCase().includes(word)),
    );
  });
  const interval = $derived(app.settings.watchIntervalMinutes);

  // Hundreds of creators are not all drawn at once: more as the end comes
  // into view.
  const BATCH = 50;
  let limit = $state(BATCH);
  const drawn = $derived(shown.slice(0, limit));
  function nearEnd(node: HTMLElement) {
    const io = new IntersectionObserver(
      (seen) => {
        if (seen.some((e) => e.isIntersecting)) limit += BATCH;
      },
      { root: node.closest('main'), rootMargin: '600px' },
    );
    io.observe(node);
    return { destroy: () => io.disconnect() };
  }

  // Everything new of the creators listed, at once. What is asked about is
  // what was there to see.
  const waiting = $derived(shown.filter((e) => e.newPosts.length));
  const waitingPosts = $derived(waiting.reduce((n, e) => n + e.newPosts.length, 0));
  let asking = $state<{
    what: 'download' | 'seen';
    seen: Record<string, string[]>;
    posts: number;
    creators: number;
  } | null>(null);
  let working = $state(false);

  function askAll(what: 'download' | 'seen') {
    asking = {
      what,
      seen: Object.fromEntries(waiting.map((e) => [e.key, e.newPosts.map((p) => p.id)])),
      posts: waitingPosts,
      creators: waiting.length,
    };
  }

  async function doAll({ what, seen }: NonNullable<typeof asking>) {
    asking = null;
    working = true;
    try {
      if (what === 'seen') await api.markWatchSeenAll(seen);
      else {
        const count = await api.queueWatchAll(seen);
        if (count) toast(t('toast.queuedPosts', { count }), 'success');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
    working = false;
    await load();
  }

  // New posts picked by hand, of the creator whose list is open.
  let picked = $state(new Set<string>());
  function expand(key: string) {
    expanded = expanded === key ? null : key;
    picked = new Set();
  }
  const pickedOf = (entry: WatchEntry) =>
    entry.newPosts.filter((p) => picked.has(p.id)).map((p) => p.id);
  function pick(id: string, on: boolean) {
    const next = new Set(picked);
    if (on) next.add(id);
    else next.delete(id);
    picked = next;
  }

  async function downloadPicked(entry: WatchEntry) {
    const ids = pickedOf(entry);
    queueing = new Set([...queueing, entry.key]);
    try {
      const result = await api.queueWatchNew(entry.key, ids);
      if (result) toast(t('toast.queuedPosts', { count: ids.length }), 'success');
      picked = new Set();
    } catch (e) {
      toast(t('toast.queueFailed', { error: describeError(e) }), 'error');
    } finally {
      queueing = new Set([...queueing].filter((k) => k !== entry.key));
    }
    await load();
  }

  async function dismissPicked(entry: WatchEntry) {
    try {
      await api.markWatchSeen(entry.key, pickedOf(entry));
      picked = new Set();
      await load();
    } catch (e) {
      showError(e);
    }
  }

  async function remove(entry: WatchEntry) {
    removing = null;
    try {
      await api.removeWatch([entry.key]);
      toast(t('watch.removed', { name: title(entry) }), 'info');
      await load();
    } catch (e) {
      showError(e);
    }
  }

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

  /**
   * Watches every creator linked in the text (post links count for their
   * creator), and of a link to a tag only that. Gives how many are new; null
   * when none could be looked up, which it says itself. And the links that
   * could not be.
   */
  async function addLinks(text: string): Promise<{ added: number | null; left: string[] }> {
    const links = await api.parseLinks(text);
    const creators = new Map<
      string,
      { service: string; creatorId: string; tag: string | null; url: string }
    >();
    // Creators already followed are not looked up again: an import of a
    // long list would otherwise ask the site for every one of them.
    const watched = new Set((entries ?? []).map((e) => e.key));
    for (const { ref, url } of links) {
      if (ref.kind !== 'creator' && ref.kind !== 'post') continue;
      const { service, creatorId } = ref;
      const tag = (ref.kind === 'creator' && ref.tag) || null;
      const key = watchKey(service, creatorId, tag);
      if (!watched.has(key)) creators.set(key, { service, creatorId, tag, url });
    }
    const failed: unknown[] = [];
    const left: string[] = [];
    let added = 0;
    for (const { service, creatorId, tag, url } of creators.values()) {
      try {
        const { creator } = await api.getCreator(service, creatorId);
        // (A link has the id of a Discord channel, the list its name.)
        const followed = creator.channels?.find((c) => c.id === tag)?.name ?? tag;
        if (await api.addWatch(service, creatorId, creator.name, followed)) added += 1;
      } catch (e) {
        failed.push(e);
        left.push(url);
      }
    }
    if (failed.length) {
      const error = describeError(failed[0]);
      toast(t('links.notAdded', { count: failed.length, error }), 'warning');
    }
    return { added: added || !failed.length ? added : null, left };
  }

  // Runs once on open, then whenever new posts are found or the browser
  // extension changes the list.
  $effect(() => {
    void app.watchNew;
    void app.listsChanged;
    void load();
  });

  async function check(key?: string) {
    // One at a time, but one creator can be looked at while all are: a check
    // of all can take long while downloads run.
    if (checking !== null || (!key && checkingAll)) return;
    if (key) checking = key;
    else checkingAll = true;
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
      if (key) checking = null;
      else checkingAll = false;
    }
  }

  async function add() {
    if (adding || !link.trim()) return;
    adding = true;
    const asked = link;
    try {
      const { added, left } = await addLinks(asked);
      if (added) {
        toast(t('watch.addedCount', { count: added }), 'success');
        // (What was typed since, and what did not go in, stays.)
        if (link === asked) link = left.join(' ');
        await load();
      } else if (added === 0) toast(t('watch.addInvalid'), 'warning');
    } catch (e) {
      showError(e);
    } finally {
      adding = false;
    }
  }

  async function downloadNew(entry: WatchEntry) {
    // Taken at once: a second press while the question shows does nothing.
    queueing = new Set([...queueing, entry.key]);
    if (!(await confirmLarge({ posts: entry.newPosts.length }))) {
      queueing = new Set([...queueing].filter((k) => k !== entry.key));
      return;
    }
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
    importing = true;
    try {
      let text: string | null = null;
      try {
        text = await openTextFile(t('common.import'));
      } catch (e) {
        toast(describeError(e), 'error');
      }
      if (!text) return;
      const { added } = await addLinks(text);
      // (None at all: what is wrong with the links was said.)
      if (added !== null)
        toast(t('watch.addedCount', { count: added }), added ? 'success' : 'info');
      await load();
    } finally {
      importing = false;
    }
  }

  const showError = (e: unknown) => toast(describeError(e), 'error');

  function exportList() {
    void exportText(
      `pawchive-watchlist-${stamp()}.txt`,
      `${entries!.map((e) => pageOf(e)).join('\n')}\n`,
    );
  }
</script>

<PageHeader title={t('nav.watchlist')}>
  {#snippet actions()}
    <Button icon="import" loading={importing} onclick={importList}>{t('common.import')}</Button>
    <Button icon="export" disabled={!entries?.length} onclick={exportList}>
      {t('common.export')}
    </Button>
    <Button
      variant="primary"
      icon="sync"
      loading={checkingAll || app.watchChecking}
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
    onkeydown={(e) => e.key === 'Enter' && !e.isComposing && add()}
  />
  <Button icon="plus" loading={adding} disabled={!link.trim()} onclick={add}>
    {t('watch.add')}
  </Button>
</div>
<p class="schedule faint">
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
  <!-- A long list needs a way to one creator in it. -->
  {#if entries.length > 8}
    <div class="look-up">
      <TextInput
        label={t('watch.search')}
        placeholder={t('watch.search')}
        icon="search"
        type="search"
        clearable
        bind:value={query}
      />
      <Chip
        label={t('watch.onlyNew')}
        count={withNew}
        active={onlyNew}
        onclick={() => (onlyNew = !onlyNew)}
      />
    </div>
    {#if !shown.length}<Empty compact icon="filter" title={t('library.noMatch')} />{/if}
  {/if}
  {#if waitingPosts}
    <div class="all-new">
      <span class="mono-num">
        {t('watch.newInAll', { count: waitingPosts })}
      </span>
      <Button
        variant="primary"
        icon="download"
        loading={working}
        onclick={() => askAll('download')}
      >
        {t('watch.downloadAllNew')}
      </Button>
      <Button icon="check" disabled={working} onclick={() => askAll('seen')}>
        {t('watch.markAllSeen')}
      </Button>
    </div>
  {/if}
  <div class="grid">
    {#each drawn as entry (entry.key)}
      <article
        class="card"
        class:fresh={entry.newPosts.length > 0}
        animate:flip={{ duration: 260, easing: cubicOut }}
      >
        <Avatar
          src={pageUrls.icon(entry.service, entry.creatorId)}
          name={entry.name}
          size={92}
          radius="12px"
        />
        <div class="who">
          <a
            class="name truncate"
            href={pageOf(entry)}
            onclick={(e) => {
              e.preventDefault();
              openLink(pageOf(entry));
            }}
          >
            {title(entry)}
          </a>
          <span class="faint checked">
            {serviceLabel(entry.service)},
            {entry.lastCheckedAt
              ? t('watch.checked', { time: fmt.relative(entry.lastCheckedAt) })
              : t('watch.neverChecked')}
          </span>
          {#if entry.error}<p class="error">{describeError(entry.error)}</p>{/if}

          {#if entry.newPosts.length}
            <button type="button" class="expander mono-num" onclick={() => expand(entry.key)}>
              {t('watch.newCount', { count: entry.newPosts.length })}, {expanded === entry.key
                ? t('watch.hidePosts')
                : t('watch.showPosts')}
            </button>
          {/if}
        </div>
        <div class="bottom">
          <div class="actions quiet">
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
              onclick={() => openLink(pageOf(entry))}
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
              onclick={() => (removing = entry)}
            />
          </div>
          {#if entry.newPosts.length}
            <Button
              variant="primary"
              icon="download"
              loading={queueing.has(entry.key)}
              onclick={() => downloadNew(entry)}
            >
              {t('watch.downloadNew', { count: entry.newPosts.length })}
            </Button>
          {/if}
          <label class="auto" data-tip={t('watch.auto')}>
            <Switch
              label={t('watch.auto')}
              checked={entry.autoDownload}
              onchange={(on) => api.setWatchAuto(entry.key, on).catch(showError).finally(load)}
            />
            <span>{t('watch.autoShort')}</span>
          </label>
        </div>
        {#if expanded === entry.key}
          {@const some = pickedOf(entry)}
          <div class="picks" transition:slide={{ duration: 200 }}>
            <div class="pick-bar">
              <Button
                size="sm"
                variant="ghost"
                onclick={() =>
                  (picked = new Set(
                    some.length === entry.newPosts.length ? [] : entry.newPosts.map((p) => p.id),
                  ))}
              >
                {some.length === entry.newPosts.length
                  ? t('common.selectNone')
                  : t('common.selectAll')}
              </Button>
              <Button
                size="sm"
                icon="download"
                disabled={!some.length || queueing.has(entry.key)}
                onclick={() => downloadPicked(entry)}
              >
                {t('selection.download', { count: some.length })}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                icon="check"
                disabled={!some.length}
                onclick={() => dismissPicked(entry)}
              >
                {t('watch.seenPicked')}
              </Button>
            </div>
            <ul class="posts">
              {#each entry.newPosts as post, i (`${post.id}:${i}`)}
                <li>
                  <Checkbox
                    checked={picked.has(post.id)}
                    label={t('watch.pick', { title: post.title || post.id })}
                    onchange={(on) => pick(post.id, on)}
                  />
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
          </div>
        {/if}
      </article>
    {/each}
  </div>
  {#if shown.length > limit}
    <!-- Made anew after every batch: still in view, it brings the next. -->
    {#key limit}
      <div class="rest" use:nearEnd>
        <Button size="sm" icon="plus" onclick={() => (limit += BATCH)}>
          {t('watch.showMore', { count: shown.length - limit })}
        </Button>
      </div>
    {/key}
  {/if}
{/if}

<Dialog
  open={asking !== null}
  title={asking?.what === 'seen'
    ? t('watch.markAllTitle', { count: asking.posts })
    : t('watch.downloadAllTitle', { count: Number(asking?.posts) })}
  confirmLabel={asking?.what === 'seen' ? t('watch.markAllSeen') : t('watch.downloadAllNew')}
  onconfirm={() => doAll(asking!)}
  oncancel={() => (asking = null)}
>
  <p>{t('watch.allFrom', { count: Number(asking?.creators) })}</p>
  <p>{asking?.what === 'seen' ? t('watch.markAllBody') : t('watch.downloadAllBody')}</p>
</Dialog>

<WatchOptionsDialog
  entry={optionsFor}
  onchanged={load}
  onclose={(saved) => {
    optionsFor = null;
    if (saved) void load();
  }}
/>

<Dialog
  open={removing !== null}
  title={t('watch.removeTitle', { name: withTag(String(removing?.name), removing?.tag) })}
  confirmLabel={t('common.remove')}
  danger
  onconfirm={() => remove(removing!)}
  oncancel={() => (removing = null)}
>
  <p>{t('watch.removeBody')}</p>
</Dialog>

<style>
  .add {
    display: flex;
    gap: 8px;
  }
  .add > :global(.field) {
    flex: 1;
  }
  .schedule {
    margin: 12px 0 36px;
    color: var(--text-dim);
  }
  .look-up {
    display: flex;
    align-items: center;
    gap: 18px;
    margin-bottom: 18px;
  }
  .look-up > :global(.field) {
    flex: 1;
    max-width: 420px;
  }
  :global([data-dense='on']) .grid {
    gap: 2px;
  }
  :global([data-dense='on']) .card {
    min-height: 60px;
  }
  :global([data-dense='on']) .card :global(.avatar) {
    --size: 60px !important;
  }
  :global([data-dense='on']) .who {
    padding: 4px 0;
  }
  :global([data-dense='on']) .name {
    font-size: 17px;
  }
  .grid {
    display: grid;
    gap: 10px;
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  /* One creator a line: who it is, what is new, what can be done. */
  .card {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: 4px 24px;
    align-items: start;
    padding: 0 var(--pad, 0px);
    min-height: 92px;
  }
  .card:hover {
    background: var(--bg-elev);
  }
  .who {
    display: grid;
    gap: 2px;
    min-width: 0;
    align-self: center;
    justify-items: start;
    padding: 10px 0;
  }
  .name {
    max-width: 100%;
    font-size: 22px;
    font-weight: 800;
    letter-spacing: -0.02em;
    color: var(--text);
  }
  .checked {
    max-width: 100%;
    color: var(--text-dim);
  }
  .error {
    overflow-wrap: anywhere;
    color: var(--warning);
  }
  .expander {
    padding: 4px 0;
    border: 0;
    background: none;
    color: var(--second);
    font-weight: 700;
  }
  .expander:hover {
    color: var(--text);
  }
  .picks {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    grid-column: 2 / -1;
    padding: 0 0 16px;
    min-width: 0;
  }
  .pick-bar,
  .all-new {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 16px;
  }
  .all-new {
    margin-bottom: 18px;
  }
  .all-new > span {
    font-weight: 700;
  }
  .rest {
    display: flex;
    justify-content: center;
    padding: 18px 0;
  }
  .posts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
    max-height: 260px;
    overflow-y: auto;
  }
  .posts li {
    display: flex;
    align-items: center;
    gap: 16px;
    min-width: 0;
  }
  .posts li > :global(.checkbox) {
    flex: none;
    padding: 4px;
  }
  .posts a {
    flex: 1;
    min-width: 0;
  }
  .posts a + span {
    flex: none;
    white-space: nowrap;
  }
  .bottom {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    align-self: center;
    gap: 8px 24px;
    padding: 12px 0;
  }
  .auto {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .actions {
    display: flex;
    gap: 2px;
  }
  /* Something to download takes more of the line than is left. */
  @media (max-width: 1500px) {
    .fresh {
      grid-template-columns: auto minmax(0, 1fr);
      padding-bottom: 14px;
    }
    .fresh > .bottom {
      grid-column: 2 / -1;
      flex-direction: row-reverse;
      justify-content: flex-end;
      padding: 0;
    }
  }
  /* No room beside: what can be done goes under who it is. */
  @media (max-width: 1179px) {
    .card {
      grid-template-columns: auto minmax(0, 1fr);
      padding-bottom: 14px;
    }
    .bottom {
      grid-column: 2 / -1;
      flex-wrap: wrap-reverse;
      padding: 0;
    }
    /* The switch comes first, under the name: the buttons beside it only show
       under the mouse. */
    .auto {
      order: -1;
    }
    .bottom:has(.quiet) .actions {
      margin-left: -10px;
    }
  }
  @media (max-width: 480px) {
    .card > .bottom,
    .picks {
      grid-column: 1 / -1;
    }
    .actions {
      flex-wrap: wrap;
    }
    /* Two channels of one server can begin alike. */
    .name {
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
</style>
