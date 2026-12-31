<script lang="ts">
  /**
   * Unpacks archives that are on the device already: those of the download
   * folder, of a chosen folder, or chosen files. The archives are kept, or put
   * in the Recycle Bin.
   */
  import { onDestroy, onMount } from 'svelte';
  import { slide } from 'svelte/transition';
  import { SvelteSet } from 'svelte/reactivity';
  import { api, pickFiles, pickFolder } from '../../lib/api';
  import type { FoundArchive, UnpackStatus } from '../../lib/types';
  import { app, fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Progress from '../../ui/components/Progress.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';

  let status = $state<UnpackStatus | null>(null);
  const chosen = new SvelteSet<number>();
  /** Tick all that can be unpacked once the look is over: they were chosen. */
  let tickAll = false;
  let password = $state('');
  let remember = $state(false);
  let after = $state<'keep' | 'bin'>('keep');
  /** Android has no folder picker: the folder is typed. */
  let typing = $state(false);
  let typed = $state('');
  let asking = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let left = false;

  // (Only asked about once a status is there.)
  const archives = $derived(status!.archives);
  const looking = $derived(status?.phase === 'looking');
  const working = $derived(status?.phase === 'working');
  const busy = $derived(looking || working || asking);
  const usable = (a: FoundArchive) => !a.damaged && !a.missing;
  const picked = $derived(archives.filter((a) => chosen.has(a.id) && usable(a)));

  async function refresh() {
    clearTimeout(timer);
    try {
      status = await api.unpackStatus();
      if (tickAll && status.phase === 'ready') {
        tickAll = false;
        selectAll();
      }
      // Unpacked, it is not chosen any more.
      for (const archive of status.archives) {
        if (archive.step === 'done') chosen.delete(archive.id);
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
    // A failed look is tried again while something goes on.
    if (!left && (status?.phase === 'looking' || status?.phase === 'working')) {
      timer = setTimeout(refresh, 400);
    }
  }

  onMount(() => void refresh());
  onDestroy(() => {
    left = true;
    clearTimeout(timer);
  });

  async function run(step: () => Promise<unknown>) {
    asking = true;
    try {
      await step();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    asking = false;
    await refresh();
  }

  const find = (paths: string[], all = false) =>
    run(async () => {
      await api.unpackFind(paths);
      chosen.clear();
      tickAll = all;
    });

  async function chooseFolder() {
    const folder = await pickFolder(t('unpack.folder'), app.settings.downloadDir);
    if (folder) await find([folder]);
  }

  async function chooseFiles() {
    const files = await pickFiles(t('unpack.files'), [
      // (The later parts of a split archive have endings of their own.)
      { name: 'ZIP, 7z, RAR', extensions: ['zip', '7z', 'rar', '001', 'z01', 'r00'] },
    ]);
    if (files.length) await find(files, true);
  }

  function typeFolder() {
    [typed, typing] = [app.settings.downloadDir, true];
  }

  async function findTyped() {
    const folder = typed.trim();
    typing = false;
    if (folder) await find([folder]);
  }

  function selectAll() {
    for (const archive of archives) {
      if (usable(archive) && !archive.unpacked) chosen.add(archive.id);
    }
  }

  function toggle(id: number, on: boolean) {
    if (on) chosen.add(id);
    else chosen.delete(id);
  }

  const start = () =>
    run(() =>
      api.unpackStart(
        picked.map((a) => a.id),
        password || null,
        remember,
        after === 'bin',
      ),
    );

  /** What a row says under its name. */
  function about(archive: FoundArchive): string {
    return [
      fmt.bytes(archive.size),
      archive.parts > 1 ? t('unpack.parts', { count: archive.parts }) : '',
      archive.locked ? t('unpack.locked') : '',
      archive.damaged ? t('unpack.damaged') : '',
      archive.missing && archive.step !== 'failed'
        ? t('unpack.missing', { part: archive.missing })
        : '',
      archive.unpacked && archive.step === 'listed' ? t('unpack.unpacked') : '',
    ]
      .filter(Boolean)
      .join(' · ');
  }

  /** How its unpacking went. */
  function outcome(archive: FoundArchive): string {
    if (archive.step === 'waiting') return t('unpack.waiting');
    if (archive.step === 'unpacking') return t('unpack.unpacking');
    if (archive.step === 'done') return t(archive.kept ? 'unpack.kept' : 'unpack.done');
    if (archive.step === 'failed') {
      return t(`left.${archive.why}`, { part: archive.missing ?? '' });
    }
    return '';
  }
</script>

<section aria-label={t('unpack.title')}>
  <h3>{t('unpack.title')}</h3>
  <p class="muted">{t('unpack.body')}</p>
  <div class="buttons">
    <Button icon="download" disabled={busy} onclick={() => find([])}>
      {t('unpack.downloads')}
    </Button>
    {#if isAndroid()}
      <Button icon="folderOpen" disabled={busy} onclick={typeFolder}>
        {t('unpack.otherFolder')}
      </Button>
    {:else}
      <Button icon="folderOpen" disabled={busy} onclick={chooseFolder}>{t('unpack.folder')}</Button>
      <Button icon="archive" disabled={busy} onclick={chooseFiles}>{t('unpack.files')}</Button>
    {/if}
  </div>

  {#if status && status.phase !== 'idle'}
    <div class="result" transition:slide={{ duration: 320, easing: spring }}>
      {#if looking}
        <p class="muted" aria-live="polite">{t('unpack.looking')}</p>
        <Progress indeterminate label={t('unpack.looking')} />
      {:else if !archives.length}
        <p class="muted">{t('unpack.none')}</p>
      {/if}

      {#if archives.length}
        <div class="head">
          <p class="muted mono-num" aria-live="polite">
            {t('unpack.found', { count: archives.length })}
          </p>
          {#if !busy}
            <Button size="sm" variant="ghost" icon="selectAll" onclick={selectAll}>
              {t('unpack.selectAll')}
            </Button>
            <Button size="sm" variant="ghost" icon="selectNone" onclick={() => chosen.clear()}>
              {t('unpack.selectNone')}
            </Button>
          {/if}
        </div>
        <ul>
          {#each archives as archive (archive.id)}
            <li class={archive.step}>
              {#if usable(archive)}
                <Checkbox
                  checked={chosen.has(archive.id)}
                  onchange={(on) => toggle(archive.id, on)}
                >
                  <span class="what">
                    <span class="name" data-tip={archive.path}>{archive.name}</span>
                    <span class="muted mono-num">{about(archive)}</span>
                  </span>
                </Checkbox>
              {:else}
                <span class="unusable">
                  <Icon name="warning" />
                  <span class="what">
                    <span class="name" data-tip={archive.path}>{archive.name}</span>
                    <span class="muted mono-num">{about(archive)}</span>
                  </span>
                </span>
              {/if}
              {#if outcome(archive)}<span class="outcome">{outcome(archive)}</span>{/if}
              {#if archive.step === 'unpacking'}
                <Progress
                  value={status.done / (status.total || 1)}
                  indeterminate={!status.total}
                  label={archive.name}
                />
              {/if}
            </li>
          {/each}
        </ul>
        {#if status.more}<p class="muted">{t('unpack.more')}</p>{/if}

        {#if !looking}
          {#if picked.some((a) => a.locked) && !working}
            <div class="password">
              <TextInput
                type="password"
                label={t('unpack.password')}
                placeholder={t('unpack.password')}
                bind:value={password}
              />
              <Checkbox bind:checked={remember}>{t('downloads.rememberPassword')}</Checkbox>
            </div>
          {/if}
          {#if !isAndroid() && !working}
            <div class="after">
              <span>{t('unpack.after')}</span>
              <Segmented
                label={t('unpack.after')}
                bind:value={after}
                pairs="narrow"
                options={[
                  { value: 'keep', label: t('unpack.keep') },
                  { value: 'bin', label: t('unpack.bin') },
                ]}
              />
            </div>
          {/if}
        {/if}
      {/if}

      <div class="buttons">
        {#if looking || working}
          <Button icon="stop" onclick={() => run(api.unpackStop)}>{t('common.stop')}</Button>
        {:else if archives.length}
          <Button
            variant="primary"
            icon="archive"
            disabled={busy || !picked.length}
            onclick={start}
          >
            {t('unpack.start', { count: picked.length })}
          </Button>
        {/if}
      </div>
    </div>
  {/if}
</section>

<Dialog
  open={typing}
  title={t('unpack.otherFolder')}
  confirmLabel={t('unpack.folder')}
  onconfirm={findTyped}
  oncancel={() => (typing = false)}
>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void findTyped();
    }}
  >
    <TextInput label={t('unpack.otherFolder')} mono focus bind:value={typed} />
  </form>
</Dialog>

<style>
  h3 {
    margin: 0 0 6px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  p {
    max-width: 680px;
    margin: 0;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 12px;
  }
  .buttons:empty {
    display: none;
  }
  .result {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    padding-top: 20px;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 20px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 440px;
    overflow: auto;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 4px 16px;
    min-height: 52px;
    padding: 8px 4px;
  }
  li :global(.checkbox),
  .unusable {
    display: flex;
    align-items: center;
    gap: 9px;
    min-width: 0;
    max-width: 100%;
  }
  .unusable :global(.icon) {
    flex: none;
    color: var(--warning);
  }
  .what {
    display: grid;
    min-width: 0;
  }
  .name {
    overflow-wrap: anywhere;
    font-weight: 700;
  }
  .what .muted {
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  .outcome {
    font-size: var(--fs-sm);
    font-weight: 700;
    overflow-wrap: anywhere;
  }
  .done .outcome {
    color: var(--success);
  }
  .failed .outcome {
    color: var(--danger);
  }
  li :global(.progress) {
    flex-basis: 100%;
  }
  .password {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px 20px;
  }
  .password :global(.field) {
    flex: 0 1 320px;
    min-width: 200px;
  }
  .after {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 16px;
  }
  .after :global(.segmented) {
    flex: 0 1 420px;
  }
</style>
