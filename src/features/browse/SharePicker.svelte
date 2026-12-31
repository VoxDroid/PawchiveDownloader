<script lang="ts" module>
  /** Tells one listing from another, to end the one nobody waits for. */
  let lookups = 0;
</script>

<script lang="ts">
  /**
   * The files behind a shared link, with their sizes, to choose from before
   * any of them is downloaded. A locked link asks for its password first.
   */
  import { onMount } from 'svelte';
  import { api, errorText, pickFolder } from '../../lib/api';
  import type { LinkListing } from '../../lib/types';
  import { app, fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import type { JobSize } from '../../ui/state/largeJob.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import VirtualList from '../../ui/components/VirtualList.svelte';

  export interface Picked {
    /** The files picked by hand; null for what the filters let through. */
    files: string[] | null;
    /** What a locked link gave when it was opened. */
    opened: string | null;
    title: string | null;
    folder: string | null;
    /** How much that is, as far as the host says. */
    size: JobSize;
  }

  interface Props {
    url: string;
    /** Passwords to try first: those of the post. */
    passwords?: string[];
    /** Part of a page and scrolled with it, instead of in a box of its own. */
    flow?: boolean;
    /** Offer to save somewhere else. */
    folderChoice?: boolean;
    ondownload: (picked: Picked) => Promise<void>;
    /** Told what the share is called, once that is known. */
    ontitle?: (title: string) => void;
  }

  let {
    url,
    passwords = [],
    flow = false,
    folderChoice = false,
    ondownload,
    ontitle,
  }: Props = $props();

  let listing = $state<LinkListing | null>(null);
  let error = $state<string | null>(null);
  /** It is locked; the message of a password that did not open it. */
  let locked = $state<{ wrong: string | null } | null>(null);
  let password = $state('');
  let loading = $state(false);
  let picked = $state(new Set<string>());
  let folder = $state<string | null>(null);
  let busy = $state(false);
  let lookup = 0;

  async function load(typed: string | null) {
    lookup = ++lookups;
    loading = true;
    error = null;
    try {
      const found = await api.listLink(url, typed, $state.snapshot(passwords), lookup);
      listing = found;
      locked = null;
      password = '';
      picked = new Set(found.files.filter((f) => f.wanted).map((f) => f.id));
      if (found.title) ontitle?.(found.title);
    } catch (e) {
      const why = errorText(e);
      if (why === 'password-needed') locked = { wrong: null };
      else if (why === 'password-wrong') locked = { wrong: describeError(e) };
      else error = describeError(e);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void load(null);
    // (Closed while it still looks: that stops.)
    return () => void api.cancelListing(lookup);
  });

  // (Read only once there is a listing.)
  const files = $derived(listing!.files);
  const chosen = $derived(files.filter((f) => picked.has(f.id)));
  const size = $derived(chosen.reduce((sum, f) => sum + (f.size ?? 0), 0));
  /** As the filters would have it: files added to the share later come too. */
  const asFiltered = $derived(files.every((f) => picked.has(f.id) === f.wanted));

  function toggle(id: string, on: boolean) {
    const next = new Set(picked);
    if (on) next.add(id);
    else next.delete(id);
    picked = next;
  }

  async function chooseFolder() {
    const to = await pickFolder(t('settings.downloadDir'), folder ?? app.settings.downloadDir);
    if (to) folder = to;
  }

  async function submit() {
    busy = true;
    await ondownload({
      files: asFiltered ? null : chosen.map((f) => f.id),
      opened: listing!.opened,
      title: listing!.title,
      folder,
      size: { files: chosen.length, bytes: size },
    });
    busy = false;
  }
</script>

<div class="picker">
  {#if locked}
    <form
      class="locked"
      onsubmit={(e) => {
        // (Without one the button is off, and Enter does nothing.)
        e.preventDefault();
        void load(password);
      }}
    >
      <p><Icon name="lock" />{t('share.locked')}</p>
      <TextInput
        type="password"
        label={t('post.password')}
        placeholder={t('post.password')}
        bind:value={password}
      />
      {#if locked.wrong}<p class="wrong" role="alert">{locked.wrong}</p>{/if}
      <p class="hint">{t('share.passwordKept')}</p>
      <Button variant="primary" type="submit" {loading} disabled={!password}>
        {t('share.unlock')}
      </Button>
    </form>
  {:else if error}
    <LoadError title={t('share.failed')} {error} onretry={() => load(null)} />
  {:else if !listing}
    <div class="loading"><Spinner size={22} /><span>{t('share.listing')}</span></div>
  {:else if !files.length}
    <Empty compact icon="info" title={t('share.empty')} />
  {:else}
    {#if listing.cut}<p class="note warning"><Icon name="warning" />{t('share.cut')}</p>{/if}
    {#if listing.zipped}<p class="note"><Icon name="info" />{t('share.zipped')}</p>{/if}
    {#if listing.host === 'Google Drive'}
      <p class="note"><Icon name="info" />{t('share.noSizes')}</p>
    {/if}
    <div class="tools">
      <span class="count mono-num">
        {t('post.selected', { count: chosen.length, total: files.length })}
        {#if size}<span class="faint">{fmt.bytes(size)}</span>{/if}
      </span>
      <span class="spacer"></span>
      <Button
        size="sm"
        variant="ghost"
        icon="selectAll"
        onclick={() => (picked = new Set(files.map((f) => f.id)))}
      >
        {t('common.selectAll')}
      </Button>
      <Button size="sm" variant="ghost" icon="selectNone" onclick={() => (picked = new Set())}>
        {t('common.selectNone')}
      </Button>
    </div>
    <div class="files" class:boxed={!flow} style={flow ? '' : `--rows:${files.length}`}>
      <VirtualList items={files} rowHeight={44} key={(f) => f.id} {flow}>
        {#snippet row(file)}
          <div class="file">
            <Checkbox checked={picked.has(file.id)} onchange={(on) => toggle(file.id, on)}>
              <span class="name truncate" data-tip={file.name || null}>
                {file.name || t('share.unnamed')}
              </span>
            </Checkbox>
            {#if !file.wanted}
              <span class="filtered truncate" data-tip={t('share.filtered')}>
                {t('share.filtered')}
              </span>
            {/if}
            <span class="size mono-num">{file.size === null ? '' : fmt.bytes(file.size)}</span>
          </div>
        {/snippet}
      </VirtualList>
    </div>
    <div class="go">
      {#if folderChoice && !isAndroid()}
        <Button variant="ghost" icon="folder" onclick={chooseFolder}>
          <span class="folder truncate">{folder ?? t('browse.changeFolder')}</span>
        </Button>
      {/if}
      <Button
        variant="primary"
        icon="download"
        loading={busy}
        disabled={!chosen.length}
        onclick={submit}
      >
        {t('post.download', { count: chosen.length })}
      </Button>
    </div>
  {/if}
</div>

<style>
  /* One column as wide as its place, whatever a long name or address. */
  .picker {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    container-type: inline-size;
  }
  .loading {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 20px 0;
  }
  .locked {
    display: grid;
    justify-items: start;
    gap: 10px;
    max-width: 420px;
  }
  .locked :global(.field) {
    justify-self: stretch;
  }
  p {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin: 0;
  }
  .hint,
  .note {
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .note {
    margin-bottom: 8px;
  }
  .warning {
    color: var(--warning);
  }
  .wrong {
    color: var(--danger);
    font-size: var(--fs-sm);
  }
  .tools {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px 12px;
    font-size: var(--fs-sm);
  }
  .faint {
    color: var(--text-faint);
    margin-left: 10px;
  }
  .spacer {
    flex: 1;
  }
  .files {
    min-width: 0;
    border-block: 1px solid var(--border);
    margin-block: 8px 12px;
  }
  /* Its own box, as high as its rows up to a part of the window. */
  .boxed {
    height: min(calc(var(--rows) * 44px + 2px), 40vh);
    min-height: 90px;
    overflow: hidden;
  }
  .file {
    display: flex;
    align-items: center;
    gap: 12px;
    height: 100%;
    min-width: 0;
    padding-inline: 4px;
  }
  .file :global(.checkbox) {
    flex: 1 1 0;
    min-width: 0;
  }
  .file :global(.checkbox .text) {
    display: flex;
    overflow: hidden;
  }
  .filtered {
    flex: 0 1 auto;
    min-width: 0;
    font-size: var(--fs-xs);
    color: var(--warning);
  }
  .size {
    flex: none;
    font-size: var(--fs-sm);
    color: var(--text-faint);
  }
  .go {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: center;
    gap: 8px 16px;
  }
  .folder {
    display: inline-block;
    max-width: min(80vw, 320px);
    vertical-align: bottom;
  }
  /* Little room: the count above its buttons, and why a file is left out
     below its name instead of in place of it. */
  @container (max-width: 520px) {
    .tools {
      margin-inline-start: 4px;
    }
    .count {
      flex: 1 0 100%;
    }
    .spacer {
      display: none;
    }
    .file {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 0 12px;
      align-content: center;
    }
    .size {
      grid-area: 1 / 2 / span 2;
    }
    .filtered {
      grid-area: 2 / 1;
      padding-inline-start: 29px;
      line-height: 1.2;
    }
  }
</style>
