<script lang="ts">
  /** The files behind one link of a download: how each is, to skip or retry. */
  import { api } from '../../lib/api';
  import type { SharedFile } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import type { IconName } from '../../ui/icons';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import VirtualList from '../../ui/components/VirtualList.svelte';

  interface Props {
    /** The item whose link it is; null while closed. */
    of: { jobId: string; itemId: string; label: string } | null;
    onclose: () => void;
  }

  let { of, onclose }: Props = $props();
  let files = $state<SharedFile[]>([]);

  async function load(jobId: string, itemId: string) {
    const list = await api.itemFiles(jobId, itemId).catch(() => null);
    if (list && of?.itemId === itemId && of.jobId === jobId) files = list;
  }

  $effect(() => {
    if (!of) return;
    const { jobId, itemId } = of;
    files = [];
    void load(jobId, itemId);
    const timer = setInterval(() => void load(jobId, itemId), 700);
    return () => clearInterval(timer);
  });

  async function change(action: typeof api.skipFile, file: SharedFile) {
    const { jobId, itemId } = of!;
    await action(jobId, itemId, file.id).catch((e) => toast(describeError(e), 'error'));
    await load(jobId, itemId);
  }

  const ICON: Record<SharedFile['state'], IconName> = {
    waiting: 'clock',
    active: 'download',
    done: 'success',
    saved: 'success',
    'left-out': 'skip',
    exists: 'skip',
    failed: 'error',
    'not-tried': 'skip',
  };

  function words(file: SharedFile): string {
    switch (file.state) {
      case 'waiting':
        return t('share.waiting');
      case 'active':
        return t('share.active');
      case 'done':
        return t('share.done');
      case 'saved':
        return t('skip.duplicate');
      case 'left-out':
        return t('share.leftOut');
      case 'exists':
        return t('skip.exists');
      case 'failed':
        return describeError(file.error);
      case 'not-tried':
        return t('share.notTried');
    }
  }
</script>

<Dialog
  open={of !== null}
  title={t('downloads.files')}
  width={640}
  cancelLabel={t('common.close')}
  oncancel={onclose}
>
  <div class="list">
    <p class="of truncate selectable" data-tip={of?.label}>{of?.label}</p>
    <div class="files" style={`--rows:${files.length}`}>
      <VirtualList items={files} rowHeight={48} key={(f) => f.id}>
        {#snippet row(file)}
          <div class="file {file.state}">
            <Icon name={ICON[file.state]} />
            <div class="words">
              <span class="truncate" data-tip={file.name}>{file.name}</span>
              <span class="state truncate" data-tip={words(file)}>{words(file)}</span>
            </div>
            <span class="size mono-num">{file.size === null ? '' : fmt.bytes(file.size)}</span>
            {#if file.state === 'failed' || file.state === 'not-tried' || file.skipped}
              <IconButton
                size="sm"
                icon="retry"
                label={t('common.retry')}
                tipSide="left"
                onclick={() => change(api.retryFile, file)}
              />
            {/if}
            {#if !file.skipped && ['waiting', 'active', 'failed', 'not-tried'].includes(file.state)}
              <IconButton
                size="sm"
                icon="close"
                label={t('downloads.skipFile')}
                tipSide="left"
                onclick={() => change(api.skipFile, file)}
              />
            {/if}
          </div>
        {/snippet}
        {#snippet empty()}
          <p class="none">{t('common.loading')}</p>
        {/snippet}
      </VirtualList>
    </div>
  </div>
</Dialog>

<style>
  p {
    margin: 0;
  }
  .list {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
    min-width: 0;
  }
  .of {
    font-size: var(--fs-sm);
  }
  .files {
    height: min(calc(var(--rows) * 48px + 2px), 45vh);
    min-height: 96px;
    overflow: hidden;
    border-block: 1px solid var(--border);
  }
  .file {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 100%;
    color: var(--text);
  }
  .file > :global(.icon) {
    flex: none;
    color: var(--text-faint);
  }
  .done > :global(.icon),
  .saved > :global(.icon) {
    color: var(--success);
  }
  .failed > :global(.icon) {
    color: var(--danger);
  }
  .active > :global(.icon) {
    color: var(--accent-strong);
  }
  .words {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.3;
  }
  .state,
  .size {
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .failed .state {
    color: var(--danger);
  }
  .size {
    flex: none;
  }
  .none {
    padding: 12px;
  }
</style>
