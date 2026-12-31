<script lang="ts">
  import { describeError } from '../../ui/state/errors';
  import { onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api, copyText, openUrl } from '../../lib/api';
  import { htmlToText } from '../../lib/text';
  import { pageUrls, serviceLabel, watchKey } from '../../lib/urls';
  import FollowButtons from './FollowButtons.svelte';
  import { followed } from './follow.svelte';
  import { loadHidden } from './hidden.svelte';
  import {
    FILE_CATEGORIES,
    type FileCategory,
    type JobOverrides,
    type Post,
    type PostView,
  } from '../../lib/types';
  import { app, fmt, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import { onListsChange, onStale } from './marks.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Avatar from '../../ui/components/Avatar.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import DownloadBar from './DownloadBar.svelte';
  import { queueJob } from './queue';
  import FileTile from './FileTile.svelte';
  import SharePicker, { type Picked } from './SharePicker.svelte';
  import OlderVersions from './OlderVersions.svelte';
  import Lightbox from './Lightbox.svelte';
  import { rememberRecent } from './batch.svelte';

  let {
    service,
    creatorId,
    postId,
    ontitle,
    active = true,
  }: {
    service: string;
    creatorId: string;
    postId: string;
    /** Called with the post's title once it is known. */
    ontitle?: (title: string) => void;
    /** It is the page on top, not one kept for going back. */
    active?: boolean;
  } = $props();

  let view = $state<PostView | null>(null);
  let error = $state<string | null>(null);
  let selected = $state(new Set<number>());
  let allTags = $state(false);
  let filter = $state<Set<FileCategory>>(new Set());
  let hideDownloaded = $state(false);
  let tab = $state<'files' | 'text' | 'links' | 'older'>('files');
  let busy = $state(false);
  let favorite = $state(false);
  /** Whether the post's creator is watched and starred. */
  let creatorMarks = $state({ watched: false, favorite: false });
  const marksIn = (watched: Set<string>, favorites: Set<string>) => {
    creatorMarks = {
      watched: watched.has(watchKey(service, creatorId)),
      favorite: favorites.has(`c:${service}:${creatorId}`),
    };
  };
  let lastIndex: number | null = null;

  const post = $derived(view?.post ?? null);
  // The rest is only read once the post is there.
  const files = $derived(view!.post.files);
  const known = $derived(new Set(view!.known));
  const counts = $derived.by(() => {
    const result = new Map<FileCategory, number>();
    for (const file of files) result.set(file.category, (result.get(file.category) ?? 0) + 1);
    return result;
  });
  const visible = $derived(
    files.filter(
      (f) =>
        (filter.size === 0 || filter.has(f.category)) &&
        !(hideDownloaded && f.hash && known.has(f.hash)),
    ),
  );
  const allVisibleSelected = $derived(
    visible.length > 0 && visible.every((f) => selected.has(f.index)),
  );
  const text = $derived(htmlToText(view!.post.contentHtml));
  const outside = $derived(view!.post.links ?? []);
  const passwords = $derived(view!.post.passwords ?? []);
  const hostOf = (url: string) => {
    try {
      return new URL(url).hostname.replace(/^www\./, '');
    } catch {
      return url;
    }
  };

  async function copyAll() {
    const lines = [...outside];
    if (passwords.length) lines.push('', ...passwords);
    await copyText(lines.join('\n'));
    toast(t('common.copied'), 'success', { duration: 1400 });
  }

  /** The link whose files are being picked, in a dialog. */
  let choosing = $state<string | null>(null);

  /**
   * Downloads the files behind one outside link into the post's folder: all
   * the filters let through, or those picked.
   */
  async function downloadLink(post: Post, url: string, picked?: Picked) {
    // A locked link is opened in the dialog first.
    if (!picked && url.includes('#P!')) {
      choosing = url;
      return;
    }
    const queued = await queueJob(
      {
        kind: 'posts',
        title: post.title || post.id,
        creator: view?.creator
          ? { service: view.creator.service, id: view.creator.id, name: view.creator.name }
          : null,
        posts: [{ post, fileIndexes: [] }],
        options: {
          // (All its links stay with the post, so this one's folder is the
          // same as when the whole post is downloaded.)
          onlyLinks: [url],
          ...(picked?.files ? { linkFiles: picked.files } : {}),
          ...(picked?.opened ? { openedLink: picked.opened } : {}),
          downloadLinks: true,
          saveContent: 'none',
          saveMetadata: false,
          saveComments: false,
          linksInComments: false,
          saveOlder: false,
        },
      },
      t('toast.queuedLink'),
      null,
      picked?.size,
    );
    if (queued) choosing = null;
  }

  async function copyOne(value: string) {
    await copyText(value);
    toast(t('common.copied'), 'success', { duration: 1400 });
  }
  const previewOnly = $derived(files.filter((f) => f.previewOnly).length);
  const creatorName = $derived(view!.creator?.name ?? view!.post.creatorId);

  async function load() {
    error = null;
    try {
      const loaded = await api.getPost(service, creatorId, postId);
      view = loaded;
      favorite = loaded.favorite;
      const fast = app.settings.fastMode;
      selected = new Set(
        loaded.post.files
          .filter((f) => fast || app.settings.categories[f.category])
          .map((f) => f.index),
      );
      rememberRecent({
        url: loaded.post.url,
        title: loaded.post.title || loaded.post.id,
        kind: 'post',
        at: Date.now(),
      });
      ontitle?.(loaded.post.title || loaded.post.id);
      void loadHidden();
      const now = await followed();
      marksIn(now.watched, now.favorites);
    } catch (e) {
      error = describeError(e);
    }
  }

  onMount(load);

  // Which files are saved can have changed since the post came.
  onStale(
    () => active,
    async () => {
      const hashes = view?.post.files.flatMap((f) => (f.hash ? [f.hash] : [])) ?? [];
      if (!hashes.length) return;
      const marks = await api.postMarks([], hashes).catch(() => null);
      if (marks) view!.known = marks.known;
    },
  );

  onListsChange(({ watched, favorites }) => {
    marksIn(watched, favorites);
    if (view)
      favorite = favorites.has(`p:${view.post.service}:${view.post.creatorId}:${view.post.id}`);
  });

  function toggleFilter(category: FileCategory) {
    const next = new Set(filter);
    if (next.has(category)) next.delete(category);
    else next.add(category);
    filter = next;
  }

  // Images (and anything with a thumbnail) can be looked at in the viewer,
  // and videos played there, straight from the site.
  const viewable = $derived(
    visible.filter((f) => f.thumbnailUrl || (f.category === 'video' && f.url && !f.previewOnly)),
  );
  let viewing = $state<number | null>(null);

  function toggleOne(index: number) {
    const next = new Set(selected);
    if (next.has(index)) next.delete(index);
    else next.add(index);
    selected = next;
  }

  function onselect(index: number, event: MouseEvent) {
    const next = new Set(selected);
    const position = visible.findIndex((f) => f.index === index);
    // The last one clicked may be filtered out by now: then it is a click.
    const from = visible.findIndex((f) => f.index === lastIndex);
    if (event.shiftKey && from >= 0) {
      const [a, b] = from < position ? [from, position] : [position, from];
      const on = !selected.has(index);
      for (const f of visible.slice(a, b + 1)) {
        if (on) next.add(f.index);
        else next.delete(f.index);
      }
    } else if (next.has(index)) next.delete(index);
    else next.add(index);
    lastIndex = index;
    selected = next;
  }

  function selectVisible(on: boolean) {
    const next = new Set(selected);
    for (const f of visible) {
      if (on) next.add(f.index);
      else next.delete(f.index);
    }
    selected = next;
  }

  function invert() {
    const next = new Set<number>();
    for (const f of files) if (!selected.has(f.index)) next.add(f.index);
    selected = next;
  }

  async function download(post: Post, options: JobOverrides) {
    const fileIndexes = [...selected].sort((a, b) => a - b);
    // No file picked and the text unticked: there is nothing to save.
    if (!fileIndexes.length && options.saveContent === 'none') {
      toast(t('post.nothingToSave'), 'warning');
      return;
    }
    busy = true;
    await queueJob(
      {
        kind: 'posts',
        title: post.title || post.id,
        creator: { service: post.service, id: post.creatorId, name: creatorName },
        posts: [{ post, fileIndexes }],
        options,
      },
      fileIndexes.length
        ? t('toast.queuedFiles', { count: fileIndexes.length })
        : t('toast.queuedPost'),
      post.files.find((f) => selected.has(f.index) && f.url)?.url,
    );
    busy = false;
  }

  async function toggleFavorite(post: Post) {
    try {
      if (favorite) {
        await api.removeFavorites([`p:${post.service}:${post.creatorId}:${post.id}`]);
        favorite = false;
        toast(t('favorites.removed'), 'info');
      } else {
        await api.addFavorite({
          service: post.service,
          creatorId: post.creatorId,
          postId: post.id,
          title: post.title || post.id,
          creatorName,
        });
        favorite = true;
        toast(t('favorites.added'), 'success');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  async function copy() {
    await copyText(text);
    toast(t('common.copied'), 'success');
  }

  /** The kinds to choose from; with a single one there is no choice. */
  const kinds = $derived(
    counts.size > 1 || filter.size ? FILE_CATEGORIES.filter((c) => counts.has(c)) : [],
  );
</script>

{#if error}
  <LoadError title={t('post.loadFailed')} {error} onretry={load} />
{:else if !post || !view}
  <div class="loading"><Spinner size={22} /><span>{t('post.loading')}</span></div>
{:else}
  <article class="post" in:fade={{ duration: 200 }}>
    <header class="intro">
      <button
        class="avatar-btn"
        aria-label={t('browse.openCreator')}
        onclick={() => openLink(pageUrls.creator(post.service, post.creatorId))}
        data-tip={t('browse.openCreator')}
      >
        <Avatar
          src={view.creator?.iconUrl}
          name={view.creator?.name ?? post.creatorId}
          size={64}
          radius="16px"
        />
      </button>
      <div class="meta">
        <h2 class="title selectable" data-tip={post.title}>{post.title || t('common.untitled')}</h2>
        <!-- Parts wrap as a whole, each separator ending its line. -->
        <p class="sub">
          <span class="part creator">
            <button
              class="crumb"
              onclick={() => openLink(pageUrls.creator(post.service, post.creatorId))}
            >
              {creatorName}
            </button><span class="sep">/</span>
          </span>
          <span class="part">{serviceLabel(post.service)}<span class="sep">/</span></span>
          {#if post.published}
            <span class="part">{fmt.date(post.published)}<span class="sep">/</span></span>
          {/if}
          <span class="part">{t('post.files', { count: post.files.length })}</span>
          <span class="part follow-part">
            <FollowButtons
              who={{ service: post.service, creatorId: post.creatorId, name: creatorName }}
              watched={creatorMarks.watched}
              favorite={creatorMarks.favorite}
              onchange={(next) => (creatorMarks = next)}
              post
            />
          </span>
        </p>
        {#if post.tags.length}
          <div class="tags">
            {#each allTags ? post.tags : post.tags.slice(0, 12) as tag, i (`${tag}:${i}`)}
              <button
                class="tag"
                data-tip={t('post.tagHint')}
                onclick={() => openLink(pageUrls.creator(post.service, post.creatorId, tag))}
              >
                #{tag}
              </button>
            {/each}
            {#if post.tags.length > 12 && !allTags}
              <button class="tag" onclick={() => (allTags = true)}>
                {t('post.moreTags', { count: post.tags.length - 12 })}
              </button>
            {/if}
          </div>
        {/if}
      </div>
      <div class="head-actions">
        {#if post.prevId}
          <IconButton
            icon="chevronLeft"
            label={t('browse.newerPost')}
            onclick={() =>
              openLink(pageUrls.post(post.service, post.creatorId, post.prevId as string))}
          />
        {/if}
        {#if post.nextId}
          <IconButton
            icon="chevronRight"
            label={t('browse.olderPost')}
            onclick={() =>
              openLink(pageUrls.post(post.service, post.creatorId, post.nextId as string))}
          />
        {/if}
        <IconButton
          icon={favorite ? 'star' : 'starOutline'}
          active={favorite}
          label={favorite ? t('favorites.remove') : t('favorites.add')}
          onclick={() => toggleFavorite(post)}
        />
        <IconButton
          icon="external"
          label={t('browse.openSite')}
          tipSide="left"
          onclick={() => openUrl(post.url)}
        />
      </div>
    </header>

    <div class="tabs">
      <Segmented
        label={t('post.view')}
        size="sm"
        bind:value={tab}
        options={[
          { value: 'files', label: t('post.files', { count: post.files.length }), icon: 'layers' },
          { value: 'text', label: t('post.text'), icon: 'text' },
          ...(outside.length || passwords.length
            ? [
                {
                  value: 'links' as const,
                  label: t('post.links', { count: outside.length + passwords.length }),
                  icon: 'link' as const,
                },
              ]
            : []),
          ...(view.mayHaveOlder
            ? [{ value: 'older' as const, label: t('older.tab'), icon: 'history' as const }]
            : []),
        ]}
      />
      {#if tab === 'files' && post.files.length}
        <div class="filters">
          {#each kinds as category (category)}
            <Chip
              label={t(`category.${category}`)}
              count={counts.get(category)}
              active={filter.has(category)}
              onclick={() => toggleFilter(category)}
            />
          {/each}
          {#if known.size || hideDownloaded}
            <Chip
              icon="eyeOff"
              label={t('post.hideDownloaded')}
              active={hideDownloaded}
              onclick={() => (hideDownloaded = !hideDownloaded)}
            />
          {/if}
        </div>
        <div class="sel">
          <Button size="sm" variant="ghost" onclick={() => selectVisible(!allVisibleSelected)}>
            {allVisibleSelected ? t('common.selectNone') : t('common.selectAll')}
          </Button>
          <Button size="sm" variant="ghost" onclick={invert}>{t('common.invert')}</Button>
        </div>
      {/if}
    </div>

    {#if tab === 'files'}
      {#if post.files.length === 0}
        <Empty compact icon="file" title={t('post.noFiles')} body={t('post.noFilesHint')} />
      {:else}
        {#if previewOnly}
          <p class="notice">
            <Icon name="info" />
            <span class="brief">
              {app.settings.previewOnly === 'relay'
                ? t('post.previewNoticeRelay', { count: previewOnly })
                : t('post.previewNotice', { count: previewOnly })}
            </span>
          </p>
        {/if}
        <div
          class="grid"
          role="listbox"
          aria-multiselectable="true"
          aria-label={t('post.filesLabel')}
        >
          {#each visible as file (file.index)}
            <FileTile
              {file}
              selected={selected.has(file.index)}
              dim={selected.size > 0}
              downloaded={Boolean(file.hash && known.has(file.hash))}
              relay={app.settings.previewOnly === 'relay'}
              onselect={(e) => onselect(file.index, e)}
              onpreview={() => (viewing = viewable.findIndex((f) => f.index === file.index))}
            />
          {/each}
        </div>
      {/if}
    {:else if tab === 'links'}
      <p class="notice"><Icon name="info" />{t('post.linksHint')}</p>
      <div class="text-actions">
        <Button size="sm" variant="ghost" icon="copy" onclick={copyAll}>{t('post.copyAll')}</Button>
      </div>
      <ul class="links">
        {#each outside as url (url)}
          <li>
            <Icon name="link" />
            <span class="host">{hostOf(url)}</span>
            <span class="url truncate selectable" data-tip={url}>{url}</span>
            {#if view.downloadable.includes(url)}
              <IconButton
                size="sm"
                icon="list"
                label={t('share.choose')}
                onclick={() => (choosing = url)}
              />
              <IconButton
                size="sm"
                icon="download"
                label={t('post.downloadLink')}
                onclick={() => downloadLink(post, url)}
              />
            {:else}
              <span class="only-browser">{t('link.needsBrowser')}</span>
            {/if}
            <IconButton
              size="sm"
              icon="copy"
              label={t('common.copy')}
              onclick={() => copyOne(url)}
            />
            <IconButton
              size="sm"
              icon="external"
              label={t('link.openBrowser')}
              tipSide="left"
              onclick={() => openUrl(url)}
            />
          </li>
        {/each}
        {#each passwords as password (password)}
          <li>
            <Icon name="lock" />
            <span class="host">{t('post.password')}</span>
            <code class="url truncate selectable">{password}</code>
            <IconButton
              size="sm"
              icon="copy"
              label={t('common.copy')}
              tipSide="left"
              onclick={() => copyOne(password)}
            />
          </li>
        {/each}
      </ul>
    {:else if tab === 'older'}
      <OlderVersions {post} {creatorName} />
    {:else if text}
      <div class="text-actions">
        <Button size="sm" variant="ghost" icon="copy" onclick={copy}>{t('common.copy')}</Button>
      </div>
      <pre class="text selectable">{text}</pre>
    {:else}
      <Empty compact icon="text" title={t('post.noText')} />
    {/if}

    <Dialog
      open={choosing !== null}
      title={t('share.choose')}
      width={620}
      oncancel={() => (choosing = null)}
    >
      {#if choosing}
        {@const url = choosing}
        <div class="chooser">
          <p class="choosing truncate selectable" data-tip={url}>{url}</p>
          <SharePicker {url} {passwords} ondownload={(picked) => downloadLink(post, url, picked)} />
        </div>
      {/if}
    </Dialog>

    <Lightbox
      files={viewable}
      index={viewing}
      {selected}
      onindex={(i) => (viewing = i)}
      ontoggle={toggleOne}
    />

    <!-- Of an older version, what is gone is saved with a button there. -->
    {#if tab !== 'older'}
      <DownloadBar
        label={selected.size
          ? t('post.download', { count: selected.size })
          : t('post.downloadNothing')}
        disabled={selected.size === 0 && !text}
        summary={post.files.length
          ? t('post.selected', { count: selected.size, total: post.files.length })
          : undefined}
        {busy}
        ondownload={(options) => download(post, options)}
      />
    {/if}
  </article>
{/if}

<style>
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 80px 0;
    color: var(--text-dim);
  }
  /* As high as the page, so the download bar is always at its foot. */
  .post {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 22px;
    min-width: 0;
  }
  .post > :global(.bar) {
    margin-top: auto;
  }
  .intro {
    display: flex;
    gap: 20px;
    align-items: center;
  }
  .avatar-btn {
    display: block;
    line-height: 0;
    padding: 0;
    border: 0;
    background: none;
    border-radius: 16px;
  }
  .meta {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 4px;
  }
  .title {
    font-size: var(--fs-2xl, 28px);
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    overflow-wrap: anywhere;
  }
  .sub {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .part {
    white-space: nowrap;
  }
  .follow-part {
    margin-inline-start: 10px;
  }
  /* With large text a date alone can be as wide as the screen. */
  :global(.phone) .part {
    white-space: normal;
  }
  /* A long name wraps inside its button; the slash stays after it. */
  .part.creator {
    white-space: normal;
    display: inline-flex;
    align-items: baseline;
    min-width: 0;
    max-width: 100%;
  }
  .part.creator .crumb {
    min-width: 0;
    text-align: start;
    overflow-wrap: anywhere;
  }
  .part.creator .sep {
    flex: none;
  }
  .crumb {
    border: 0;
    background: none;
    padding: 0;
    color: var(--text);
    font-weight: 700;
  }
  .crumb:hover {
    color: var(--second);
  }
  .sep {
    margin: 0 0.6em;
    color: var(--text-faint);
  }
  .links {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  /* The signs go below the address where there is no room beside it. */
  .links li {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: center;
    gap: 4px 10px;
    min-width: 0;
    padding: 8px 0;
  }
  .links .host {
    flex: none;
    font-weight: 600;
    font-size: var(--fs-sm);
  }
  .links .url {
    flex: 1 1 160px;
    min-width: 0;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 8px;
    margin-top: 2px;
  }
  .tag {
    max-width: 100%;
    padding: 0;
    border: 0;
    background: none;
    overflow-wrap: anywhere;
    text-align: start;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .tag:hover {
    color: var(--second);
  }
  .head-actions {
    display: flex;
    gap: 2px;
    flex: none;
  }
  /* Phones: the creator, the date and the buttons on one row beside a
     smaller picture, and the title under them across the whole width. */
  @media (max-width: 760px) {
    .intro {
      display: grid;
      grid-template-columns: auto minmax(0, 1fr) auto;
      grid-template-areas:
        'avatar sub actions'
        'title title title'
        'tags tags tags';
      gap: 10px 12px;
      align-items: center;
    }
    .meta {
      display: contents;
    }
    .avatar-btn {
      grid-area: avatar;
    }
    .avatar-btn :global(.avatar) {
      width: 44px;
      height: 44px;
      border-radius: 12px;
    }
    .sub {
      grid-area: sub;
      line-height: 1.45;
    }
    .title {
      grid-area: title;
    }
    .tags {
      grid-area: tags;
      margin-top: -4px;
    }
    .head-actions {
      grid-area: actions;
    }
  }
  /* Narrow phones: the buttons go under the byline, which keeps the width. */
  @media (max-width: 400px) {
    .intro {
      grid-template-columns: auto minmax(0, 1fr);
      grid-template-areas:
        'avatar sub'
        'avatar actions'
        'title title'
        'tags tags';
      gap: 6px 12px;
    }
    .avatar-btn {
      align-self: start;
    }
    .head-actions {
      justify-self: start;
      margin-left: -6px;
    }
  }
  /* The same with large system text (App.svelte). */
  :global(.tight) .intro {
    grid-template-columns: auto minmax(0, 1fr);
    grid-template-areas:
      'avatar sub'
      'avatar actions'
      'title title'
      'tags tags';
    gap: 6px 12px;
  }
  :global(.tight) .avatar-btn {
    align-self: start;
  }
  :global(.tight) .head-actions {
    justify-self: start;
    margin-left: -6px;
  }
  .tabs {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }
  .sel {
    display: flex;
    align-items: center;
    gap: 4px 18px;
    flex-wrap: wrap;
  }
  .filters {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    gap: 6px;
  }
  /* Less room: the kinds go on a line of their own. */
  @media (max-width: 1365px) {
    .filters {
      order: 1;
      flex-basis: 100%;
    }
  }
  @media (max-width: 760px) {
    .post {
      gap: 14px;
    }
  }
  .notice {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  /* The files themselves say it too. */
  @media (max-width: 760px) {
    .brief {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(188px, 1fr));
    gap: 3px;
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  .only-browser {
    flex: none;
    font-size: var(--fs-sm);
    color: var(--warning);
  }
  .chooser {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
    min-width: 0;
  }
  .choosing {
    margin: 0;
    font-size: var(--fs-sm);
  }
  .text-actions {
    display: flex;
    justify-content: flex-end;
    margin-bottom: -8px;
  }
  .text {
    margin: 0;
    max-width: 76ch;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: inherit;
    font-size: 16px;
    line-height: 1.75;
    color: var(--text);
  }
</style>
