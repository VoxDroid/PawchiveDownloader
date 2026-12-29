<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    id,
    title,
    description,
    words,
    children,
  }: {
    id: string;
    title: string;
    description?: string;
    /** What else people call it, for the search. */
    words?: string;
    children: Snippet;
  } = $props();
</script>

<section {id} data-section={words ?? ''}>
  <header>
    <h2>{title}</h2>
    {#if description}<p>{description}</p>{/if}
  </header>
  <div class="card">{@render children()}</div>
</section>

<style>
  section {
    scroll-margin-top: 24px;
    margin-bottom: 56px;
  }
  header {
    display: grid;
    gap: 6px;
    margin-bottom: 14px;
    /* A long word in large letters goes on in a second line. */
    overflow-wrap: anywhere;
  }
  h2 {
    font-size: 28px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
  }
  p {
    color: var(--text-dim);
  }
</style>
