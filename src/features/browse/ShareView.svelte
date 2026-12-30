<script lang="ts">
  /** A shared link pasted by itself: what is in it, to download. */
  import { openUrl } from '../../lib/api';
  import { app, t } from '../../ui/state/app.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import { queueJob } from './queue';
  import SharePicker, { type Picked } from './SharePicker.svelte';

  let { url, ontitle }: { url: string; ontitle?: (title: string) => void } = $props();

  let title = $state<string | null>(null);

  async function download({ files, opened, title, folder, size }: Picked) {
    await queueJob(
      {
        kind: 'link',
        url,
        title,
        options: {
          skipDownloaded: app.settings.skipDownloaded,
          ...(files ? { linkFiles: files } : {}),
          ...(opened ? { openedLink: opened } : {}),
          ...(folder ? { downloadDir: folder } : {}),
        },
      },
      t('toast.queuedLink'),
      null,
      size,
    );
  }
</script>

<article>
  <header>
    <div class="words">
      <h2 class="selectable">{title ?? t('share.crumb')}</h2>
      <p class="selectable truncate" data-tip={url}>{url}</p>
    </div>
    <IconButton
      icon="external"
      label={t('link.openBrowser')}
      tipSide="left"
      onclick={() => openUrl(url)}
    />
  </header>
  <SharePicker
    {url}
    flow
    folderChoice
    ondownload={download}
    ontitle={(name) => {
      title = name;
      ontitle?.(name);
    }}
  />
</article>

<style>
  article {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    gap: 16px;
  }
  header {
    display: flex;
    align-items: flex-start;
    gap: 12px;
  }
  .words {
    flex: 1;
    min-width: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
    overflow-wrap: anywhere;
  }
  p {
    margin: 4px 0 0;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
</style>
