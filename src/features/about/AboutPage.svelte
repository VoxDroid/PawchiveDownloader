<script lang="ts">
  import { api, openUrl } from '../../lib/api';
  import { app, t } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { go } from '../../ui/state/router.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import SupportCard from '../../ui/components/SupportCard.svelte';
  import { LINKS } from '../../lib/links';

  // The pages open only once the app knows about itself.
  const version = $derived(app.info!.version);
  const platform = $derived(
    (
      { windows: 'Windows', macos: 'macOS', linux: 'Linux', android: 'Android' } as Record<
        string,
        string
      >
    )[app.info!.platform] ?? app.info!.platform,
  );
  let checking = $state(false);
  // Read only when asked for: it is long, and it is part of the app.
  let licenses = $state('');

  async function showLicenses() {
    licenses = (await import('./licenses.txt?raw')).default;
  }

  async function checkNow() {
    checking = true;
    app.update = await api.checkUpdates().catch(() => null);
    checking = false;
  }

  const FEATURES = [
    'about.featureBrowse',
    'about.featureCreators',
    'about.featureResume',
    'about.featureZip',
    'about.featureRelay',
    'about.featureVerify',
    'about.featureTemplates',
    'about.featureBatch',
    'about.featureWatch',
    'about.featureFavorites',
    'about.featureTray',
    'about.featureProxy',
    'about.featureHistory',
    'about.featureLanguages',
  ];

  const STEPS = ['about.step1', 'about.step2', 'about.step3', 'about.step4'];
</script>

<div class="hero">
  <div>
    <h1>{t('app.name')}</h1>
    <p class="tagline">{t('about.tagline')}</p>
    <p class="meta mono-num">
      v{version}, {platform}
      {app.info?.arch},
      <span class:official={app.info?.channel === 'official'}>
        {app.info?.channel === 'official' ? t('about.channelOfficial') : t('about.channelSource')}
      </span>{#if app.info?.portable}, {t('about.portable')}{/if}, MIT
    </p>
  </div>
</div>

<section class="update" class:available={app.update?.available}>
  <div>
    {#if app.update?.available}
      <strong>{t('about.updateAvailable', { version: app.update.latest! })}</strong>
      <span>{t('about.updateBody')}</span>
    {:else if app.update && !app.update.error}
      <strong>{t('about.upToDate')}</strong>
      <span>{t('about.upToDateBody', { version })}</span>
    {:else if app.update?.error}
      <strong>{t('about.updateUnknown')}</strong>
      <span>
        {app.update.error === 'no-release' ? t('about.noRelease') : describeError(app.update.error)}
      </span>
    {:else}
      <strong>{t('about.updates')}</strong>
      <span>{t('about.updatesBody')}</span>
    {/if}
  </div>
  {#if app.update?.available}
    <Button variant="primary" icon="coffee" onclick={() => app.update && openUrl(app.update.url)}>
      {t('about.getUpdate')}
    </Button>
    <Button
      variant="ghost"
      icon="github"
      onclick={() => app.update && openUrl(app.update.sourceUrl)}
    >
      {t('about.buildSource')}
    </Button>
  {:else}
    <Button icon="sync" loading={checking} onclick={checkNow}>{t('about.checkNow')}</Button>
  {/if}
</section>

<div class="support"><SupportCard /></div>

<section>
  <h2>{t('about.start')}</h2>
  <ol class="steps">
    {#each STEPS as step (step)}
      <li>{t(step)}</li>
    {/each}
  </ol>
</section>

<section>
  <h2>{t('about.features')}</h2>
  <div class="features">
    {#each FEATURES as key (key)}
      <div class="feature">
        {t(key)}
      </div>
    {/each}
  </div>
</section>

<section class="notes">
  <div class="note">
    <h3>{t('about.sitesTitle')}</h3>
    <p>{t('about.sitesBody')}</p>
  </div>
  <div class="note">
    <h3>{t('about.politeTitle')}</h3>
    <p>{t('about.politeBody')}</p>
  </div>
  <div class="note">
    <h3>{t('about.ethicsTitle')}</h3>
    <p>{t('about.ethicsBody')}</p>
  </div>
  <div class="note">
    <h3>{t('about.privacyTitle')}</h3>
    <p>{t('about.privacyBody')}</p>
  </div>
</section>

<section class="links">
  <Button icon="github" onclick={() => openUrl(LINKS.repo)}>{t('about.source')}</Button>
  <Button icon="update" onclick={() => openUrl(LINKS.releases)}>{t('about.whatsNew')}</Button>
  <Button icon="bug" onclick={() => openUrl(LINKS.issues)}>{t('about.report')}</Button>
  <Button icon="book" onclick={() => go('help')}>{t('nav.help')}</Button>
  <Button icon="file" onclick={showLicenses}>{t('about.licenses')}</Button>
  <Button variant="ghost" icon="external" onclick={() => openUrl(LINKS.extension)}>
    {t('about.extension')}
  </Button>
  <Button variant="ghost" icon="external" onclick={() => openUrl(LINKS.kemonoDownloader)}>
    KemonoDownloader
  </Button>
</section>

<p class="credits faint">{t('about.credits')}</p>

<Dialog
  open={licenses !== ''}
  title={t('about.licenses')}
  cancelLabel={t('common.close')}
  oncancel={() => (licenses = '')}
  width={760}
>
  <!-- The focus is on the text, so that the arrow keys scroll it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <pre tabindex="0" data-focus>{licenses}</pre>
</Dialog>

<style>
  .hero {
    --look-line: var(--hello-text);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 32px;
    margin: -24px calc(-1 * var(--pad, 0px)) 0;
    padding: 34px var(--pad, 0px) 30px;
    background: var(--hello);
    color: var(--hello-text);
  }
  h1 {
    font-size: var(--fs-2xl);
    font-weight: 800;
    letter-spacing: -0.04em;
    line-height: 1.05;
  }
  .tagline {
    max-width: 640px;
    margin: 12px 0;
    font-size: var(--fs-lg);
  }
  .official {
    font-weight: 700;
  }
  .update {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 14px 24px;
    margin: 34px 0 48px;
  }
  .update div {
    flex: 1 1 320px;
    display: grid;
    gap: 4px;
  }
  .update strong {
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .update.available strong {
    color: var(--second);
  }
  .update span {
    color: var(--text-dim);
  }
  .support {
    margin-bottom: 48px;
  }
  section {
    margin-bottom: 48px;
  }
  h2 {
    margin: 0 0 18px;
    font-size: 28px;
    font-weight: 800;
    letter-spacing: -0.03em;
  }
  .steps {
    display: grid;
    gap: 12px;
    margin: 0;
    padding-left: 1.6em;
  }
  .steps li::marker {
    color: var(--second);
    font-weight: 800;
  }
  .features {
    columns: 340px;
    column-gap: 48px;
  }
  .feature {
    break-inside: avoid;
    padding: 9px 0;
  }
  .notes {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: 24px 48px;
  }
  h3 {
    margin-bottom: 8px;
    font-size: var(--fs-lg);
    font-weight: 800;
  }
  .note p {
    color: var(--text-dim);
  }
  .links {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  pre {
    font: inherit;
    font-size: var(--fs-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }
  .credits {
    font-size: var(--fs-sm);
  }
  @media (max-width: 760px) {
    .hero {
      flex-direction: column-reverse;
      align-items: flex-start;
    }
  }
</style>
