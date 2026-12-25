<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { IconName } from '../icons';
  import Icon from './Icon.svelte';
  import Cat from './Cat.svelte';

  let {
    icon = 'paw',
    title,
    body,
    children,
    compact = false,
  }: {
    icon?: IconName;
    title: string;
    body?: string;
    children?: Snippet;
    compact?: boolean;
  } = $props();

  // The waving cat fits an empty page, not a failure.
  const failure = $derived(icon === 'error' || icon === 'cloudOff');
</script>

<div class="empty" class:compact>
  {#if !compact && !failure}
    <Cat size={168} />
  {:else}
    <div class="badge"><Icon name={icon} size={compact ? 28 : 44} /></div>
  {/if}
  <h3>{title}</h3>
  {#if body}<p>{body}</p>{/if}
  {#if children}<div class="actions">{@render children()}</div>{/if}
</div>

<style>
  .empty {
    display: grid;
    justify-items: center;
    text-align: center;
    gap: 10px;
    padding: 56px 24px;
    animation: pdl-rise var(--dur-slow) var(--ease-out);
  }
  .compact {
    padding: 28px 16px;
  }
  .badge {
    color: var(--second);
  }
  h3 {
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  p {
    color: var(--text-dim);
    max-width: min(460px, 100%);
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }
</style>
