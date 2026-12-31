<script lang="ts">
  import { t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import Button from '../../ui/components/Button.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { openPdf } from '../pdf/start';
  import ConnectionHelp from '../settings/ConnectionHelp.svelte';
  import HealthTool from './HealthTool.svelte';
  import MoveTool from './MoveTool.svelte';
  import OrganizeTool from './OrganizeTool.svelte';
  import SourceTool from './SourceTool.svelte';
  import UnpackTool from './UnpackTool.svelte';
</script>

<PageHeader title={t('nav.tools')} />

<section class="card box">
  <div class="text">
    <h3>{t('pdf.title')}</h3>
    <p>{t('pdf.toolBody')}</p>
  </div>
  <Button icon="document" onclick={() => openPdf()}>{t('pdf.start')}</Button>
</section>

<div class="box"><SourceTool /></div>
<div class="box"><UnpackTool /></div>
<div class="box"><ConnectionHelp /></div>

<div class="box"><HealthTool /></div>
<div class="box"><MoveTool /></div>

<!-- On Android it only remembers files: nothing is moved there. -->
<OrganizeTool />

<section class="card">
  <div class="text">
    <h3>{t('tools.missingTitle')}</h3>
    <p>{t('tools.missingBody')}</p>
  </div>
  <Button icon="database" onclick={() => go('stats')}>{t('tools.openStats')}</Button>
</section>

<style>
  .box {
    margin-bottom: 48px;
  }
  .card {
    display: flex;
    align-items: center;
    gap: 16px 32px;
    flex-wrap: wrap;
  }
  .text {
    flex: 1 1 320px;
    min-width: 0;
  }
  h3 {
    margin: 0 0 6px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  p {
    max-width: 680px;
    margin: 0;
    color: var(--text-dim);
  }
</style>
