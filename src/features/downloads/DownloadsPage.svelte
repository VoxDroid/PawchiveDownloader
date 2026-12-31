<script lang="ts">
  import FailedHelp from './FailedHelp.svelte';
  import FilesDialog from './FilesDialog.svelte';
  import { describeError, describeUnshown } from '../../ui/state/errors';
  import { onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { slide } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { api, openUrl } from '../../lib/api';
  import { BIG_DOWNLOAD, SUPPORT_PROMPT_AFTER } from '../../lib/links';
  import { failureKind } from '../../lib/failures';
  import type { ItemView, JobAction, WhenDone } from '../../lib/types';
  import { saveTextFile, stamp } from '../../lib/files';
  import { pageUrls } from '../../lib/urls';
  import type { IconName } from '../../ui/icons';
  import { app, fmt, isAndroid, overallProgress, t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import JobCard from '../../ui/components/JobCard.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Select from '../../ui/components/Select.svelte';
  import SupportCard from '../../ui/components/SupportCard.svelte';
  import VirtualList from '../../ui/components/VirtualList.svelte';
  import { isPhone } from '../../ui/state/layout.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';

  type Filter = 'all' | 'active' | 'finished';
  let filter = $state<Filter>('all');
  let openId = $state<string | null>(null);
  let detail = $state<ItemView[] | null>(null);
  let itemFilter = $state<'all' | 'failed'>('all');
  // Why the open job's items could not be read, instead of "Loading" forever.
  let detailError = $state<string | null>(null);
  let exporting = $state(false);
  let clearing = $state(false);
  /** The link whose files are on show. */
  let filesOf = $state<{ jobId: string; itemId: string; label: string } | null>(null);
  /** The locked link or archive a password is typed for. */
  let locked = $state<{ jobId: string; itemId: string; archive: boolean } | null>(null);
  let remember = $state(false);
  let password = $state('');
  let wrong = $state<string | null>(null);
  let unlocking = $state(false);
  // Hundreds of jobs at once would make the page slow; the rest is one button away.
  let limit = $state(60);

  const isLive = (status: string) =>
    status === 'running' || status === 'queued' || status === 'resolving' || status === 'paused';
  // Live jobs in queue order (the order they run in), finished ones newest first.
  const jobs = $derived(
    app.jobs
      .map((job, order) => ({ job, order }))
      .filter(({ job: j }) =>
        filter === 'all' ? true : filter === 'active' ? isLive(j.status) : !isLive(j.status),
      )
      .sort(
        (a, b) =>
          Number(isLive(b.job.status)) - Number(isLive(a.job.status)) ||
          (isLive(a.job.status) ? a.order - b.order : b.job.createdAt - a.job.createdAt),
      )
      .map(({ job }) => job),
  );
  const totals = $derived(overallProgress(app.jobs));
  const finishedCount = $derived(app.jobs.filter((j) => !isLive(j.status)).length);
  const liveCount = $derived(app.jobs.filter((j) => isLive(j.status)).length);
  const anyRunning = $derived(
    app.jobs.some(
      (j) => j.status === 'running' || j.status === 'queued' || j.status === 'resolving',
    ),
  );
  const anyPaused = $derived(app.jobs.some((j) => j.status === 'paused'));
  const failedCount = $derived(app.jobs.reduce((n, j) => n + j.stats.failed, 0));
  const items = $derived(detail!.filter((i) => itemFilter === 'all' || i.status === 'failed'));

  /** Reads the open job's items; a failure shows only while nothing is shown yet. */
  async function loadItems(id: string) {
    try {
      const list = await api.jobItems(id);
      if (openId === id) {
        detail = list;
        detailError = null;
      }
    } catch (e) {
      if (openId === id && !detail) detailError = describeError(e);
    }
  }

  // Refresh the open job's items while it runs, or one of them is unpacked.
  $effect(() => {
    const id = openId;
    if (!id) return;
    void loadItems(id);
    const timer = setInterval(() => {
      const job = app.jobs.find((j) => j.id === id);
      if (job && (isLive(job.status) || detail?.some((i) => i.unpacking))) void loadItems(id);
    }, 700);
    return () => clearInterval(timer);
  });

  // One last refresh when the open job finishes.
  $effect(() => {
    const job = app.jobs.find((j) => j.id === openId);
    if (job && !isLive(job.status)) void loadItems(job.id);
  });

  function toggle(id: string) {
    detailError = null;
    if (openId === id) {
      openId = null;
      detail = null;
    } else {
      openId = id;
      detail = null;
      itemFilter = 'all';
    }
  }

  async function all(action: 'pause' | 'resume' | 'retry') {
    await api.jobsActionAll(action).catch((e) => toast(describeError(e), 'error'));
  }

  async function clearFinished() {
    clearing = true;
    try {
      await api.clearFinished();
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      clearing = false;
    }
  }

  function askPassword(jobId: string, itemId: string, archive = false) {
    [password, wrong, remember] = ['', null, false];
    locked = { jobId, itemId, archive };
  }

  async function unlock() {
    if (!locked || !password) return;
    unlocking = true;
    try {
      if (locked.archive) await unpack(locked.jobId, locked.itemId, password, remember);
      else await api.unlockItem(locked.jobId, locked.itemId, password);
      locked = null;
      password = '';
    } catch (e) {
      wrong = describeError(e);
    } finally {
      unlocking = false;
    }
  }

  /** Unpacks what is left packed; the list shows how far it is. */
  async function unpack(jobId: string, itemId: string, typed: string | null, keep: boolean) {
    await api.unpackItem(jobId, itemId, typed, keep);
    await loadItems(jobId);
  }

  const unpackAgain = (jobId: string, itemId: string) =>
    unpack(jobId, itemId, null, false).catch((e) => toast(describeError(e), 'error'));

  const stopUnpacking = (jobId: string, itemId: string) =>
    api.stopUnpacking(jobId, itemId).catch((e) => toast(describeError(e), 'error'));

  const needsPassword = (item: ItemView) =>
    item.left?.why === 'locked' || item.left?.why === 'wrongPassword';

  /** What an item says under its name. */
  function note(item: ItemView): string {
    if (item.skipReason) return t(`skip.${item.skipReason}`);
    if (item.left && !item.unpacking) {
      return t(`left.${item.left.why}`, { part: item.left.part ?? '' });
    }
    const files = item.files
      ? t('downloads.filesDone', { done: item.files.done, total: item.files.total })
      : '';
    return item.error ? [describeError(item.error), files].filter(Boolean).join(' / ') : files;
  }

  /** Writes every failed item (post link, file, error) to a text file. */
  async function exportFailed() {
    exporting = true;
    try {
      const lines: string[] = [];
      for (const job of app.jobs.filter((j) => j.stats.failed > 0)) {
        const items = await api.jobItems(job.id);
        for (const item of items.filter((i) => i.status === 'failed')) {
          // (A shared link downloaded by itself is of no post.)
          const post =
            item.service === 'link'
              ? item.link
              : pageUrls.post(item.service, item.creatorId, item.postId);
          lines.push([post, item.label, item.error ?? ''].join('\t'));
        }
      }
      if (!lines.length) return;
      const path = await saveTextFile(
        `pawchive-failed-${stamp()}.txt`,
        `${lines.join('\n')}\n`,
        t('downloads.exportFailed'),
      );
      if (path) toast(t('downloads.exportedFailed', { count: lines.length }), 'success');
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      exporting = false;
    }
  }

  function whenDone(action: WhenDone) {
    void api.setWhenDone(action).catch((e) => toast(describeError(e), 'error'));
  }

  async function act(jobId: string, action: JobAction) {
    await api.jobAction(jobId, action).catch((e) => toast(describeError(e), 'error'));
  }

  async function showFile(path: string | null) {
    if (!path) return;
    const lost = t('downloads.fileMissing');
    try {
      if (!(await api.revealPath(path))) toast(lost, 'warning');
    } catch (e) {
      toast(describeUnshown(e, lost), 'warning');
    }
  }

  async function openFolder(path: string) {
    await api.ensureDir(path).catch(() => undefined);
    await api
      .openPath(path)
      .catch((e) => toast(describeUnshown(e, t('history.folderMissing')), 'warning'));
  }

  // One line of thanks, below the list, after a download that was really big
  // for someone who has used the app a few times. Closed once, it stays away.
  const big = $derived(
    Math.max(
      0,
      ...app.jobs
        .filter((j) => j.status === 'done' && j.stats.done >= BIG_DOWNLOAD)
        .map((j) => j.stats.done),
    ),
  );
  let showSupport = $state(false);
  onMount(async () => {
    let dismissed: boolean;
    try {
      dismissed = localStorage.getItem('pdl.supportDismissed') === '1';
    } catch {
      dismissed = false;
    }
    const counts = await api.counts().catch(() => ({ history: 0 }));
    showSupport = !dismissed && counts.history >= SUPPORT_PROMPT_AFTER;
  });
  function dismissSupport() {
    showSupport = false;
    try {
      localStorage.setItem('pdl.supportDismissed', '1');
    } catch {
      // ignore
    }
  }

  const ITEM_ICON: Record<ItemView['status'], IconName> = {
    pending: 'clock',
    active: 'download',
    done: 'success',
    failed: 'error',
    skipped: 'skip',
    cancelled: 'close',
  };

  const facts = $derived(
    totals.active > 0
      ? [
          { value: String(totals.active), label: t('downloads.statActive') },
          { value: `${Math.round(totals.ratio * 100)}%`, label: t('downloads.statProgress') },
          ...(totals.speed > 0 ? [{ value: `${fmt.bytes(totals.speed)}/s`, label: '' }] : []),
          { value: String(finishedCount), label: t('downloads.statFinished') },
        ]
      : undefined,
  );
</script>

<PageHeader title={t('nav.downloads')} {facts}>
  {#snippet actions()}
    {#if anyRunning}<Button icon="pause" onclick={() => all('pause')}>
        {t('downloads.pauseAll')}
      </Button>{/if}
    {#if anyPaused}<Button icon="play" onclick={() => all('resume')}>
        {t('downloads.resumeAll')}
      </Button>{/if}
    {#if failedCount}<Button icon="retry" onclick={() => all('retry')}>
        {t('downloads.retryFailed', { count: failedCount })}
      </Button>{/if}
  {/snippet}
</PageHeader>

<div class="toolbar">
  <Segmented
    label={t('downloads.filter')}
    size="sm"
    bind:value={filter}
    options={[
      { value: 'all', label: t('downloads.filterAll') },
      { value: 'active', label: t('downloads.filterActive') },
      { value: 'finished', label: t('downloads.filterFinished') },
    ]}
  />
  <!-- Quitting, sleeping or shutting down afterwards is for computers. -->
  {#if !isAndroid()}
    <label class="when-done">
      <span>{t('whenDone.label')}</span>
      <Select
        label={t('whenDone.label')}
        value={app.queue.whenDone}
        onchange={whenDone}
        options={[
          { value: 'nothing', label: t('whenDone.nothing') },
          { value: 'quit', label: t('whenDone.quit') },
          // A Linux without systemd cannot do either.
          ...(app.info?.powerControl === false
            ? []
            : [
                { value: 'sleep' as const, label: t('whenDone.sleep') },
                { value: 'shutdown' as const, label: t('whenDone.shutdown') },
              ]),
        ]}
      />
    </label>
  {/if}
</div>

{#if jobs.length === 0}
  <Empty icon="queue" title={t('downloads.emptyTitle')} body={t('downloads.emptyBody')}>
    <Button variant="primary" icon="compass" onclick={() => go('browse')}>
      {t('downloads.browse')}
    </Button>
  </Empty>
{:else}
  <div class="list">
    {#each jobs.slice(0, limit) as job (job.id)}
      <div animate:flip={{ duration: 260, easing: cubicOut }}>
        <JobCard {job} onopen={() => toggle(job.id)}>
          {#snippet tools()}
            <div class="details-toggle">
              <span class="job-tools quiet">
                <!-- On a phone these come with the files: no room for more signs. -->
                {#if isLive(job.status) && liveCount > 1 && (!isPhone() || openId === job.id)}
                  <IconButton
                    size="sm"
                    icon="toTop"
                    label={t('downloads.toTop')}
                    onclick={() => act(job.id, 'top')}
                  />
                  <IconButton
                    size="sm"
                    icon="arrowUp"
                    label={t('downloads.moveUp')}
                    onclick={() => act(job.id, 'up')}
                  />
                  <IconButton
                    size="sm"
                    icon="arrowDown"
                    label={t('downloads.moveDown')}
                    onclick={() => act(job.id, 'down')}
                  />
                {/if}
                {#if isLive(job.status)}
                  <IconButton
                    size="sm"
                    icon="folderOpen"
                    label={t('downloads.openFolder')}
                    tipSide="left"
                    onclick={() => openFolder(job.folder)}
                  />
                {/if}
              </span>
              <!-- Once it is over, where it went is what there is to do. -->
              {#if !isLive(job.status)}
                <Button size="sm" variant="ghost" onclick={() => openFolder(job.folder)}>
                  {t('downloads.openFolder')}
                </Button>
              {/if}
              <Button
                size="sm"
                variant="ghost"
                iconRight={openId === job.id ? 'chevronUp' : 'chevronDown'}
                onclick={() => toggle(job.id)}
              >
                {openId === job.id
                  ? t('downloads.hideItems')
                  : t('downloads.showItems', { count: job.stats.total })}
              </Button>
              {#if job.finishedAt}<span class="faint">{fmt.relative(job.finishedAt)}</span>{/if}
            </div>
          {/snippet}
          {#snippet details()}
            {#if openId === job.id}
              <div class="details" transition:slide={{ duration: 220 }}>
                {#if !detail && detailError}
                  <div class="pad load-error">
                    <span class="muted">{detailError}</span>
                    <Button
                      size="sm"
                      variant="ghost"
                      icon="retry"
                      onclick={() => loadItems(job.id)}
                    >
                      {t('common.retry')}
                    </Button>
                  </div>
                {:else if !detail}
                  <p class="muted pad">{t('common.loading')}</p>
                {:else}
                  <FailedHelp items={detail} onretry={() => act(job.id, 'retry')} />
                  <div class="item-tools">
                    <Segmented
                      label={t('downloads.filter')}
                      size="sm"
                      bind:value={itemFilter}
                      options={[
                        { value: 'all', label: t('downloads.itemsAll') },
                        { value: 'failed', label: t('downloads.itemsFailed') },
                      ]}
                    />
                  </div>
                  <div
                    class="items"
                    style={`height:${Math.min(440, Math.max(1, items.length) * 48)}px`}
                  >
                    <VirtualList {items} rowHeight={48} key={(i) => i.id}>
                      {#snippet row(item)}
                        <div class="item {item.status}" class:packed={item.left && !item.unpacking}>
                          <Icon name={ITEM_ICON[item.status]} />
                          <div class="item-main">
                            <span class="truncate" data-tip={item.path}>{item.label}</span>
                            {#if note(item)}
                              <span class="item-note truncate" data-tip={note(item)}>
                                {note(item)}
                              </span>
                            {/if}
                          </div>
                          {#if (item.status === 'active' || item.unpacking) && item.totalBytes > 0}
                            <span
                              class="item-bar"
                              style={`--p:${Math.min(1, item.bytes / item.totalBytes)}`}
                            >
                              <span></span>
                            </span>
                          {/if}
                          <span class="mono-num faint">
                            {item.bytes > 0
                              ? (item.status === 'active' || item.unpacking) && item.totalBytes > 0
                                ? `${fmt.bytes(item.bytes)} / ${fmt.bytes(item.totalBytes)}`
                                : fmt.bytes(item.bytes)
                              : ''}
                          </span>
                          {#if item.building}<span class="tag building">
                              {t('downloads.building')}
                            </span>{/if}
                          {#if item.unpacking}
                            <span class="tag building">{t('downloads.unpacking')}</span>
                            <IconButton
                              size="sm"
                              icon="stop"
                              label={t('downloads.stopUnpacking')}
                              tipSide="left"
                              onclick={() => stopUnpacking(job.id, item.id)}
                            />
                          {:else if needsPassword(item)}
                            <IconButton
                              size="sm"
                              icon="lock"
                              label={t('downloads.enterPassword')}
                              tipSide="left"
                              onclick={() => askPassword(job.id, item.id, true)}
                            />
                          {:else if item.left}
                            <IconButton
                              size="sm"
                              icon="archive"
                              label={t('downloads.unpack')}
                              tipSide="left"
                              onclick={() => unpackAgain(job.id, item.id)}
                            />
                          {/if}
                          {#if item.fallback}<span
                              class="tag"
                              data-tip={t('downloads.fallbackHint')}
                            >
                              {t('file.preview')}
                            </span>{/if}
                          {#if item.files}
                            <IconButton
                              size="sm"
                              icon="list"
                              label={t('downloads.files')}
                              tipSide="left"
                              onclick={() =>
                                (filesOf = { jobId: job.id, itemId: item.id, label: item.label })}
                            />
                          {/if}
                          {#if item.status === 'failed' && failureKind(item.error ?? '') === 'password'}
                            <IconButton
                              size="sm"
                              icon="lock"
                              label={t('downloads.enterPassword')}
                              tipSide="left"
                              onclick={() => askPassword(job.id, item.id)}
                            />
                          {/if}
                          {#if item.kind === 'browser' || item.skipReason === 'browser'}
                            <IconButton
                              size="sm"
                              icon="external"
                              label={t('link.openBrowser')}
                              tipSide="left"
                              onclick={() => openUrl(item.link!)}
                            />
                          {:else if item.status === 'done'}
                            <IconButton
                              size="sm"
                              icon="folderOpen"
                              label={t('downloads.showInFolder')}
                              tipSide="left"
                              onclick={() => showFile(item.target)}
                            />
                          {:else if item.status === 'failed' || item.status === 'cancelled'}
                            <IconButton
                              size="sm"
                              icon="retry"
                              label={t('common.retry')}
                              tipSide="left"
                              onclick={() =>
                                api
                                  .retryItem(job.id, item.id)
                                  .catch((e) => toast(describeError(e), 'error'))}
                            />
                          {/if}
                        </div>
                      {/snippet}
                      {#snippet empty()}
                        <p class="muted pad">{t('downloads.noItems')}</p>
                      {/snippet}
                    </VirtualList>
                  </div>
                {/if}
              </div>
            {/if}
          {/snippet}
        </JobCard>
      </div>
    {/each}
  </div>
  <div class="after">
    {#if jobs.length > limit}
      <Button variant="ghost" onclick={() => (limit += 100)}>
        {t('history.more', { count: jobs.length - limit })}
      </Button>
    {/if}
    {#if failedCount}
      <Button variant="ghost" icon="export" loading={exporting} onclick={exportFailed}>
        {t('downloads.exportFailed')}
      </Button>
    {/if}
    {#if finishedCount}
      <Button variant="ghost" icon="trash" loading={clearing} onclick={clearFinished}>
        {t('downloads.clearFinished')}
      </Button>
    {/if}
  </div>
{/if}

<FilesDialog of={filesOf} onclose={() => (filesOf = null)} />

<Dialog
  open={locked !== null}
  title={t('downloads.enterPassword')}
  confirmLabel={t(locked?.archive ? 'downloads.unpackConfirm' : 'share.unlock')}
  busy={unlocking}
  onconfirm={unlock}
  oncancel={() => (locked = null)}
>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void unlock();
    }}
  >
    <TextInput
      type="password"
      label={t('post.password')}
      placeholder={t('post.password')}
      focus
      bind:value={password}
    />
  </form>
  {#if wrong}<p class="wrong" role="alert">{wrong}</p>{/if}
  {#if locked?.archive}
    <p><Checkbox bind:checked={remember}>{t('downloads.rememberPassword')}</Checkbox></p>
    <p class="muted">{t('downloads.passwordSaved')}</p>
  {:else}
    <p>{t('share.passwordKept')}</p>
  {/if}
</Dialog>

{#if showSupport && big}
  <div class="support"><SupportCard files={big} ondismiss={dismissSupport} /></div>
{/if}

<style>
  .after {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 24px;
    margin-top: 12px;
  }
  .when-done {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    margin-left: auto;
    font-size: var(--fs-sm);
  }
  .support {
    margin-top: 20px;
  }
  .toolbar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px 16px;
    margin-bottom: 14px;
  }
  .toolbar :global(.segmented) {
    width: 320px;
  }
  @media (max-width: 760px) {
    .toolbar :global(.segmented) {
      width: 100%;
    }
  }
  .list {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 20px;
  }
  :global([data-dense='on']) .list {
    gap: 2px;
  }
  .details-toggle {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    max-width: 100%;
    gap: 4px 12px;
  }
  .details {
    display: grid;
    gap: 12px;
  }
  .item-tools :global(.segmented) {
    min-width: 220px;
  }
  .items {
    overflow: hidden;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 100%;
    padding: 0;
  }
  .item > :global(.icon) {
    color: var(--text-faint);
  }
  .done > :global(.icon) {
    color: var(--success);
  }
  .failed > :global(.icon) {
    color: var(--danger);
  }
  .active > :global(.icon) {
    color: var(--accent-strong);
  }
  .item-main {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.3;
  }
  .item-note {
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .failed .item-note {
    color: var(--danger);
  }
  .packed .item-note {
    color: var(--warning);
  }
  .wrong {
    color: var(--danger);
  }
  .load-error {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .pad {
    padding: 12px;
  }
  .job-tools {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  /* Phones: the first words stand under the title. */
  @media (max-width: 760px) {
    .job-tools:not(:has(*)) + :global(.btn) {
      margin-left: -16px;
    }
  }
  .job-tools .faint {
    margin-left: 8px;
  }
  .item-bar {
    width: 90px;
    height: 6px;
    background: var(--bg-elev-3);
    overflow: hidden;
    flex: none;
  }
  .item-bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    transform-origin: left;
    transform: scaleX(var(--p));
    transition: transform 600ms var(--ease-out);
  }
  .tag.building {
    color: var(--accent-strong);
    animation: pdl-pulse 1.4s var(--ease) infinite;
  }
  .tag {
    color: var(--warning);
    font-size: var(--fs-sm);
    font-weight: 700;
  }
</style>
