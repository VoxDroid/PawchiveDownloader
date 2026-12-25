import { saveTextFile } from '../../lib/files';
import { t } from './app.svelte';
import { describeError } from './errors';
import { toast } from './toasts.svelte';

/** `saveTextFile` that says when the file cannot be written. Null then, too. */
export async function exportText(
  name: string,
  text: string,
  title = t('common.export'),
): Promise<string | null> {
  try {
    return await saveTextFile(name, text, title);
  } catch (e) {
    toast(describeError(e), 'error');
    return null;
  }
}
