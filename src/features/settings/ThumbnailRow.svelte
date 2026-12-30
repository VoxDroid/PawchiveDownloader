<script lang="ts">
  /** The room the Library's thumbnails take, and clearing them. */
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import SettingRow from '../../ui/layout/SettingRow.svelte';

  let size = $state<number | null>(null);
  let asked = $state(false);

  async function read() {
    try {
      size = await api.thumbnailsSize();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }
  onMount(() => void read());

  async function clear() {
    asked = false;
    try {
      await api.clearThumbnails();
      toast(t('settings.thumbsCleared'), 'success');
    } catch (e) {
      toast(describeError(e), 'error');
    }
    await read();
  }
</script>

<SettingRow
  label={t('settings.thumbs')}
  description={t('settings.thumbsHint', { size: size === null ? '…' : fmt.bytes(size) })}
>
  <Button size="sm" variant="ghost" icon="trash" disabled={!size} onclick={() => (asked = true)}>
    {t('settings.thumbsClear')}
  </Button>
</SettingRow>

<Dialog
  open={asked}
  title={t('settings.thumbsClearTitle')}
  confirmLabel={t('settings.thumbsClear')}
  danger
  onconfirm={clear}
  oncancel={() => (asked = false)}
>
  <p>{t('settings.thumbsClearBody')}</p>
</Dialog>
