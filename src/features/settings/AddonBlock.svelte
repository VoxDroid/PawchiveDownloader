<script lang="ts">
  import { tick } from 'svelte';
  import { addonView, type AddonAct } from '../../lib/addons';
  import type { AddonInfo } from '../../lib/types';
  import { fmt, t } from '../../ui/state/app.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Progress from '../../ui/components/Progress.svelte';
  import Switch from '../../ui/components/Switch.svelte';

  interface Props {
    info: AddonInfo;
    onact: (act: AddonAct) => void;
    onswitch: (on: boolean) => void;
  }

  let { info, onact, onswitch }: Props = $props();

  const view = $derived(addonView(info, t, fmt.bytes));
  const name = $derived(t(`addons.${info.id}.name`));
  const labelId = $derived(`addon-${info.id}`);
  const facts = $derived(
    [
      info.download > 0 ? t('addons.toDownload', { size: fmt.bytes(info.download) }) : '',
      info.installed > 0 ? t('addons.onDisk', { size: fmt.bytes(info.installed) }) : '',
      t('addons.license', { license: info.license }),
    ]
      .filter(Boolean)
      .join(', '),
  );
  const WORDS: Record<AddonAct, string> = {
    get: 'addons.get',
    again: 'addons.again',
    pause: 'common.pause',
    resume: 'common.resume',
    workPause: 'common.pause',
    workResume: 'common.resume',
    workRetry: 'addons.tryAgain',
    retry: 'addons.tryAgain',
    newer: 'addons.newer',
    stop: 'common.stop',
    remove: 'common.remove',
  };
  const strong = (act: AddonAct) => act === 'get' || act === 'again' || act.endsWith('esume');

  let box = $state<HTMLDivElement>();
  let heading = $state<HTMLHeadingElement>();
  /** The button with the focus can go with the state: the name takes it over. */
  $effect.pre(() => {
    void [view.main, view.others, view.switches];
    if (!box?.contains(document.activeElement)) return;
    void tick().then(() => {
      if (box && !box.contains(document.activeElement)) heading!.focus();
    });
  });
</script>

<div class="addon" role="group" aria-labelledby={labelId} bind:this={box}>
  <div class="head">
    <h3 id={labelId} tabindex="-1" bind:this={heading}>{name}</h3>
    {#if view.switches}
      <span class="switching">
        <Switch label={name} checked={info.on} onchange={onswitch} />
        <span aria-hidden="true">{info.on ? t('addons.on') : t('settings.off')}</span>
      </span>
    {/if}
  </div>
  <p class="about">{t(`addons.${info.id}.about`)}</p>
  <p class="dim">{facts}</p>
  <div class="notes dim">
    <p>{t(`addons.${info.id}.privacy`, { site: info.source })}</p>
    <p>{t(`addons.${info.id}.leftOut`)}</p>
    <p>{t(`addons.${info.id}.time`)}</p>
    <p>{t(`addons.${info.id}.mistakes`)}</p>
  </div>
  {#if view.lines.length}
    <div class="status">
      {#each view.lines as words, i (i)}
        <p class:warn={view.warn && i === 0}>{words}</p>
      {/each}
    </div>
  {/if}
  {#if view.bar}
    <div class="bar">
      <Progress
        value={view.bar.value}
        indeterminate={view.bar.indeterminate}
        tone={view.bar.muted ? 'muted' : 'accent'}
        height={8}
        label={view.bar.label}
      />
    </div>
  {/if}
  <!-- The first button stays one element while its words change, so the focus stays. -->
  <div class="buttons">
    {#if view.main}
      <Button
        variant={strong(view.main) ? 'primary' : 'secondary'}
        onclick={() => onact(view.main!)}
      >
        {t(WORDS[view.main])}
      </Button>
    {/if}
    {#each view.others as act (act)}
      <Button onclick={() => onact(act)}>{t(WORDS[act])}</Button>
    {/each}
  </div>
  <p class="sr-only" aria-live="polite">{view.spoken}</p>
</div>

<style>
  .addon {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
    padding: 12px 0 18px;
    overflow-wrap: anywhere;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px 24px;
  }
  h3 {
    min-width: 0;
    font-size: 20px;
    font-weight: 800;
    letter-spacing: -0.02em;
    line-height: 1.25;
  }
  .switching {
    display: inline-flex;
    align-items: center;
    gap: 12px;
    min-height: 34px;
    font-weight: 700;
  }
  .about,
  .notes,
  .status {
    max-width: 620px;
  }
  .dim {
    color: var(--text-dim);
  }
  .notes {
    display: grid;
    gap: 6px;
  }
  .status {
    display: grid;
    gap: 4px;
    margin-top: 6px;
    font-weight: 700;
  }
  .status p + p {
    font-weight: 400;
  }
  .warn {
    color: var(--warning);
  }
  .bar {
    max-width: 620px;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 4px;
  }
  /* Long words go on in a second line rather than end in dots. */
  .buttons :global(.btn) {
    height: auto;
    min-height: var(--h);
    padding-block: 4px;
  }
  .buttons :global(.btn .label) {
    white-space: normal;
    line-height: 1.2;
  }
</style>
