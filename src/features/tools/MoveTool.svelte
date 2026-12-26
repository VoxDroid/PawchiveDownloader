<script lang="ts">
  /**
   * Moves followed creators and favorites from Kemono to Pawchive or back.
   * It says who can move before anything is changed.
   */
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import type { MovedCreators } from '../../lib/types';
  import { siteName, type SiteId } from '../../lib/urls';
  import { t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';

  type From = Extract<SiteId, 'kemono' | 'pawchive'>;
  const OTHER: Record<From, From> = { kemono: 'pawchive', pawchive: 'kemono' };

  let from = $state<From>('kemono');
  let found = $state<MovedCreators | null>(null);
  let working = $state(false);
  const site = $derived(siteName(OTHER[from]));
  const way = (from: From) => ({
    value: from,
    label: t('move.way', { from: siteName(from), to: siteName(OTHER[from]) }),
  });
  const groupsOf = (found: MovedCreators) =>
    [
      { id: 'ready', title: 'move.ready', names: found.ready },
      { id: 'already', title: 'move.already', names: found.already },
      { id: 'missing', title: 'move.missing', names: found.missing },
    ].filter((g) => g.names.length);

  async function run(apply: boolean) {
    working = true;
    const start = from;
    try {
      const result = await api.moveCreators(start, OTHER[start], apply);
      if (apply) {
        const site = siteName(OTHER[start]);
        toast(t('move.done', { count: result.ready.length, site }), 'success');
        found = null;
      } else if (start === from) found = result;
    } catch (e) {
      toast(describeError(e), 'error');
    }
    working = false;
  }
</script>

<section aria-label={t('move.title')}>
  <div class="ask">
    <div>
      <h3>{t('move.title')}</h3>
      <p class="muted">{t('move.body')}</p>
    </div>
    <Button icon="search" loading={working && !found} disabled={working} onclick={() => run(false)}>
      {t('move.look')}
    </Button>
  </div>
  <Segmented
    label={t('move.direction')}
    options={[way('kemono'), way('pawchive')]}
    bind:value={from}
    onchange={() => (found = null)}
  />

  {#if found}
    {@const groups = groupsOf(found)}
    <div class="result" aria-live="polite" transition:slide={{ duration: 320, easing: spring }}>
      {#each groups as group (group.id)}
        <div class="group">
          <div>
            <strong>{t(group.title, { count: group.names.length, site })}</strong>
            <p class="muted names selectable">{group.names.join(', ')}</p>
          </div>
          {#if group.id === 'ready'}
            <Button variant="primary" icon="sync" loading={working} onclick={() => run(true)}>
              {t('move.apply', { site })}
            </Button>
          {/if}
        </div>
      {:else}
        <p class="muted">{t('move.nothing', { site: siteName(from) })}</p>
      {/each}
    </div>
  {/if}
</section>

<style>
  section {
    display: grid;
    gap: 18px;
    justify-items: start;
  }
  .ask,
  .result {
    width: 100%;
  }
  .ask,
  .group {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px 32px;
  }
  .ask > div,
  .group > div {
    flex: 1 1 300px;
    min-width: 0;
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
    gap: 20px;
  }
  .names {
    max-height: 160px;
    margin-top: 4px;
    overflow: auto;
    overflow-wrap: anywhere;
  }
</style>
