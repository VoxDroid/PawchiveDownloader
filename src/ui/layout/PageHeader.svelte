<script lang="ts">
  import type { Snippet } from 'svelte';
  import { fitText } from '../actions/fitText';
  import Numbers from '../components/Numbers.svelte';

  type Fact = { value: string; label: string; hint?: string };
  let {
    title,
    facts,
    actions,
  }: {
    title: string;
    /** What there is, in a few figures beside the title. */
    facts?: Fact[];
    actions?: Snippet;
  } = $props();
</script>

<header>
  <div class="text" use:fitText={title}>
    <h1><span data-fit>{title}</span></h1>
    {#if facts?.length}<Numbers items={facts} small />{/if}
  </div>
  {#if actions}<div class="actions">{@render actions()}</div>{/if}
</header>

<style>
  /* One line across the page: what it is, what there is, what to do. */
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px 40px;
    flex-wrap: wrap;
    min-height: 92px;
    margin: -24px calc(-1 * var(--pad, 0px)) 36px;
    padding: 20px var(--pad, 0px);
    background: var(--hello);
    color: var(--hello-text);
  }
  .text {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px 32px;
    min-width: 0;
    flex: 1 1 320px;
  }
  h1 {
    font-size: var(--fs-2xl);
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1;
    max-width: 100%;
  }
  /* Goes on in a second line; only a word too long for one shrinks it. */
  h1 span {
    display: block;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  /* The bar is dark in the light themes, too. */
  :global(#app[data-look]) .actions :global(.btn.danger),
  :global(#app[data-look]) .actions :global(.btn.danger:hover:not(:disabled)) {
    color: var(--hello-text);
  }
  .actions :global(.btn.danger:hover:not(:disabled) .label) {
    text-decoration: underline;
    text-underline-offset: 4px;
  }
  :global([data-dense='on']) header {
    min-height: 60px;
    margin-bottom: 22px;
    padding-block: 9px;
  }
  :global(#app[data-look][data-dense='on'] main) h1 {
    font-size: 28px;
  }
  @media (max-width: 760px) {
    header {
      min-height: 0;
      margin-bottom: 24px;
      padding-block: 24px 20px;
    }
    .actions :global(.btn > .icon) {
      display: none;
    }
  }
</style>
