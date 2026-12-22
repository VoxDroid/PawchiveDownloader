<script lang="ts">
  /** A page's totals as big figures with their word beside them. */
  interface Item {
    value: string;
    label: string;
    hint?: string;
  }

  /** `small`: a line of them, as under a page's title. */
  let { items, small = false }: { items: Item[]; small?: boolean } = $props();
</script>

<div class="stats" class:small>
  {#each items as item (item.label)}
    <div class="stat" data-tip={item.hint}>
      <span class="value mono-num">{item.value}</span>
      {#if item.label}<span class="label">{item.label}</span>{/if}
    </div>
  {/each}
</div>

<style>
  .stats {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 8px 40px;
    margin-bottom: 26px;
  }
  .stat {
    display: flex;
    align-items: baseline;
    gap: 10px;
    min-width: 0;
  }
  .value {
    font-size: 34px;
    font-weight: 800;
    letter-spacing: -0.04em;
    line-height: 1.1;
  }
  .label {
    color: var(--text-dim);
  }
  .small {
    gap: 4px 24px;
    margin: 0;
  }
  .small .stat {
    gap: 7px;
  }
  .small .value {
    font-size: inherit;
    letter-spacing: 0;
  }
  .small .label {
    color: inherit;
  }
  @media (max-width: 760px) {
    .stats:not(.small) {
      gap: 6px 24px;
      margin-bottom: 18px;
    }
    .stats:not(.small) .value {
      font-size: 24px;
    }
  }
</style>
