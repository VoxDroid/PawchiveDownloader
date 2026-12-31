<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { api, pickFolder } from '../../lib/api';
  import { serviceLabel } from '../../lib/urls';
  import type {
    OrganizeCandidate,
    OrganizeFound,
    OrganizeMove,
    OrganizePreview,
    OrganizeStatus,
  } from '../../lib/types';
  import { app, fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Numbers from '../../ui/components/Numbers.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Progress from '../../ui/components/Progress.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import VirtualList from '../../ui/components/VirtualList.svelte';

  const BUSY = ['posts', 'hashing', 'applying', 'remembering', 'undoing'];

  /** The folder picked, or null for the download folder. */
  let source = $state<string | null>(null);
  let found = $state<OrganizeFound | null>(null);
  let finding = $state(false);
  /** `service:id` of the creators ticked. */
  let ticked = $state(new Set<string>());
  let extra = $state<OrganizeCandidate[]>([]);
  let link = $state('');
  let adding = $state(false);
  let status = $state<OrganizeStatus | null>(null);
  let preview = $state<OrganizePreview | null>(null);
  let filter = $state('');
  let confirming = $state<'apply' | 'undo' | null>(null);
  let starting = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;

  const busy = $derived(!!status && BUSY.includes(status.phase));
  // On Android nothing is moved: the files are only remembered.
  const android = $derived(isAndroid());
  /** Whether remembering would add anything. */
  const news = $derived(!!preview && preview.newFiles + preview.newPosts > 0);
  const key = (c: { service: string; id: string }) => `${c.service}:${c.id}`;
  const creators = $derived([...(found?.creators ?? []), ...extra]);
  const chosen = $derived(creators.filter((c) => ticked.has(key(c))));
  const shownMoves = $derived.by(() => {
    // Listed only while a plan is shown.
    const moves = preview!.moves;
    const q = filter.trim().toLowerCase();
    if (!q) return moves;
    return moves.filter(
      (m) =>
        m.from.toLowerCase().includes(q) ||
        m.to.toLowerCase().includes(q) ||
        m.title.toLowerCase().includes(q),
    );
  });

  /** The backend's short codes, said in words. */
  function message(e: unknown): string {
    const code = String((e as { message?: string })?.message ?? e);
    const known: Record<string, string> = {
      busy: t('organize.error.busy'),
      'no-creators': t('organize.error.noCreators'),
      'folder-missing': t('organize.error.folderMissing'),
      'nothing-to-undo': t('organize.error.nothingToUndo'),
      'no-plan': t('organize.error.noPlan'),
      'stale-plan': t('organize.error.stalePlan'),
      'no-posts': t('organize.error.noPosts'),
      'downloads-running': t('organize.error.downloadsRunning'),
      cancelled: t('organize.cancelled'),
    };
    return known[code] ?? describeError(e);
  }

  async function refresh() {
    timer = null;
    try {
      const next = await api.organizeStatus();
      const was = status?.phase;
      status = next;
      if (next.phase === 'ready' && (was !== 'ready' || !preview)) {
        preview = await api.organizePreview();
      }
      if (next.phase !== 'ready' && next.phase !== 'done') preview = null;
      if (was && BUSY.includes(was) && next.phase === 'failed' && next.error) {
        toast(message(next.error), 'error');
      }
    } catch (e) {
      toast(describeError(e), 'error');
    }
    // A failed look is tried again while something runs.
    if (!left && status && BUSY.includes(status.phase)) timer = setTimeout(refresh, 400);
  }

  onMount(() => void refresh());
  /** The page was left, maybe while a look at the run is on its way. */
  let left = false;
  onDestroy(() => {
    left = true;
    if (timer) clearTimeout(timer);
  });

  async function chooseFolder() {
    const picked = await pickFolder(t('organize.folder'), source ?? app.settings.downloadDir);
    if (picked) {
      source = picked;
      found = null;
    }
  }

  async function find() {
    finding = true;
    const asked = source;
    try {
      const answer = await api.organizeFind(asked);
      // Another folder was chosen meanwhile.
      if (source !== asked) return;
      found = answer;
      extra = [];
      // Creators whose files the app recorded are certain; the rest too, as
      // the user sees and can untick them.
      ticked = new Set(found.creators.map(key));
    } catch (e) {
      toast(message(e), 'error');
    } finally {
      finding = false;
    }
  }

  async function add() {
    const text = link.trim();
    if (!text || adding) return;
    adding = true;
    try {
      const ref = (await api.parseLinks(text))[0]?.ref;
      if (!ref || ref.kind !== 'creator') {
        toast(t('organize.notCreator'), 'warning');
        return;
      }
      const c: OrganizeCandidate = {
        service: ref.service,
        id: ref.creatorId,
        name: ref.creatorId,
        files: 0,
        recorded: false,
      };
      if (!creators.some((x) => key(x) === key(c))) extra = [...extra, c];
      ticked = new Set([...ticked, key(c)]);
      link = '';
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      adding = false;
    }
  }

  function toggle(c: OrganizeCandidate, on: boolean) {
    const next = new Set(ticked);
    if (on) next.add(key(c));
    else next.delete(key(c));
    ticked = next;
  }

  async function start(run: () => Promise<void>) {
    starting = true;
    try {
      await run();
    } catch (e) {
      toast(message(e), 'error');
    }
    try {
      await refresh();
    } finally {
      starting = false;
      confirming = null;
    }
  }

  const scan = () =>
    start(() =>
      api.organizeScan(
        source,
        chosen.map((c) => ({ service: c.service, id: c.id, name: c.name })),
      ),
    );
  const apply = () => start(() => api.organizeApply());
  const remember = () => start(() => api.organizeRemember());
  const undo = () => start(() => api.organizeUndo());

  async function cancel() {
    try {
      await api.organizeCancel();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  /** Drops the plan or the result shown and goes back to the start. */
  async function startOver() {
    preview = null;
    filter = '';
    try {
      await api.organizeCancel();
    } catch (e) {
      toast(describeError(e), 'error');
    }
    await refresh();
  }

  const runLabel = $derived.by(() => {
    const { phase, current } = status!;
    if (phase === 'posts') return t('organize.readingPosts', { name: current });
    if (phase === 'hashing') return t('organize.readingFiles');
    if (phase === 'remembering') return t('organize.remembering');
    if (phase === 'undoing') return t('organize.undoing');
    return t('organize.moving');
  });
  const rowKey = (m: OrganizeMove) => `${m.from}>${m.to}`;
  /** The site and how a creator was found, as one line. */
  const sourceOf = (c: OrganizeCandidate) =>
    [
      serviceLabel(c.service),
      c.recorded ? t('organize.recorded') : c.files ? t('organize.fromFolder') : '',
    ]
      .filter(Boolean)
      .join(', ');
  /** A path's folders (with the last slash) and its file name, so a long
   * path is cut in its folders and the name stays readable. */
  const splitAt = (path: string) => Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  const dirOf = (path: string) => path.slice(0, splitAt(path) + 1);
  const fileOf = (path: string) => path.slice(splitAt(path) + 1);
</script>

<section class="card">
  <header class="head">
    <div>
      <h3>{t('organize.title')}</h3>
      <p class="lead">{t('organize.body')}</p>
    </div>
  </header>

  {#if busy && status}
    <div class="running" aria-live="polite">
      <div class="run-head">
        <strong>{runLabel}</strong>
        {#if status.total > 0}
          <span class="mono-num faint">
            {t('organize.step', {
              done: fmt.number(status.done),
              total: fmt.number(status.total),
            })}
          </span>
        {/if}
      </div>
      <Progress
        value={status.total ? status.done / status.total : 0}
        indeterminate={status.total === 0}
        label={runLabel}
      />
      {#if status.phase === 'hashing' && status.current}
        <p class="current truncate faint" data-tip={status.current}>{status.current}</p>
      {/if}
      {#if status.phase === 'posts' || status.phase === 'hashing'}
        <div class="actions">
          <Button variant="ghost" icon="stop" onclick={cancel}>{t('common.cancel')}</Button>
        </div>
      {/if}
    </div>
  {:else if status?.phase === 'done' && status.report}
    <div class="result">
      <p class="ok">
        <Icon name="checkCircle" />
        {status.report.rememberOnly
          ? t('organize.remembered', { count: status.report.remembered.files })
          : status.report.undo
            ? t('organize.movedBack', { count: status.report.moved })
            : t('organize.moved', { count: status.report.moved })}
      </p>
      {#if !status.report.rememberOnly && status.report.remembered.files}
        <p>{t('organize.remembered', { count: status.report.remembered.files })}</p>
      {/if}
      {#if status.report.remembered.posts}
        <p>{t('organize.rememberedPosts', { count: status.report.remembered.posts })}</p>
      {/if}
      {#if status.report.failedCount}
        <p class="warn">
          <Icon name="warning" />{t('organize.failed', { count: status.report.failedCount })}
        </p>
        <ul class="paths">
          {#each status.report.failed as [path, reason], i (i)}
            <li class="truncate" data-tip={`${path}: ${describeError(reason)}`}>
              <span class="mono">{path}</span> <span class="faint">{describeError(reason)}</span>
            </li>
          {/each}
        </ul>
        {#if status.report.failedCount > status.report.failed.length}
          <p class="faint">{t('organize.failedMore', { shown: status.report.failed.length })}</p>
        {/if}
      {/if}
      <div class="actions">
        {#if status.undo && !status.report.undo && !status.report.rememberOnly}
          <Button icon="retry" onclick={() => (confirming = 'undo')}>{t('organize.undo')}</Button>
        {/if}
        <Button variant="ghost" onclick={() => void startOver()}>{t('organize.again')}</Button>
      </div>
    </div>
  {:else if status?.phase === 'ready' && preview}
    {@const unknown = {
      value: fmt.number(preview.unknown),
      label: t('organize.unknown'),
      hint: t('organize.unknownHint'),
    }}
    {#if !android}
      <p class="faint">{t('organize.target', { folder: preview.target })}</p>
    {/if}
    <Numbers
      items={android
        ? [
            { value: fmt.number(preview.recognised), label: t('organize.recognized') },
            { value: fmt.number(preview.newFiles), label: t('organize.newToApp') },
            unknown,
          ]
        : [
            { value: fmt.number(preview.moves.length), label: t('organize.toMove') },
            { value: fmt.number(preview.inPlace), label: t('organize.inPlace') },
            unknown,
            {
              value: fmt.number(preview.duplicates),
              label: t('organize.duplicates'),
              hint: t('organize.duplicatesHint'),
            },
          ]}
    />
    {#each preview.creators.filter((c) => c.error) as c (key(c))}
      <p class="warn">
        <Icon name="warning" />{t('organize.creatorFailed', {
          name: c.name,
          error: describeError(c.error!),
        })}
      </p>
    {/each}
    {#if android}
      {#if !news}
        <Empty
          compact
          icon="checkCircle"
          title={preview.recognised ? t('organize.allKnown') : t('organize.nothingRecognized')}
        />
      {/if}
    {:else if preview.moves.length === 0}
      <Empty
        compact
        icon="checkCircle"
        title={t('organize.allInPlace')}
        body={t('organize.allInPlaceBody')}
      />
    {:else}
      <div class="filter">
        <TextInput
          label={t('organize.filter')}
          placeholder={t('organize.filter')}
          icon="filter"
          bind:value={filter}
          clearable
        />
      </div>
      <div class="moves">
        <VirtualList items={shownMoves} rowHeight={54} key={rowKey}>
          {#snippet row(m)}
            <div class="move">
              <span class="path from mono" data-tip={m.from}>
                <span class="dir">{dirOf(m.from)}</span><span class="file">{fileOf(m.from)}</span>
              </span>
              <span class="path to mono" data-tip={m.to}>
                <Icon name="chevronRight" size={14} />
                <span class="dir">{dirOf(m.to)}</span><span class="file">{fileOf(m.to)}</span>
              </span>
              <span class="tags">
                {#if m.companion}<span class="tag">{t('organize.companion')}</span>{/if}
                {#if m.numbered}<span class="tag warn-tag">{t('organize.numbered')}</span>{/if}
              </span>
            </div>
          {/snippet}
          {#snippet empty()}
            <Empty compact icon="filter" title={t('organize.noMatches')} />
          {/snippet}
        </VirtualList>
      </div>
    {/if}
    {#if news}
      <div class="news">
        {#if preview.newFiles}
          <p>{t('organize.newFiles', { count: preview.newFiles })}</p>
        {/if}
        {#if preview.newPosts}
          <p>{t('organize.newPosts', { count: preview.newPosts })}</p>
        {/if}
        <p class="faint">{t('organize.rememberHint')}</p>
      </div>
    {/if}
    {#if preview.unknownExamples.length}
      <details class="unknown">
        <summary>{t('organize.showUnknown')}</summary>
        <ul class="paths">
          {#each preview.unknownExamples as path, i (i)}
            <li class="mono truncate" data-tip={path}>{path}</li>
          {/each}
        </ul>
      </details>
    {/if}
    <div class="actions">
      {#if preview.moves.length && !android}
        <Button
          variant="primary"
          icon="rename"
          loading={starting}
          onclick={() => (confirming = 'apply')}
        >
          {t('organize.apply', { count: preview.moves.length })}
        </Button>
      {/if}
      {#if news}
        {@const alone = android || !preview.moves.length}
        <Button
          variant={alone ? 'primary' : 'secondary'}
          icon="database"
          loading={starting}
          onclick={remember}
        >
          {alone ? t('organize.remember') : t('organize.rememberOnly')}
        </Button>
      {/if}
      <Button variant="ghost" disabled={starting} onclick={() => void startOver()}>
        {t('organize.back')}
      </Button>
    </div>
  {:else}
    <div class="folders">
      <div class="folder">
        <span class="label">{t('organize.folder')}</span>
        <span class="mono truncate" data-tip={source ?? app.settings.downloadDir}>
          {source ?? app.settings.downloadDir}
        </span>
        {#if !android}
          <span class="buttons">
            <Button size="sm" onclick={chooseFolder}>{t('settings.change')}</Button>
            {#if source}
              <Button
                size="sm"
                variant="ghost"
                onclick={() => {
                  source = null;
                  found = null;
                }}
              >
                {t('organize.useDownloads')}
              </Button>
            {/if}
          </span>
        {/if}
      </div>
      {#if !android}
        <p class="faint">{t('organize.target', { folder: app.settings.downloadDir })}</p>
      {/if}
    </div>

    {#if status?.phase === 'cancelled' || (status?.phase === 'failed' && status.error)}
      <p class="warn">
        <Icon name="warning" />{message(status.error ?? 'cancelled')}
      </p>
    {/if}

    {#if !found}
      <div class="actions">
        <Button variant="primary" icon="search" loading={finding} onclick={find}>
          {t('organize.find')}
        </Button>
        {#if status?.undo}
          <Button variant="ghost" icon="retry" onclick={() => (confirming = 'undo')}>
            {t('organize.undoLast', {
              count: status.undo.files,
              date: fmt.date(status.undo.at, true),
            })}
          </Button>
        {/if}
      </div>
    {:else}
      <h4>{t('organize.creatorsTitle')}</h4>
      <p class="faint">{t('organize.creatorsHint')}</p>
      {#if creators.length === 0}
        <p class="warn"><Icon name="info" />{t('organize.none')}</p>
      {:else}
        <ul class="creators">
          {#each creators as c (key(c))}
            <li>
              <Checkbox checked={ticked.has(key(c))} onchange={(on) => toggle(c, on)}>
                <span class="name truncate">{c.name}</span>
              </Checkbox>
              <span class="mono-num faint right">
                {c.files ? t('stats.filesCount', { count: c.files }) : ''}
              </span>
              <span class="meta faint">{sourceOf(c)}</span>
            </li>
          {/each}
        </ul>
      {/if}
      {#if found.unmatched.length}
        <p class="faint small">
          {t('organize.unmatched', { names: found.unmatched.slice(0, 8).join(', ') })}
        </p>
      {/if}
      <form
        class="add"
        onsubmit={(e) => {
          e.preventDefault();
          void add();
        }}
      >
        <TextInput
          label={t('organize.addLabel')}
          placeholder={t('organize.addPlaceholder')}
          icon="link"
          bind:value={link}
        />
        <Button size="sm" type="submit" loading={adding}>{t('organize.add')}</Button>
      </form>
      <p class="faint small">{t('organize.scanHint')}</p>
      <div class="actions">
        <Button
          variant="primary"
          icon="fileCheck"
          loading={starting}
          disabled={chosen.length === 0}
          onclick={scan}
        >
          {t('organize.scan')}
        </Button>
        <Button variant="ghost" onclick={() => (found = null)}>{t('organize.back')}</Button>
      </div>
    {/if}
  {/if}
</section>

<Dialog
  open={confirming !== null}
  title={confirming === 'undo' ? t('organize.undo') : t('organize.confirmTitle')}
  confirmLabel={confirming === 'undo'
    ? t('organize.undo')
    : t('organize.apply', { count: preview?.moves.length ?? 0 })}
  busy={starting}
  onconfirm={() => void (confirming === 'undo' ? undo() : apply())}
  oncancel={() => (confirming = null)}
>
  <p>
    {confirming === 'undo'
      ? t('organize.undoConfirm', { count: status?.undo?.files ?? 0 })
      : t('organize.confirmBody')}
  </p>
  {#if news && confirming !== 'undo'}
    <p>{t('organize.confirmRemember')}</p>
  {/if}
</Dialog>

<style>
  .card {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 18px;
    margin-bottom: 48px;
    min-width: 0;
  }
  .head {
    display: flex;
    gap: 12px;
    align-items: flex-start;
  }
  .lead {
    max-width: 760px;
    color: var(--text-dim);
  }
  h3 {
    margin: 0 0 6px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  h4 {
    margin: 4px 0 0;
    font-size: var(--fs-base);
  }
  p {
    margin: 0;
    /* Paths have no spaces to break at. */
    overflow-wrap: anywhere;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .folders {
    display: grid;
    gap: 6px;
  }
  .folder {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    min-width: 0;
  }
  .folder .mono {
    flex: 1 1 200px;
    min-width: 0;
  }
  .label {
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .buttons {
    display: flex;
    gap: 6px;
  }
  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .creators {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
    max-height: 320px;
    overflow: auto;
  }
  .creators li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    column-gap: 10px;
    row-gap: 2px;
    align-items: center;
    padding: 8px 0;
  }
  /* A long name gives way to the file count. */
  .creators li :global(.checkbox) {
    min-width: 0;
  }
  .creators li :global(.checkbox .text) {
    min-width: 0;
    overflow: hidden;
  }
  .name {
    font-weight: 600;
  }
  .right {
    text-align: right;
  }
  .meta {
    grid-column: 1 / -1;
    /* Under the name, past the box. */
    padding-left: 26px;
    font-size: var(--fs-xs);
  }
  .add {
    display: flex;
    gap: 8px;
    align-items: center;
    max-width: 640px;
  }
  .add :global(> :first-child) {
    flex: 1;
    min-width: 0;
  }
  .running {
    display: grid;
    gap: 8px;
  }
  .run-head {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    min-width: 0;
  }
  .current {
    font-size: var(--fs-sm);
  }
  .filter {
    max-width: 420px;
  }
  .moves {
    height: min(52vh, 460px);
    min-height: 220px;
  }
  .move {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    grid-template-rows: auto auto;
    column-gap: 10px;
    height: 100%;
    align-content: center;
    font-size: var(--fs-sm);
  }
  .path {
    display: flex;
    align-items: center;
    min-width: 0;
    white-space: nowrap;
  }
  .path .dir {
    /* The folders give way first. */
    flex: 0 1000 auto;
    min-width: 2ch;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .path .file {
    flex: none;
    min-width: 0;
    max-width: 75%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .from {
    color: var(--text-dim);
  }
  .to {
    gap: 4px;
    grid-row: 2;
    color: var(--text);
  }
  .to :global(svg),
  .to :global(.icon) {
    flex: none;
  }
  .tags {
    grid-row: 1 / span 2;
    grid-column: 2;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .tag {
    color: var(--text-dim);
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
  .warn-tag {
    color: var(--warning);
    font-weight: 700;
  }
  .unknown summary {
    cursor: default;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }
  .paths {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
    display: grid;
    /* Rows keep their height and the list scrolls; truncated rows would
       otherwise be squeezed to nothing in a long list. */
    grid-auto-rows: max-content;
    gap: 2px;
    font-size: var(--fs-sm);
    max-height: 200px;
    overflow: auto;
  }
  .ok,
  .warn {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .ok {
    color: var(--success);
  }
  .warn {
    color: var(--warning);
  }
  .result {
    display: grid;
    gap: 10px;
  }
  .news {
    display: grid;
    gap: 4px;
  }
</style>
