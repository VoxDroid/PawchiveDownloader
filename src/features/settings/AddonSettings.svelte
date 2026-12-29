<script lang="ts">
  import { addonView, confirmFor, type AddonAct } from '../../lib/addons';
  import { api } from '../../lib/api';
  import type { AddonInfo } from '../../lib/types';
  import { addonError, addons, setAddonOn } from '../../ui/state/addons.svelte';
  import { fmt, t } from '../../ui/state/app.svelte';
  import { go } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import SettingSection from '../../ui/layout/SettingSection.svelte';
  import AddonBlock from './AddonBlock.svelte';

  const said = (error: unknown) => toast(addonError(error), 'error');
  const run = (action: Promise<void>) => void action.catch(said);

  /** What is asked before it is done. */
  let asked = $state<{ id: string; act: AddonAct } | null>(null);
  // (Gone with its button: a download that ended meanwhile is not one to stop.)
  const question = $derived.by(() => {
    const info = addons.list.find((a) => a.id === asked?.id);
    if (!info || !addonView(info, t, fmt.bytes).others.includes(asked!.act)) return null;
    const kind = confirmFor(info, asked!.act);
    return kind && { info, kind };
  });
  /** What the dialog last said, kept while it fades away. */
  let last = $state.raw<{ info: AddonInfo; kind: 'remove' | 'stop' } | null>(null);
  $effect.pre(() => {
    if (question) last = question;
  });
  const stopping = $derived(last?.kind === 'stop');

  function act(info: AddonInfo, what: AddonAct) {
    const { id } = info;
    if (what === 'newer') go('about');
    else if (what === 'pause') run(api.addonPause(id));
    else if (what === 'workPause') run(api.addonWorkPause(id, true));
    else if (what === 'workResume') run(api.addonWorkPause(id, false));
    // (A Get of one that is here checks it and lets it try again.)
    else if (['get', 'again', 'resume', 'workRetry'].includes(what)) run(api.addonGet(id));
    else if (confirmFor(info, what)) asked = { id, act: what };
    else run(api.addonRemove(id));
  }

  function confirmed() {
    const { id } = question!.info;
    asked = null;
    run(api.addonRemove(id));
  }
</script>

<SettingSection
  id="s-addons"
  title={t('settings.addons')}
  description={t('addons.intro')}
  words={t('settings.words.addons')}
>
  {#each addons.list as info (info.id)}
    <AddonBlock
      {info}
      onact={(what) => act(info, what)}
      onswitch={(on) => run(setAddonOn(info.id, on))}
    />
  {/each}
</SettingSection>

<Dialog
  open={question !== null}
  title={stopping
    ? t('addons.stopTitle')
    : t('addons.removeTitle', { name: t(`addons.${last?.info.id}.name`) })}
  confirmLabel={stopping ? t('common.stop') : t('common.remove')}
  cancelLabel={stopping ? t('addons.keepIt') : undefined}
  danger
  onconfirm={confirmed}
  oncancel={() => (asked = null)}
>
  {#if last}
    <p>
      {stopping
        ? t('addons.stopBody')
        : t('addons.removeBody', { size: fmt.bytes(last.info.installed) })}
    </p>
  {/if}
</Dialog>
