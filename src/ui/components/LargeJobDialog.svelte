<script lang="ts">
  import { app, fmt, t } from '../state/app.svelte';
  import { answerLarge, largeJob } from '../state/largeJob.svelte';
  import Dialog from './Dialog.svelte';

  const size = $derived(largeJob.size);
  const counted = $derived(
    size
      ? [
          size.creators ? t('large.creators', { count: size.creators }) : '',
          size.posts ? t('large.posts', { count: size.posts }) : '',
          size.files ? t('large.files', { count: size.files }) : '',
        ].filter(Boolean)
      : [],
  );
  const what = $derived(new Intl.ListFormat(app.locale.replace('_', '-')).format(counted));
</script>

<Dialog
  open={size !== null}
  title={t('large.title')}
  confirmLabel={t('large.confirm')}
  onconfirm={() => answerLarge(true)}
  oncancel={() => answerLarge(false)}
>
  {#if size}
    <p><strong>{t('large.body', { what })}</strong></p>
    <p>
      {size.bytes ? t('large.size', { size: fmt.bytes(size.bytes) }) : t('large.noSize')}
    </p>
    <p>{t('large.off')}</p>
  {/if}
</Dialog>
