<script lang="ts">
  import { isAndroid, t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import ConnectionHelp from '../settings/ConnectionHelp.svelte';
  import OrganizeTool from './OrganizeTool.svelte';
</script>

<PageHeader title={t('nav.tools')} description={t('tools.description')} />

<div class="box"><ConnectionHelp /></div>

{#if isAndroid()}
  <Empty icon="tools" title={t('tools.desktopOnly')} />
{:else}
  <OrganizeTool />

  <section class="card">
    <span class="badge"><Icon name="fileCheck" size={20} /></span>
    <div class="text">
      <h3>{t('tools.missingTitle')}</h3>
      <p class="faint">{t('tools.missingBody')}</p>
    </div>
    <Button icon="database" onclick={() => go('stats')}>{t('tools.openStats')}</Button>
  </section>
{/if}

<style>
  .box {
    margin-bottom: 12px;
    border-radius: var(--radius-lg);
    border: 1px solid var(--border);
    background: var(--bg-elev);
  }
  .card {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    padding: 16px 18px;
    border-radius: var(--radius-lg);
    border: 1px solid var(--border);
    background: var(--bg-elev);
  }
  .badge {
    display: grid;
    place-items: center;
    flex: none;
    width: 40px;
    height: 40px;
    border-radius: var(--radius-md);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .text {
    flex: 1 1 260px;
    min-width: 0;
  }
  h3 {
    margin: 0 0 4px;
    font-size: var(--fs-md);
  }
  p {
    margin: 0;
  }
</style>
