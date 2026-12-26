<script lang="ts">
  /**
   * "Where is this from?": a file from this computer leads back to the posts
   * it was in. Files can be dropped anywhere on the window (App.svelte) or
   * chosen here.
   */
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import { siteSrc } from '../../lib/media';
  import type { Post } from '../../lib/types';
  import { pageUrls, serviceLabel, siteName } from '../../lib/urls';
  import { fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Progress from '../../ui/components/Progress.svelte';
  import { askAgain, findSource, forgetSource, source } from './source.svelte';

  let input: HTMLInputElement;
  const busy = $derived(source.phase === 'reading' || source.phase === 'asking');
  const found = $derived(source.phase === 'done' ? source.found : null);
  const saved = $derived(found?.saved);
  const silent = $derived(found?.silent.map(siteName).join(', '));

  function choose() {
    const [file] = input.files!;
    // The same file can be chosen again.
    input.value = '';
    if (file) void findSource(file);
  }

  const thumb = (post: Post) => post.files.find((f) => f.thumbnailUrl)?.thumbnailUrl;

  async function reveal(path: string) {
    try {
      await api.revealPath(path);
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }
</script>

<section aria-label={t('source.title')}>
  <div class="ask">
    <div>
      <h3>{t('source.title')}</h3>
      <p class="muted">{t('source.body')}</p>
    </div>
    <input type="file" hidden bind:this={input} onchange={choose} />
    <Button variant="primary" icon="search" disabled={busy} onclick={() => input.click()}>
      {t('source.choose')}
    </Button>
  </div>

  <div aria-live="polite">
    {#if source.file}
      <div class="result" transition:slide={{ duration: 320, easing: spring }}>
        <div class="file">
          <Icon name="file" />
          <strong class="truncate">{source.file.name}</strong>
          <span class="muted mono-num">{fmt.bytes(source.file.size)}</span>
          <Button size="sm" variant="ghost" icon="close" onclick={forgetSource}>
            {busy ? t('common.cancel') : t('common.clear')}
          </Button>
        </div>

        {#if busy}
          <p class="muted">
            {source.phase === 'reading' ? t('source.reading') : t('source.asking')}
          </p>
          <Progress
            value={source.part}
            indeterminate={source.phase === 'asking'}
            label={t('source.title')}
          />
        {/if}

        {#if source.phase === 'done' && source.error}
          <p class="bad">{source.error}</p>
        {/if}

        {#if saved}
          <div class="saved">
            <div>
              <strong class="good"><Icon name="check" />{t('source.saved')}</strong>
              <span class="mono path">{saved.path}</span>
            </div>
            {#if saved.there && !isAndroid()}
              <Button size="sm" icon="folderOpen" onclick={() => void reveal(saved.path)}>
                {t('downloads.showInFolder')}
              </Button>
            {/if}
            {#if !found?.posts.length}
              <Button
                size="sm"
                icon="chevronRight"
                onclick={() =>
                  openLink(pageUrls.post(saved.service, saved.creatorId, saved.postId))}
              >
                {t('creator.openPost')}
              </Button>
            {/if}
          </div>
        {/if}

        {#if found?.posts.length}
          <p>
            <strong>
              {t('source.found', { count: found.posts.length, site: siteName(found.site!) })}
            </strong>
          </p>
          <ul>
            {#each found.posts as { post, creatorName } (post.service + post.creatorId + post.id)}
              {@const picture = thumb(post)}
              <li>
                <span class="thumb">
                  {#if picture}
                    <img src={siteSrc(picture)} alt="" loading="lazy" />
                  {:else}
                    <Icon name="file" />
                  {/if}
                </span>
                <div class="what">
                  <strong class="truncate">{post.title || t('common.untitled')}</strong>
                  <span class="muted truncate">
                    {[
                      creatorName ?? post.creatorId,
                      serviceLabel(post.service),
                      post.published && fmt.date(post.published),
                    ]
                      .filter(Boolean)
                      .join(' · ')}
                  </span>
                </div>
                <Button icon="chevronRight" onclick={() => openLink(post.url)}>
                  {t('creator.openPost')}
                </Button>
              </li>
            {/each}
          </ul>
        {:else if found}
          {#if !saved && !silent}
            <p><strong>{t('source.none')}</strong></p>
            <p class="muted">{t('source.exact')}</p>
          {/if}
          {#if silent}
            <p class="warn">{t('source.silent', { sites: silent })}</p>
          {/if}
        {/if}
        {#if source.phase === 'done' && (source.error || (silent && !found?.posts.length))}
          <div>
            <Button icon="retry" onclick={() => void askAgain()}>{t('common.retry')}</Button>
          </div>
        {/if}
      </div>
    {/if}
  </div>
</section>

<style>
  .ask {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px 32px;
  }
  .ask > div {
    flex: 1 1 300px;
    max-width: 680px;
  }
  h3 {
    margin: 0 0 6px;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  p {
    margin: 0;
  }
  .result {
    display: grid;
    gap: 14px;
    padding-top: 20px;
  }
  .file,
  .saved {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .file .muted {
    flex: none;
    white-space: nowrap;
  }
  .file :global(.btn) {
    margin-left: auto;
  }
  .saved {
    flex-wrap: wrap;
  }
  .saved > div {
    flex: 1 1 280px;
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .path {
    overflow-wrap: anywhere;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  .good {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--success);
  }
  .bad {
    color: var(--danger);
  }
  .warn {
    color: var(--warning);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 420px;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 76px;
  }
  .thumb {
    flex: none;
    display: grid;
    place-items: center;
    width: 60px;
    height: 60px;
    background: var(--bg-elev-2);
    overflow: hidden;
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .what {
    flex: 1;
    display: grid;
    gap: 3px;
    min-width: 0;
  }
  @media (max-width: 520px) {
    li {
      flex-wrap: wrap;
      padding: 8px 0;
    }
    .what {
      flex-basis: calc(100% - 80px);
    }
    /* The date is at the end: a second line rather than cut off. */
    .what .muted {
      white-space: normal;
    }
  }
</style>
