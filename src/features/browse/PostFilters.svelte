<script lang="ts">
  import { slide } from 'svelte/transition';
  import { t } from '../../ui/state/app.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import DateField from '../../ui/components/DateField.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import type { ViewFilter } from './postFilter';

  let {
    value,
    downloaded,
    onchange,
  }: {
    value: ViewFilter;
    /** How many of the loaded posts are saved already. */
    downloaded: number;
    onchange: (next: ViewFilter) => void;
  } = $props();

  const set = (patch: Partial<ViewFilter>) => onchange({ ...value, ...patch });
</script>

<div
  class="filters"
  transition:slide={{ duration: 220 }}
  onintroend={(e) => e.currentTarget.scrollIntoView({ block: 'nearest', behavior: 'smooth' })}
>
  <div class="title-filter">
    <TextInput
      label={t('creator.search')}
      placeholder={t('creator.search')}
      bind:value={() => value.title, (title) => set({ title })}
      clearable
    />
  </div>
  <div class="range">
    <DateField
      label={t('creator.from')}
      bind:value={() => value.from, (from) => set({ from })}
      max={value.to}
    />
    <DateField
      label={t('creator.to')}
      bind:value={() => value.to, (to) => set({ to })}
      min={value.from}
    />
  </div>
  <Chip
    label={t('creator.onlyFiles')}
    active={value.onlyFiles}
    onclick={() => set({ onlyFiles: !value.onlyFiles })}
  />
  {#if downloaded || value.hideDownloaded}
    <Chip
      label={t('creator.hideDownloaded')}
      count={downloaded}
      active={value.hideDownloaded}
      onclick={() => set({ hideDownloaded: !value.hideDownloaded })}
    />
  {/if}
</div>

<style>
  .filters {
    flex-basis: 100%;
    /* Clear of the download bar pinned to the bottom of a small window. */
    scroll-margin: 12px 0 190px;
    display: flex;
    gap: 12px 18px;
    align-items: center;
    flex-wrap: wrap;
  }
  .title-filter {
    width: 240px;
  }
  .range {
    display: flex;
    gap: 14px;
    align-items: center;
  }
  @media (max-width: 760px) {
    .range {
      flex: 1 1 100%;
    }
    .range :global(> *) {
      flex: 1;
      min-width: 0;
    }
    .title-filter {
      width: 100%;
    }
  }
</style>
