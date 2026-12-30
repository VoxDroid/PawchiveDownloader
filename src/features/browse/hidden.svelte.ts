/** Creators left out of the search and the lists of posts. */

import { api } from '../../lib/api';
import type { HiddenCreator } from '../../lib/types';
import { t } from '../../ui/state/app.svelte';
import { describeError } from '../../ui/state/errors';
import { toast } from '../../ui/state/toasts.svelte';
import type { Who } from './follow.svelte';

export const hidden = $state({ creators: [] as HiddenCreator[] });

/** Whether a creator, or the creator of a post, is hidden. */
export const isHidden = (service: string, creatorId: string) =>
  hidden.creators.some((c) => c.service === service && c.creatorId === creatorId);

export async function loadHidden(): Promise<void> {
  // (Without an answer they stay as they are.)
  hidden.creators = await api.listHidden().catch(() => hidden.creators);
}

export async function showCreator(service: string, creatorId: string): Promise<void> {
  try {
    await api.showCreator(service, creatorId);
  } catch (e) {
    toast(describeError(e), 'error');
  }
  await loadHidden();
}

export async function hideCreator({ service, creatorId, name }: Who): Promise<void> {
  try {
    await api.hideCreator(service, creatorId, name);
    toast(t('hidden.done', { name }), 'info', {
      action: { label: t('hidden.undo'), run: () => void showCreator(service, creatorId) },
    });
  } catch (e) {
    toast(describeError(e), 'error');
  }
  await loadHidden();
}
