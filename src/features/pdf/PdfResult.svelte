<script lang="ts">
  /** How far the PDFs are, and what was made. */
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import type { PdfStatus } from '../../lib/types';
  import { fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import { spring } from '../../ui/motion';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Progress from '../../ui/components/Progress.svelte';

  let { status, onclose }: { status: PdfStatus; onclose: () => void } = $props();

  const nameOf = (path: string) => path.split(/[\\/]/).pop();
  const reveal = (path: string) =>
    api.revealPath(path).catch((e) => toast(describeError(e), 'error'));
</script>

<div class="result" transition:slide={{ duration: 320, easing: spring }}>
  {#if status.phase !== 'making'}
    <div class="away">
      <IconButton
        icon="close"
        size="sm"
        label={t('common.close')}
        tipSide="left"
        onclick={onclose}
      />
    </div>
  {/if}
  {#if status.phase === 'making'}
    <Progress value={status.done / (status.total || 1)} label={t('pdf.title')} />
    <p class="muted mono-num">
      {t('pdf.progress', { done: fmt.number(status.done), count: status.total })}
    </p>
  {:else if status.phase === 'failed'}
    <p class="bad"><Icon name="error" />{t('pdf.failed')}</p>
    <p class="muted">{describeError(status.error)}</p>
  {:else if status.phase === 'stopped'}
    <p class="head"><Icon name="info" />{t('pdf.stopped')}</p>
  {:else if status.madeCount}
    <p class="good" role="status">
      <Icon name="checkCircle" />
      {t('pdf.made', { count: status.madeCount, size: fmt.bytes(status.bytes) })}
    </p>
  {:else}
    <p class="bad"><Icon name="warning" />{t('pdf.nothing')}</p>
  {/if}

  {#if status.made.length}
    {#if isAndroid()}<p class="muted path">{t('pdf.savedIn', { folder: status.folder })}</p>{/if}
    <ul>
      {#each status.made as file (file.path)}
        <li>
          <span>
            <strong class="path">{nameOf(file.path)}</strong>
            <span class="muted mono-num">
              {[t('pdf.pages', { count: file.pages }), fmt.bytes(file.bytes)].join(', ')}
            </span>
          </span>
          {#if !isAndroid()}
            <IconButton
              icon="folderOpen"
              label={t('downloads.showInFolder')}
              tipSide="left"
              onclick={() => reveal(file.path)}
            />
          {/if}
        </li>
      {/each}
    </ul>
    {#if status.madeCount > status.made.length}
      <p class="muted">{t('health.more', { count: status.madeCount - status.made.length })}</p>
    {/if}
  {/if}

  {#if status.leftOut}
    <p class="head"><Icon name="warning" />{t('pdf.out', { count: status.leftOut })}</p>
    <p class="muted">{t('pdf.outHint')}</p>
    <ul>
      {#each status.leftOutFiles as path, i (i)}
        <li class="muted path">{path}</li>
      {/each}
    </ul>
    {#if status.leftOut > status.leftOutFiles.length}
      <p class="muted">
        {t('health.more', { count: status.leftOut - status.leftOutFiles.length })}
      </p>
    {/if}
  {/if}
</div>

<style>
  .result {
    position: relative;
    display: grid;
    gap: 12px;
    min-width: 0;
    /* The page and the button under it stay in reach. */
    max-height: min(380px, 38vh);
    overflow-y: auto;
  }
  p {
    margin: 0;
    padding-right: 48px;
  }
  .away {
    position: sticky;
    top: 0;
    justify-self: end;
    height: 0;
  }
  .good,
  .bad,
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 700;
  }
  .good {
    color: var(--success);
  }
  .bad {
    color: var(--danger);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 52px;
  }
  li > span {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  li span span,
  li.path {
    font-size: var(--fs-sm);
  }
  .path {
    overflow-wrap: anywhere;
  }
</style>
