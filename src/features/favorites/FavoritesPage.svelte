<script lang="ts">
  import { serviceLabel } from '../../lib/urls';
  import { describeError } from '../../ui/state/errors';
  import { flip } from 'svelte/animate';
  import { fade } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { api, errorText, pickFile, pickSavePath } from '../../lib/api';
  import { stamp } from '../../lib/files';
  import type { Favorite, PageRef } from '../../lib/types';
  import { isDiscord, pageUrls, watchKey } from '../../lib/urls';
  import { followed, toggleWatch } from '../browse/follow.svelte';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { go, openLibrary, openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { confirmLarge } from '../../ui/state/largeJob.svelte';

  let items = $state<Favorite[] | null>(null);
  let loadError = $state<string | null>(null);
  let kind = $state<'all' | 'creator' | 'post'>('all');
  let query = $state('');
  let link = $state('');
  let adding = $state(false);
  let selected = $state(new Set<string>());
  let editing = $state<Favorite | null>(null);
  let editTitle = $state('');
  let editNote = $state('');

  const shown = $derived(
    (items ?? []).filter((f) => {
      if (kind !== 'all' && f.kind !== kind) return false;
      const q = query.trim().toLowerCase();
      const words = `${f.title} ${f.creatorName ?? ''} ${f.tag ?? ''} ${f.note}`;
      return !q || words.toLowerCase().includes(q);
    }),
  );

  /** The ticked ones on show: nothing happens to what the filter hides. */
  const picked = $derived(shown.filter((f) => selected.has(f.key)));
  /** Asked before these are removed. */
  let removing = $state<Favorite[]>([]);

  /** The watch keys of the creators followed. */
  let watched = $state(new Set<string>());

  /** Whom a favorite is of, for following them: of a post, its creator. */
  const who = (f: Favorite) => ({
    service: f.service,
    creatorId: f.creatorId,
    name: f.creatorName ?? (f.kind === 'creator' ? f.title : f.creatorId),
    tag: f.tag ?? null,
  });
  const isWatched = (f: Favorite) => watched.has(watchKey(f.service, f.creatorId, f.tag));

  async function watch(f: Favorite) {
    const person = who(f);
    // A starred post can come without its creator's name.
    if (!isWatched(f) && f.kind === 'post' && !f.creatorName) {
      const view = await api.getCreator(f.service, f.creatorId).catch(() => null);
      if (view) person.name = view.creator.name;
    }
    const on = await toggleWatch(person, isWatched(f));
    const key = watchKey(f.service, f.creatorId, f.tag);
    const next = new Set(watched);
    if (on) next.add(key);
    else next.delete(key);
    watched = next;
  }

  async function load() {
    try {
      items = await api.listFavorites();
      watched = (await followed()).watched;
      loadError = null;
    } catch (e) {
      if (items === null) loadError = describeError(e);
      else toast(describeError(e), 'error');
    }
  }
  // Runs once on open, then whenever the browser extension adds some.
  $effect(() => {
    void app.listsChanged;
    void load();
  });

  /**
   * What the site does not have goes by its number. Without an answer that
   * would be its name for good, so nothing is added then.
   */
  const orGone = (e: unknown) => {
    if (errorText(e) !== 'not-found') throw e;
    return null;
  };

  async function bookmark(ref: PageRef & { kind: 'post' | 'creator' }) {
    const { service, creatorId } = ref;
    if (ref.kind === 'post') {
      const { postId } = ref;
      const view = await api.getPost(service, creatorId, postId).catch(orGone);
      await api.addFavorite({
        service,
        creatorId,
        postId,
        title: view?.post.title || postId,
        creatorName: view?.creator?.name ?? null,
      });
    } else {
      const view = await api.getCreator(service, creatorId).catch(orGone);
      // (A link has the id of a Discord channel, the site its name.)
      const channel = view?.creator.channels?.find((c) => c.id === ref.tag);
      const tag = channel?.name ?? ref.tag ?? null;
      const title = view?.creator.name ?? creatorId;
      await api.addFavorite({ service, creatorId, title, ...(tag ? { tag } : {}) });
    }
  }

  async function add() {
    if (!link.trim()) return;
    adding = true;
    const asked = link;
    const left: string[] = [];
    // (What was typed since, and what did not go in, stays.)
    const empty = () => {
      if (link === asked) link = left.join(' ');
    };
    try {
      const links = await api.parseLinks(asked);
      // Each favorite once, and none that is there already: those would be
      // looked up on the site for nothing and counted as added.
      const have = new Set((items ?? []).map((f) => f.key));
      let added = 0;
      let already = 0;
      const failed: unknown[] = [];
      for (const { ref, url } of links) {
        if (ref.kind !== 'post' && ref.kind !== 'creator') continue;
        const key =
          ref.kind === 'post'
            ? `p:${ref.service}:${ref.creatorId}:${ref.postId}`
            : `c:${watchKey(ref.service, ref.creatorId, ref.tag)}`;
        if (have.has(key)) {
          already += 1;
          continue;
        }
        have.add(key);
        try {
          await bookmark(ref);
          added += 1;
        } catch (e) {
          failed.push(e);
          left.push(url);
        }
      }
      if (added) {
        toast(t('favorites.addedCount', { count: added }), 'success');
        empty();
        await load();
      } else if (already) {
        toast(t('favorites.already'), 'info');
        empty();
      } else if (!failed.length) toast(t('favorites.invalid'), 'warning');
      if (failed.length) {
        const error = describeError(failed[0]);
        toast(t('links.notAdded', { count: failed.length, error }), 'warning');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      adding = false;
    }
  }

  async function queue(keys: string[]) {
    // (A creator's key starts with `c:`: everything they posted.)
    const creators = keys.filter((k) => k.startsWith('c:')).length;
    if (!(await confirmLarge({ creators, posts: keys.length - creators }))) return;
    try {
      const jobs = await api.queueFavorites(keys);
      toast(t('favorites.queued', { count: jobs.length }), 'success', {
        action: { label: t('nav.downloads'), run: () => go('downloads') },
      });
      selected = new Set([...selected].filter((k) => !keys.includes(k)));
      await load();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  /** Asks when more than one star would be gone: several, or a note with it. */
  function askRemove(favs: Favorite[]) {
    if (favs.length > 1 || favs.some((f) => f.note)) removing = favs;
    else void remove(favs);
  }

  async function remove(favs: Favorite[]) {
    const keys = favs.map((f) => f.key);
    removing = [];
    try {
      await api.removeFavorites(keys);
      selected = new Set([...selected].filter((k) => !keys.includes(k)));
      toast(t('favorites.removed'), 'info');
      await load();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  function edit(fav: Favorite) {
    editing = fav;
    editTitle = fav.title;
    editNote = fav.note;
  }

  async function saveEdit() {
    try {
      // Saved from the dialog, which is open only while one is being edited.
      await api.updateFavorite(editing!.key, editTitle, editNote);
      editing = null;
      await load();
    } catch (e) {
      // The dialog stays open so the edit is not lost.
      toast(describeError(e), 'error');
    }
  }

  async function exportList() {
    const path = await pickSavePath(t('common.export'), `pawchive-favorites-${stamp()}.txt`, [
      { name: 'Text', extensions: ['txt'] },
    ]);
    if (!path) return;
    try {
      const count = await api.exportFavorites(path);
      toast(t('favorites.exported', { count }), 'success');
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  async function importList() {
    const path = await pickFile(t('common.import'), [{ name: 'Text', extensions: ['txt'] }]);
    if (!path) return;
    try {
      const count = await api.importFavorites(path);
      toast(t('favorites.addedCount', { count }), count ? 'success' : 'info');
      await load();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  function url(f: Favorite) {
    return f.postId
      ? pageUrls.post(f.service, f.creatorId, f.postId)
      : pageUrls.creator(f.service, f.creatorId, f.tag);
  }

  function toggle(key: string) {
    const next = new Set(selected);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    selected = next;
  }
</script>

<PageHeader title={t('nav.favorites')}>
  {#snippet actions()}
    <Button icon="import" onclick={importList}>{t('common.import')}</Button>
    <Button icon="export" disabled={!items?.length} onclick={exportList}>
      {t('common.export')}
    </Button>
  {/snippet}
</PageHeader>

<form
  class="add"
  onsubmit={(e) => {
    e.preventDefault();
    void add();
  }}
>
  <TextInput
    label={t('favorites.addLabel')}
    placeholder={t('favorites.addPlaceholder')}
    icon="link"
    bind:value={link}
  />
  <Button variant="primary" type="submit" icon="star" loading={adding} disabled={!link.trim()}>
    {t('favorites.add')}
  </Button>
</form>

<div class="toolbar">
  <Segmented
    label={t('favorites.kind')}
    size="sm"
    bind:value={kind}
    options={[
      { value: 'all', label: t('history.all') },
      { value: 'creator', label: t('favorites.creators'), icon: 'account' },
      { value: 'post', label: t('favorites.posts'), icon: 'document' },
    ]}
  />
  <TextInput
    label={t('common.search')}
    placeholder={t('favorites.search')}
    icon="search"
    bind:value={query}
    clearable
  />
  {#if picked.length}
    <span class="bulk" in:fade={{ duration: 150 }}>
      <span class="faint mono-num">{t('selection.count', { count: picked.length })}</span>
      <Button
        size="sm"
        variant="primary"
        icon="download"
        onclick={() => queue(picked.map((f) => f.key))}
      >
        {t('favorites.downloadSelected')}
      </Button>
      <IconButton
        icon="trash"
        label={t('common.remove')}
        tipSide="left"
        onclick={() => askRemove(picked)}
      />
    </span>
  {/if}
</div>

{#if items === null && loadError}
  <Empty icon="error" title={t('common.loadFailed')} body={loadError}>
    <Button icon="retry" onclick={load}>{t('common.retry')}</Button>
  </Empty>
{:else if items && items.length === 0}
  <Empty icon="starOutline" title={t('favorites.emptyTitle')} body={t('favorites.emptyBody')} />
{:else if items && shown.length === 0}
  <Empty compact icon="search" title={t('history.noMatches')} />
{:else}
  <div class="list">
    {#each shown as fav (fav.key)}
      <article
        class="row"
        class:selected={selected.has(fav.key)}
        animate:flip={{ duration: 220, easing: cubicOut }}
      >
        <Checkbox
          checked={selected.has(fav.key)}
          label={fav.title}
          onchange={() => toggle(fav.key)}
        />
        {#if fav.kind === 'creator'}
          <Avatar
            src={pageUrls.icon(fav.service, fav.creatorId)}
            name={fav.title}
            size={64}
            radius="11px"
          />
        {:else}
          <span class="avatar post"><Icon name="document" size={26} /></span>
        {/if}
        <div class="main">
          <button class="title truncate" onclick={() => openLink(url(fav))}>{fav.title}</button>
          <span class="sub truncate">
            <span>
              {fav.kind === 'creator' ? t('favorites.creator') : (fav.creatorName ?? fav.creatorId)}
            </span>
            <span>{serviceLabel(fav.service)}</span>
            {#if fav.tag}<span>{t('creator.tagged', { tag: fav.tag })}</span>{/if}
            <span>{t('favorites.addedAt', { date: fmt.date(fav.addedAt) })}</span>
            {#if fav.lastDownloadedAt}
              <span>
                {t('favorites.lastDownloaded', { time: fmt.relative(fav.lastDownloadedAt) })}
              </span>
            {/if}
          </span>
          {#if fav.note}<span class="note truncate">{fav.note}</span>{/if}
        </div>
        <div class="actions quiet">
          <IconButton
            icon="thumbnails"
            label={t('library.show')}
            onclick={() => openLibrary(fav.service, fav.creatorId, fav.postId)}
          />
          <IconButton
            icon="compass"
            label={t('common.openInBrowse')}
            onclick={() => openLink(url(fav))}
          />
          {#if fav.tag || !isDiscord(fav.service)}
            <IconButton
              icon={isWatched(fav) ? 'bellRing' : 'bell'}
              active={isWatched(fav)}
              label={t(isWatched(fav) ? 'follow.unwatch' : 'follow.watch', { name: who(fav).name })}
              onclick={() => watch(fav)}
            />
          {/if}
          <IconButton
            icon="download"
            label={t('favorites.download')}
            onclick={() => queue([fav.key])}
          />
          <IconButton icon="pencil" label={t('favorites.edit')} onclick={() => edit(fav)} />
          <IconButton
            icon="trash"
            label={t('common.remove')}
            tipSide="left"
            onclick={() => askRemove([fav])}
          />
        </div>
      </article>
    {/each}
  </div>
{/if}

<Dialog
  open={removing.length > 0}
  title={t('favorites.removeTitle', { count: removing.length })}
  confirmLabel={t('common.remove')}
  danger
  onconfirm={() => remove(removing)}
  oncancel={() => (removing = [])}
>
  <p>{t('favorites.removeBody')}</p>
</Dialog>

<Dialog
  open={editing !== null}
  title={t('favorites.edit')}
  confirmLabel={t('common.save')}
  onconfirm={saveEdit}
  oncancel={() => (editing = null)}
>
  <TextInput label={t('favorites.titleLabel')} bind:value={editTitle} />
  <textarea
    class="note-input selectable"
    aria-label={t('favorites.notePlaceholder')}
    rows="4"
    placeholder={t('favorites.notePlaceholder')}
    bind:value={editNote}></textarea>
</Dialog>

<style>
  /* The button drops below the field when the field would get too narrow. */
  .add {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    margin-bottom: 18px;
  }
  .add :global(> :first-child) {
    flex: 1 1 180px;
  }
  .toolbar {
    display: flex;
    gap: 12px;
    align-items: center;
    flex-wrap: wrap;
    margin-bottom: 14px;
  }
  .toolbar :global(.segmented) {
    width: 340px;
  }
  .toolbar :global(> :nth-child(2)) {
    width: 240px;
  }
  .bulk {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-sm);
  }
  .list {
    display: grid;
    gap: 3px;
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  .row {
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 0 var(--pad, 0px);
  }
  .row:hover {
    background: var(--bg-elev);
  }
  .row.selected {
    background: var(--stroke);
  }
  .avatar {
    width: 64px;
    height: 64px;
    flex: none;
    object-fit: cover;
    background: var(--bg-elev-2);
  }
  .avatar.post {
    display: grid;
    place-items: center;
    color: var(--text-dim);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
  }
  .title {
    border: 0;
    background: none;
    padding: 0;
    text-align: left;
    font-size: var(--fs-lg);
    font-weight: 700;
    color: var(--text);
  }
  .title:hover {
    color: var(--second);
  }
  .sub,
  .note {
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .sub {
    display: flex;
    gap: 2px 18px;
  }
  /* The details wrap instead of losing their end. */
  @media (max-width: 1100px) {
    .sub {
      flex-wrap: wrap;
      white-space: normal;
    }
  }
  .note {
    color: var(--text);
  }
  .actions {
    display: flex;
    gap: 2px;
    margin-right: -10px;
  }
  .note-input {
    width: 100%;
    resize: vertical;
    padding: 12px;
    border: 0;
    border-bottom: 2px solid var(--border-strong);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-sm);
    outline: none;
  }
  .note-input:focus {
    border-color: var(--second);
  }
  /* Phones: the buttons on a line of their own, under the title. */
  @media (max-width: 760px) {
    .row {
      flex-wrap: wrap;
      gap: 8px 12px;
    }
    .main {
      flex: 1 1 calc(100% - 96px);
    }
    .actions {
      margin-left: auto;
    }
    /* The details wrap instead of losing their end. */
    .sub {
      flex-wrap: wrap;
      white-space: normal;
    }
    .toolbar :global(.segmented) {
      width: 100%;
    }
    .toolbar :global(> :nth-child(2)) {
      width: 100%;
    }
  }
</style>
