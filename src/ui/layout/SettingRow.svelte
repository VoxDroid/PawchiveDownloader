<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    label,
    description,
    children,
    stacked = false,
  }: { label: string; description?: string; children: Snippet; stacked?: boolean } = $props();
</script>

<div class="row" class:stacked>
  <div class="text">
    <span class="label">{label}</span>
    {#if description}<span class="description">{description}</span>{/if}
  </div>
  <div class="control">{@render children()}</div>
</div>

<style>
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px 24px;
    padding: 15px 0;
  }
  .stacked {
    flex-direction: column;
    flex-wrap: nowrap;
    align-items: stretch;
  }
  .text {
    display: grid;
    gap: 3px;
    min-width: 0;
    flex: 1;
  }
  .label {
    font-size: 16px;
    font-weight: 700;
  }
  .description {
    color: var(--text-dim);
    max-width: 620px;
  }
  .control {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
    max-width: 100%;
  }
  .stacked .control {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
  }
  /* A control that would squeeze its text below this goes under it (a
     tablet or a narrow window, not only a phone). Side by side only: in a
     stacked row the basis would be a height. */
  .row:not(.stacked) .text {
    flex: 1 1 240px;
  }
  /* Phones: a control too wide to sit beside its text goes below it. */
  @media (max-width: 760px) {
    .row {
      gap: 10px 16px;
      padding: 13px 0;
    }
    .row:not(.stacked) .text {
      flex: 1 1 180px;
    }
    .row:not(.stacked) .control {
      flex: 0 1 auto;
      flex-wrap: wrap;
      min-width: 0;
      max-width: 100%;
    }
  }
</style>
