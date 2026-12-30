<script lang="ts">
  import { onMount } from 'svelte';
  import Button from '../../ui/components/Button.svelte';
  import { t } from '../../ui/state/app.svelte';
  import { serviceLabel } from '../../lib/urls';
  import SettingSection from '../../ui/layout/SettingSection.svelte';
  import { hidden, loadHidden, showCreator } from '../browse/hidden.svelte';

  onMount(loadHidden);
</script>

<SettingSection
  id="s-hidden"
  title={t('hidden.title')}
  description={t('hidden.body')}
  words={t('hidden.words')}
>
  {#if hidden.creators.length === 0}
    <p class="none">{t('hidden.none')}</p>
  {:else}
    <ul>
      {#each hidden.creators as c, i (`${c.service}:${c.creatorId}:${i}`)}
        <li>
          <span class="who">
            <span class="name">{c.name}</span>
            <span class="faint">{serviceLabel(c.service)}</span>
          </span>
          <Button size="sm" icon="eye" onclick={() => showCreator(c.service, c.creatorId)}>
            {t('hidden.show')}<span class="sr-only">: {c.name}</span>
          </Button>
        </li>
      {/each}
    </ul>
  {/if}
</SettingSection>

<style>
  .none {
    color: var(--text-dim);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px 16px;
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 14px;
    min-width: 0;
  }
  .name {
    font-weight: 700;
    overflow-wrap: anywhere;
  }
</style>
