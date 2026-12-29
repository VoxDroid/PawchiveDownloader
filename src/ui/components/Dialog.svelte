<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import { fade, scale } from 'svelte/transition';
  import { spring } from '../motion';
  import { keepTab, takeFocus } from '../actions/focus';
  import Button from './Button.svelte';
  import { t } from '../state/app.svelte';
  import { closeOnBack } from '../state/back';

  interface Props {
    open: boolean;
    title: string;
    confirmLabel?: string;
    danger?: boolean;
    busy?: boolean;
    onconfirm?: () => void;
    oncancel: () => void;
    /** Instead of "Cancel", where there is nothing to call off. */
    cancelLabel?: string;
    /** An optional middle action, between Cancel and the main one. */
    secondaryLabel?: string;
    onsecondary?: () => void;
    children?: Snippet;
    /** Width in pixels. */
    width?: number;
  }

  let {
    open,
    title,
    confirmLabel,
    danger = false,
    busy = false,
    onconfirm,
    oncancel,
    cancelLabel,
    secondaryLabel,
    onsecondary,
    children,
    width = 440,
  }: Props = $props();

  let dialog = $state<HTMLDivElement>();

  $effect(() => {
    if (open) {
      const first = (what: string) => dialog!.querySelector<HTMLElement>(what);
      return takeFocus(first('[data-focus]') ?? first('.primary, .danger, button'));
    }
  });

  function handleKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') oncancel();
    else if (e.key === 'Tab') keepTab(dialog!, e);
  }

  // Back closes the dialog, not the page under it.
  $effect(() => {
    if (open) return untrack(() => closeOnBack(() => oncancel()));
  });
</script>

{#if open}
  <div
    class="scrim"
    transition:fade={{ duration: 160 }}
    onclick={oncancel}
    role="presentation"
  ></div>
  <div
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-label={title}
    bind:this={dialog}
    in:scale={{ start: 0.9, duration: 340, easing: spring }}
    out:scale={{ start: 0.96, duration: 140 }}
    onkeydown={handleKeydown}
    tabindex="-1"
    style="--w:{width}px"
  >
    <h2>{title}</h2>
    {#if children}<div class="body">{@render children()}</div>{/if}
    <div class="actions">
      <Button variant="ghost" onclick={oncancel}>{cancelLabel ?? t('common.cancel')}</Button>
      {#if onsecondary}
        <Button variant="secondary" onclick={onsecondary}>{secondaryLabel}</Button>
      {/if}
      {#if onconfirm}
        <Button variant={danger ? 'danger' : 'primary'} loading={busy} onclick={onconfirm}>
          {confirmLabel}
        </Button>
      {/if}
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: var(--frame-h) 0 0;
    background: var(--scrim);
    backdrop-filter: blur(2px);
    z-index: 1000;
  }
  .dialog {
    position: fixed;
    left: 50%;
    top: 50%;
    translate: -50% -50%;
    z-index: 1001;
    width: min(var(--w), calc(100vw - 32px));
    max-height: calc(100vh - 2 * var(--frame-h) - 32px);
    display: flex;
    flex-direction: column;
    padding: 20px;
    border-radius: var(--radius-lg);
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-lg);
    outline: none;
  }
  h2 {
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
    line-height: 1.2;
    margin-bottom: 12px;
    overflow-wrap: anywhere;
  }
  .body {
    color: var(--text-dim);
    font-size: var(--fs-md);
    display: grid;
    gap: 12px;
    /* In a low window this scrolls and the buttons stay. The room at its
       sides is for the outline of what has the focus. */
    min-height: 0;
    overflow-y: auto;
    margin: 0 -20px;
    padding: 4px 20px;
  }
  /* With the keyboard up on a phone held sideways: all of it scrolls, or
     nothing is left for what is typed. */
  @media (max-height: 300px) {
    .dialog {
      padding-block: 12px;
      overflow-y: auto;
    }
    .body {
      flex: none;
      overflow: visible;
    }
  }
  /* Buttons wrap onto a second line rather than run past the edge. */
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    flex: none;
    margin-top: 16px;
  }
</style>
