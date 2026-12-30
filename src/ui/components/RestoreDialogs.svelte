<script lang="ts">
  import { app, t } from '../state/app.svelte';
  import { confirmRestore, restore } from '../state/restore.svelte';
  import { go } from '../state/router.svelte';
  import Dialog from './Dialog.svelte';

  const someMissing = $derived(!!restore.report && restore.report.found < restore.report.files);
</script>

<Dialog
  open={restore.asked !== null}
  title={t('restore.title')}
  confirmLabel={t('settings.backupRestore')}
  onconfirm={() => void confirmRestore()}
  oncancel={() => (restore.asked = null)}
>
  {#if restore.asked}
    <p>{t('restore.holds', { ...restore.asked.inside })}</p>
    <p>{t('restore.what')}</p>
  {/if}
</Dialog>

<!-- What the backup named of the downloaded files, and what is here. -->
<Dialog
  open={restore.report !== null}
  title={t('settings.restoreTitle')}
  cancelLabel={t('common.close')}
  confirmLabel={t('settings.restoreOpenTools')}
  onconfirm={someMissing
    ? () => {
        restore.report = null;
        go('tools');
      }
    : undefined}
  oncancel={() => (restore.report = null)}
>
  {#if restore.report}
    <p>
      {t('settings.restoreFound', { found: restore.report.found, count: restore.report.files })}
    </p>
    {#if restore.report.posts}
      <p>{t('organize.rememberedPosts', { count: restore.report.posts })}</p>
    {/if}
    {#if someMissing}
      <p class="selectable">
        {t('settings.restoreMissing', {
          folder: app.settings.downloadDir,
          tool: t('organize.title'),
        })}
      </p>
    {/if}
  {/if}
</Dialog>
