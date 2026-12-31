<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { JobAction, JobSummary } from '../../lib/types';
  import { api } from '../../lib/api';
  import { timeLeft } from '../../lib/eta';
  import { describeError } from '../state/errors';
  import { filesDone, fmt, t } from '../state/app.svelte';
  import { toast } from '../state/toasts.svelte';
  import { openLibrary, openLink } from '../state/router.svelte';
  import { refOfPage } from '../../lib/urls';
  import IconButton from './IconButton.svelte';
  import Progress from './Progress.svelte';
  import { confirmLarge } from '../state/largeJob.svelte';

  interface Props {
    job: JobSummary;
    /** What can be done with it, at the end of its last line. */
    tools: Snippet;
    details: Snippet;
    onopen: () => void;
  }

  let { job, tools, details, onopen }: Props = $props();

  const s = $derived(job.stats);
  const finished = $derived(
    job.status === 'done' || job.status === 'failed' || job.status === 'cancelled',
  );
  // Finished items plus how far the running ones are, so the bar moves
  // during big files instead of jumping when each one completes.
  const progress = $derived(s.total ? Math.min(1, filesDone(job) / s.total) : 0);
  // Some files saved, some not: a warning rather than a plain failure.
  const partial = $derived(
    (job.status === 'done' || job.status === 'failed') && s.failed > 0 && s.done > 0,
  );
  const tone = $derived(
    partial || job.status === 'paused'
      ? 'warning'
      : job.status === 'failed'
        ? 'danger'
        : job.status === 'done'
          ? 'success'
          : job.status === 'cancelled'
            ? 'muted'
            : 'accent',
  );
  const statusLabel = $derived(partial ? t('status.partial') : t(`status.${job.status}`));
  const left = $derived(timeLeft(job));

  // Files skipped because they were downloaded before and are still there.
  const already = $derived(s.already ?? 0);
  // Links only a web browser can open, listed in the items.
  const browser = $derived(s.browser ?? 0);
  const otherSkipped = $derived(Math.max(0, s.skipped - already - browser));
  // Nothing new came of it: say why, and offer to fetch them anyway.
  const nothingNew = $derived(
    finished && already > 0 && otherSkipped === 0 && s.done === 0 && s.failed === 0,
  );

  /** Whose files it saved, when they are of one creator. */
  const saved = $derived(
    finished && job.mode !== 'links' && s.done + already > 0 ? refOfPage(job.browseUrl) : null,
  );

  async function act(action: JobAction) {
    if (action === 'redownload') {
      const { total: files, totalBytes: bytes } = job.stats;
      if (!(await confirmLarge({ posts: job.postCount, files, bytes }))) return;
    }
    try {
      await api.jobAction(job.id, action);
    } catch (error) {
      toast(describeError(error), 'error');
    }
  }
</script>

