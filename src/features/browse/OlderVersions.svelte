<script lang="ts">
  /**
   * What changed in a post since the site first took it in: the files, the
   * title and the text of an older version beside today's.
   */
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { changesOf } from '../../lib/changes';
  import { siteSrc } from '../../lib/media';
  import { CATEGORY_ICON } from '../../lib/text';
  import type { OlderPost, Post, PostFile } from '../../lib/types';
  import Button from '../../ui/components/Button.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import LoadError from '../../ui/components/LoadError.svelte';
  import Select from '../../ui/components/Select.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import Lightbox from './Lightbox.svelte';
  import { queueJob } from './queue';

  let { post, creatorName }: { post: Post; creatorName: string } = $props();

  let versions = $state.raw<OlderPost[] | null>(null);
  let error = $state<string | null>(null);
  let chosen = $state('');
  let busy = $state(false);

  async function load() {
    error = null;
    try {
      versions = await api.getOlderPosts(post.service, post.creatorId, post.id);
      chosen = versions[0]?.id ?? '';
    } catch (e) {
      error = describeError(e);
    }
  }
  onMount(load);

  const version = $derived(versions?.find((v) => v.id === chosen) ?? null);
  const changes = $derived(version && changesOf(version.post, post));
  const known = $derived(new Set(version?.known));
  const dateOf = (p: Post) => p.edited ?? p.published ?? p.added;
  const named = (v: OlderPost) => {
    const date = dateOf(v.post);
    return date ? `${fmt.date(date)} (${v.id})` : v.id;
  };

  /** The groups of files, each with its own order in the viewer. (These and
      the lines are only asked for with a version on show.) */
  const groups = $derived(
    [
      { id: 'gone', title: t('older.gone'), files: changes!.gone },
      { id: 'added', title: t('older.added'), files: changes!.added },
    ].filter((g) => g.files.length),
  );
  const viewable = (f: PostFile) =>
    Boolean(f.thumbnailUrl || (f.category === 'video' && f.url && !f.previewOnly));
  const shown = $derived(groups.flatMap((g) => g.files).filter(viewable));
  let viewing = $state<number | null>(null);

  /** Text that did not change is left out, but for the lines beside. */
  const lines = $derived.by(() => {
    const all = changes!.text;
    const near = (i: number) =>
      [i - 2, i - 1, i, i + 1, i + 2].some((n) => all[n] && all[n].kind !== 'same');
    const kept: Array<{ kind: 'same' | 'gone' | 'new' | 'cut'; text: string }> = [];
    all.forEach((line, i) => {
      if (near(i)) kept.push(line);
      else if (kept.at(-1)?.kind !== 'cut') kept.push({ kind: 'cut', text: '…' });
    });
    return kept;
  });

  async function save() {
    busy = true;
    await queueJob(
      {
        kind: 'posts',
        title: post.title || post.id,
        creator: { service: post.service, id: post.creatorId, name: creatorName },
        posts: [{ post, fileIndexes: [] }],
        options: {
          mode: 'individual',
          saveContent: 'txt',
          saveMetadata: false,
          saveComments: false,
          linksInComments: false,
          downloadLinks: false,
          saveOlder: true,
        },
      },
      t('toast.queuedPost'),
      changes?.gone.find((f) => f.url)?.url,
    );
    busy = false;
  }
</script>

