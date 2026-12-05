<script lang="ts">
  import { onMount } from 'svelte';
  import { fade, fly } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import {
    app,
    isAndroid,
    onOpenLinks,
    overallProgress,
    startApp,
    t,
    themeDocument,
  } from './ui/state/app.svelte';
  import { ROUTES, go, openLink, router, type Route } from './ui/state/router.svelte';
  import { describeError } from './ui/state/errors';
  import Icon from './ui/components/Icon.svelte';
  import Logo from './ui/components/Logo.svelte';
  import Spinner from './ui/components/Spinner.svelte';
  import Toaster from './ui/components/Toaster.svelte';
  import SupportCard from './ui/components/SupportCard.svelte';
  import QueueBanner from './ui/components/QueueBanner.svelte';
  import SetupScreen from './features/setup/SetupScreen.svelte';
  import { needsSetup, setup, startSetup } from './ui/state/setup.svelte';
  import { mentionsSite } from './lib/urls';
  import Tooltip from './ui/components/Tooltip.svelte';
  import { fitText } from './ui/actions/fitText';
  import MediaDownDialog from './ui/components/MediaDownDialog.svelte';
  import StatsPage from './features/stats/StatsPage.svelte';
  import ToolsPage from './features/tools/ToolsPage.svelte';
  import BrowsePage from './features/browse/BrowsePage.svelte';
  import BatchDialog from './features/browse/BatchDialog.svelte';
  import DownloadsPage from './features/downloads/DownloadsPage.svelte';
  import HistoryPage from './features/history/HistoryPage.svelte';
  import LibraryPage from './features/library/LibraryPage.svelte';
  import WatchlistPage from './features/watchlist/WatchlistPage.svelte';
  import FavoritesPage from './features/favorites/FavoritesPage.svelte';
  import LogsPage from './features/logs/LogsPage.svelte';
  import SettingsPage from './features/settings/SettingsPage.svelte';
  import HelpPage from './features/help/HelpPage.svelte';
  import AboutPage from './features/about/AboutPage.svelte';
  import { batch } from './features/browse/batch.svelte';
  import { api, on } from './lib/api';
  import { toast } from './ui/state/toasts.svelte';

  themeDocument();

  const progress = $derived(overallProgress(app.jobs));
  let failedToStart = $state<string | null>(null);
  let dragging = $state(false);

  // Android keeps its splash screen up until the first real screen is
  // ready (MainActivity.holdSplash), so the start goes from the splash
  // straight to the app.
  $effect(() => {
    if (failedToStart || (app.ready && setup.ready)) document.documentElement.dataset.ready = '1';
  });

  const GROUPS = ['main', 'library', 'app'] as const;

  onMount(() => {
    startApp()
      .then(async () => {
        await startSetup();
        const links = app.info?.args.filter((a) => mentionsSite(a)) ?? [];
        if (links.length === 1) openLink(links[0] as string);
        else if (links.length > 1) batch.show(links.join('\n'));
        // Links copied anywhere while the clipboard watcher is on.
        void on<string>('clipboard-links', (text) => {
          const links = text.split('\n').filter(Boolean);
          toast(t('clipboard.found', { count: links.length }), 'info', {
            duration: 8000,
            action: {
              label: t('clipboard.open'),
              run: () => (links.length === 1 ? openLink(links[0] as string) : batch.show(text)),
            },
          });
        });
        const crash = app.info?.lastCrash;
        if (crash) {
          toast(t('crash.notice'), 'warning', {
            duration: 0,
            action: { label: t('crash.show'), run: () => void api.revealPath(crash) },
          });
          void api.ackCrash().catch(() => undefined);
        }
        const damaged = app.info?.damagedLibrary;
        if (damaged) {
          toast(t('crash.libraryDamaged'), 'warning', {
            duration: 0,
            action: { label: t('downloads.showInFolder'), run: () => void api.revealPath(damaged) },
          });
        }
      })
      .catch((e) => (failedToStart = describeError(e)));
    const off = onOpenLinks((text) => {
      const lines = text.split(/\s+/).filter(Boolean);
      if (lines.length === 1) openLink(lines[0] as string);
      else batch.show(text);
    });
    return off;
  });

  $effect(() => {
    document.title = `${t(`nav.${router.route}`)} - ${t('app.name')}`;
  });

  // Browse stays alive while other pages are open, so coming back shows the
  // same post or creator at the same spot instead of loading it again.
  let scroller = $state<HTMLElement>();
  let browsePage = $state<HTMLElement>();
  let browseSeen = $state(router.route === 'browse');
  let browseScroll = 0;
  const onBrowse = $derived(router.route === 'browse');

  function onscroll() {
    if (onBrowse && scroller) browseScroll = scroller.scrollTop;
  }

  // Other pages start at the top, before they are drawn.
  $effect.pre(() => {
    if (!onBrowse && scroller) scroller.scrollTop = 0;
  });
  // Browse returns to where it was, once it is shown again.
  $effect(() => {
    if (!onBrowse) return;
    browseSeen = true;
    const page = browsePage;
    if (!page || !scroller) return;
    scroller.scrollTop = browseScroll;
    page.animate(
      [
        { opacity: 0, transform: 'translateY(8px)' },
        { opacity: 1, transform: 'none' },
      ],
      { duration: 240, easing: 'cubic-bezier(0.33, 1, 0.68, 1)' },
    );
  });

  function onkeydown(event: KeyboardEvent) {
    const mod = event.ctrlKey || event.metaKey;
    if (!mod || event.altKey) return;
    const n = Number(event.key);
    if (n >= 1 && n <= NAV.length) {
      event.preventDefault();
      go((NAV[n - 1] as (typeof NAV)[number]).id);
    } else if (event.key === ',') {
      event.preventDefault();
      go('settings');
    } else if (event.key.toLowerCase() === 'l') {
      event.preventDefault();
      go('browse');
      requestAnimationFrame(() => window.dispatchEvent(new CustomEvent('pdl:focus-link')));
    } else if (event.key.toLowerCase() === 'b' && event.shiftKey) {
      event.preventDefault();
      batch.show('');
    } else if (event.key.toLowerCase() === 'b') {
      event.preventDefault();
      toggleSidebar();
    }
  }

  // Links dragged from a browser onto the window.
  function ondragover(event: DragEvent) {
    if (
      !event.dataTransfer?.types.some(
        (t) => t === 'text/uri-list' || t === 'text/plain' || t === 'Files',
      )
    )
      return;
    event.preventDefault();
    dragging = true;
  }

  async function ondrop(event: DragEvent) {
    event.preventDefault();
    dragging = false;
    const data = event.dataTransfer;
    if (!data) return;
    let text = data.getData('text/uri-list') || data.getData('text/plain');
    if (!text && data.files.length) {
      const file = data.files[0] as File;
      if (file.size < 4 * 1024 * 1024) text = await file.text();
    }
    if (!text) return;
    const links = text.split(/\s+/).filter((l) => mentionsSite(l));
    if (links.length === 1) openLink(links[0] as string);
    else if (links.length > 1) batch.show(links.join('\n'));
  }

  /** The pages offered here: some are desktop only. */
  // Known once the app info has arrived.
  const NAV = $derived(ROUTES.filter((r) => !(r.desktopOnly && isAndroid())));
  /** A page's name with the key that opens it, if one does (Ctrl+1 to 9). */
  function withShortcut(item: (typeof NAV)[number]): string {
    const n = NAV.indexOf(item) + 1;
    const key = n <= 9 ? `Ctrl+${n}` : item.id === 'settings' ? 'Ctrl+,' : '';
    return key ? `${label(item.id)} (${key})` : label(item.id);
  }

  function label(route: Route) {
    return t(`nav.${route}`);
  }

  // The sidebar can shrink to icons; remembered on this computer.
  const COLLAPSED_KEY = 'pdl.sidebarCollapsed';
  let collapsed = $state(
    (() => {
      try {
        return localStorage.getItem(COLLAPSED_KEY) === '1';
      } catch {
        return false;
      }
    })(),
  );

  function toggleSidebar() {
    collapsed = !collapsed;
    try {
      localStorage.setItem(COLLAPSED_KEY, collapsed ? '1' : '0');
    } catch {
      // Not saved; it still works for this session.
    }
  }

  // Phones: a bar at the bottom with the four pages used most and More for
  // the rest. Tablets and wide windows keep the sidebar.
  const narrowQuery = matchMedia('(max-width: 760px)');
  let narrow = $state(narrowQuery.matches);
  $effect(() => {
    const update = (e: MediaQueryListEvent) => (narrow = e.matches);
    narrowQuery.addEventListener('change', update);
    return () => narrowQuery.removeEventListener('change', update);
  });
  const phone = $derived(isAndroid() && narrow);
  // A narrow phone, or one whose large system text makes it one: Android's
  // text size scales the type but not what CSS widths match, so the layouts
  // for narrow phones also follow this class. It is checked again when the
  // app comes back, as after a change of the text size in the system settings.
  let tight = $state(false);
  $effect(() => {
    if (!phone) {
      tight = false;
      return;
    }
    const probe = document.createElement('span');
    probe.style.cssText = 'position:absolute;visibility:hidden;font-size:100px';
    const update = () => {
      document.body.append(probe);
      const scale = parseFloat(getComputedStyle(probe).fontSize) / 100 || 1;
      probe.remove();
      tight = innerWidth / scale < 400;
    };
    update();
    addEventListener('resize', update);
    document.addEventListener('visibilitychange', update);
    return () => {
      removeEventListener('resize', update);
      document.removeEventListener('visibilitychange', update);
    };
  });
  /** The bottom tabs' height, for what sits above them (--tabs-h). */
  let tabsHeight = $state(66);

  // The keyboard takes much of a phone's height: the tabs step aside while
  // it is up, as in other Android apps. It is up when a text field has the
  // focus and the page is clearly lower than it has been at this width.
  let typing = $state(false);
  $effect(() => {
    if (!phone) return;
    let width = 0;
    let tallest = 0;
    const update = () => {
      if (innerWidth !== width) {
        width = innerWidth;
        tallest = innerHeight;
      }
      tallest = Math.max(tallest, innerHeight);
      const field = document.activeElement?.matches(
        'textarea, [contenteditable], input:not([type=checkbox], [type=radio], [type=range], [type=color], [type=button], [type=submit])',
      );
      typing = !!field && innerHeight < tallest - 150;
    };
    // Removing a focused button (the setup's last step) loses the focus
    // while the page is still being redrawn, where state may not change:
    // the check waits for that to finish.
    let live = true;
    const later = () => queueMicrotask(() => live && update());
    update();
    addEventListener('resize', update);
    document.addEventListener('focusin', later);
    document.addEventListener('focusout', later);
    return () => {
      live = false;
      typing = false;
      removeEventListener('resize', update);
      document.removeEventListener('focusin', later);
      document.removeEventListener('focusout', later);
    };
  });
  const TABS: Route[] = ['browse', 'downloads', 'library', 'watchlist'];
  const MORE = $derived(NAV.filter((r) => !TABS.includes(r.id)));
  const onMore = $derived(!TABS.includes(router.route));
  let moreOpen = $state(false);

  // The open sheet has a history entry of its own, so Android's back closes
  // it instead of leaving the page; a page picked in it replaces the entry.
  const sheetEntry = () => (history.state as { sheet?: boolean } | null)?.sheet === true;

  function openMore() {
    history.pushState({ sheet: true }, '', location.hash);
    moreOpen = true;
  }

  function closeMore() {
    if (sheetEntry()) history.back();
    else moreOpen = false;
  }

  function pick(route: Route) {
    if (route === router.route) closeMore();
    else go(route, '', sheetEntry());
  }

  function onpopstate() {
    if (moreOpen && !sheetEntry()) moreOpen = false;
  }

  // Any change of page closes the sheet.
  $effect(() => {
    void router.route;
    moreOpen = false;
  });

  function onwindowkeydown(event: KeyboardEvent) {
    if (moreOpen && event.key === 'Escape') {
      event.preventDefault();
      closeMore();
      return;
    }
    onkeydown(event);
  }
