import { flushSync } from 'svelte';

/** Runs code that needs a component around it (it uses `$effect`), once. */
export function inEffect(work: () => void): void {
  const stop = $effect.root(work);
  flushSync();
  stop();
}
