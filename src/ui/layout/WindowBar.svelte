<script lang="ts">
  /** The app's own title bar. macOS keeps its three round buttons. */
  import { onMount } from 'svelte';
  import { watchMaximized, windowAction } from '../../lib/window';
  import { app, t } from '../state/app.svelte';
  import { currentPreset, isCompact, shell, toggleSmall } from '../state/layout.svelte';
  import { go, router } from '../state/router.svelte';
  import { describeError } from '../state/errors';
  import { toast } from '../state/toasts.svelte';
  import { needsSetup, setup } from '../state/setup.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Logo from '../components/Logo.svelte';

  let maximized = $state(false);
  let slot = $state<HTMLElement>();
  const mac = $derived(app.info?.platform === 'macos');
  /** The app itself is showing, not its start or the setup. */
  const inside = $derived(app.ready && setup.ready && !needsSetup());
  const compact = $derived(isCompact());
  const small = $derived(currentPreset() === 'simple');
  const canGoBack = $derived(
    inside && compact && (router.route !== 'browse' || shell.browseBack !== null),
  );

  $effect(() => {
    shell.barSlot = inside && !compact ? (slot ?? null) : null;
    return () => (shell.barSlot = null);
  });

  onMount(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    void watchMaximized((on) => (maximized = on))
      .then((off) => {
        if (gone) off();
        else stop = off;
      })
      .catch(() => undefined);
    return () => {
      gone = true;
      stop?.();
    };
  });

  function back() {
    if (router.route !== 'browse') go('browse');
    else shell.browseBack?.();
  }

  function change() {
    void toggleSmall().catch((e) => toast(describeError(e), 'error'));
  }
</script>

<header class="bar" class:compact class:mac data-tauri-drag-region>
  <div class="name" data-tauri-drag-region>
    {#if canGoBack}
      <IconButton icon="chevronLeft" label={t('setup.back')} tipSide="bottom" onclick={back} />
    {:else}
      <Logo size={24} />
    {/if}
    <strong class="truncate" data-tauri-drag-region>
      {canGoBack && router.route !== 'browse' ? t(`nav.${router.route}`) : 'Pawchive'}
    </strong>
  </div>
  <div class="slot" bind:this={slot} data-tauri-drag-region></div>
  {#if inside}
    <div class="tools">
      {#if compact}
        <IconButton
          icon="menu"
          label={t('window.pages')}
          tipSide="bottom"
          active={shell.menuOpen}
          onclick={() => (shell.menuOpen = !shell.menuOpen)}
        />
      {/if}
      <button
        class="resize"
        aria-label={small ? t('window.full') : t('window.small')}
        data-tip={small ? t('window.full') : t('window.small')}
        data-tip-side="bottom"
        onclick={change}
      >
        <svg viewBox="0 0 20 20" aria-hidden="true">
          <path d="M2.500 4.500h15v11h-15z" />
          <path class="pane" class:small d="M11 8.500h4.500v5H11z" />
        </svg>
      </button>
    </div>
  {/if}
  {#if !mac}
    <div class="controls">
      <button aria-label={t('window.minimize')} onclick={() => void windowAction('minimize')}>
        <svg viewBox="0 0 11 11" aria-hidden="true"><path d="M.5 5.500h10" /></svg>
      </button>
      <button
        aria-label={maximized ? t('window.restore') : t('window.maximize')}
        onclick={() => void windowAction('toggleMaximize')}
      >
        <svg viewBox="0 0 11 11" aria-hidden="true">
          {#if maximized}
            <path d="M.5 2.500h8v8h-8zM2.500 2.500v-2h8v8h-2" />
          {:else}
            <path d="M.5.5h10v10H.5z" />
          {/if}
        </svg>
      </button>
      <button
        class="close"
        aria-label={t('window.close')}
        onclick={() => void windowAction('close')}
      >
        <svg viewBox="0 0 11 11" aria-hidden="true"><path d="M.5.5l10 10M10.500.5l-10 10" /></svg>
      </button>
    </div>
  {/if}
</header>

<style>
  .bar {
    display: flex;
    align-items: center;
    height: var(--frame-h);
    background: var(--bg-elev);
    position: relative;
    z-index: 40;
  }
  .mac {
    padding-left: 78px;
  }
  .name {
    display: flex;
    align-items: center;
    gap: 9px;
    width: var(--side-w);
    padding-left: 16px;
    flex: none;
  }
  .compact .name {
    flex: 1;
    width: auto;
    min-width: 0;
    padding-left: 12px;
  }
  .name :global(img) {
    pointer-events: none;
  }
  strong {
    font-size: var(--fs-md);
    font-weight: 700;
  }
  .slot {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    align-items: center;
  }
  .compact .slot {
    display: none;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 8px;
  }
  .resize {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-dim);
    transition:
      background-color var(--dur-fast) var(--ease),
      color var(--dur-fast) var(--ease),
      transform var(--dur) var(--spring);
  }
  .resize:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .resize:active {
    transform: scale(0.88);
  }
  svg {
    fill: none;
    stroke: currentColor;
  }
  .resize svg {
    width: 18px;
    height: 18px;
    stroke-width: 1.5;
    stroke-linejoin: round;
  }
  .pane {
    fill: currentColor;
    transform-origin: 15.5px 13.5px;
    transition: transform var(--dur-slow) var(--spring);
  }
  .pane.small {
    transform: scale(2.45, 1.45);
    opacity: 0.55;
  }
  .controls {
    display: flex;
    height: 100%;
  }
  .controls button {
    width: 46px;
    height: 100%;
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    transition: background-color var(--dur-fast) linear;
  }
  .controls button:hover {
    background: var(--bg-active);
  }
  .controls .close:hover {
    background: #c8323c;
    color: #fff;
  }
  .controls button:focus-visible {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .controls svg {
    width: 11px;
    height: 11px;
    stroke-width: 1.1;
  }
</style>
