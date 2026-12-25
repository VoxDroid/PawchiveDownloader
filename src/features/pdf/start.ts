import { go } from '../../ui/state/router.svelte';
import type { Draft } from './plan';

/** What "Make a PDF" opens with; taken once. */
export const start = {
  creator: null as string | null,
  post: null as string | null,
};

/** What was picked when the page was left, for when one comes back. */
export const kept = { creator: '', query: '', drafts: [] as Draft[] };

export function openPdf(creator: string | null = null, post: string | null = null): void {
  Object.assign(start, { creator, post });
  go('tools', 'pdf');
}
