<script lang="ts">
  /**
   * Reads every saved file and compares it with its checksum. Damaged files
   * get another name and are downloaded again; files the user changed are
   * only named.
   */
  import { onDestroy, onMount } from 'svelte';
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import type { HealthStatus } from '../../lib/types';
  import { fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Progress from '../../ui/components/Progress.svelte';

  let status = $state<HealthStatus | null>(null);
  let working = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** The page was left, maybe while a look at the run is on its way. */
  let left = false;

  const reading = $derived(status?.phase === 'reading');
  /** The files worth a look, with what to say of them. */
  const groups = $derived(
    status
      ? [
          {
            id: 'damaged',
            icon: 'warning' as const,
            title: t('health.damaged', { count: status.damaged }),
            hint: t('health.damagedHint'),
            count: status.damaged,
            files: status.damagedFiles,
          },
          {
            id: 'changed',
            icon: 'info' as const,
            title: t('health.changed', { count: status.changed }),
            hint: t('health.changedHint'),
            count: status.changed,
            files: status.changedFiles,
          },
          {
            id: 'unread',
            icon: 'info' as const,
            title: t('health.unread', { count: status.unread }),
            hint: t('health.unreadHint'),
            count: status.unread,
            files: status.unreadFiles,
          },
        ].filter((g) => g.count)
      : [],
  );

  async function refresh() {
    clearTimeout(timer);
    try {
      status = await api.healthStatus();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    // A failed look is tried again while files are read.
    if (!left && status?.phase === 'reading') timer = setTimeout(refresh, 500);
  }

  onMount(() => void refresh());
  onDestroy(() => {
    left = true;
    clearTimeout(timer);
  });

  async function run(step: () => Promise<unknown>) {
    working = true;
    try {
      await step();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    working = false;
    await refresh();
  }

  const repair = () =>
    run(async () => {
      const { again, left } = await api.healthRepair();
      if (again) {
        toast(t('health.again', { count: again }), 'success', {
          action: { label: t('nav.downloads'), run: () => go('downloads') },
        });
      }
      if (left) toast(t('health.left', { count: left }), 'warning');
    });

  const reveal = (path: string) =>
    api.revealPath(path).catch((e) => toast(describeError(e), 'error'));
</script>

<section aria-label={t('health.title')}>
  <div class="ask">
    <div>
      <h3>{t('health.title')}</h3>
      <p class="muted">{t('health.body')}</p>
    </div>
    {#if reading}
      <Button icon="close" onclick={() => run(api.healthStop)}>{t('health.stop')}</Button>
    {:else}
      <Button icon="fileCheck" disabled={working || !status} onclick={() => run(api.healthCheck)}>
        {t('health.check')}
      </Button>
    {/if}
  </div>

  {#if status && status.phase !== 'idle'}
    <div class="result" transition:slide={{ duration: 320, easing: spring }}>
      {#if reading}
        <Progress value={status.done / (status.total || 1)} label={t('health.title')} />
      {/if}
      <p class="muted mono-num" aria-live="polite">
        {t(status.phase === 'stopped' ? 'health.stopped' : 'health.read', {
          done: fmt.number(status.done),
          total: fmt.number(status.total),
          size: fmt.bytes(status.bytes),
        })}
      </p>

      {#if status.phase === 'done' && !groups.length}
        <p class="good">
          <Icon name="checkCircle" />
          {status.healthy ? t('health.allGood', { count: status.healthy }) : t('health.nothing')}
        </p>
      {/if}

      {#each groups as group (group.id)}
        <div class="group {group.id}">
          <div class="head">
            <div>
              <strong><Icon name={group.icon} />{group.title}</strong>
              <p class="muted">{group.hint}</p>
            </div>
            {#if group.id === 'damaged' && !reading}
              <Button variant="primary" icon="download" disabled={working} onclick={repair}>
                {t('health.repair')}
              </Button>
            {/if}
          </div>
          <ul>
            {#each group.files as path (path)}
              <li>
                <span class="path selectable">{path}</span>
                {#if !isAndroid()}
                  <IconButton
                    icon="folderOpen"
                    label={t('downloads.showInFolder')}
                    tipSide="left"
                    onclick={() => reveal(path)}
                  />
                {/if}
              </li>
            {/each}
          </ul>
          {#if group.count > group.files.length}
            <p class="muted">{t('health.more', { count: group.count - group.files.length })}</p>
          {/if}
        </div>
      {/each}

      {#if status.missing}
        <div class="head">
          <p class="muted">{t('health.missing', { count: status.missing })}</p>
          <Button size="sm" onclick={() => go('stats')}>{t('tools.openStats')}</Button>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .ask,
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px 32px;
  }
  .ask > div,
  .head > div {
    flex: 1 1 300px;
    max-width: 680px;
  }
  h3 {
    margin: 0 0 6px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  p {
    margin: 0;
  }
  .result {
    display: grid;
    gap: 18px;
    padding-top: 20px;
  }
  .group {
    display: grid;
    gap: 10px;
    min-width: 0;
  }
  strong,
  .good {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .good {
    color: var(--success);
    font-weight: 700;
  }
  .damaged strong {
    color: var(--danger);
  }
  .head p {
    margin-top: 4px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 300px;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 44px;
    padding: 6px 0;
  }
  .path {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
</style>
