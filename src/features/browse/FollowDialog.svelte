<script lang="ts">
  import Dialog from '../../ui/components/Dialog.svelte';
  import { t } from '../../ui/state/app.svelte';
  import { answerFollow, followPrompt } from './follow.svelte';
</script>

<Dialog
  open={followPrompt.open}
  title={followPrompt.title}
  confirmLabel={t('common.remove')}
  danger
  onconfirm={() => answerFollow(true)}
  oncancel={() => answerFollow(false)}
>
  <p>{followPrompt.body}</p>
</Dialog>
