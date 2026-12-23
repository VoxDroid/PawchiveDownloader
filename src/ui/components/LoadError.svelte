<script lang="ts">
  /** Something from the sites could not be loaded: try again, or get help. */
  import { t } from '../state/app.svelte';
  import { go } from '../state/router.svelte';
  import Button from './Button.svelte';
  import Empty from './Empty.svelte';

  interface Props {
    title: string;
    error: string;
    onretry: () => void;
  }
  let { title, error, onretry }: Props = $props();
  /** The site answered: the connection is fine. */
  const missing = $derived(error === t('error.notFound'));
</script>

<Empty icon="cloudOff" {title} body={error}>
  <Button icon="retry" onclick={onretry}>{t('common.retry')}</Button>
  {#if !missing}
    <Button variant="ghost" icon="network" onclick={() => go('settings', 'network')}>
      {t('net.title')}
    </Button>
  {/if}
</Empty>
