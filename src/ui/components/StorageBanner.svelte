<script lang="ts">
  import { slide } from 'svelte/transition';
  import { app, isAndroid, t } from '../state/app.svelte';
  import { allowStorage, device } from '../state/device.svelte';
  import { toast } from '../state/toasts.svelte';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';

  let busy = $state(false);

  async function allow() {
    busy = true;
    try {
      if (!(await allowStorage())) toast(t('android.storageDenied'), 'warning');
    } catch (e) {
      toast(String(e), 'error');
    } finally {
      busy = false;
    }
  }
</script>

<!-- Android: downloads cannot be written to shared storage yet. -->
{#if isAndroid() && !device.storage}
  <div class="banner" role="alert" transition:slide={{ duration: 180 }}>
    <Icon name="harddisk" />
    <span class="text">
      <strong>{t('android.storageTitle')}</strong>
      <span>{t('android.storageBody', { folder: app.settings.downloadDir })}</span>
    </span>
    <Button size="sm" variant="primary" loading={busy} onclick={allow}>
      {t('android.storageAllow')}
    </Button>
  </div>
{/if}

<style>
  .banner {
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: var(--page-width, 1040px);
    margin: 0 auto 22px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid color-mix(in srgb, var(--warning) 50%, transparent);
    background: color-mix(in srgb, var(--warning) 14%, var(--bg-elev));
    font-size: var(--fs-sm);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    overflow-wrap: anywhere;
  }
</style>
