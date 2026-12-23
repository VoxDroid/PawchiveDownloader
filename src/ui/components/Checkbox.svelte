<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    checked?: boolean;
    label?: string;
    onchange?: (checked: boolean, event: MouseEvent | KeyboardEvent) => void;
    children?: Snippet;
  }

  let { checked = $bindable(false), label, onchange, children }: Props = $props();

  function toggle(event: MouseEvent | KeyboardEvent) {
    checked = !checked;
    onchange?.(checked, event);
  }
</script>

<span
  class="checkbox"
  class:checked
  role="checkbox"
  tabindex="0"
  aria-checked={checked}
  aria-label={label}
  onclick={(e) => {
    e.stopPropagation();
    toggle(e);
  }}
  onkeydown={(e) => {
    if (e.key === ' ' || e.key === 'Enter') {
      e.preventDefault();
      toggle(e);
    }
  }}
>
  <span class="box">
    <svg viewBox="0 0 22 22" aria-hidden="true">
      <path
        class="square"
        d="M3.500 4.200Q10 3 18.600 3.700q.7 7-.2 14.700-7 .9-14.700.1Q2.900 11 3.500 4.200z"
      />
      <path class="mark" d="M6.500 11.500l3.500 4L20 2" />
    </svg>
  </span>
  {#if children}<span class="text">{@render children()}</span>{/if}
</span>

<style>
  .checkbox {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    cursor: default;
    user-select: none;
    border-radius: var(--radius-xs);
    color: var(--text);
    font-size: var(--fs-md);
  }
  /* Drawn by hand, and ticked with one stroke. */
  .box {
    width: 20px;
    height: 20px;
    flex: none;
    transition: transform var(--dur) var(--spring);
  }
  .checkbox:active .box {
    transform: scale(0.82);
  }
  svg {
    display: block;
    width: 100%;
    height: 100%;
    overflow: visible;
    fill: none;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .square {
    stroke: var(--text-faint);
    stroke-width: 1.8;
    transition:
      fill var(--dur-fast) var(--ease),
      stroke var(--dur-fast) var(--ease);
  }
  .checkbox:hover .square {
    stroke: var(--accent);
  }
  .checked .square {
    stroke: var(--accent);
    fill: var(--stroke);
  }
  .mark {
    stroke: var(--second);
    stroke-width: 3;
    stroke-dasharray: 24;
    stroke-dashoffset: 24;
    opacity: 0;
    transition: stroke-dashoffset var(--dur-slow) var(--ease-out);
  }
  .checked .mark {
    stroke-dashoffset: 0;
    opacity: 1;
  }
  .text {
    min-width: 0;
  }
</style>
