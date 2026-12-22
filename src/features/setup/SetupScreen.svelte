<script lang="ts">
  import { api, pickFolder } from '../../lib/api';
  import { LANGUAGE_NAMES } from '../../lib/i18n';
  import { LOCALES, resolveLocale, type Settings } from '../../lib/types';
  import type { IconName } from '../../ui/icons.generated';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Logo from '../../ui/components/Logo.svelte';
  import { app, t, updateSettings } from '../../ui/state/app.svelte';
  import { allowNotifications, allowStorage, device } from '../../ui/state/device.svelte';
  import { describeError } from '../../ui/state/errors';
  import { finishSetup, setup } from '../../ui/state/setup.svelte';
  import { toast } from '../../ui/state/toasts.svelte';

  /**
   * The setup screen before the app (see setup.svelte.ts): the language,
   * then the download folder, or on Android what the system must allow.
   * Only access to files is required, since nothing can be saved without it.
   */
  let index = $state(0);
  const page = $derived(setup.pages[index] ?? 'language');
  const last = $derived(index === setup.pages.length - 1);
  let busy = $state<string | null>(null);

  // ------------------------------------------------------------ language

  const languages = $derived([
    {
      value: 'auto',
      label: t('settings.languageAuto'),
      hint: LANGUAGE_NAMES[resolveLocale('auto', navigator.language)],
    },
    ...LOCALES.map((l) => ({ value: l as string, label: LANGUAGE_NAMES[l], hint: '' })),
  ]);

  async function chooseLanguage(value: string) {
    try {
      await updateSettings({ language: value as Settings['language'] });
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  // -------------------------------------------------------------- folder

  async function chooseFolder() {
    const picked = await pickFolder(t('settings.downloadDir'), app.settings.downloadDir);
    if (!picked) return;
    try {
      await api.ensureDir(picked);
      await updateSettings({ downloadDir: picked });
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  // --------------------------------------------------------- permissions

  type Need = 'required' | 'recommended' | 'optional';
  interface Step {
    id: string;
    icon: IconName;
    need: Need;
    title: string;
    body: string;
    /** A folder shown under the text. */
    folder?: string;
    granted: boolean;
    action: string;
    run: () => Promise<unknown>;
  }

  const steps = $derived<Step[]>([
    {
      id: 'files',
      icon: 'harddisk',
      need: 'required',
      title: t('settings.fileAccess'),
      body: t('settings.fileAccessHint'),
      folder: app.settings.downloadDir,
      granted: device.storage,
      action: t('settings.allow'),
      run: async () => {
        if (!(await allowStorage())) toast(t('android.storageDenied'), 'warning');
      },
    },
    {
      id: 'notifications',
      icon: 'bell',
      need: 'recommended',
      title: t('settings.notifyPermission'),
      body: t('settings.notifyPermissionHint'),
      granted: device.notifications,
      action: t('settings.allow'),
      run: allowNotifications,
    },
    {
      id: 'links',
      icon: 'link',
      need: 'optional',
      title: t('settings.siteLinks'),
      body: t('settings.siteLinksHint'),
      granted: device.links,
      action: t('settings.openSystemSettings'),
      // Answered when the app is in front again (see refreshDevice).
      run: () => api.openLinkSettings(),
    },
  ]);

  async function run(step: Step) {
    busy = step.id;
    try {
      await step.run();
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      busy = null;
    }
  }

  // ---------------------------------------------------------- navigation

  /** Android may not go on without access to files (it can put it off). */
  const blocked = $derived(page === 'permissions' && !device.storage);

  function next() {
    if (last) void finishSetup();
    else index += 1;
  }
</script>

<div class="setup">
  <div class="inner" class:wide={page === 'language'}>
    {#if setup.pages.length > 1}
      <div
        class="dots"
        role="img"
        aria-label={t('setup.step', { n: index + 1, total: setup.pages.length })}
      >
        {#each setup.pages as p, i (p)}
          <span class:on={i === index}></span>
        {/each}
      </div>
    {/if}

    {#if page === 'language'}
      <header>
        <Logo size={64} />
        <h1>{t('setup.title')}</h1>
        <p>{t('setup.languageTitle')}</p>
      </header>
      <div class="choices" role="radiogroup" aria-label={t('setup.languageTitle')}>
        {#each languages as l (l.value)}
          <button
            type="button"
            role="radio"
            aria-checked={app.settings.language === l.value}
            class="choice"
            class:on={app.settings.language === l.value}
            onclick={() => void chooseLanguage(l.value)}
          >
            <span class="label">
              {l.label}
              {#if l.hint}<span class="hint-inline">{l.hint}</span>{/if}
            </span>
            {#if app.settings.language === l.value}<Icon name="check" />{/if}
          </button>
        {/each}
      </div>
    {:else if page === 'folder'}
      <header>
        <span class="badge"><Icon name="folderOpen" /></span>
        <h1>{t('setup.folderTitle')}</h1>
        <p>{t('setup.folderBody')}</p>
      </header>
      <div class="folder">
        <Icon name="folder" />
        <span class="path">{app.settings.downloadDir}</span>
        <Button size="sm" onclick={() => void chooseFolder()}>{t('settings.change')}</Button>
      </div>
    {:else}
      <header>
        {#if setup.pages.length === 1}<Logo size={64} />{:else}
          <span class="badge"><Icon name="shieldLock" /></span>
        {/if}
        <h1>{t('setup.permissionsTitle')}</h1>
        <p>{t('setup.intro')}</p>
      </header>
      <ul>
        {#each steps as step (step.id)}
          <li class:granted={step.granted}>
            <span class="icon"><Icon name={step.granted ? 'checkCircle' : step.icon} /></span>
            <div class="text">
              <div class="head">
                <strong>{step.title}</strong>
                <span class="need {step.need}">{t(`setup.${step.need}`)}</span>
              </div>
              <span class="body">{step.body}</span>
              {#if step.folder}
                <span class="where"><Icon name="folder" /><span>{step.folder}</span></span>
              {/if}
            </div>
            <div class="action">
              {#if step.granted}
                <span class="ok"><Icon name="check" />{t('settings.allowed')}</span>
              {:else}
                <Button
                  size="sm"
                  variant={step.need === 'required' ? 'primary' : 'secondary'}
                  icon={step.id === 'links' ? 'external' : undefined}
                  loading={busy === step.id}
                  disabled={busy !== null && busy !== step.id}
                  onclick={() => void run(step)}
                >
                  {step.action}
                </Button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}

    <footer>
      <Button variant="primary" size="lg" block disabled={blocked} onclick={next}>
        {last ? t('setup.continue') : t('setup.next')}
      </Button>
      {#if blocked}
        <p class="hint">{t('setup.needsFiles')}</p>
        <Button variant="ghost" block onclick={() => void finishSetup()}>{t('setup.later')}</Button>
      {:else if index > 0}
        <Button variant="ghost" block icon="chevronLeft" onclick={() => (index -= 1)}>
          {t('setup.back')}
        </Button>
      {/if}
    </footer>
  </div>
</div>

<style>
  .setup {
    height: calc(100vh - var(--frame-h));
    height: calc(100dvh - var(--frame-h));
    overflow-y: auto;
    background: var(--bg);
  }
  .inner {
    max-width: 560px;
    min-height: 100%;
    margin: 0 auto;
    padding: 36px 18px 24px;
    display: flex;
    flex-direction: column;
    gap: 24px;
  }
  /* Room for three languages a row, so the list stays short. */
  .inner.wide {
    max-width: 680px;
  }
  .dots {
    display: flex;
    justify-content: center;
    gap: 6px;
  }
  .dots span {
    width: 8px;
    height: 8px;
    border-radius: 99px;
    background: var(--border-strong);
    transition: width 0.2s;
  }
  .dots span.on {
    width: 22px;
    background: var(--accent);
  }
  header {
    display: grid;
    justify-items: center;
    gap: 12px;
    text-align: center;
  }
  h1 {
    margin: 4px 0 0;
    font-size: var(--fs-xl);
    line-height: 1.3;
  }
  header p {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-sm);
    line-height: 1.6;
  }
  .badge {
    display: grid;
    place-items: center;
    width: 64px;
    height: 64px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 30px;
  }

  /* Language */
  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 6px;
  }
  /* "Same as the system" first, on a row of its own. */
  .choice:first-child {
    grid-column: 1 / -1;
  }
  .choice {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    width: 100%;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .choice:hover {
    border-color: var(--border-strong);
  }
  .choice.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .choice:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .label {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 8px;
  }
  .hint-inline {
    font-size: var(--fs-sm);
    font-weight: 400;
    color: var(--text-dim);
  }

  /* Folder */
  .folder {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--bg-elev);
    color: var(--text-dim);
  }
  .path {
    flex: 1;
    min-width: 0;
    color: var(--text);
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }

  /* Permissions */
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }
  li {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 14px;
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--bg-elev);
  }
  .icon {
    grid-row: span 2;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 20px;
  }
  li.granted .icon {
    background: color-mix(in srgb, var(--success) 16%, transparent);
    color: var(--success);
  }
  .text {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
  }
  .need {
    padding: 1px 8px;
    border-radius: 99px;
    font-size: var(--fs-xs);
    font-weight: 600;
    border: 1px solid var(--border-strong);
    color: var(--text-dim);
  }
  .need.required {
    border-color: color-mix(in srgb, var(--accent) 60%, transparent);
    color: var(--accent);
  }
  .where {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    font-size: var(--fs-xs);
    color: var(--text);
    overflow-wrap: anywhere;
  }
  .where > :global(.icon) {
    flex: none;
    margin-top: 2px;
    color: var(--text-dim);
  }
  .body {
    font-size: var(--fs-sm);
    color: var(--text-dim);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .action {
    grid-column: 2;
    display: flex;
    justify-content: flex-start;
  }
  .ok {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--success);
    font-size: var(--fs-sm);
    font-weight: 600;
  }

  footer {
    margin-top: auto;
    display: grid;
    gap: 10px;
  }
  /* On a computer the page sits in the middle of the window, the button
     under the choices; phones keep it at the bottom, under the thumb. */
  :global(html:not(.android)) .inner {
    justify-content: center;
  }
  :global(html:not(.android)) footer {
    margin-top: 8px;
  }
  .hint {
    margin: 0;
    text-align: center;
    font-size: var(--fs-sm);
    color: var(--text-dim);
  }

  /* Short windows: everything closer together, so the button stays in view. */
  @media (max-height: 720px) {
    .inner {
      padding-top: 20px;
      padding-bottom: 16px;
      gap: 16px;
    }
    header {
      gap: 6px;
    }
    header :global(.logo),
    .badge {
      width: 44px;
      height: 44px;
    }
    .badge {
      font-size: 22px;
    }
    h1 {
      margin: 0;
      font-size: var(--fs-lg);
    }
    .choice {
      padding: 9px 12px;
    }
  }
</style>