</script>

<svelte:window onkeydown={onwindowkeydown} {onpopstate} />

{#if failedToStart}
  <div class="boot">
    <Logo size={56} />
    <p>{failedToStart}</p>
  </div>
{:else if !app.ready || !setup.ready}
  <div class="boot"><Logo size={56} /><Spinner size={20} /></div>
{:else if needsSetup()}
  <SetupScreen />
{:else}
  <div
    class="layout"
    class:collapsed={collapsed && !phone}
    class:phone
    class:tight
    style:--tabs-h={phone ? `${typing ? 0 : tabsHeight}px` : null}
    role="application"
    {ondragover}
    ondragleave={(e) => {
      if (e.relatedTarget === null) dragging = false;
    }}
    {ondrop}
  >
    {#if !phone}
      <nav aria-label={t('app.name')}>
        <div class="brand">
          <Logo size={34} />
          <div>
            <strong>{t('app.name')}</strong>
            <span class="faint mono-num">v{app.info?.version}</span>
          </div>
        </div>
        {#each GROUPS as group (group)}
          <ul>
            {#each NAV.filter((r) => r.group === group) as item, i (item.id)}
              <li>
                <a
                  href="#{item.id}"
                  class:active={router.route === item.id}
                  aria-current={router.route === item.id ? 'page' : undefined}
                  title={collapsed ? undefined : withShortcut(item)}
                  aria-label={collapsed ? label(item.id) : undefined}
                  data-tip={collapsed ? withShortcut(item) : undefined}
                  onclick={(e) => {
                    e.preventDefault();
                    go(item.id);
                  }}
                  data-index={i}
                >
                  <Icon name={item.icon} />
                  <span class="label">{label(item.id)}</span>
                  {#if item.id === 'downloads' && progress.active > 0}
                    <span class="badge mono-num">{progress.active}</span>
                  {:else if item.id === 'watchlist' && app.watchNew > 0}
                    <span class="badge ok mono-num">{app.watchNew}</span>
                  {:else if item.id === 'about' && app.update?.available}
                    <span class="badge ok"><Icon name="update" /></span>
                  {/if}
                </a>
              </li>
            {/each}
          </ul>
        {/each}
        <div class="nav-foot">
          {#if progress.active > 0}
            <button
              class="mini-progress"
              style="--p:{progress.ratio}"
              onclick={() => go('downloads')}
              data-tip={collapsed
                ? `${t('nav.activeJobs', { count: progress.active })}, ${Math.round(progress.ratio * 100)}%`
                : undefined}
            >
              <span class="row">
                <span>{t('nav.activeJobs', { count: progress.active })}</span>
                <span class="mono-num">{Math.round(progress.ratio * 100)}%</span>
              </span>
              <span class="bar"><span></span></span>
            </button>
          {/if}
          <SupportCard variant={collapsed ? 'icon' : 'compact'} />
          <button
            class="collapse"
            onclick={toggleSidebar}
            aria-expanded={!collapsed}
            aria-label={collapsed ? t('nav.expand') : t('nav.collapse')}
            data-tip={collapsed ? `${t('nav.expand')} (Ctrl+B)` : undefined}
            title={collapsed ? undefined : `${t('nav.collapse')} (Ctrl+B)`}
          >
            <Icon name={collapsed ? 'chevronRight' : 'chevronLeft'} />
            <span class="label">{t('nav.collapse')}</span>
          </button>
        </div>
      </nav>
    {/if}

    <main
      bind:this={scroller}
      {onscroll}
      class:flush={onBrowse}
      style:--page-width={onBrowse ? '1240px' : '1040px'}
    >
      <QueueBanner />
      {#if browseSeen}
        <div class="page wide" bind:this={browsePage} hidden={!onBrowse}>
          <BrowsePage active={onBrowse} />
        </div>
      {/if}
      {#key router.route}
        {#if !onBrowse}
          <div class="page" in:fly={{ y: 8, duration: 240, easing: cubicOut }}>
            {#if router.route === 'downloads'}
              <DownloadsPage />
            {:else if router.route === 'library'}
              <LibraryPage />
            {:else if router.route === 'history'}
              <HistoryPage />
            {:else if router.route === 'watchlist'}
              <WatchlistPage />
            {:else if router.route === 'favorites'}
              <FavoritesPage />
            {:else if router.route === 'stats'}
              <StatsPage />
            {:else if router.route === 'tools'}
              <ToolsPage />
            {:else if router.route === 'logs'}
              <LogsPage />
            {:else if router.route === 'settings'}
              <SettingsPage />
            {:else if router.route === 'help'}
              <HelpPage />
            {:else}
              <AboutPage />
            {/if}
          </div>
        {/if}
      {/key}
    </main>

    {#if phone}
      <nav
        class="tabs"
        class:away={typing}
        aria-label={t('app.name')}
        bind:offsetHeight={tabsHeight}
        use:fitText={app.locale}
      >
        {#each TABS as id (id)}
          {@const item = ROUTES.find((r) => r.id === id)}
          <a
            href="#{id}"
            class:active={router.route === id && !moreOpen}
            aria-current={router.route === id ? 'page' : undefined}
            onclick={(e) => {
              e.preventDefault();
              if (moreOpen) pick(id);
              else go(id);
            }}
          >
            <span class="pill">
              <Icon name={item?.icon ?? 'compass'} />
              {#if id === 'downloads' && progress.active > 0}
                <span class="badge mono-num">{progress.active}</span>
              {:else if id === 'watchlist' && app.watchNew > 0}
                <span class="badge ok mono-num">{app.watchNew}</span>
              {/if}
            </span>
            <span class="tab-label" data-fit>{label(id)}</span>
          </a>
        {/each}
        <button
          class:active={onMore || moreOpen}
          aria-expanded={moreOpen}
          aria-haspopup="dialog"
          onclick={() => (moreOpen ? closeMore() : openMore())}
        >
          <span class="pill">
            <Icon name="more" />
            {#if app.update?.available}
              <span class="badge ok dot"></span>
            {/if}
          </span>
          <span class="tab-label" data-fit>{t('nav.more')}</span>
        </button>
      </nav>

      {#if moreOpen}
        <button
          class="scrim"
          aria-label={t('common.close')}
          tabindex="-1"
          onclick={closeMore}
          transition:fade={{ duration: 160 }}
        ></button>
        <div
          class="sheet"
          role="dialog"
          aria-modal="true"
          aria-label={t('nav.more')}
          transition:fly={{ y: 24, duration: 200, easing: cubicOut }}
        >
          <ul>
            {#each MORE as item (item.id)}
              <li>
                <a
                  href="#{item.id}"
                  class:active={router.route === item.id}
                  aria-current={router.route === item.id ? 'page' : undefined}
                  onclick={(e) => {
                    e.preventDefault();
                    pick(item.id);
                  }}
                >
                  <Icon name={item.icon} />
                  <span class="label">{label(item.id)}</span>
                  {#if item.id === 'about' && app.update?.available}
                    <span class="badge ok"><Icon name="update" /></span>
                  {/if}
                </a>
              </li>
            {/each}
          </ul>
          <SupportCard variant="compact" />
        </div>
      {/if}
    {/if}

    {#if dragging}
      <div class="drop" aria-hidden="true">
        <div><Icon name="link" size={28} /><span>{t('browse.dropHint')}</span></div>
      </div>
    {/if}
  </div>
  <BatchDialog />
{/if}
<Toaster />
<Tooltip />
<MediaDownDialog />

<style>
  .boot {
    height: 100vh;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 18px;
    color: var(--text-dim);
  }
  .layout {
    display: grid;
    grid-template-columns: 232px minmax(0, 1fr);
    height: 100vh;
    transition: grid-template-columns var(--dur) var(--ease);
  }
  .layout.collapsed {
    grid-template-columns: 68px minmax(0, 1fr);
  }
  .collapse {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 7px 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-faint);
    font: inherit;
    font-size: var(--fs-sm);
    font-weight: 600;
    text-align: left;
    transition:
      background-color var(--dur-fast) var(--ease),
      color var(--dur-fast) var(--ease);
  }
  .collapse:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  /* Icons only: labels, the brand name and the progress text go; badges
     become dots on the icons. */
  .collapsed nav {
    padding-left: 10px;
    padding-right: 10px;
    overflow-x: hidden;
  }
  .collapsed .label,
  .collapsed .brand div,
  .collapsed .mini-progress .row {
    display: none;
  }
  .collapsed .brand {
    justify-content: center;
    padding: 0 0 4px;
  }
  .collapsed a,
  .collapsed .collapse {
    justify-content: center;
    padding: 9px 0;
  }
  .collapsed a.active::before {
    left: -10px;
  }
  .collapsed .badge {
    position: absolute;
    top: 4px;
    right: 8px;
    min-width: 0;
    width: 8px;
    height: 8px;
    padding: 0;
    font-size: 0;
    line-height: 0;
    box-shadow: 0 0 0 2px var(--bg-elev);
  }
  .collapsed .badge :global(.icon) {
    display: none;
  }
  .collapsed .nav-foot {
    padding: 0;
  }
  .collapsed .mini-progress {
    padding: 4px 6px;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 18px 12px 14px;
    border-right: 1px solid var(--border);
    background: var(--bg-elev);
    overflow-y: auto;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 11px;
    padding: 0 6px 4px;
  }
  .brand div {
    display: grid;
    line-height: 1.3;
  }
  .brand strong {
    font-size: var(--fs-md);
  }
  .brand span {
    font-size: var(--fs-xs);
  }
  ul {
    list-style: none;
    padding: 0 0 12px;
    margin: 0;
    display: grid;
    gap: 2px;
    border-bottom: 1px solid var(--border);
  }
  ul:last-of-type {
    border-bottom: 0;
  }
  a {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    color: var(--text-dim);
    font-weight: 600;
    text-decoration: none;
    position: relative;
    transition:
      background-color var(--dur-fast) var(--ease),
      color var(--dur-fast) var(--ease);
  }
  a:hover {
    color: var(--text);
    background: var(--bg-hover);
    text-decoration: none;
  }
  a.active {
    color: var(--text);
    background: var(--accent-soft);
  }
  a.active::before {
    content: '';
    position: absolute;
    left: -12px;
    top: 8px;
    bottom: 8px;
    width: 3px;
    border-radius: 0 3px 3px 0;
    background: var(--accent);
  }
  a.active :global(.icon) {
    color: var(--accent-strong);
  }
  .badge {
    margin-left: auto;
    min-width: 22px;
    padding: 0 7px;
    border-radius: 99px;
    background: var(--accent);
    color: var(--accent-contrast);
    font-size: var(--fs-xs);
    line-height: 20px;
    text-align: center;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .badge.ok {
    background: var(--success);
    color: #062b1b;
  }
  .nav-foot {
    margin-top: auto;
    display: grid;
    gap: 12px;
    padding: 0 4px;
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .mini-progress {
    display: grid;
    gap: 6px;
    color: var(--text-dim);
    background: none;
    border: 0;
    padding: 0 2px;
    text-align: left;
    font-size: var(--fs-xs);
  }
  .mini-progress .row {
    display: flex;
    justify-content: space-between;
  }
  .bar {
    height: 4px;
    border-radius: 99px;
    background: var(--bg-elev-3);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    width: 100%;
    background: var(--accent);
    transform-origin: left;
    transform: scaleX(var(--p));
    transition: transform 500ms var(--ease-out);
  }
  main {
    min-width: 0;
    overflow-y: auto;
    scrollbar-gutter: stable;
    padding: 28px clamp(20px, 3.4vw, 48px) 56px;
  }
  main.flush {
    padding-bottom: 0;
  }
  .page {
    max-width: 1040px;
    margin: 0 auto;
  }
  .page.wide {
    max-width: 1240px;
  }
  /* Phones: the page above a bar of tabs. */
  .layout.phone {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto;
  }
  .phone main {
    padding: 16px 14px 28px;
    scrollbar-gutter: auto;
    /* A touch screen pans sideways at the slightest overflow. */
    overflow-x: hidden;
  }
  .phone main.flush {
    padding-bottom: 0;
  }
  nav.tabs {
    position: relative;
    flex-direction: row;
    gap: 0;
    padding: 6px 4px 8px;
    border-right: 0;
    border-top: 1px solid var(--border);
    background: var(--bg);
    overflow: visible;
    z-index: 31;
  }
  .tabs a,
  .tabs button {
    flex: 1 1 0;
    min-width: 0;
    display: grid;
    justify-items: center;
    gap: 4px;
    padding: 0 1px;
    border: 0;
    border-radius: 0;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: 11.5px;
    font-weight: 600;
    -webkit-tap-highlight-color: transparent;
  }
  .tabs a:hover,
  .tabs button:hover {
    background: none;
  }
  .tabs a.active::before {
    display: none;
  }
  .tabs .pill {
    position: relative;
    display: grid;
    place-items: center;
    width: 56px;
    height: 30px;
    border-radius: 99px;
    transition: background-color var(--dur-fast) var(--ease);
  }
  .tabs .active {
    color: var(--text);
  }
  .tabs .active .pill {
    background: var(--accent-soft);
  }
  .tabs .active .pill :global(.icon) {
    color: var(--accent-strong);
  }
  nav.tabs.away {
    display: none;
  }
  .tab-label {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tabs .badge {
    position: absolute;
    top: -3px;
    left: 32px;
    min-width: 18px;
    padding: 0 5px;
    line-height: 17px;
    font-size: 10.5px;
    box-shadow: 0 0 0 2px var(--bg);
  }
  .tabs .badge.dot {
    min-width: 0;
    width: 8px;
    height: 8px;
    padding: 0;
    top: 2px;
    left: 36px;
  }
  .scrim {
    position: fixed;
    inset: 0;
    border: 0;
    padding: 0;
    background: var(--scrim);
    z-index: 29;
  }
  .sheet {
    position: fixed;
    left: 8px;
    right: 8px;
    /* Above the tabs, whose height follows the font size. */
    bottom: calc(var(--tabs-h, 66px) + 8px);
    display: grid;
    gap: 12px;
    max-height: calc(100% - 90px);
    overflow-y: auto;
    padding: 12px;
    border-radius: var(--radius-xl);
    border: 1px solid var(--border);
    background: var(--bg-elev);
    box-shadow: var(--shadow-lg);
    z-index: 30;
  }
  .sheet ul {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 4px;
    padding: 0;
    border: 0;
  }
  .sheet a {
    padding: 12px;
  }
  .sheet a.active::before {
    display: none;
  }
  .drop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--scrim);
    backdrop-filter: blur(3px);
    z-index: 50;
    animation: pdl-fade-in var(--dur) var(--ease);
    pointer-events: none;
  }
  .drop div {
    display: grid;
    justify-items: center;
    gap: 12px;
    padding: 28px 40px;
    border-radius: var(--radius-xl);
    border: 2px dashed var(--accent);
    background: var(--bg-elev);
    color: var(--text);
    font-weight: 600;
    box-shadow: var(--shadow-lg);
  }
</style>
