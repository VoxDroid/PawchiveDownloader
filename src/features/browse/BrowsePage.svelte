<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { on } from 'svelte/events';
  import { fade } from 'svelte/transition';
  import { api } from '../../lib/api';
  import type { PageRef } from '../../lib/types';
  import { app, fmt, t, updateSettings, isAndroid, shortcut } from '../../ui/state/app.svelte';
  import { browse, openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import CreatorSearch from './CreatorSearch.svelte';
  import CreatorView from './CreatorView.svelte';
  import ListingView from './ListingView.svelte';
  import PostView from './PostView.svelte';
  import ShareView from './ShareView.svelte';
  import { batch, clearRecent, loadRecent, type RecentLink } from './batch.svelte';
  import { creatorListOf, mentionsLink, type SiteId } from '../../lib/urls';
  import { portal } from '../../ui/actions/portal';
  import { isCompact, shell } from '../../ui/state/layout.svelte';
  import Cat from '../../ui/components/Cat.svelte';
  import Switch from '../../ui/components/Switch.svelte';

  let { active = true }: { active?: boolean } = $props();

  let input = $state(browse.input);
  type Current =
    | Exclude<PageRef, { kind: 'other' | 'share' }>
    | { kind: 'share'; url: string }
    | { kind: 'search'; query: string; site?: SiteId };
  /** One page opened in Browse. Earlier ones stay loaded underneath. */
  interface View {
    id: number;
    current: Current;
    input: string;
    title: string;
    scroll: number;
  }
  /** How many opened pages stay loaded for going back. */
  const MAX_VIEWS = 8;
  let views = $state<View[]>([]);
  let nextId = 0;
  const top = $derived(views.at(-1) ?? null);
  /** The address is the page on show: nothing to open. */
  const here = $derived(top !== null && input.trim() === top.input.trim());
  const current = $derived(top?.current ?? null);
  /** Pages left with Back, for going forward again. */
  let ahead = $state<Array<{ current: Current; input: string; title: string }>>([]);
  let invalid = $state(false);
  let field = $state<HTMLInputElement>();
  let recent = $state<RecentLink[]>(loadRecent());

  // The link field is one form in three places: the title bar, the start of
  // the small window and, on Android, the top of this page.
  const compact = $derived(isCompact());
  let homeSlot = $state<HTMLElement | null>(null);
  /** On the start the field is part of the page, anywhere else in the bar. */
  const atStart = $derived(active && views.length === 0);
  const slot = $derived((atStart && homeSlot) || shell.barSlot || null);
  $effect(() => {
    shell.atHome = views.length === 0;
    shell.browseBack = views.length ? back : null;
    shell.browseHome = home;
  });

  let page = $state<HTMLElement>();
  const scroller = () => page?.closest('main');

  function keyOf(c: Current): string {
    switch (c.kind) {
      case 'post':
        return `post/${c.service}/${c.creatorId}/${c.postId}`;
      case 'creator':
        return JSON.stringify(['creator', c.service, c.creatorId, c.query ?? '', c.tag ?? '']);
      case 'listing':
        return `listing/${c.site ?? 'pawchive'}/${c.query ?? ''}`;
      case 'share':
        return `share/${c.url}`;
      case 'search':
        return `search/${c.site ?? ''}/${c.query}`;
    }
  }

  function fallbackTitle(c: Current): string {
    switch (c.kind) {
      case 'post':
        return t('browse.crumbPost');
      case 'creator':
        return t('browse.crumbCreator');
      case 'listing':
        return c.query ? t('listing.searchTitle', { query: c.query }) : t('browse.recentPosts');
      case 'share':
        return t('share.crumb');
      case 'search':
        return c.query ? `"${c.query}"` : t('browse.findCreators');
    }
  }

  function scrollTo(y: number) {
    void tick().then(() => scroller()?.scrollTo(0, y));
  }

  function keepScroll() {
    const main = scroller();
    if (active && top && main) top.scroll = main.scrollTop;
  }

  /** Shows a page: one already loaded comes back as it was, others load. */
  function show(next: Current, text: string, title = '', fresh = true) {
    const key = keyOf(next);
    const at = views.findIndex((v) => keyOf(v.current) === key);
    // (A page searched anew can show what one further back does.)
    if (top && keyOf(top.current) === key) {
      top.input = text;
      return;
    }
    keepScroll();
    if (fresh) ahead = [];
    if (at >= 0) {
      // Opened before and still loaded: go back to it as it was.
      const kept = views[at] as View;
      views = views.slice(0, at + 1);
      kept.input = text;
      scrollTo(kept.scroll);
      return;
    }
    const view: View = { id: nextId++, current: next, input: text, title, scroll: 0 };
    views = [...views, view].slice(-MAX_VIEWS);
    scrollTo(0);
    // What was pressed to get here is gone: the keys go on in the new page.
    void tick().then(() => {
      if (active && document.activeElement === document.body)
        page!.querySelector<HTMLElement>('.view:not([hidden])')!.focus({ preventScroll: true });
    });
  }

  /** A page that changed what it shows (another site, a search) says where. */
  function setAddress(view: View, url: string) {
    view.input = url;
    input = url;
  }

  // Only the newest lookup counts: a slow one replaces neither what was typed
  // after it nor the page someone went back, forward or home to meanwhile.
  let openRun = 0;

  /** Back to the page before, still loaded; from the first page, the start. */
  function back() {
    openRun++;
    const leaving = views.at(-1)!;
    ahead = [
      { current: leaving.current, input: leaving.input, title: leaving.title },
      ...ahead,
    ].slice(0, MAX_VIEWS);
    views = views.slice(0, -1);
    const now = views.at(-1);
    input = now?.input ?? '';
    invalid = false;
    if (now) scrollTo(now.scroll);
    else {
      recent = loadRecent();
      scrollTo(0);
    }
  }

  function forward() {
    openRun++;
    const next = ahead[0]!;
    ahead = ahead.slice(1);
    input = next.input;
    show(next.current, next.input, next.title, false);
  }

  /** Goes back to the page at `index` in the trail (-1 for the start). */
  function backTo(index: number) {
    while (views.length - 1 > index) back();
  }

  async function open(text = input) {
    const run = ++openRun;
    const value = text.trim();
    const parsed = await api.parseLinks(value).catch(() => []);
    // (What leads nowhere is after the others.)
    const links = parsed.filter((l) => l.ref.kind !== 'other');
    if (run !== openRun) return;
    if (links.length > 1) {
      batch.show(value);
      return;
    }
    const link = links[0];
    if (!link) {
      // The list of a site's creators is the search here.
      const list = creatorListOf(value);
      if (list) {
        invalid = false;
        show({ kind: 'search', ...list }, value);
        return;
      }
      // Plain words search creators by name; other web addresses are wrong.
      if (/^([a-z][a-z\d+.-]*:\/\/|www\.)|\.[a-z]{2,}\//i.test(value) || value.length > 120) {
        invalid = true;
        toast(t('browse.invalid'), 'warning');
        return;
      }
      invalid = false;
      show({ kind: 'search', query: value }, value);
      return;
    }
    invalid = false;
    input = link.url;
    const ref = link.ref.kind === 'share' ? { kind: 'share' as const, url: link.url } : link.ref;
    show(ref as Current, input);
  }

  // Links opened from elsewhere (history, favorites, watchlist, drops).
  $effect(() => {
    void browse.nonce;
    const text = browse.input;
    if (!text) return;
    untrack(() => {
      input = text;
      void open(text);
    });
  });

  async function paste() {
    try {
      // (Android's web views keep it from pages.)
      const text = isAndroid() ? await api.copiedText() : await navigator.clipboard.readText();
      if (text) {
        input = text.trim();
        void open(input);
      } else field?.focus();
    } catch {
      field?.focus();
    }
  }

  function home() {
    openRun++;
    keepScroll();
    ahead = [
      ...[...views].reverse().map((v) => ({ current: v.current, input: v.input, title: v.title })),
      ...ahead,
    ].slice(0, MAX_VIEWS);
    views = [];
    input = '';
    invalid = false;
    recent = loadRecent();
    scrollTo(0);
  }

  /** A dialog or the image viewer is open; keys and buttons belong to it. */
  const modalOpen = () =>
    [...document.querySelectorAll('[aria-modal="true"]')].some((el) => el.checkVisibility());

  // Android's Back button asks here first (MainActivity): it goes from page to
  // page like the arrow does, and only then back in the window's own history.
  // (This page stays for as long as the app is open.)
  onMount(() => {
    if (!isAndroid()) return;
    window.pdlBack = () => {
      if (!active || !views.length || modalOpen()) return false;
      back();
      return true;
    };
  });

  onMount(() => {
    const focus = () => {
      if (compact && views.length) home();
      void tick().then(() => {
        field?.focus();
        field?.select();
      });
    };
    if (active && !current) field?.focus();
    return on(window, 'pdl:focus-link', focus);
  });

  // Ctrl+V anywhere on the page (outside text fields) opens the pasted link.
  function onpaste(event: ClipboardEvent) {
    if (!active || modalOpen()) return;
    // (With nothing in focus it can be the document, which is no element.)
    const { target } = event;
    if (target instanceof Element && target.closest('input, textarea, [contenteditable]')) return;
    const text = event.clipboardData?.getData('text')?.trim() ?? '';
    if (!mentionsLink(text)) return;
    event.preventDefault();
    input = text;
    void open(text);
  }

  // Alt+Left and Alt+Right, and the mouse's back and forward buttons, move
  // through the pages opened here, like a web browser.
  function onkeydown(event: KeyboardEvent) {
    if (!active || !event.altKey || event.ctrlKey || event.metaKey || modalOpen()) return;
    if (event.key === 'ArrowLeft' && views.length) {
      event.preventDefault();
      back();
    } else if (event.key === 'ArrowRight' && ahead.length) {
      event.preventDefault();
      forward();
    }
  }

  function onmouse(event: MouseEvent) {
    if (!active || modalOpen()) return;
    if (event.button === 3 && views.length) {
      event.preventDefault();
      if (event.type === 'mouseup') back();
    } else if (event.button === 4 && ahead.length) {
      event.preventDefault();
      if (event.type === 'mouseup') forward();
    }
  }

  const trailed = $derived(!compact && (views.length > 1 || ahead.length > 0) && views.length > 0);
</script>

<svelte:window {onpaste} {onkeydown} onmousedown={onmouse} onmouseup={onmouse} />

{#snippet recents()}
  <div class="recent">
    <div class="recent-head">
      <h3>{t('browse.recent')}</h3>
      <button
        class="clear"
        onclick={() => {
          clearRecent();
          recent = [];
        }}
      >
        {t('common.clear')}
      </button>
    </div>
    <ul>
      {#each recent as link (link.url)}
        <li>
          <button onclick={() => openLink(link.url)}>
            <span class="truncate">{link.title}</span>
            <span class="when">{fmt.relative(link.at)}</span>
          </button>
        </li>
      {/each}
    </ul>
  </div>
{/snippet}

<div
  class="browse"
  class:compact
  class:fill={current?.kind === 'creator'}
  class:trailed
  bind:this={page}
>
  <form
    use:portal={slot}
    class="linkbar"
    class:in-bar={!atStart && shell.barSlot !== null}
    class:in-home={atStart}
    class:hidden={compact && views.length > 0}
    class:invalid
    onsubmit={(e) => {
      e.preventDefault();
      if (!input.trim()) return;
      if (active) void open();
      else openLink(input);
    }}
  >
    {#if current && active}
      <IconButton icon="chevronLeft" label={t('browse.back')} onclick={back} />
    {/if}
    <input
      bind:this={field}
      bind:value={input}
      class="selectable"
      type="text"
      spellcheck="false"
      autocomplete="off"
      placeholder={atStart ? t('home.field') : t('browse.placeholder')}
      aria-label={t('browse.placeholder')}
      oninput={() => (invalid = false)}
      onpaste={(e) => {
        const text = e.clipboardData?.getData('text') ?? '';
        if (mentionsLink(text)) {
          e.preventDefault();
          input = text.trim();
          void open(input);
        }
      }}
    />
    {#if !input || here}
      <Button size="sm" variant="ghost" icon="clipboard" onclick={paste}>
        {t('browse.paste')}
      </Button>
    {/if}
    {#if input.trim() && !here}
      <Button size="sm" variant="primary" type="submit" icon="arrowRight">
        {t('browse.open')}
      </Button>
    {/if}
    <Button
      size="sm"
      variant="ghost"
      icon="playlistPlus"
      onclick={() => batch.show()}
      title={shortcut('Shift+B')}
    >
      {t('browse.batch')}
    </Button>
  </form>

  <!-- One step in, the Back button says enough. -->
  {#if trailed}
    <nav class="trail" aria-label={t('browse.trail')}>
      <button class="crumb home" onclick={home} data-tip={t('browse.home')}>
        <span>{t('browse.start')}</span>
      </button>
      {#each views as view, i (view.id)}
        {#if i === views.length - 2 && i > 0}
          {@const earlier = views[i - 1]!}
          <!-- Phones show only the last two pages; this steps back past them. -->
          <span class="step fold">
            <Icon name="chevronRight" size={14} />
            <button
              class="crumb"
              aria-label={earlier.title || fallbackTitle(earlier.current)}
              onclick={() => backTo(i - 1)}
            >
              …
            </button>
          </span>
        {/if}
        <span class="step" class:far={i < views.length - 2} class:prev={i === views.length - 2}>
          <Icon name="chevronRight" size={14} />
          {#if i === views.length - 1}
            <span class="crumb now truncate" aria-current="page">
              {view.title || fallbackTitle(view.current)}
            </span>
          {:else}
            <button class="crumb truncate" onclick={() => backTo(i)}>
              {view.title || fallbackTitle(view.current)}
            </button>
          {/if}
        </span>
      {/each}
      {#if ahead.length}
        <IconButton
          icon="chevronRight"
          size="sm"
          label={t('browse.forward', {
            title: ahead[0]!.title || fallbackTitle(ahead[0]!.current),
          })}
          tipSide="left"
          onclick={forward}
        />
      {/if}
    </nav>
  {/if}

  {#each views as view, i (view.id)}
    {@const c = view.current}
    {@const onTop = active && i === views.length - 1}
    <div class="view" tabindex="-1" hidden={i !== views.length - 1}>
      {#if c.kind === 'share'}
        <ShareView url={c.url} ontitle={(title) => (view.title = title)} />
      {:else if c.kind === 'post'}
        <PostView
          service={c.service}
          creatorId={c.creatorId}
          postId={c.postId}
          active={onTop}
          ontitle={(title) => (view.title = title)}
        />
      {:else if c.kind === 'creator'}
        <CreatorView
          service={c.service}
          creatorId={c.creatorId}
          initialQuery={c.query}
          tag={c.tag ?? null}
          active={onTop}
          ontitle={(title) => (view.title = title)}
        />
      {:else if c.kind === 'listing'}
        <ListingView
          initialQuery={c.query}
          initialSite={c.site ?? 'pawchive'}
          active={onTop}
          onaddress={(url, query, site) => {
            // Back, forward and the trail open the page by this.
            view.current = { ...c, query, site };
            setAddress(view, url);
          }}
        />
      {:else}
        <CreatorSearch
          query={c.query}
          initialSite={c.site}
          onsearch={compact
            ? (query) => {
                view.current = { ...c, query };
                setAddress(view, query);
              }
            : undefined}
        />
      {/if}
    </div>
  {/each}

  {#if !views.length}
    <div class="start" in:fade={{ duration: 200 }}>
      <section class="hello">
        <div class="greet">
          <button class="cat" onclick={paste} aria-label={t('home.paste')}>
            <Cat size={220} />
          </button>
          <!-- Nothing can be dropped on a phone. -->
          {#if isAndroid()}
            <h1>{t('browse.welcomeTitle')}</h1>
          {:else}
            <h1>{t('home.drop')}</h1>
            <p>{t('home.or')}</p>
          {/if}
          <div class="home-slot" bind:this={homeSlot}></div>
          <div class="big">
            {#if input.trim()}
              <Button variant="primary" size="lg" block onclick={() => void open()}>
                {t('browse.open')}
              </Button>
            {:else}
              <Button variant="primary" size="lg" block onclick={paste}>{t('home.paste')}</Button>
            {/if}
          </div>
        </div>
      </section>
      <div class="rest">
        <div class="ways">
          <button onclick={() => openLink('https://pawchive.pw/posts')}>
            <strong>{t('browse.recentPosts')}</strong>
            <span>{t('browse.recentPostsBody')}</span>
            <Icon name="arrowRight" />
          </button>
          <button onclick={() => show({ kind: 'search', query: '' }, '')}>
            <strong>{t('browse.findCreators')}</strong>
            <span>{t('browse.findCreatorsBody')}</span>
            <Icon name="arrowRight" />
          </button>
          <button onclick={() => batch.show()}>
            <strong>{t('browse.batchTitle')}</strong>
            <span>{t('browse.batchBody')}</span>
            <Icon name="arrowRight" />
          </button>
        </div>
        {#if recent.length}{@render recents()}{/if}
        <div class="fast">
          <div>
            <strong>{t('settings.fastMode')}</strong>
            <span>{t('settings.fastModeHint')}</span>
          </div>
          <Switch
            checked={app.settings.fastMode}
            label={t('settings.fastMode')}
            onchange={(fastMode) => updateSettings({ fastMode })}
          />
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .browse {
    display: flex;
    flex-direction: column;
    gap: 22px;
    min-height: 100%;
  }
  /* A creator's posts scroll on their own; the page around them stays. */
  .browse.fill {
    gap: 12px;
  }
  .browse.fill:has(:global(.view:not([hidden]) .creator.beside)) {
    height: 100%;
  }
  .view:not([hidden]) {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
    outline: none;
  }
  .fill .view:has(:global(.creator.beside)) {
    min-height: 0;
  }
  .fill {
    --lift: 24px;
  }
  .fill.trailed {
    /* The room the trail takes: the creator's banner reaches up behind it. */
    --lift: 60px;
  }
  .fill .trail {
    height: 32px;
    margin: -8px 0 0 -8px;
    position: relative;
    z-index: 1;
    color: var(--text);
  }
  .fill .crumb {
    color: var(--text);
  }
  /* What gets the keyboard's place comes out from under the download bar. */
  .fill :global(:is(button, input, a):not(footer *)) {
    scroll-margin-block: 76px min(190px, 30vh);
  }
  .fill:has(:global(.view:not([hidden]) .side aside)) .trail {
    margin-right: calc(376px - var(--pad) + 12px);
  }
  .linkbar {
    position: sticky;
    /* The page has 28px of top padding and the bar a -8px margin, so it
       rests 20px below the window's edge; -8px keeps it right there while
       scrolling instead of sliding up against the title bar. */
    top: -8px;
    z-index: 6;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 8px 8px 12px;
    margin: -8px -4px 0;
    border-radius: var(--radius-lg);
    border: 1px solid var(--border-strong);
    background: color-mix(in srgb, var(--bg-elev) 92%, transparent);
    backdrop-filter: blur(10px);
    /* The second shadow is the page's colour around the bar, its top and
       sides: rows scrolling under it stay out of its rounded corners. */
    box-shadow:
      var(--shadow-sm),
      0 -16px 0 16px var(--bg);
    transition:
      border-color var(--dur-fast) var(--ease),
      box-shadow var(--dur-fast) var(--ease);
  }
  /* Covers the gap above the bar, so nothing scrolls past between the bar
     and the window's edge. */
  .linkbar::before {
    content: '';
    position: absolute;
    left: -16px;
    right: -16px;
    bottom: calc(100% + 1px);
    height: 24px;
    background: var(--bg);
    pointer-events: none;
    /* Behind the bar's own layer, so the focus ring draws over it. */
    z-index: -1;
  }
  /* The same ring as elsewhere, drawn as an outline. */
  .linkbar:focus-within {
    border-color: var(--accent);
    outline: 2px solid color-mix(in srgb, var(--accent) 70%, transparent);
    outline-offset: 2px;
  }
  .linkbar.invalid {
    border-color: var(--danger);
  }
  /* In the title bar and at the start of the small window: a line to write
     on, not a box. */
  .linkbar.in-bar,
  .linkbar.in-home {
    position: relative;
    top: 0;
    width: 100%;
    margin: 0;
    padding: 0 0 0 2px;
    border: 0;
    border-bottom: 2px solid var(--accent);
    border-radius: 0;
    background: none;
    backdrop-filter: none;
    box-shadow: none;
  }
  .linkbar.in-bar {
    height: 36px;
    max-width: 860px;
  }
  .linkbar.in-home {
    height: 44px;
  }
  .linkbar.in-bar::before,
  .linkbar.in-home::before,
  .in-home > :global(:not(input)) {
    display: none;
  }
  .linkbar.in-bar:focus-within,
  .linkbar.in-home:focus-within {
    border-color: var(--second);
    outline: none;
  }
  .linkbar.in-bar.invalid,
  .linkbar.in-home.invalid {
    border-color: var(--danger);
  }
  .linkbar.hidden {
    display: none;
  }
  .in-home input {
    height: 100%;
    font-size: 18px;
    text-align: center;
  }
  /* The cat on a block of its own, the other ways in beside it. */
  .start {
    flex: 1;
    display: grid;
    grid-template-columns: minmax(380px, 1fr) minmax(0, 1fr);
    margin: -24px calc(-1 * var(--pad)) 0;
  }
  .hello {
    --look-line: var(--hello-text);
    background: var(--hello);
    color: var(--hello-text);
    text-align: center;
  }
  /* In the middle of the window, however long the list beside it is. */
  .greet {
    position: sticky;
    top: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    min-height: var(--main-h);
    padding: 24px clamp(20px, 4vw, 56px);
  }
  .cat :global(svg) {
    width: auto;
    height: clamp(76px, calc(var(--main-h) - 400px), 220px);
  }
  .hello h1 {
    margin-top: 18px;
  }
  .hello p {
    margin-top: 6px;
    font-size: var(--fs-lg);
  }
  .cat {
    padding: 0;
    border: 0;
    background: none;
    transform-origin: 50% 100%;
    transition: transform var(--dur-slow) var(--spring);
  }
  .cat:hover {
    transform: scale(1.05) rotate(-2.5deg);
  }
  .cat:active {
    transform: scale(0.95, 0.88);
  }
  .home-slot,
  .big {
    width: 100%;
    max-width: 420px;
  }
  .home-slot {
    height: 52px;
    margin: 22px 0 16px;
  }
  .rest {
    display: flex;
    flex-direction: column;
    gap: 34px;
    min-width: 0;
    padding: 34px clamp(20px, 3.4vw, 48px) 28px;
  }
  .ways {
    display: grid;
    gap: 2px;
  }
  .ways button {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 3px 16px;
    margin: 0 -16px;
    padding: 14px 16px;
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
    transition:
      background-color var(--dur-fast) linear,
      transform var(--dur) var(--spring);
  }
  .ways :global(.icon) {
    grid-area: 1 / 2 / span 2;
    align-self: center;
    font-size: 26px;
  }
  .ways strong {
    font-size: var(--fs-xl);
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .ways span {
    color: var(--text-dim);
  }
  .ways button:hover {
    background: var(--act);
    color: var(--act-text, var(--bg));
    transform: translateX(6px);
  }
  .ways button:hover span {
    color: inherit;
  }
  input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: var(--fs-md);
    padding: 6px 2px;
    text-overflow: ellipsis;
  }
  input:focus-visible {
    box-shadow: none;
  }
  input::placeholder {
    color: var(--text-faint);
  }
  /* Where you came from: each earlier page is still loaded, so going back
     is instant and keeps your place. */
  .trail {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    margin: -10px 2px -8px;
    color: var(--text-faint);
    font-size: var(--fs-sm);
  }
  .trail :global(.icon) {
    flex: none;
  }
  .step {
    display: flex;
    align-items: center;
    gap: 4px;
    /* The arrow, the padding and a letter or two; then the start gives way. */
    min-width: calc(34px + 1.5em);
    flex: 0 1000 auto;
  }
  .step.fold {
    display: none;
    flex: none;
  }
  .crumb {
    min-width: 0;
    max-width: 260px;
    flex: 0 1 auto;
    padding: 3px 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-dim);
    font: inherit;
    transition:
      background-color var(--dur-fast) var(--ease),
      color var(--dur-fast) var(--ease);
  }
  button.crumb:hover {
    background: var(--bg-elev-2);
    color: var(--text);
  }
  .crumb.home {
    flex: 0 1 auto;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .crumb.now {
    color: var(--text);
    font-weight: 600;
  }
  /* It takes the keys, but it is no control to point out. */
  .view:focus-visible {
    box-shadow: none;
  }
  .view[hidden] {
    display: none;
  }
  .fast {
    display: flex;
    align-items: center;
    gap: 24px;
    margin-top: auto;
  }
  .fast div {
    display: grid;
    gap: 3px;
    flex: 1;
  }
  .fast strong,
  h3 {
    font-size: var(--fs-lg);
    font-weight: 700;
  }
  .fast span {
    color: var(--text-dim);
  }
  .recent-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    margin-bottom: 6px;
  }
  .clear {
    padding: 6px 0;
    border: 0;
    background: none;
    color: var(--text-dim);
    text-decoration: underline;
    text-underline-offset: 4px;
  }
  .clear:hover {
    color: var(--second);
  }
  ul {
    list-style: none;
    padding: 0;
    margin: 0 -16px;
  }
  li button {
    width: 100%;
    display: flex;
    align-items: baseline;
    gap: 16px;
    padding: 9px 16px;
    border: 0;
    background: none;
    color: var(--text);
    text-align: left;
  }
  li button:hover {
    background: var(--bg-elev-2);
  }
  .when {
    margin-left: auto;
    flex: none;
    /* Large letters go on in a second line. */
    max-width: 60%;
    text-align: right;
    color: var(--text-dim);
    font-size: var(--fs-sm);
  }
  :global(.compact) .start,
  :global(.phone) .start {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto 1fr;
  }
  :global(.compact) .greet,
  :global(.phone) .greet {
    position: static;
    min-height: min(560px, var(--main-h));
  }
  /* Beside the side menu there is no room for two columns either. */
  @media (max-width: 960px) {
    .start {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: auto 1fr;
    }
    .greet {
      position: static;
      min-height: min(520px, var(--main-h));
    }
  }
  /* Phones: the link bar keeps the field wide (the buttons show icons, their
     names stay for screen readers) and the welcome cards go two by two. */
  /* A phone on its side: the cat makes room for the link field. */
  @media (max-height: 520px) {
    .greet {
      justify-content: flex-start;
      padding-block: 14px;
    }
    .hello h1 {
      margin-top: 4px;
    }
  }
  @media (max-width: 760px) {
    .browse {
      grid-template-columns: minmax(0, 1fr);
      gap: 16px;
    }
    .linkbar {
      gap: 4px;
      padding: 6px 6px 6px 8px;
      margin: -8px 0 0;
    }
    .linkbar :global(.btn:not([type='submit']) .label) {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
    /* The trail keeps the last two pages; "…" steps back past them. */
    .step.far {
      display: none;
    }
    .step.fold {
      display: flex;
    }
    /* The page before keeps a readable part of its name. */
    .step.prev {
      flex: none;
      max-width: 40%;
    }
  }
</style>