{#if error}
  <LoadError title={t('older.loadFailed')} {error} onretry={load} />
{:else if !versions}
  <div class="loading"><Spinner size={22} /><span>{t('older.loading')}</span></div>
{:else if !version || !changes}
  <Empty compact icon="history" title={t('older.none')} body={t('older.noneHint')} />
{:else}
  <div class="top">
    <div class="which">
      {#if versions.length > 1}
        <span class="word">{t('older.compare')}</span>
        <Select
          label={t('older.compare')}
          bind:value={chosen}
          options={versions.map((v) => ({ value: v.id, label: named(v) }))}
        />
      {:else}
        <p class="word">{t('older.since', { date: named(version) })}</p>
      {/if}
    </div>
    {#if changes.gone.length || changes.title || lines.some((l) => l.kind === 'gone')}
      <Button icon="download" loading={busy} onclick={save}>{t('older.save')}</Button>
    {/if}
  </div>

  {#if !groups.length && !changes.title && !lines.length}
    <Empty compact icon="check" title={t('older.same')} body={t('older.sameHint')} />
  {/if}

  {#if changes.title}
    <section>
      <h3>{t('older.title')}</h3>
      <p class="line gone"><span class="sign">-</span>{version.post.title}</p>
      <p class="line new"><span class="sign">+</span>{post.title}</p>
    </section>
  {/if}

  {#each groups as group (group.id)}
    <section>
      <h3>
        <span>{group.title}</span> <span class="count">{fmt.number(group.files.length)}</span>
      </h3>
      <ul class="files">
        {#each group.files as file (file.index)}
          <li>
            <button
              class="file"
              disabled={!viewable(file)}
              aria-label={t('older.view', { name: file.name })}
              onclick={() => (viewing = shown.indexOf(file))}
            >
              <span class="thumb">
                <Icon name={CATEGORY_ICON[file.category]} size={34} />
                {#if file.thumbnailUrl}
                  <img
                    src={siteSrc(file.thumbnailUrl)}
                    alt=""
                    loading="lazy"
                    onerror={(e) => ((e.currentTarget as HTMLElement).hidden = true)}
                  />
                {/if}
              </span>
              <span class="name">{file.name}</span>
              {#if file.hash && known.has(file.hash)}
                <span class="state">{t('file.downloaded')}</span>
              {:else if file.previewOnly}
                <span class="state">{t('file.preview')}</span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    </section>
  {/each}

  {#if lines.length}
    <section>
      <h3>{t('post.text')}</h3>
      <div class="text selectable">
        {#each lines as line, i (i)}
          <p class="line {line.kind}">
            <span class="sign">
              {line.kind === 'gone' ? '-' : line.kind === 'new' ? '+' : ''}
            </span>{line.text}
          </p>
        {/each}
      </div>
    </section>
  {/if}

  <Lightbox files={shown} index={viewing} onindex={(i) => (viewing = i)} />
{/if}

<style>
  .loading {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 60px 0;
    color: var(--text-dim);
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px 24px;
  }
  .which {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 16px;
    min-width: 0;
  }
  .word {
    color: var(--text-dim);
  }
  section {
    display: grid;
    gap: 12px;
    min-width: 0;
  }
  h3 {
    font-size: var(--fs-lg);
    font-weight: 700;
  }
  .count {
    margin-left: 0.4em;
    color: var(--text-dim);
    font-weight: 500;
  }
  .files {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 16px 12px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .file {
    display: grid;
    gap: 6px;
    width: 100%;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    text-align: start;
  }
  .thumb {
    position: relative;
    display: grid;
    place-items: center;
    aspect-ratio: 1;
    overflow: hidden;
    background: var(--bg-elev-2);
    color: var(--text-faint);
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .file:hover:enabled .thumb,
  .file:focus-visible .thumb {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-sm);
  }
  .state {
    margin-top: -4px;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .text {
    max-width: 84ch;
  }
  .line {
    display: flex;
    gap: 12px;
    min-height: 1.7em;
    padding: 2px 12px 2px 0;
    line-height: 1.7;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    border-left: 3px solid transparent;
    color: var(--text-dim);
  }
  .sign {
    flex: none;
    width: 1.4em;
    text-align: center;
    font-weight: 700;
  }
  .line.gone {
    border-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 12%, transparent);
    color: var(--text);
  }
  .line.new {
    border-color: var(--success);
    background: color-mix(in srgb, var(--success) 12%, transparent);
    color: var(--text);
  }
  .gone .sign {
    color: var(--danger);
  }
  .new .sign {
    color: var(--success);
  }
</style>
