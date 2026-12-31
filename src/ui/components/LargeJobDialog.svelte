<script lang="ts">
  import { app, fmt, t } from '../state/app.svelte';
  import { answerLarge, largeJob, type JobSize } from '../state/largeJob.svelte';
  import Dialog from './Dialog.svelte';

  const size = $derived(largeJob.size);
  const what = ({ creators, posts, files }: JobSize) =>
    new Intl.ListFormat(app.locale.replace('_', '-')).format(
      [
        creators ? t('large.creators', { count: creators }) : '',
        posts ? t('large.posts', { count: posts }) : '',
        files ? t('large.files', { count: files }) : '',
      ].filter(Boolean),
    );
</script>

<Dialog
  open={size !== null}
  title={t('large.title')}
  confirmLabel={t('large.confirm')}
  onconfirm={() => answerLarge(true)}
  oncancel={() => answerLarge(false)}
>
  {#if size}
    <p><strong>{t('large.body', { what: what(size) })}</strong></p>
    <p>
      {size.bytes ? t('large.size', { size: fmt.bytes(size.bytes) }) : t('large.noSize')}
    </p>
    <p>{t('large.off')}</p>
  {/if}
</Dialog>
