import { go } from '../../ui/state/router.svelte';

/** What "Make a PDF" opens with; taken once. */
export const start = {
  creator: null as string | null,
  post: null as string | null,
};

export function openPdf(creator: string | null = null, post: string | null = null): void {
  Object.assign(start, { creator, post });
  go('tools', 'pdf');
}
