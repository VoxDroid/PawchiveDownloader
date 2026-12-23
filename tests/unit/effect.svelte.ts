import { flushSync } from 'svelte';

/** Runs code that needs a component around it (it uses `$effect`); the answer ends it. */
export function startEffect(work: () => void): () => void {
  const stop = $effect.root(work);
  flushSync();
  return stop;
}

/** The same, once. */
export function inEffect(work: () => void): void {
  startEffect(work)();
}
