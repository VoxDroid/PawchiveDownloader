<script lang="ts">
  import { onMount } from 'svelte';
  import { on as listen } from 'svelte/events';
  import { keepTab, takeFocus } from './ui/actions/focus';
  import { crossfade, fade, fly, slide } from 'svelte/transition';
  import {
    app,
    isAndroid,
    onOpenLinks,
    overallProgress,
    shortcut,
    startApp,
    t,
    themeDocument,
  } from './ui/state/app.svelte';
  import { ROUTES, go, openLink, router, type Route } from './ui/state/router.svelte';
  import { describeError } from './ui/state/errors';
  import Button from './ui/components/Button.svelte';
  import Icon from './ui/components/Icon.svelte';
  import Logo from './ui/components/Logo.svelte';
  import Spinner from './ui/components/Spinner.svelte';
  import Toaster from './ui/components/Toaster.svelte';
  import QueueBanner from './ui/components/QueueBanner.svelte';
  import SetupScreen from './features/setup/SetupScreen.svelte';
  import { needsSetup, setup, startSetup } from './ui/state/setup.svelte';
  import { mentionsFile, mentionsLink, mentionsSite } from './lib/urls';
  import Tooltip from './ui/components/Tooltip.svelte';
  import { fitText } from './ui/actions/fitText';
  import MediaDownDialog from './ui/components/MediaDownDialog.svelte';
  import LargeJobDialog from './ui/components/LargeJobDialog.svelte';
  import RestoreDialogs from './ui/components/RestoreDialogs.svelte';
  import FollowDialog from './features/browse/FollowDialog.svelte';
  import StatsPage from './features/stats/StatsPage.svelte';
  import PdfPage from './features/pdf/PdfPage.svelte';
  import ToolsPage from './features/tools/ToolsPage.svelte';
  import { findSource } from './features/tools/source.svelte';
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
  import { hasTitleBar, isCompact, isPhone, shell } from './ui/state/layout.svelte';
  import { spring } from './ui/motion';
  import Cat from './ui/components/Cat.svelte';
  import WindowBar from './ui/layout/WindowBar.svelte';
  import QueuePanel from './ui/layout/QueuePanel.svelte';
  import { api, on } from './lib/api';
  import { onFullscreen } from './lib/fullscreen';
  import { toast } from './ui/state/toasts.svelte';
  import { startAddons } from './ui/state/addons.svelte';

  themeDocument();
  onFullscreen((on) => (shell.fullscreen = on));

  const progress = $derived(overallProgress(app.jobs));
  /** Downloads that do something, not only wait for their turn. */
  const underWay = $derived(progress.active - progress.waiting);
  const goingOn = $derived(
    underWay
      ? t('nav.activeJobs', { count: underWay })
      : t('nav.waiting', { count: progress.waiting }),
  );
  const FOOT = ['downloads', 'library', 'watchlist', 'settings'] as const;
  let failedToStart = $state<string | null>(null);
  let dragging = $state(false);

  // Android keeps its splash screen up until the first real screen is
  // ready (MainActivity.holdSplash), so the start goes from the splash
  // straight to the app.
  $effect(() => {
    if (failedToStart || (app.ready && setup.ready)) document.documentElement.dataset.ready = '1';
  });

  onMount(() => {
    startApp()
      .then(async () => {
        void startAddons();
        await startSetup();
        const links = app.info!.args.filter((a) => mentionsLink(a));
        if (links.length === 1) openLink(links[0] as string);
        else if (links.length > 1) batch.show(links.join('\n'));
        // The notification about new posts was clicked.
        void on('open-watch', () => go('watchlist'));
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
            // (On Android it is in the app's own folder, which nothing can show.)
            action: isAndroid()
              ? undefined
              : { label: t('downloads.showInFolder'), run: () => void api.revealPath(damaged) },
          });
        }
      })
      .catch((e) => (failedToStart = describeError(e)));
    const off = onOpenLinks((text) => {
      // (Android hands over an empty one when what was shared has no link
      // of the sites.)
      const links = text.split(/\s+/).filter((l) => mentionsLink(l));
      if (links.length === 1) openLink(links[0] as string);
      else if (links.length) batch.show(text);
      else toast(t('browse.invalid'), 'warning');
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
  let browseScroll = 0;
  const onBrowse = $derived(router.route === 'browse');
  /** A page of its own, though it is one of the tools. */
  const onPdf = $derived(router.route === 'tools' && router.section === 'pdf');
  const open = $derived(onPdf ? 'pdf' : router.route);

  function onscroll() {
    if (onBrowse && scroller) browseScroll = scroller.scrollTop;
  }

  // Other pages start at the top, before they are drawn.
  $effect.pre(() => {
    if (open !== 'browse' && scroller) scroller.scrollTop = 0;
  });
  // Browse returns to where it was, once it is shown again.
  $effect(() => {
    if (!onBrowse) return;
    const page = browsePage;
    if (!page || !scroller) return;
    scroller.scrollTop = browseScroll;
    page.animate(
      [
        { opacity: 0, transform: 'translateY(8px)' },
        { opacity: 1, transform: 'none' },
      ],
      { duration: motion(300), easing: 'cubic-bezier(0.2, 0.9, 0.25, 1)' },
    );
  });

  function onkeydown(event: KeyboardEvent) {
    const mod = event.ctrlKey || event.metaKey;
    if (!mod || event.altKey) return;
    // What is open over the page has the keys. (Browse keeps pages out of
    // sight, with what was open on them, and one on its way out is inert.)
    const dialogs = [...document.querySelectorAll('[role="dialog"]:not([inert])')];
    if (dialogs.some((d) => d.checkVisibility())) return;
    const n = Number(event.key);
    if (n >= 1 && n <= ROUTES.length) {
      event.preventDefault();
      go((ROUTES[n - 1] as (typeof ROUTES)[number]).id);
    } else if (event.key === ',') {
      event.preventDefault();
      go('settings');
    } else if (event.key.toLowerCase() === 'f') {
      // The search field of the page on show.
      const fields = document.querySelectorAll<HTMLInputElement>('main .field[data-find] input');
      const field = [...fields].find((f) => f.offsetParent);
      if (!field) return;
      event.preventDefault();
      field.focus();
      field.select();
    } else if (event.key.toLowerCase() === 'l') {
      event.preventDefault();
      go('browse');
      requestAnimationFrame(() => window.dispatchEvent(new CustomEvent('pdl:focus-link')));
    } else if (event.key.toLowerCase() === 'b' && event.shiftKey) {
      event.preventDefault();
      batch.show();
    } else if (event.key.toLowerCase() === 'b') {
      event.preventDefault();
      toggleSidebar();
    }
  }

  /** Let go over an open dialog, it would take that away with all in it. */
  const inDialog = (event: DragEvent) =>
    (event.target as Element).closest('[aria-modal="true"], .scrim') !== null;

  // Links dragged from a browser onto the window, or a file someone wants to
  // know the post of.
  function ondragover(event: DragEvent) {
    if (
      inDialog(event) ||
      !event.dataTransfer?.types.some(
        (t) => t === 'text/uri-list' || t === 'text/plain' || t === 'Files',
      )
    )
      return;
    event.preventDefault();
    dragging = true;
  }

  async function ondrop(event: DragEvent) {
    if (inDialog(event)) return;
    event.preventDefault();
    dragging = false;
    const data = event.dataTransfer;
    if (!data) return;
    const [file] = data.files;
    let text = data.getData('text/uri-list') || data.getData('text/plain');
    // Pictures can have an address inside that has nothing to do with them.
    const media = /^(image|video|audio)\//.test(file?.type ?? '');
    if (!text && file && !media && file.size < 4 * 1024 * 1024) text = await file.text();
    // A picture dragged from a web page is here itself: the address of its file
    // on some server says less than the picture does.
    const itself = (l: string) => media && mentionsFile(l) && !mentionsSite(l);
    const links = text.split(/\s+/).filter((l) => mentionsLink(l) && !itself(l));
    if (links.length === 1) openLink(links[0] as string);
    else if (links.length > 1) batch.show(links.join('\n'));
    else if (file) {
      go('tools');
      void findSource(file);
    } else if (/:\/\/|www\.|\.[a-z]{2,}\//i.test(text)) {
      toast(t('browse.invalid'), 'warning');
    }
  }

  /** A page's name with the key that opens it, if one does (Ctrl+1 to 9). */
  function withShortcut(item: (typeof ROUTES)[number]): string {
    const n = ROUTES.indexOf(item) + 1;
    const key = n <= 9 ? shortcut(String(n)) : item.id === 'settings' ? shortcut(',') : '';
    return key ? `${label(item.id)} (${key})` : label(item.id);
  }

  /** Said to screen readers where the badge of a newer version shows. */
  const newer = $derived(
    app.update?.available ? t('about.updateAvailable', { version: app.update.latest ?? '' }) : '',
  );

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
    restUnfolded = false;
    try {
      localStorage.setItem(COLLAPSED_KEY, collapsed ? '1' : '0');
    } catch {
      // Not saved; it still works for this session.
    }
  }

  // Phones: a bar at the bottom with the four pages used most and More for
  // the rest. Tablets and wide windows keep the sidebar.
  const narrowQuery = matchMedia('(max-width: 760px)');
  shell.narrow = narrowQuery.matches;
  $effect(() => {
    return listen(narrowQuery, 'change', () => (shell.narrow = narrowQuery.matches));
  });
  let mainHeight = $state(0);
  const phone = $derived(isPhone());
  const compact = $derived(isCompact());
  const titleBar = $derived(hasTitleBar());
  const icons = $derived(collapsed && !phone && !compact);
  const queuePanel = $derived(app.settings.downloadList && !isAndroid() && !shell.narrow);
  // The small window has the current download and three pages at its foot,
  // where there is nothing to pick or download.
  const foot = $derived(
    compact && ((router.route === 'browse' && shell.atHome) || router.route === 'downloads'),
  );
  // Dialogs and viewers start under the title bar, so the window can always
  // be moved, minimized or closed.
  $effect(() => {
    document.documentElement.style.setProperty('--frame-h', titleBar ? '48px' : '0px');
  });

  const motion = (ms: number) => (document.documentElement.dataset.motion === 'reduced' ? 0 : ms);
  // The brush stroke behind the open page glides to the next one.
  const [send, receive] = crossfade({ duration: () => motion(420), easing: spring });
  // Pages come in from the side they are on in the menu.
  let last = router.route;
  let way = $state(1);
  $effect.pre(() => {
    const at = (r: Route) => ROUTES.findIndex((x) => x.id === r);
    if (router.route === last) return;
    way = at(router.route) >= at(last) ? 1 : -1;
    last = router.route;
  });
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
      const scale = parseFloat(getComputedStyle(probe).fontSize) / 100;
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
  const MORE = $derived(ROUTES.filter((r) => !TABS.includes(r.id)));
  const onMore = $derived(!TABS.includes(router.route));
  // The side menu: the pages used most, the rest under More, then Settings.
  const REST = $derived(MORE.filter((r) => r.id !== 'settings'));
  const MORE_KEY = 'pdl.menuMore';
  let restUnfolded = $state(
    (() => {
      try {
        return localStorage.getItem(MORE_KEY) === '1';
      } catch {
        return false;
      }
    })(),
  );
  // Folded, it still shows the one of them that is open.
  const restShown = $derived(restUnfolded ? REST : REST.filter((r) => r.id === router.route));
  function toggleRest() {
    restUnfolded = !restUnfolded;
    try {
      localStorage.setItem(MORE_KEY, restUnfolded ? '1' : '0');
    } catch {
      // Not saved; it still works for this session.
    }
  }
  /** The download the side menu names: the first one going, or about to. */
  const nowJob = $derived(
    app.jobs.find((j) => j.status === 'running') ??
      app.jobs.find((j) => j.status === 'resolving' || j.status === 'queued'),
  );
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

  // Any change of page closes the sheet and the menu.
  $effect(() => {
    void router.route;
    moreOpen = false;
    shell.menuOpen = false;
  });

  /** The keys work in the menu while it is open, and go back after it. */
  function menuKeys(node: HTMLElement) {
    const links = [...node.querySelectorAll<HTMLElement>('a')];
    const giveBack = takeFocus(node.querySelector<HTMLElement>('.active'));
    const off = listen(node, 'keydown', (event) => {
      const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
      if (event.key === 'Tab') keepTab(node, event);
      if (!step) return;
      event.preventDefault();
      const at = links.indexOf(document.activeElement as HTMLElement);
      links[(at + step + links.length) % links.length]!.focus();
    });
    return {
      destroy() {
        off();
        giveBack();
      },
    };
  }

  function onwindowkeydown(event: KeyboardEvent) {
    if (shell.menuOpen && event.key === 'Escape') {
      event.preventDefault();
      shell.menuOpen = false;
      return;
    }
    if (moreOpen && event.key === 'Escape') {
      event.preventDefault();
      closeMore();
      return;
    }
    onkeydown(event);
  }
</script>

<svelte:window onkeydown={onwindowkeydown} {onpopstate} />

{#snippet stroke()}
  <span class="stroke" aria-hidden="true" in:receive={{ key: 'page' }} out:send={{ key: 'page' }}
  ></span>
{/snippet}

{#snippet page(item: (typeof ROUTES)[number])}
  <a
    href="#{item.id}"
    class:active={router.route === item.id}
    aria-current={router.route === item.id ? 'page' : undefined}
    aria-label={icons
      ? [label(item.id), item.id === 'about' ? newer : ''].filter(Boolean).join(', ')
      : undefined}
    data-tip={icons ? withShortcut(item) : undefined}
    data-tip-side="right"
    onclick={(e) => {
      e.preventDefault();
      shell.menuOpen = false;
      // Once more on Browse leads to its start.
      if (item.id === 'browse' && onBrowse) shell.browseHome();
      else go(item.id);
    }}
  >
    {#if router.route === item.id && !phone}{@render stroke()}{/if}
    <Icon name={item.icon} />
    <span class="label">{label(item.id)}</span>
    {#if item.id === 'downloads' && progress.active > 0}
      <span class="badge mono-num">{progress.active}</span>
    {:else if item.id === 'watchlist' && app.watchNew > 0}
      <span class="badge mono-num">{app.watchNew}</span>
    {:else if item.id === 'about' && app.update?.available}
      <span class="badge ok"><Icon name="update" /><span class="sr-only">{newer}</span></span>
    {/if}
  </a>
{/snippet}

{#if titleBar}<WindowBar />{/if}
{#if failedToStart}
  <div class="boot">
    <Logo size={56} />
    <h1>{t('app.startFailed')}</h1>
    <p class="selectable">{failedToStart}</p>
    <Button variant="primary" icon="retry" onclick={() => location.reload()}>
      {t('app.startAgain')}
    </Button>
  </div>
{:else if !app.ready || !setup.ready}
  <div class="boot"><Logo size={56} /><Spinner size={20} /></div>
{:else if needsSetup()}
  <SetupScreen />
{:else}
  <div
    class="layout"
    class:collapsed={icons}
    class:phone
    class:compact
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
      <nav aria-label={t('app.name')} inert={compact}>
        <ul>
          {#each TABS as id (id)}
            {@const item = ROUTES.find((r) => r.id === id)!}
            <li>{@render page(item)}</li>
          {/each}
          <li>
            <button
              class="more"
              aria-expanded={restUnfolded}
              aria-label={icons ? t('nav.more') : undefined}
              data-tip={icons ? t('nav.more') : undefined}
              onclick={toggleRest}
            >
              <Icon name="more" />
              <span class="label">{t('nav.more')}</span>
              {#if !restUnfolded && app.update?.available}
                <span class="badge ok">
                  <Icon name="update" /><span class="sr-only">{newer}</span>
                </span>
              {/if}
              <span class="turn" class:open={restUnfolded}><Icon name="chevronDown" /></span>
            </button>
          </li>
          {#if restShown.length}
            <li class="rest" transition:slide={{ duration: motion(320), easing: spring }}>
              <ul>
                {#each restShown as item (item.id)}
                  <li transition:slide={{ duration: motion(240), easing: spring }}>
                    {@render page(item)}
                  </li>
                {/each}
              </ul>
            </li>
          {/if}
          <li>{@render page(ROUTES.find((r) => r.id === 'settings')!)}</li>
        </ul>
        <div class="nav-foot">
          <!-- The docked download list shows all of this already. -->
          {#if !queuePanel}
            <button
              class="now"
              style="--p:{progress.ratio}"
              onclick={() => go('downloads')}
              aria-label={progress.active
                ? `${goingOn}, ${Math.round(progress.ratio * 100)}%`
                : t('nav.downloads')}
              data-tip={icons && progress.active
                ? `${goingOn}, ${Math.round(progress.ratio * 100)}%`
                : undefined}
            >
              <!-- The start of Browse has the cat already. -->
              {#if icons || !onBrowse || !shell.atHome}
                <span class="cat" transition:slide={{ duration: motion(320), easing: spring }}>
                  <Cat size={icons ? 42 : 84} />
                </span>
              {/if}
              {#if progress.active > 0}
                {#if progress.active === 1}
                  <span class="what truncate">{nowJob?.title || t('common.untitled')}</span>
                {/if}
                <span class="row mono-num">
                  <span>
                    {underWay
                      ? t('nav.running', { count: underWay })
                      : t('nav.waiting', { count: progress.waiting })}
                  </span>
                  <span>{Math.round(progress.ratio * 100)}%</span>
                </span>
                <span class="bar"><span></span></span>
              {/if}
            </button>
          {/if}
          <button
            class="collapse"
            onclick={toggleSidebar}
            aria-expanded={!collapsed}
            aria-label={collapsed ? t('nav.expand') : t('nav.collapse')}
            data-tip={`${collapsed ? t('nav.expand') : t('nav.collapse')} (${shortcut('B')})`}
          >
            <Icon name={collapsed ? 'chevronRight' : 'chevronLeft'} />
          </button>
        </div>
      </nav>
    {/if}

    <main
      bind:this={scroller}
      bind:clientHeight={mainHeight}
      style:--main-h="{mainHeight}px"
      {onscroll}
      class:flush={onBrowse || onPdf}
      style:--page-width={onBrowse ? '1600px' : '1040px'}
    >
      <QueueBanner />
      <!-- Always there: its link field sits in the title bar of every page. -->
      <div class="page wide" bind:this={browsePage} hidden={!onBrowse}>
        <BrowsePage active={onBrowse} />
      </div>
      {#key open}
        {#if !onBrowse}
          <div
            class="page"
            in:fly|global={{
              x: compact || phone ? 40 * way : 0,
              y: compact || phone ? 0 : 14,
              duration: motion(420),
              easing: spring,
            }}
          >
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
            {:else if onPdf}
              <PdfPage />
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

    {#if queuePanel && router.route !== 'downloads'}<QueuePanel />{/if}

    {#if foot}
      <footer class="foot" transition:slide={{ duration: motion(280), easing: spring }}>
        {#if progress.active > 0}
          <button class="going" style={`--p:${progress.ratio}`} onclick={() => go('downloads')}>
            <span class="row mono-num">
              <span class="truncate">
                {progress.active === 1 ? nowJob?.title || t('common.untitled') : goingOn}
              </span>
              <span class="pct">{Math.round(progress.ratio * 100)}%</span>
            </span>
            <span class="bar"><span></span></span>
          </button>
        {/if}
        <div class="links" use:fitText={app.locale}>
          <!-- The line above leads to Downloads while something runs. -->
          {#each FOOT.filter((id) => id !== 'downloads' || !progress.active) as id (id)}
            <button onclick={() => go(id)}>
              <span class="fits" data-fit>{label(id)}</span>
              {#if id === 'watchlist' && app.watchNew > 0}
                <span class="pct mono-num">{app.watchNew}</span>
              {/if}
            </button>
          {/each}
        </div>
      </footer>
    {/if}

    {#if compact && shell.menuOpen}
      <button
        class="scrim"
        aria-label={t('common.close')}
        tabindex="-1"
        onclick={() => (shell.menuOpen = false)}
        transition:fade={{ duration: motion(180) }}
      ></button>
      <nav
        class="menu"
        aria-label={t('window.pages')}
        use:menuKeys
        transition:fly={{ y: -24, duration: motion(360), easing: spring }}
      >
        <ul>
          {#each ROUTES as item (item.id)}
            <li>{@render page(item)}</li>
          {/each}
        </ul>
      </nav>
    {/if}

    {#if phone}
      <nav
        class="tabs"
        class:away={typing}
        aria-label={t('app.name')}
        bind:offsetHeight={tabsHeight}
        use:fitText={app.locale}
      >
        {#each TABS as id (id)}
          {@const item = ROUTES.find((r) => r.id === id)!}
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
              <Icon name={item.icon} />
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
              <span class="badge ok dot"><span class="sr-only">{newer}</span></span>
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
          transition:fly={{ y: 24, duration: motion(320), easing: spring }}
        >
          <ul use:fitText={app.locale}>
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
                  <span class="label" data-fit>{label(item.id)}</span>
                  {#if item.id === 'about' && app.update?.available}
                    <span class="badge ok"><Icon name="update" /></span>
                  {/if}
                </a>
              </li>
            {/each}
          </ul>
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
<LargeJobDialog />
<RestoreDialogs />
<FollowDialog />

<style>
  .boot {
    height: calc(100vh - var(--frame-h));
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 18px;
    color: var(--text-dim);
    text-align: center;
  }
  .boot h1 {
    color: var(--text);
    font-size: var(--fs-2xl);
    font-weight: 800;
  }
  .layout {
    /* Wider with large text (Android's text size), up to a third. */
    --side-w: clamp(212px, 14em, 34vw);
    display: grid;
    grid-template-columns: var(--side-w) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto;
    height: calc(100vh - var(--frame-h));
    overflow: hidden;
    transition: grid-template-columns var(--dur-move) var(--spring);
  }
  .layout.collapsed {
    grid-template-columns: 68px minmax(0, 1fr);
  }
  .layout.compact {
    grid-template-columns: 0 minmax(0, 1fr);
  }
  nav {
    width: var(--side-w);
    display: flex;
    flex-direction: column;
    padding: 10px 10px 12px;
    background: var(--bg-elev);
    overflow: hidden auto;
    transition:
      width var(--dur-move) var(--spring),
      opacity var(--dur) var(--ease),
      visibility 0s;
  }
  .collapsed nav {
    width: 68px;
  }
  .compact > nav:not(.menu) {
    opacity: 0;
    visibility: hidden;
    transition-delay: 0s, 0s, var(--dur);
  }
  ul {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    gap: 2px;
  }
  .rest ul {
    padding: 0;
  }
  a,
  .more {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    height: 38px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--radius-md);
    background: none;
    color: var(--text-dim);
    font-weight: 500;
    text-align: left;
    text-decoration: none;
    position: relative;
    transition:
      color var(--dur-fast) var(--ease),
      transform var(--dur) var(--spring);
  }
  a:hover,
  .more:hover {
    color: var(--text);
    text-decoration: none;
  }
  a:active,
  .more:active {
    transform: scale(0.96);
  }
  a.active {
    color: var(--text);
    font-weight: 600;
  }
  a > :global(.icon),
  .label {
    position: relative;
  }
  /* The block behind the open page. */
  .stroke {
    position: absolute;
    inset: 0;
    background: var(--stroke);
    mask: var(--brush) center / 100% 100% no-repeat;
  }
  .turn {
    margin-left: auto;
    display: flex;
    transition: transform var(--dur-slow) var(--spring);
  }
  .turn.open {
    transform: rotate(180deg);
  }
  .badge {
    position: relative;
    margin-left: auto;
    color: var(--second);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
  }
  .badge.ok {
    color: var(--success);
  }
  .badge + .turn {
    margin-left: 0;
  }
  /* Icons only: labels go, badges become dots on the icons. */
  .collapsed .label,
  .collapsed .turn {
    display: none;
  }
  .collapsed a,
  .collapsed .more {
    justify-content: center;
    padding: 0;
  }
  .collapsed .badge,
  .tabs .badge.dot {
    position: absolute;
    top: 6px;
    right: 8px;
    width: 8px;
    height: 8px;
    border-radius: 99px;
    background: var(--second);
    font-size: 0;
  }
  .collapsed .badge.ok {
    background: var(--success);
  }
  .collapsed .badge :global(.icon) {
    display: none;
  }
  .nav-foot {
    margin-top: auto;
    padding-top: 16px;
    display: flex;
    align-items: flex-end;
    gap: 4px;
  }
  .now {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 3px;
    padding: 0 0 0 8px;
    border: 0;
    background: none;
    text-align: left;
  }
  .cat {
    display: block;
    width: fit-content;
    transform-origin: 50% 100%;
    transition: transform var(--dur-slow) var(--spring);
  }
  .now:hover .cat {
    transform: rotate(-3deg) scale(1.05);
  }
  .now:active .cat {
    transform: scale(0.95, 0.88);
  }
  .what {
    font-size: var(--fs-sm);
  }
  /* A low window keeps the room for the pages. */
  @media (max-height: 760px) {
    .nav-foot .cat {
      display: none;
    }
  }
  .now .row {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 4px;
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }
  .collapse {
    margin-left: auto;
    display: grid;
    place-items: center;
    flex: none;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-dim);
    transition: background-color var(--dur-fast) var(--ease);
  }
  .collapse:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  .collapsed .collapse {
    margin-left: 0;
  }
  .collapsed .nav-foot {
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }
  .collapsed .now {
    flex: none;
    width: 44px;
    padding: 0;
  }
  .collapsed .what,
  .collapsed .now .row {
    display: none;
  }
  .bar {
    display: block;
    height: 6px;
    border-radius: 3px;
    background: var(--bg-elev-3);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--second);
    transform-origin: left;
    transform: scaleX(var(--p));
    transition: transform 500ms var(--ease-out);
  }
  main {
    grid-column: 2;
    min-width: 0;
    overflow: hidden auto;
    --pad: clamp(18px, 2.6vw, 36px);
    padding: 24px var(--pad) 48px;
    position: relative;
    display: flex;
    flex-direction: column;
  }
  main.flush {
    scrollbar-gutter: auto;
    padding-bottom: 0;
  }
  .page {
    width: 100%;
  }
  .page.wide {
    max-width: none;
    flex: 1;
    min-height: 0;
  }
  .page[hidden] {
    display: none;
  }
  .compact main {
    --pad: 16px;
    padding: 24px var(--pad);
    scrollbar-gutter: auto;
    overflow-x: hidden;
  }
  .compact main.flush {
    padding-bottom: 0;
  }
  /* The foot of the small window. */
  .foot {
    grid-column: 1 / -1;
    background: var(--bg-elev);
  }
  .going {
    display: grid;
    gap: 7px;
    width: 100%;
    padding: 12px 18px 4px;
    border: 0;
    background: none;
    text-align: left;
  }
  .going .row {
    display: flex;
    gap: 12px;
    font-size: var(--fs-sm);
  }
  .going .row > :first-child {
    flex: 1;
  }
  .pct {
    color: var(--second);
  }
  .links {
    display: flex;
    justify-content: space-between;
    padding: 4px 10px 6px;
  }
  .links button {
    display: flex;
    gap: 6px;
    min-width: 0;
    padding: 9px 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    font-weight: 500;
    transition: transform var(--dur) var(--spring);
  }
  .fits {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
  }
  .links button:hover {
    color: var(--accent-strong);
  }
  .links button:active {
    transform: scale(0.94);
  }
  nav.menu {
    position: fixed;
    top: calc(var(--frame-h) + 6px);
    right: 8px;
    z-index: 30;
    width: 244px;
    max-height: calc(100vh - var(--frame-h) - 20px);
    /* All twelve pages fit in the smallest window. */
    --item-h: clamp(36px, calc((100vh - var(--frame-h) - 40px) / 12), 48px);
    padding: 8px;
    border-radius: var(--radius-lg);
    background: var(--bg-elev-2);
    box-shadow: var(--shadow-lg);
  }
  /* Phones: the page above a bar of tabs. */
  .layout.phone {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto;
  }
  .phone main {
    grid-column: 1;
    --pad: 14px;
    padding: 24px var(--pad) 28px;
    scrollbar-gutter: auto;
    /* A touch screen pans sideways at the slightest overflow. */
    overflow-x: hidden;
  }
  .phone main.flush {
    padding-bottom: 0;
  }
  nav.tabs {
    width: auto;
    position: relative;
    flex-direction: row;
    gap: 0;
    padding: 6px 4px 8px;
    border-top: 1px solid var(--border);
    background: var(--bg);
    overflow: visible;
    z-index: 31;
  }
  .tabs a,
  .tabs button {
    /* (A long word gets some of the room a short one leaves.) */
    flex: 1 1 auto;
    width: auto;
    min-width: 0;
    height: auto;
    display: grid;
    justify-items: center;
    gap: 4px;
    padding: 0 4px;
    border: 0;
    border-radius: 0;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: 11.5px;
    font-weight: 600;
    -webkit-tap-highlight-color: transparent;
  }
  .tabs .pill {
    position: relative;
    display: grid;
    place-items: center;
    width: 56px;
    height: 30px;
    border-radius: 99px;
    transition:
      background-color var(--dur) var(--ease),
      transform var(--dur-slow) var(--spring);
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
    border-radius: 99px;
    justify-content: center;
    background: var(--second);
    color: #2a1a00;
    line-height: 17px;
    font-size: 10.5px;
    box-shadow: 0 0 0 2px var(--bg);
  }
  .tabs .badge.dot {
    min-width: 0;
    padding: 0;
    top: 2px;
    left: 36px;
  }
  .scrim {
    position: fixed;
    inset: var(--frame-h) 0 0;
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
  .sheet .label {
    min-width: 0;
  }
  .drop {
    position: fixed;
    inset: var(--frame-h) 0 0;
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
    --look-line: var(--hello-text);
    padding: 36px 64px;
    border-radius: var(--radius-xl);
    background: var(--hello);
    color: var(--hello-text);
    font-size: var(--fs-xl);
    font-weight: 800;
    box-shadow: var(--shadow-lg);
  }
</style>
