<script lang="ts">
  /** The downloads along the bottom of every page (the Power layout). */
  import { flip } from 'svelte/animate';
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { timeLeft } from '../../lib/eta';
  import { keep, kept } from '../../lib/remember';
  import type { JobSummary } from '../../lib/types';
  import { app, fmt, isFinished, overallProgress, t } from '../state/app.svelte';
  import { describeError } from '../state/errors';
  import { go } from '../state/router.svelte';
  import { toast } from '../state/toasts.svelte';
  import { spring } from '../motion';
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';

  let folded = $state(kept('pdl.queueFolded', false));
  const totals = $derived(overallProgress(app.jobs));
  // Those still to do in their order, then the latest finished ones.
  const jobs = $derived(
    [
      ...app.jobs.filter((j) => !isFinished(j)),
      ...app.jobs.filter(isFinished).sort((a, b) => b.createdAt - a.createdAt),
    ].slice(0, 12),
  );
  const running = $derived(app.jobs.some((j) => j.status === 'running' || j.status === 'queued'));
  const paused = $derived(app.jobs.some((j) => j.status === 'paused'));

  const done = (j: JobSummary) =>
    j.stats.done + j.stats.failed + j.stats.skipped + (j.stats.partial ?? 0);
  const ratio = (j: JobSummary) =>
    j.stats.total ? done(j) / j.stats.total : j.status === 'done' ? 1 : 0;

  function act(run: Promise<void>) {
    run.catch((e) => toast(describeError(e), 'error'));
  }
</script>

<section
  class="queue"
  class:folded
  aria-label={t('layout.downloadList')}
  transition:slide={{ duration: 320, easing: spring }}
>
  <header>
    <button class="title" onclick={() => go('downloads')}>{t('layout.downloadList')}</button>
    <span class="speed mono-num">
      {totals.speed > 0 ? `${fmt.bytes(totals.speed)}/s` : t('queue.idle')}
    </span>
    <button class="fact" onclick={() => go('settings', 'downloads')}>
      {app.settings.speedLimitKbps
        ? t('queue.limit', { speed: `${fmt.bytes(app.settings.speedLimitKbps * 1024)}/s` })
        : t('queue.noLimit')}
    </button>
    <button class="fact" onclick={() => go('settings', 'network')}>
      {t(`queue.proxy.${app.settings.proxy.mode}`)}
    </button>
    <span class="gap"></span>
    {#each [['pause', running], ['resume', paused]] as const as [action, can] (action)}
      {#if can}
        <Button
          size="sm"
          variant="ghost"
          icon={action === 'pause' ? 'pause' : 'play'}
          onclick={() => act(api.jobsActionAll(action))}
        >
          {t(`downloads.${action}All`)}
        </Button>
      {/if}
    {/each}
    <IconButton
      size="sm"
      icon={folded ? 'chevronUp' : 'chevronDown'}
      label={t(folded ? 'queue.unfold' : 'queue.fold')}
      tipSide="left"
      onclick={() => keep('pdl.queueFolded', (folded = !folded))}
    />
  </header>
  <div class="rows" hidden={folded}>
    {#each jobs as job (job.id)}
      {@const left = timeLeft(job)}
      <div class="row" animate:flip={{ duration: 320, easing: spring }}>
        <span class="truncate" title={job.title}>{job.title || t('common.untitled')}</span>
        <span class="track" class:bad={job.stats.failed > 0} class:ok={job.status === 'done'}>
          <span style:transform="scaleX({ratio(job)})"></span>
        </span>
        <span class="state mono-num truncate">
          {t(`status.${job.status}`)}
          {#if job.stats.total}<span class="faint">
              {fmt.number(Math.floor(done(job)))} / {fmt.number(job.stats.total)}
            </span>{/if}
        </span>
        <span class="mono-num">
          {job.status === 'running' && job.speed > 0 ? `${fmt.bytes(job.speed)}/s` : ''}
        </span>
        <span class="mono-num truncate faint">
          {left ? t(left.rough ? 'jobs.about' : 'jobs.eta', { time: fmt.duration(left.ms) }) : ''}
        </span>
        <span class="acts">
          {#if job.stats.failed}
            <IconButton
              size="sm"
              icon="retry"
              label={t('common.retry')}
              tipSide="left"
              onclick={() => act(api.jobAction(job.id, 'retry'))}
            />
          {/if}
          {#if job.status === 'paused'}
            <IconButton
              size="sm"
              icon="play"
              label={t('common.resume')}
              tipSide="left"
              onclick={() => act(api.jobAction(job.id, 'resume'))}
            />
          {:else if !isFinished(job)}
            <IconButton
              size="sm"
              icon="pause"
              label={t('common.pause')}
              tipSide="left"
              onclick={() => act(api.jobAction(job.id, 'pause'))}
            />
          {/if}
          {#if !isFinished(job)}
            <IconButton
              size="sm"
              icon="stop"
              label={t('common.cancel')}
              tipSide="left"
              onclick={() => act(api.jobAction(job.id, 'cancel'))}
            />
          {/if}
        </span>
      </div>
    {:else}
      <p class="faint">{t('downloads.emptyTitle')}</p>
    {/each}
  </div>
</section>

<style>
  .queue {
    grid-column: 1 / -1;
    height: clamp(104px, 23vh, 188px);
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    border-top: 1px solid var(--border);
    background: color-mix(in srgb, var(--bg-elev) 60%, var(--bg));
    font-size: var(--fs-sm);
  }
  header {
    display: flex;
    align-items: center;
    gap: 20px;
    padding: 6px 12px 4px 18px;
    min-height: 40px;
  }
  .queue.folded {
    height: auto;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
  }
  .acts :global(.icon-btn.sm) {
    height: 34px;
    width: 38px;
  }
  .title,
  .fact {
    padding: 0;
    border: 0;
    background: none;
  }
  .title {
    font-size: var(--fs-md);
    font-weight: 700;
  }
  .fact {
    color: var(--text-dim);
  }
  .title:hover,
  .fact:hover {
    text-decoration: underline;
    text-underline-offset: 4px;
  }
  .speed {
    color: var(--second);
  }
  .gap {
    flex: 1;
  }
  .rows {
    overflow-y: auto;
    padding: 0 12px 8px 18px;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1.1fr) minmax(90px, 1fr) 200px 88px 150px 114px;
    align-items: center;
    gap: 18px;
    height: 34px;
  }
  @media (max-width: 980px) {
    .row {
      grid-template-columns: minmax(0, 1fr) minmax(60px, 0.6fr) 170px 114px;
    }
    .row > :is(:nth-child(4), :nth-child(5)) {
      display: none;
    }
  }
  .track {
    height: 5px;
    border-radius: 3px;
    background: var(--bg-elev-3);
    overflow: hidden;
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--second);
    transform-origin: left;
    transition: transform 500ms var(--ease-out);
  }
  .track.ok span {
    background: var(--success);
  }
  .track.bad span {
    background: var(--danger);
  }
  p {
    padding: 14px 0;
  }
</style>