<article class={`job ${tone}`} class:finished>
  <div class="head">
    <div class="titles">
      <button type="button" class="title truncate link" onclick={onopen}>
        {job.title || t('common.untitled')}
      </button>
      <span class="sub truncate">
        <span class="status">{statusLabel}</span>
        {#if job.subtitle}<span class="dot">/</span> {job.subtitle}{/if}
        {#if job.mode === 'zip'}<span class="dot">/</span> ZIP{/if}
        {#if job.mode === 'cbz'}<span class="dot">/</span> CBZ{/if}
        {#if job.mode === 'links'}<span class="dot">/</span> {t('options.linkList')}{/if}
      </span>
    </div>
    {#if !finished && s.total > 0}
      <span class="percent mono-num">{`${Math.round(progress * 100)}%`}</span>
    {/if}
    <div class="actions">
      {#if saved}
        <IconButton
          size="sm"
          icon="thumbnails"
          label={t('library.show')}
          onclick={() => openLibrary(saved.service, saved.creatorId, saved.postId)}
        />
      {/if}
      {#if job.browseUrl}
        <IconButton
          size="sm"
          icon="compass"
          label={t('common.openInBrowse')}
          onclick={() => openLink(job.browseUrl as string)}
        />
      {/if}
      {#if job.status === 'running' || job.status === 'queued' || job.status === 'resolving'}
        <IconButton size="sm" icon="pause" label={t('common.pause')} onclick={() => act('pause')} />
      {/if}
      {#if job.status === 'paused'}
        <IconButton
          size="sm"
          icon="play"
          label={t('common.resume')}
          onclick={() => act('resume')}
        />
      {/if}
      {#if !finished}
        <IconButton
          size="sm"
          icon="stop"
          label={t('common.cancel')}
          onclick={() => act('cancel')}
        />
      {/if}
      {#if finished && (s.failed > 0 || s.cancelled > 0 || job.status === 'failed' || job.lookupLeft)}
        <IconButton size="sm" icon="retry" label={t('common.retry')} onclick={() => act('retry')} />
      {/if}
      {#if finished}
        <IconButton
          size="sm"
          icon="close"
          label={t('common.remove')}
          tipSide="left"
          onclick={() => act('remove')}
        />
      {/if}
    </div>
  </div>

  <Progress
    value={progress}
    indeterminate={job.status === 'resolving' && s.total === 0}
    {tone}
    height={8}
    label={job.title}
  />

  <div class="under">
    <div class="meta mono-num">
      {#if job.status === 'resolving' && job.scan && s.total === 0}
        <span>
          {t('jobs.scanning', {
            pages: job.scan.pages,
            posts: t('library.posts', { count: job.scan.posts }),
          })}
        </span>
      {:else}
        <!-- Why nothing was downloaded, with a way to fetch it anyway. -->
        <span>
          {nothingNew
            ? t('jobs.nothingNew', { count: already })
            : t('jobs.progress', { done: s.done, total: s.total })}
        </span>
        {#if job.status === 'resolving' && job.scan}<span class="scan">
            {t('jobs.stillScanning', { posts: job.scan.posts })}
          </span>{/if}
        {#if s.failed}<span class="bad">{t('jobs.failed', { count: s.failed })}</span>{/if}
        {#if already && !nothingNew}<span class="already" data-tip={t('jobs.alreadyHint')}>
            {t('jobs.already', { count: already })}
          </span>{/if}
        {#if otherSkipped}<span>{t('jobs.skipped', { count: otherSkipped })}</span>{/if}
        {#if s.packed}<span class="packed">{t('jobs.packed', { count: s.packed })}</span>{/if}
        {#if browser}<span class="browser">{t('jobs.browser', { count: browser })}</span>{/if}
        {#if s.bytes > 0}<span>{fmt.bytes(s.bytes)}</span>{/if}
        {#if (job.status === 'running' || job.status === 'resolving') && job.speed > 0}<span
            class="speed"
          >
            {fmt.bytes(job.speed)}/s
          </span>{/if}
        {#if left}<span>
            {t(left.rough ? 'jobs.about' : 'jobs.eta', { time: fmt.duration(left.ms) })}
          </span>{/if}
        {#if job.current.length && job.status === 'running'}
          <span class="current truncate" data-tip={job.current.join('\n')}>{job.current[0]}</span>
          {#if job.current.length > 1}
            <span data-tip={job.current.join('\n')}>+{job.current.length - 1}</span>
          {/if}
        {/if}
      {/if}
      {#if finished && already > 0}
        <button
          class="again"
          data-tip={nothingNew ? undefined : t('jobs.someAlready', { count: already })}
          onclick={() => act('redownload')}
        >
          {t('jobs.downloadAgain')}
        </button>
      {/if}
    </div>
    {@render tools()}
  </div>
  {#if job.error && job.error !== 'nothing-found'}
    <p class="error">{describeError(job.error)}</p>
  {:else if job.error === 'nothing-found'}
    <p class="error">{t('error.nothingFound')}</p>
  {/if}
  {@render details()}
</article>

<style>
  .job {
    --tone: var(--second, var(--accent));
    display: grid;
    gap: 12px;
    padding: 20px 0 14px;
    animation: pdl-rise var(--dur-slow) var(--ease-out);
  }
  .success {
    --tone: var(--success);
  }
  .warning {
    --tone: var(--warning);
  }
  .danger {
    --tone: var(--danger);
  }
  .muted {
    --tone: var(--text-faint);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .titles {
    display: grid;
    min-width: 0;
    flex: 1;
  }
  .title {
    font-weight: 700;
    font-size: 20px;
    letter-spacing: -0.02em;
    color: var(--text);
    text-align: left;
  }
  .link {
    border: 0;
    background: transparent;
    padding: 0;
  }
  .link:hover {
    color: var(--second);
  }
  /* How far it is, readable from across the room. */
  .percent {
    font-size: 34px;
    font-weight: 800;
    letter-spacing: -0.04em;
    line-height: 1;
  }
  .sub {
    color: var(--text-dim);
  }
  .status {
    color: var(--tone);
    font-weight: 600;
  }
  .dot {
    color: var(--text-dim);
  }
  .actions {
    display: flex;
    gap: 2px;
    flex: none;
  }
  .meta {
    flex: 1 1 300px;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 4px 20px;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .bad {
    color: var(--danger);
  }
  .packed {
    color: var(--warning);
    font-weight: 700;
  }
  .scan {
    color: var(--text-faint);
  }
  .speed {
    color: var(--text);
    font-weight: 700;
  }
  .error {
    color: var(--danger);
    word-break: break-word;
  }
  .current {
    max-width: 320px;
  }
  .under {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 4px 24px;
    min-height: 38px;
  }
  .already {
    color: var(--success);
  }
  .browser {
    color: var(--warning);
  }
  .again {
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    font-weight: 700;
  }
  .again:hover {
    color: var(--second);
  }
  /* Many downloads in view. */
  :global([data-dense='on']) .job {
    gap: 6px;
    padding: 12px 0 6px;
  }
  :global([data-dense='on']) .titles {
    display: flex;
    align-items: baseline;
    gap: 18px;
  }
  :global([data-dense='on']) .title {
    font-size: 16px;
  }
  :global([data-dense='on']) .percent {
    font-size: 22px;
  }
  /* Phones: the status and creator wrap instead of losing their end. */
  @media (max-width: 760px) {
    .title {
      white-space: normal;
      line-height: 1.25;
    }
    .sub {
      white-space: normal;
    }
  }
  /* Where it would be squeezed, a running one's title has the whole width. */
  @media (max-width: 560px) {
    .job:not(.finished) .head {
      flex-wrap: wrap;
    }
    .job:not(.finished) .titles {
      flex-basis: 100%;
    }
    .actions {
      margin-left: auto;
    }
  }
</style>
