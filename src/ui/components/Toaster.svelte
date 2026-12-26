<script lang="ts">
  import { flip } from 'svelte/animate';
  import { fly } from 'svelte/transition';
  import { cubicOut } from 'svelte/easing';
  import { dismissToast, toasts, type ToastKind } from '../state/toasts.svelte';
  import type { IconName } from '../icons';
  import Icon from './Icon.svelte';
  import { t } from '../state/app.svelte';

  const ICON: Record<ToastKind, IconName> = {
    info: 'info',
    success: 'success',
    warning: 'warning',
    error: 'error',
  };
</script>

<div class="toaster" role="region" aria-live="polite" aria-label={t('settings.notifications')}>
  {#each toasts as item (item.id)}
    <div
      class="toast {item.kind}"
      role={item.kind === 'error' ? 'alert' : 'status'}
      animate:flip={{ duration: 220, easing: cubicOut }}
      transition:fly={{ y: -16, duration: 220, easing: cubicOut }}
    >
      <Icon name={item.icon ?? ICON[item.kind]} class="toast-icon" />
      <span class="message">{item.message}</span>
      {#if item.action}
        <button
          type="button"
          class="action"
          onclick={() => {
            item.action!.run();
            dismissToast(item.id);
          }}
        >
          {item.action.label}
        </button>
      {/if}
      <button
        type="button"
        class="close"
        aria-label={t('common.close')}
        onclick={() => dismissToast(item.id)}
      >
        <Icon name="close" />
      </button>
    </div>
  {/each}
</div>

<style>
  .toaster {
    position: fixed;
    left: 50%;
    /* Under the title bar: the buttons are at the bottom of a page. */
    top: calc(var(--frame-h, 0px) + env(safe-area-inset-top, 0px) + 12px);
    transform: translateX(-50%);
    z-index: 2147483647;
    display: flex;
    flex-direction: column;
    gap: 8px;
    width: min(420px, calc(100vw - 32px));
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    /* The button goes below where the words need the room. */
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    max-height: 60vh;
    overflow-y: auto;
    padding: 10px 10px 10px 14px;
    border-radius: var(--radius-md);
    background: var(--bg-elev-3);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-lg);
    color: var(--text);
    font-size: var(--fs-md);
  }
  .toast :global(.toast-icon) {
    color: var(--tone, var(--info));
  }
  .success {
    --tone: var(--success);
  }
  .warning {
    --tone: var(--warning);
  }
  .error {
    --tone: var(--danger);
  }
  .message {
    flex: 1 1 170px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .action {
    margin-left: auto;
    border: 0;
    background: var(--accent-soft);
    color: var(--text);
    font-weight: 600;
    font-size: var(--fs-sm);
    padding: 4px 10px;
    border-radius: var(--radius-sm);
  }
  :global(.phone) :is(.action, .close) {
    min-width: 40px;
    min-height: 40px;
    justify-content: center;
    align-items: center;
  }
  .close {
    border: 0;
    background: transparent;
    color: var(--text-faint);
    padding: 4px;
    border-radius: var(--radius-sm);
    display: inline-flex;
  }
  .close:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
</style>
