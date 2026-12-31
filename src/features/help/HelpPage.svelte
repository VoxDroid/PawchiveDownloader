<script lang="ts">
  import { slide } from 'svelte/transition';
  import { openUrl } from '../../lib/api';
  import { LINKS } from '../../lib/links';
  import { isAndroid, t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Empty from '../../ui/components/Empty.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';

  const TOPICS: Array<{ id: string; group: 'basics' | 'features' | 'help' }> = [
    { id: 'start', group: 'basics' },
    { id: 'post', group: 'basics' },
    { id: 'creator', group: 'basics' },
    { id: 'batch', group: 'basics' },
    { id: 'search', group: 'basics' },
    { id: 'sites', group: 'basics' },
    { id: 'discord', group: 'basics' },
    { id: 'layouts', group: 'features' },
    { id: 'looks', group: 'features' },
    { id: 'keyboard', group: 'features' },
    { id: 'formats', group: 'features' },
    { id: 'queue', group: 'features' },
    { id: 'resume', group: 'features' },
    { id: 'preview', group: 'features' },
    { id: 'watch', group: 'features' },
    { id: 'favorites', group: 'features' },
    { id: 'history', group: 'features' },
    { id: 'move', group: 'features' },
    { id: 'filters', group: 'features' },
    { id: 'naming', group: 'features' },
    { id: 'organize', group: 'features' },
    { id: 'source', group: 'features' },
    { id: 'older', group: 'features' },
    { id: 'health', group: 'features' },
    { id: 'pdf', group: 'features' },
    { id: 'schedule', group: 'features' },
    { id: 'library', group: 'features' },
    { id: 'addons', group: 'features' },
    { id: 'outside', group: 'features' },
    { id: 'gallery', group: 'features' },
    { id: 'portable', group: 'features' },
    { id: 'backup', group: 'features' },
    { id: 'bridge', group: 'features' },
    { id: 'network', group: 'features' },
    { id: 'tray', group: 'features' },
    { id: 'polite', group: 'help' },
    { id: 'trouble', group: 'help' },
    { id: 'updates', group: 'help' },
    { id: 'uninstall', group: 'help' },
    { id: 'android', group: 'help' },
    { id: 'privacy', group: 'help' },
  ];

  // The portable folder, the browser extension, add-ons and the keyboard are
  // for computers; what differs on Android is told there.
  const DESKTOP_ONLY = new Set(['portable', 'bridge', 'addons', 'keyboard']);
  const topics = $derived(
    TOPICS.filter((topic) => (isAndroid() ? !DESKTOP_ONLY.has(topic.id) : topic.id !== 'android')),
  );

  let query = $state('');
  let open = $state<Set<string>>(new Set(['start']));

  const shown = $derived(
    topics.filter((topic) => {
      // Every word, in any order, where a word begins: "not load" finds
      // "nothing loads", but not "download". Chinese and Japanese are written
      // without spaces, so there it may stand anywhere.
      const text = `${t(`help.${topic.id}.title`)} ${t(`help.${topic.id}.body`)}`.toLowerCase();
      const words = text.split(/[^\p{L}\p{N}]+/u);
      return query
        .toLowerCase()
        .split(/\s+/)
        .every((q) => words.some((w) => w.startsWith(q)) || (/[^\w]/.test(q) && text.includes(q)));
    }),
  );

  function toggle(id: string) {
    const next = new Set(open);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    open = next;
  }

  function paragraphs(id: string) {
    return t(`help.${id}.body`).split('\n').filter(Boolean);
  }
</script>

<PageHeader title={t('nav.help')}>
  {#snippet actions()}
    <Button icon="bug" onclick={() => openUrl(LINKS.issues)}>{t('about.report')}</Button>
    <Button icon="logs" onclick={() => go('logs')}>{t('nav.logs')}</Button>
  {/snippet}
</PageHeader>

<div class="search">
  <TextInput
    label={t('help.search')}
    placeholder={t('help.search')}
    icon="search"
    bind:value={query}
    clearable
  />
</div>

{#if shown.length === 0}
  <Empty compact icon="search" title={t('history.noMatches')} />
{/if}

{#each ['basics', 'features', 'help'] as group (group)}
  {@const topics = shown.filter((topic) => topic.group === group)}
  {#if topics.length}
    <h2 class="group">{t(`help.group.${group}`)}</h2>
    <div class="topics">
      {#each topics as topic (topic.id)}
        {@const expanded = open.has(topic.id) || query.trim().length > 0}
        <section class="topic" class:expanded>
          <button class="head" aria-expanded={expanded} onclick={() => toggle(topic.id)}>
            <span class="title">{t(`help.${topic.id}.title`)}</span>
            <Icon name={expanded ? 'chevronUp' : 'chevronDown'} class="chev" />
          </button>
          {#if expanded}
            <div class="body selectable" transition:slide={{ duration: 200 }}>
              {#each paragraphs(topic.id) as text, i (i)}
                <p>{text}</p>
              {/each}
              {#if topic.id === 'trouble'}
                <Button size="sm" onclick={() => go('settings', 'network')}>
                  {t('net.check')}
                </Button>
              {/if}
            </div>
          {/if}
        </section>
      {/each}
    </div>
  {/if}
{/each}

<style>
  .search {
    max-width: 560px;
    margin-bottom: 20px;
  }
  .group {
    margin: 40px 0 8px;
    color: var(--second);
    font-size: var(--fs-lg);
    font-weight: 800;
  }
  .topics {
    display: grid;
    margin: 0 calc(-1 * var(--pad, 0px));
  }
  .head {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px var(--pad, 0px);
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
  }
  .head:hover {
    background: var(--bg-elev);
  }
  .title {
    flex: 1;
    font-size: 22px;
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .head :global(.chev) {
    color: var(--text-dim);
    font-size: 18px;
  }
  .body {
    display: grid;
    gap: 10px;
    padding: 2px var(--pad, 0px) 26px;
    font-size: 16px;
    line-height: 1.7;
    max-width: 860px;
  }
</style>
