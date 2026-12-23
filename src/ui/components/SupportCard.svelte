<script lang="ts">
  import { fade } from 'svelte/transition';
  import { LINKS } from '../../lib/links';
  import { openUrl } from '../../lib/api';
  import { fmt, t } from '../state/app.svelte';
  import Icon from './Icon.svelte';
  import IconButton from './IconButton.svelte';
  import Cat from './Cat.svelte';

  interface Props {
    /** Says thanks in one line, after a download of this many files. */
    files?: number;
    ondismiss?: () => void;
  }

  let { files = 0, ondismiss }: Props = $props();

  function external(event: MouseEvent) {
    event.preventDefault();
    void openUrl((event.currentTarget as HTMLAnchorElement).href);
  }
</script>

{#if files}
  <p class="thanks" out:fade|global={{ duration: 180 }}>
    <span class="heart"><Icon name="heart" /></span>
    <span>{t('support.thanks', { count: fmt.number(files) })}</span>
    <a href={LINKS.kofi} target="_blank" rel="noopener noreferrer" onclick={external}>
      {t('support.kofi')}
    </a>
    <IconButton
      icon="close"
      label={t('support.dismiss')}
      size="sm"
      tipSide="left"
      onclick={ondismiss}
    />
  </p>
{:else}
  <section class="card" aria-label={t('support.title')}>
    <div class="art" aria-hidden="true">
      <Cat size={150} />
    </div>
    <div class="text">
      <h2>{t('support.title')}</h2>
      <p>{t('support.body')}</p>
      <div class="actions">
        <a
          class="btn primary"
          href={LINKS.kofi}
          target="_blank"
          rel="noopener noreferrer"
          onclick={external}
        >
          <span>{t('support.kofi')}</span>
        </a>
        <a
          class="btn"
          href={LINKS.repo}
          target="_blank"
          rel="noopener noreferrer"
          onclick={external}
        >
          <span>{t('support.star')}</span>
        </a>
      </div>
    </div>
  </section>
{/if}

<style>
  .card {
    --look-line: var(--hello-text);
    display: flex;
    gap: 36px;
    align-items: center;
    margin: 0 calc(-1 * var(--pad, 0px));
    padding: 28px var(--pad, 0px);
    background: var(--hello);
    color: var(--hello-text);
  }
  .art {
    flex: none;
    transition: transform var(--dur-slow) var(--spring);
  }
  .card:hover .art {
    transform: rotate(-3deg) scale(1.04);
  }
  .text {
    display: grid;
    gap: 8px;
    min-width: 0;
  }
  h2 {
    font-size: 28px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
  }
  p {
    max-width: 640px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 10px;
  }
  .btn {
    display: inline-flex;
    align-items: center;
    height: 48px;
    padding: 0 22px;
    background: color-mix(in oklab, var(--hello-text) 13%, var(--hello));
    color: var(--hello-text);
    font-weight: 700;
    text-decoration: none;
    transition:
      background-color var(--dur-fast) linear,
      transform var(--dur) var(--spring);
  }
  .btn.primary {
    background: var(--act, var(--accent));
    color: var(--act-text, var(--accent-contrast));
  }
  .btn:hover {
    background: var(--hello-text);
    color: var(--hello);
  }
  .btn:active {
    transform: scale(0.95);
  }
  .thanks {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    max-width: none;
  }
  .heart {
    color: var(--second);
  }
  @media (max-width: 560px) {
    .card {
      flex-direction: column;
      align-items: flex-start;
    }
  }
</style>
