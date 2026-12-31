<script lang="ts">
  /**
   * The passwords the app tries on locked archives. They stay on this device:
   * no backup or settings file has them.
   */
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { t } from '../../ui/state/app.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { describeError } from '../../ui/state/errors';
  import Button from '../../ui/components/Button.svelte';
  import Checkbox from '../../ui/components/Checkbox.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';

  let passwords = $state<string[]>([]);
  let show = $state(false);
  let typed = $state('');
  /** The one asked about before it is removed. */
  let removing = $state<string | null>(null);

  async function load() {
    try {
      passwords = await api.archivePasswords();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  onMount(() => void load());

  async function change(step: () => Promise<unknown>): Promise<boolean> {
    let done = false;
    try {
      await step();
      done = true;
    } catch (e) {
      toast(describeError(e), 'error');
    }
    await load();
    return done;
  }

  // (With nothing typed the button is off, and Enter does nothing.)
  async function add() {
    if (await change(() => api.addArchivePassword(typed))) typed = '';
  }

  async function remove() {
    const password = removing!;
    removing = null;
    await change(() => api.removeArchivePassword(password));
  }
</script>

<div class="passwords">
  {#if passwords.length}
    <ul>
      {#each passwords as password (password)}
        <li>
          <code class:selectable={show}>{show ? password : '••••••••'}</code>
          <IconButton
            icon="trash"
            label={t('settings.passwordRemove')}
            tipSide="left"
            onclick={() => (removing = password)}
          />
        </li>
      {/each}
    </ul>
    <Checkbox bind:checked={show}>{t('settings.passwordShow')}</Checkbox>
  {:else}
    <p class="muted">{t('settings.passwordNone')}</p>
  {/if}
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void add();
    }}
  >
    <TextInput
      type={show ? 'text' : 'password'}
      label={t('settings.passwordNew')}
      placeholder={t('settings.passwordNew')}
      bind:value={typed}
    />
    <Button type="submit" icon="plus" disabled={!typed}>{t('settings.passwordAdd')}</Button>
  </form>
</div>

<Dialog
  open={removing !== null}
  title={t('settings.passwordRemoveTitle')}
  confirmLabel={t('common.remove')}
  danger
  onconfirm={remove}
  oncancel={() => (removing = null)}
>
  <p>{t('settings.passwordRemoveBody')}</p>
</Dialog>

<style>
  .passwords {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    justify-items: start;
    gap: 10px;
    width: 100%;
    max-width: 480px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    width: 100%;
    max-height: 260px;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 40px;
  }
  code {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
  form {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    width: 100%;
  }
  form :global(.field) {
    flex: 1 1 200px;
  }
</style>
