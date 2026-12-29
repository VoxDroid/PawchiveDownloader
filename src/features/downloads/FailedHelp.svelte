<script lang="ts">
  /** Says in plain words why files of a download failed, and what to do. */
  import { failureGroups, HOPELESS, type FailureGroup } from '../../lib/failures';
  import type { ItemView } from '../../lib/types';
  import { t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import { describeError } from '../../ui/state/errors';
  import Button from '../../ui/components/Button.svelte';

  interface Props {
    items: ItemView[];
    onretry: () => void;
  }

  let { items, onretry }: Props = $props();
  // What the message already says in full.
  const OWN_WORDS = new Set([
    'megaQuota',
    'megaKey',
    'onlyBrowser',
    'drivePrivate',
    'driveRefused',
    'dropboxPage',
    'cutShare',
  ]);
  const groups = $derived(failureGroups(items));

  function words({ kind, error }: FailureGroup): { why: string; fix: string } {
    if (kind === 'password') return { why: describeError(error), fix: t('fix.password') };
    if (OWN_WORDS.has(kind)) return { why: describeError(error), fix: '' };
    if (kind === 'other')
      return { why: describeError(error) || t('why.unknown'), fix: t('fix.other') };
    return { why: t(`why.${kind}`), fix: t(`fix.${kind}`) };
  }
</script>

{#if groups.length}
  <section class="why" aria-label={t('why.title')}>
    <h3>{t('why.title')}</h3>
    <ul>
      {#each groups as group (group.kind)}
        {@const { why, fix } = words(group)}
        <li>
          <span class="count mono-num">{group.count}</span>
          <span class="words"><b>{why}</b> <span class="muted">{fix}</span></span>
          {#if group.kind === 'connection' || group.kind === 'denied'}
            <Button size="sm" icon="network" onclick={() => go('settings', 'network')}>
              {t('net.title')}
            </Button>
          {:else if group.kind === 'full' || group.kind === 'folder'}
            <Button size="sm" icon="folder" onclick={() => go('settings', 'downloads')}>
              {t('why.pickFolder')}
            </Button>
          {:else if group.kind === 'other'}
            <Button size="sm" icon="logs" onclick={() => go('logs')}>{t('nav.logs')}</Button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if groups.some((g) => !HOPELESS.has(g.kind))}
      <Button size="sm" icon="retry" onclick={onretry}>{t('common.retry')}</Button>
    {/if}
  </section>
{/if}

<style>
  .why {
    display: grid;
    justify-items: start;
    gap: 10px;
    padding: 12px 14px 14px;
    border-bottom: 1px solid var(--border);
  }
  h3 {
    margin: 0;
    font-size: var(--fs-md);
  }
  ul {
    display: grid;
    gap: 8px;
    width: 100%;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 12px;
    font-size: var(--fs-sm);
    line-height: 1.45;
  }
  .count {
    min-width: 28px;
    color: var(--second);
    font-size: var(--fs-md);
    font-weight: 700;
    text-align: right;
  }
  .words {
    flex: 1 1 240px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
