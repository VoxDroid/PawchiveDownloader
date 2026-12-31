<script lang="ts">
  import { describeError } from '../../ui/state/errors';
  import { onMount } from 'svelte';
  import { api, inTauri, pickFolder, pickSavePath } from '../../lib/api';
  import { openTextFile, stamp } from '../../lib/files';
  import { BCP47, LANGUAGE_NAMES } from '../../lib/i18n';
  import {
    buildArchivePath,
    buildFilePath,
    withoutWords,
    FILE_TEMPLATE_PRESETS,
    FOLDER_TEMPLATE_PRESETS,
    type NameContext,
  } from '../../lib/naming/template';
  import {
    ACCENTS,
    DEFAULT_SETTINGS,
    FILE_CATEGORIES,
    LOCALES,
    LOOKS,
    TEXT_SIZES,
    THEMES,
    WATCH_INTERVALS,
    type Counts,
    type ProxyMode,
    type Settings,
  } from '../../lib/types';
  import {
    app,
    fmt,
    isAndroid,
    isMac,
    replaceSettings,
    t,
    themeAccent,
    updateSettings,
  } from '../../ui/state/app.svelte';
  import {
    allowNotifications,
    allowStorage,
    device,
    refreshDevice,
  } from '../../ui/state/device.svelte';
  import { router } from '../../ui/state/router.svelte';
  import { isHandLook, LOOK_INFO } from '../../ui/looks/looks';
  import { askRestore, restore } from '../../ui/state/restore.svelte';
  import { exportText } from '../../ui/state/save';
  import { toast } from '../../ui/state/toasts.svelte';
  import Button from '../../ui/components/Button.svelte';
  import ColorField from '../../ui/components/ColorField.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Dialog from '../../ui/components/Dialog.svelte';
  import Icon from '../../ui/components/Icon.svelte';
  import Mascot from '../../ui/components/Mascot.svelte';
  import ScrollRow from '../../ui/components/ScrollRow.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Select from '../../ui/components/Select.svelte';
  import Switch from '../../ui/components/Switch.svelte';
  import TextInput from '../../ui/components/TextInput.svelte';
  import TimeField from '../../ui/components/TimeField.svelte';
  import PageHeader from '../../ui/layout/PageHeader.svelte';
  import { forgetListing } from '../library/listing';
  import SettingRow from '../../ui/layout/SettingRow.svelte';
  import SettingSection from '../../ui/layout/SettingSection.svelte';
  import ThumbnailRow from './ThumbnailRow.svelte';
  import FilterEditor from '../../ui/layout/FilterEditor.svelte';
  import AddonSettings from './AddonSettings.svelte';
  import ArchivePasswords from './ArchivePasswords.svelte';
  import BridgeSettings from './BridgeSettings.svelte';
  import HiddenCreators from './HiddenCreators.svelte';
  import ConnectionHelp from './ConnectionHelp.svelte';
  import LayoutSettings from './LayoutSettings.svelte';
  import TermsInput from '../../ui/components/TermsInput.svelte';
  import TemplateField from '../../ui/layout/TemplateField.svelte';

  const s = $derived(app.settings);
  let resetOpen = $state(false);
  let forgetOpen = $state(false);
  let counts = $state<Counts | null>(null);
  // Follows the setting: connection help can set the address too.
  let proxyUrl = $derived(app.settings.proxy.url);
  let proxyError = $state<string | null>(null);

  const SAMPLE: NameContext = {
    service: 'patreon',
    creatorId: '2581747',
    creatorName: 'Aster Vale',
    postId: '175580645',
    postTitle: 'Spring Sketchbook: Forest Studies',
    published: '2026-11-17T08:59:08',
    added: '2026-11-17T10:00:00',
    index: 3,
    count: 12,
    fileName: 'forest-morning.png',
    ext: 'png',
    hash: '64bb473acd217b4e30e4c4a65a78b5dd1d0e649f32e8b9c704912165d3625336',
    role: 'attachment',
  };
  const sep = $derived(app.info?.platform === 'windows' ? '\\' : '/');
  const example = $derived(
    `${s.downloadDir}${sep}${buildFilePath(s.folderTemplate, s.fileTemplate, withoutWords(SAMPLE, s.nameRemove)).replaceAll('/', sep)}`,
  );
  const archiveExample = $derived(
    `${s.downloadDir}${sep}${buildArchivePath(s.folderTemplate, s.archiveTemplate, withoutWords(SAMPLE, s.nameRemove)).replaceAll('/', sep)}`,
  );

  const GB = (n: number) => (n === 0 ? t('settings.unlimited') : `${fmt.number(n / 1024)} GB`);
  const SPEEDS = [0, 512, 1024, 2048, 5120, 10240, 25600];
  const speedLabel = (kb: number) =>
    kb === 0 ? t('settings.unlimited') : `${fmt.bytes(kb * 1024)}/s`;

  onMount(() => {
    // (Without them there is nothing to forget.)
    void api.counts().then(
      (c) => (counts = c),
      () => undefined,
    );
    void refreshDevice();
    if (router.section) {
      requestAnimationFrame(() =>
        document.getElementById(`s-${router.section}`)?.scrollIntoView({ behavior: 'smooth' }),
      );
    }
  });

  function set<K extends keyof Settings>(key: K, value: Settings[K]) {
    void updateSettings({ [key]: value } as Partial<Settings>)
      .then(() => toast(t('settings.saved'), 'success', { duration: 1400 }))
      .catch((e) => toast(describeError(e), 'error'));
  }

  async function chooseFolder() {
    if (android) {
      folderInput = s.downloadDir;
      folderError = null;
      folderOpen = true;
      return;
    }
    const picked = await pickFolder(t('settings.downloadDir'), s.downloadDir);
    if (!picked) return;
    // Said now rather than at the first download: a folder such as
    // Program Files can be picked but not written to.
    try {
      await api.ensureDir(picked);
    } catch (e) {
      toast(describeError(e), 'error');
      return;
    }
    set('downloadDir', picked);
  }

  // Android has no folder picker: the path is typed, and must be in the
  // device storage (/storage/emulated/0/... or a memory card), as the Rust
  // side requires.
  const android = $derived(isAndroid());
  let folderOpen = $state(false);
  let folderInput = $state('');
  let folderError = $state<string | null>(null);
  let folderBusy = $state(false);

  const readyFolders: string[] = Object.values(FOLDER_TEMPLATE_PRESETS);
  /** The last template of one's own here, to go back to. */
  let ownFolders = $state('');
  $effect(() => {
    if (!readyFolders.includes(s.folderTemplate)) ownFolders = s.folderTemplate;
  });
  const folderChoices = $derived([
    ...Object.entries(FOLDER_TEMPLATE_PRESETS).map(([name, value]) => ({
      value: value as string,
      label: t(`preset.${name}`),
    })),
    ...(ownFolders ? [{ value: ownFolders, label: t('preset.custom') }] : []),
  ]);

  async function saveFolder() {
    const path = folderInput.trim().replace(/\/+$/, '');
    if (!/^\/(storage|sdcard)(\/|$)/.test(path) || path.split('/').includes('..')) {
      folderError = t('settings.folderInvalid');
      return;
    }
    folderBusy = true;
    try {
      await api.ensureDir(path);
      await updateSettings({ downloadDir: path });
      folderOpen = false;
      toast(t('settings.saved'), 'success', { duration: 1400 });
    } catch (e) {
      folderError = describeError(e);
    } finally {
      folderBusy = false;
    }
  }

  async function askStorage() {
    try {
      if (!(await allowStorage())) toast(t('android.storageDenied'), 'warning');
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }

  /** With the saved address: one still being typed is checked first. */
  function setProxyMode(mode: ProxyMode) {
    set('proxy', { mode, url: s.proxy.url });
  }

  async function saveProxyUrl() {
    proxyError = await api.checkProxyUrl(proxyUrl).catch(() => 'invalid');
    if (!proxyError) set('proxy', { mode: 'custom', url: proxyUrl.trim() });
  }

  /** With a very large library, a backup takes a while. */
  let saving = $state(false);

  async function exportBackup() {
    const path = await pickSavePath(
      t('settings.backupSave'),
      `pawchive-downloader-backup-${stamp()}.json`,
      [{ name: 'JSON', extensions: ['json'] }],
    );
    if (!path) return;
    saving = true;
    try {
      const { outside, gone } = await api.exportBackup(path);
      toast(t('settings.backupSaved'), 'success');
      if (outside) toast(t('settings.backupOutside', { count: outside }), 'warning');
      if (gone) toast(t('settings.backupGone', { count: gone }), 'warning');
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      saving = false;
    }
  }

  async function exportFile() {
    const path = await exportText(
      `pawchive-downloader-settings-${stamp()}.json`,
      `${JSON.stringify(s, null, 2)}\n`,
    );
    if (path) toast(t('settings.exported'), 'success');
  }

  async function importFile() {
    try {
      const text = await openTextFile(t('common.import'), ['json']);
      if (!text) return;
      const parsed = JSON.parse(text) as Partial<Settings>;
      // Another kind of file (a backup, a favorites export) is not settings:
      // it would change nothing and still say "imported".
      if (
        !parsed ||
        typeof parsed !== 'object' ||
        Array.isArray(parsed) ||
        !Object.keys(parsed).some((key) => key in app.settings)
      ) {
        throw new Error('invalid');
      }
      // Tor or a proxy set here stays, as when a backup is restored: without it
      // the next request would go out directly, without a word. Nor does a file
      // switch the system's proxy off.
      const { mode, url } = app.settings.proxy;
      if (mode !== 'system' || url || parsed.proxy?.mode === 'none') delete parsed.proxy;
      // What the backend kept after checking the file, not the file itself:
      // an unknown language or a missing filter would break the page.
      replaceSettings(await api.updateSettings(parsed));
      toast(t('settings.imported'), 'success');
    } catch {
      toast(t('settings.importFailed'), 'error');
    }
  }

  const showError = (e: unknown) => toast(describeError(e), 'error');

  async function reset() {
    replaceSettings(await api.resetSettings());
    resetOpen = false;
    proxyUrl = app.settings.proxy.url;
    toast(t('settings.resetDone'), 'success');
  }

  async function forget() {
    await api.forgetKnown();
    forgetListing();
    forgetOpen = false;
    counts = await api.counts();
    toast(t('settings.forgotten'), 'success');
  }

  const ALL_SECTIONS = [
    'layout',
    'appearance',
    'downloads',
    'naming',
    'filters',
    'zip',
    'network',
    'background',
    'shortcuts',
    'bridge',
    'addons',
    'data',
  ] as const;
  // No browser extension, keyboard shortcuts or add-ons on Android.
  const DESKTOP = new Set(['bridge', 'shortcuts', 'addons']);
  const sections = $derived(ALL_SECTIONS.filter((id) => !(android && DESKTOP.has(id))));

  // The list on the left marks the part being read.
  let here = $state<string>('layout');
  $effect(() => {
    const main = document.querySelector('main')!;
    const mark = () => {
      const top = main.getBoundingClientRect().top + 120;
      const end = main.scrollTop + main.clientHeight >= main.scrollHeight - 4;
      const above = sections.filter((id) => {
        const at = document.getElementById(`s-${id}`)?.getBoundingClientRect().top;
        return at !== undefined && at <= top;
      });
      here = (end ? sections.at(-1) : above.at(-1)) ?? 'layout';
    };
    main.addEventListener('scroll', mark, { passive: true });
    return () => main.removeEventListener('scroll', mark);
  });

  // Search: every setting whose text matches stays; a matching section title
  // keeps its whole section. Works on the page itself, so new settings are
  // found without listing them anywhere.
  let query = $state('');
  let nothing = $state(false);

  $effect(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (text: string) => {
      const lower = text.toLowerCase();
      return words.every((w) => lower.includes(w));
    };
    let shown = 0;
    for (const section of document.querySelectorAll<HTMLElement>('[data-section]')) {
      const header = `${section.querySelector('header')!.textContent} ${section.dataset.section}`;
      const whole = words.length === 0 || matches(header);
      let any = false;
      for (const child of section.querySelectorAll<HTMLElement>(':scope > .card > *')) {
        const show = whole || matches(child.textContent!);
        child.style.display = show ? '' : 'none';
        any ||= show;
      }
      section.style.display = whole || any ? '' : 'none';
      if (whole || any) shown += 1;
    }
    nothing = words.length > 0 && shown === 0;
  });

  /** Each key of a shortcut on a cap of its own. */
  const mod = $derived(isMac() ? '⌘' : 'Ctrl');
  const shortcuts = $derived([
    [[mod, 'L'], 'shortcut.focusLink'],
    [[mod, 'V'], 'shortcut.paste'],
    [[mod, 'Shift', 'B'], 'shortcut.batch'],
    [[mod, 'B'], 'shortcut.sidebar'],
    [[mod, '1 ... 9'], 'shortcut.pages'],
    [[mod, ','], 'shortcut.settings'],
    [[mod, 'F'], 'shortcut.search'],
    [[isMac() ? 'Option' : 'Alt', 'Left / Right'], 'shortcut.history'],
    [[mod, 'A'], 'shortcut.selectAll'],
    [['Shift', 'Click'], 'shortcut.range'],
    [['Up / Down'], 'shortcut.extend'],
    [['Enter'], 'shortcut.openPost'],
  ] as const);
  /** Those of the pictures and videos opened from a post or the Library. */
  const VIEWER = [
    [['Left / Right'], 'shortcut.viewStep'],
    [['Space'], 'shortcut.viewSpace'],
    [['+ / -'], 'shortcut.zoom'],
    [['0'], 'shortcut.zoomFit'],
    [['1'], 'shortcut.zoomActual'],
    [['F'], 'shortcut.fullscreen'],
    [['J / L'], 'shortcut.videoSkip'],
    [['Up / Down'], 'shortcut.videoVolume'],
    [['M'], 'shortcut.videoMute'],
    [['Home'], 'shortcut.videoStart'],
    [['Esc'], 'shortcut.closeViewer'],
  ] as const;

  const percent = (n: number) =>
    new Intl.NumberFormat(BCP47[app.locale], { style: 'percent' }).format(n / 100);
</script>

<PageHeader title={t('nav.settings')} />

<div class="settings">
  <div class="find">
    <TextInput
      label={t('settings.search')}
      placeholder={t('settings.search')}
      icon="search"
      bind:value={query}
      clearable
      onkeydown={(e) => e.key === 'Escape' && (query = '')}
    />
    {#if query.trim() && nothing}
      <span class="faint">{t('settings.searchNone')}</span>
    {/if}
  </div>

  <nav class="jump" class:hidden={query.trim().length > 0}>
    <ScrollRow current={here}>
      {#each sections as id (id)}
        <a
          class:here={here === id}
          aria-current={here === id ? 'true' : undefined}
          href="#settings/{id}"
          onclick={(e) => {
            e.preventDefault();
            document.getElementById(`s-${id}`)?.scrollIntoView({ behavior: 'smooth' });
          }}
        >
          {id === 'layout' ? t('layout.title') : t(`settings.${id}`)}
        </a>
      {/each}
    </ScrollRow>
  </nav>

  <LayoutSettings />

  <SettingSection
    id="s-appearance"
    title={t('settings.appearance')}
    words={t('settings.words.appearance')}
  >
    <SettingRow label={t('settings.language')} description={t('settings.languageHint')}>
      <Select
        label={t('settings.language')}
        value={s.language}
        options={[
          { value: 'auto', label: t('settings.languageAuto') },
          ...LOCALES.map((l) => ({ value: l, label: LANGUAGE_NAMES[l] })),
        ]}
        onchange={(v) => set('language', v)}
      />
    </SettingRow>
    <!-- Android makes all text larger by itself, as its system settings say. -->
    {#if !android}
      <SettingRow label={t('settings.textSize')} description={t('settings.textSizeHint')}>
        <Select
          label={t('settings.textSize')}
          value={s.textSize}
          options={TEXT_SIZES.map((n) => ({ value: n as number, label: percent(n) }))}
          onchange={(v) => set('textSize', v)}
        />
      </SettingRow>
    {/if}
    <SettingRow label={t('settings.highContrast')} description={t('settings.highContrastHint')}>
      <Switch
        label={t('settings.highContrast')}
        checked={s.highContrast}
        onchange={(v) => set('highContrast', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.blurPreviews')} description={t('settings.blurPreviewsHint')}>
      <Switch
        label={t('settings.blurPreviews')}
        checked={s.blurPreviews}
        onchange={(v) => set('blurPreviews', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.look')} description={t('settings.lookHint')} stacked>
      <div class="themes looks" class:overridden={s.highContrast}>
        {#each LOOKS as look (look)}
          <button
            type="button"
            class="theme-swatch"
            class:active={s.look === look}
            aria-pressed={s.look === look}
            onclick={() => set('look', look)}
          >
            <span
              class="look-preview"
              data-look={look}
              style:--accent={isHandLook(look) ? LOOK_INFO[look].accent : ACCENTS[0]}
            >
              <Mascot look={isHandLook(look) ? look : 'ink'} size={62} />
            </span>
            <span>{t(`look.${look}`)}</span>
          </button>
        {/each}
      </div>
    </SettingRow>
    <SettingRow
      label={t('settings.theme')}
      description={isHandLook(s.look) && !s.highContrast
        ? t('settings.lookOwnsColors', { look: t(`look.${s.look}`) })
        : undefined}
      stacked
    >
      <div class="themes" class:overridden={isHandLook(s.look) && !s.highContrast}>
        {#each [...THEMES, 'system'] as theme (theme)}
          <button
            type="button"
            class="theme-swatch"
            data-preview={theme}
            class:active={s.theme === theme}
            aria-pressed={s.theme === theme}
            onclick={() => set('theme', theme as Settings['theme'])}
          >
            <span class="preview">
              {#each theme === 'system' ? ['midnight', 'light'] : [theme] as own (own)}
                <span
                  class="mini"
                  data-look="standard"
                  data-theme={own}
                  style:--accent={themeAccent(own, s.accent)}
                >
                  <span class="m-frame"></span><span class="m-title"></span>
                  <span class="m-row"></span><span class="m-act"></span>
                </span>
              {/each}
            </span>
            <span>{t(`theme.${theme}`)}</span>
          </button>
        {/each}
      </div>
    </SettingRow>
    <SettingRow label={t('settings.accent')}>
      <div class="accents" class:overridden={isHandLook(s.look) || s.highContrast}>
        {#each ACCENTS as color (color)}
          <button
            type="button"
            class="accent"
            class:active={s.accent === color}
            aria-pressed={s.accent === color}
            style="--c:{color}"
            aria-label={color}
            onclick={() => set('accent', color)}
          ></button>
        {/each}
        <span class="accent custom" style:--c={s.accent}>
          <ColorField
            label={t('settings.customColor')}
            value={s.accent}
            onchange={(v) => set('accent', v)}
          />
        </span>
      </div>
    </SettingRow>
    <SettingRow label={t('settings.motion')} description={t('settings.motionHint')}>
      <Segmented
        label={t('settings.motion')}
        size="sm"
        value={s.reduceMotion}
        onchange={(v) => set('reduceMotion', v)}
        options={[
          { value: 'auto', label: t('motion.auto') },
          { value: 'off', label: t('motion.off') },
          { value: 'on', label: t('motion.on') },
        ]}
      />
    </SettingRow>
  </SettingSection>

  <SettingSection
    id="s-downloads"
    words={t('settings.words.downloads')}
    title={t('settings.downloads')}
    description={t('settings.downloadsHint')}
  >
    <SettingRow label={t('settings.downloadDir')} description={t('settings.downloadDirHint')}>
      <div class="folder-row">
        <code class="path selectable" data-tip={s.downloadDir}>{s.downloadDir}</code>
        <Button size="sm" icon="folder" onclick={chooseFolder}>{t('settings.change')}</Button>
        <Button
          size="sm"
          variant="ghost"
          icon="openFolder"
          onclick={async () => {
            await api.ensureDir(s.downloadDir).catch(() => undefined);
            await api.openPath(s.downloadDir).catch((e) => toast(describeError(e), 'error'));
          }}
        >
          {t('settings.open')}
        </Button>
      </div>
    </SettingRow>
    <SettingRow label={t('settings.folders')} description={t('settings.foldersHint')}>
      <Select
        label={t('settings.folders')}
        value={s.folderTemplate}
        onchange={(v) => set('folderTemplate', v)}
        options={folderChoices}
      />
    </SettingRow>
    <SettingRow label={t('settings.mode')} description={t('settings.modeHint')}>
      <Segmented
        label={t('settings.mode')}
        size="sm"
        pairs="narrow"
        value={s.downloadMode}
        onchange={(v) => set('downloadMode', v)}
        options={[
          { value: 'individual', label: t('options.individual'), icon: 'layers' },
          { value: 'zip', label: t('options.zip'), icon: 'folderZip' },
          { value: 'cbz', label: t('options.comic'), icon: 'image' },
          { value: 'thumbnails', label: t('options.thumbnails'), icon: 'thumbnails' },
          { value: 'links', label: t('options.linkList'), icon: 'link' },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.fastMode')} description={t('settings.fastModeHint')}>
      <Switch
        label={t('settings.fastMode')}
        checked={s.fastMode}
        onchange={(v) => set('fastMode', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.confirmLarge')} description={t('settings.confirmLargeHint')}>
      <Switch
        label={t('settings.confirmLarge')}
        checked={s.confirmLargeJobs}
        onchange={(v) => set('confirmLargeJobs', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.concurrency')} description={t('settings.concurrencyHint')}>
      <Segmented
        label={t('settings.concurrency')}
        size="sm"
        value={String(s.concurrency)}
        onchange={(v) => set('concurrency', Number(v))}
        options={['1', '2', '3', '4', '5'].map((n) => ({ value: n, label: n }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.interval')} description={t('settings.intervalHint')}>
      <Select
        label={t('settings.interval')}
        value={s.requestIntervalMs}
        onchange={(v) => set('requestIntervalMs', v)}
        options={[1000, 1500, 2000, 3000, 5000].map((ms) => ({
          value: ms,
          label: t('settings.seconds', { count: ms / 1000 }),
        }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.speedLimit')} description={t('settings.speedLimitHint')}>
      <Select
        label={t('settings.speedLimit')}
        value={s.speedLimitKbps}
        onchange={(v) => set('speedLimitKbps', v)}
        options={SPEEDS.map((kb) => ({ value: kb, label: speedLabel(kb) }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.schedule')} description={t('settings.scheduleHint')}>
      {#if s.scheduleEnabled}
        <span class="clock">
          <TimeField
            label={t('settings.scheduleStart')}
            value={s.scheduleStart}
            onchange={(v) => set('scheduleStart', v)}
          />
          <span class="faint">-</span>
          <TimeField
            label={t('settings.scheduleEnd')}
            value={s.scheduleEnd}
            onchange={(v) => set('scheduleEnd', v)}
          />
        </span>
      {/if}
      <Switch
        label={t('settings.schedule')}
        checked={s.scheduleEnabled}
        onchange={(v) => set('scheduleEnabled', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.autoRetry')} description={t('settings.autoRetryHint')}>
      <Select
        label={t('settings.autoRetry')}
        value={s.autoRetryMinutes}
        onchange={(v) => set('autoRetryMinutes', v)}
        options={[0, 15, 30, 60, 180].map((m) => ({
          value: m,
          label: m === 0 ? t('settings.off') : t('settings.afterMinutes', { count: m }),
        }))}
      />
    </SettingRow>
    <SettingRow
      label={t('settings.keepAwake')}
      description={app.info?.powerControl === false
        ? t('settings.noPowerControl')
        : t('settings.keepAwakeHint')}
    >
      <Switch
        label={t('settings.keepAwake')}
        checked={s.keepAwake}
        onchange={(v) => set('keepAwake', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.minFreeSpace')} description={t('settings.minFreeSpaceHint')}>
      <Select
        label={t('settings.minFreeSpace')}
        value={s.minFreeSpaceMb}
        onchange={(v) => set('minFreeSpaceMb', v)}
        options={[0, 512, 1024, 2048, 5120, 10240].map((mb) => ({
          value: mb,
          label: mb === 0 ? t('settings.off') : fmt.bytes(mb * 1024 * 1024),
        }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.retries')} description={t('settings.retriesHint')}>
      <Select
        label={t('settings.retries')}
        value={s.maxRetries}
        onchange={(v) => set('maxRetries', v)}
        options={[0, 1, 2, 3, 5, 8, 10, 15, 20, 30, 50].map((n) => ({
          value: n,
          label: String(n),
        }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.conflict')} description={t('settings.conflictHint')}>
      <Select
        label={t('settings.conflict')}
        value={s.conflictAction}
        onchange={(v) => set('conflictAction', v)}
        options={[
          { value: 'uniquify', label: t('conflict.uniquify') },
          { value: 'overwrite', label: t('conflict.overwrite') },
          { value: 'skip', label: t('conflict.skip') },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.skipDownloaded')} description={t('settings.skipDownloadedHint')}>
      <Switch
        label={t('settings.skipDownloaded')}
        checked={s.skipDownloaded}
        onchange={(v) => set('skipDownloaded', v)}
      />
    </SettingRow>
    <SettingRow
      label={t('settings.completeFolders')}
      description={t('settings.completeFoldersHint')}
    >
      <Switch
        label={t('settings.completeFolders')}
        checked={s.completeFolders}
        disabled={!s.skipDownloaded}
        onchange={(v) => set('completeFolders', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.stopAtKnown')} description={t('settings.stopAtKnownHint')}>
      <Switch
        label={t('settings.stopAtKnown')}
        checked={s.stopAtKnown}
        disabled={!s.skipDownloaded}
        onchange={(v) => set('stopAtKnown', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.verifyHashes')} description={t('settings.verifyHashesHint')}>
      <Switch
        label={t('settings.verifyHashes')}
        checked={s.verifyHashes}
        onchange={(v) => set('verifyHashes', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.previewOnly')} description={t('settings.previewOnlyHint')}>
      <Select
        label={t('settings.previewOnly')}
        value={s.previewOnly}
        onchange={(v) => set('previewOnly', v)}
        options={[
          { value: 'relay', label: t('preview.relay') },
          { value: 'thumbnail', label: t('preview.thumbnail') },
          { value: 'skip', label: t('preview.skip') },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.outsideLinks')} description={t('settings.outsideLinksHint')}>
      <Switch
        label={t('settings.outsideLinks')}
        checked={s.downloadOutsideLinks}
        onchange={(v) => set('downloadOutsideLinks', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.commentLinks')} description={t('settings.commentLinksHint')}>
      <Switch
        label={t('settings.commentLinks')}
        checked={s.linksInComments}
        onchange={(v) => set('linksInComments', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.extract')} description={t('settings.extractHint')}>
      <Select
        label={t('settings.extract')}
        value={s.extractArchives}
        onchange={(v) => set('extractArchives', v)}
        options={[
          { value: 'off', label: t('settings.off') },
          { value: 'keep', label: t('settings.extractKeep') },
          { value: 'delete', label: t('settings.extractDelete') },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.passwords')} description={t('settings.passwordsHint')} stacked>
      <ArchivePasswords />
    </SettingRow>
    <SettingRow
      label={t('settings.thumbnailFallback')}
      description={t('settings.thumbnailFallbackHint')}
    >
      <Switch
        label={t('settings.thumbnailFallback')}
        checked={s.thumbnailFallback}
        onchange={(v) => set('thumbnailFallback', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.content')} description={t('settings.contentHint')}>
      <Select
        label={t('settings.content')}
        value={s.saveContent}
        onchange={(v) => set('saveContent', v)}
        options={[
          { value: 'none', label: t('content.none') },
          { value: 'txt', label: t('content.txt') },
          { value: 'html', label: t('content.html') },
          { value: 'both', label: t('content.both') },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.metadata')} description={t('settings.metadataHint')}>
      <Switch
        label={t('settings.metadata')}
        checked={s.saveMetadata}
        onchange={(v) => set('saveMetadata', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.links')} description={t('settings.linksHint')}>
      <Switch
        label={t('settings.links')}
        checked={s.saveLinks}
        onchange={(v) => set('saveLinks', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.comments')} description={t('settings.commentsHint')}>
      <Switch
        label={t('settings.comments')}
        checked={s.saveComments}
        onchange={(v) => set('saveComments', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.announcements')} description={t('settings.announcementsHint')}>
      <Switch
        label={t('settings.announcements')}
        checked={s.saveAnnouncements}
        onchange={(v) => set('saveAnnouncements', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.older')} description={t('settings.olderHint')}>
      <Switch
        label={t('settings.older')}
        checked={s.saveOlder}
        onchange={(v) => set('saveOlder', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.postDates')} description={t('settings.postDatesHint')}>
      <Switch
        label={t('settings.postDates')}
        checked={s.postDates}
        onchange={(v) => set('postDates', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.categories')} description={t('settings.categoriesHint')} stacked>
      <div class="chips">
        {#each FILE_CATEGORIES as category (category)}
          <Chip
            label={t(`category.${category}`)}
            active={s.categories[category]}
            onclick={() =>
              set('categories', { ...s.categories, [category]: !s.categories[category] })}
          />
        {/each}
      </div>
    </SettingRow>
  </SettingSection>

  <SettingSection id="s-naming" title={t('settings.naming')} description={t('settings.namingHint')}>
    <SettingRow label={t('settings.folderTemplate')} stacked>
      <TemplateField
        kind="folder"
        label={t('settings.folderTemplate')}
        value={s.folderTemplate}
        presets={FOLDER_TEMPLATE_PRESETS}
        onsave={(v) => set('folderTemplate', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.fileTemplate')} stacked>
      <TemplateField
        kind="file"
        label={t('settings.fileTemplate')}
        value={s.fileTemplate}
        presets={FILE_TEMPLATE_PRESETS}
        onsave={(v) => set('fileTemplate', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.archiveTemplate')} stacked>
      <TemplateField
        kind="file"
        label={t('settings.archiveTemplate')}
        value={s.archiveTemplate}
        presets={{ default: DEFAULT_SETTINGS.archiveTemplate, short: '{post_id}' }}
        onsave={(v) => set('archiveTemplate', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.nameRemove')} description={t('settings.nameRemoveHint')} stacked>
      <TermsInput
        label={t('settings.nameRemove')}
        placeholder={t('settings.nameRemovePlaceholder')}
        value={s.nameRemove}
        onchange={(v) => set('nameRemove', v)}
      />
    </SettingRow>
    <div class="example">
      <span class="faint">{t('settings.example')}</span>
      <code class="selectable">{example}</code>
      <code class="selectable">{archiveExample}</code>
    </div>
  </SettingSection>

  <SettingSection
    id="s-filters"
    title={t('settings.filters')}
    description={t('settings.filtersHint')}
  >
    <div class="filters">
      <FilterEditor value={s.filter} onchange={(v) => set('filter', v)} />
    </div>
  </SettingSection>

  <HiddenCreators />

  <SettingSection id="s-zip" title={t('settings.zip')} description={t('settings.zipHint')}>
    <SettingRow label={t('settings.zipMax')} description={t('settings.zipMaxHint')}>
      <Select
        label={t('settings.zipMax')}
        value={s.zipMaxSizeMb}
        onchange={(v) => set('zipMaxSizeMb', v)}
        options={[0, 1024, 2048, 4096, 8192, 16384].map((n) => ({ value: n, label: GB(n) }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.zipVideos')} description={t('settings.zipVideosHint')}>
      <Switch
        label={t('settings.zipVideos')}
        checked={s.zipVideosSeparately}
        onchange={(v) => set('zipVideosSeparately', v)}
      />
    </SettingRow>
  </SettingSection>

  <SettingSection
    id="s-network"
    words={t('settings.words.network')}
    title={t('settings.network')}
    description={t('settings.networkHint')}
  >
    <div class="net-help"><ConnectionHelp /></div>
    <SettingRow
      label={t('settings.proxy')}
      description={app.info?.platform === 'linux'
        ? t('settings.proxyHintLinux')
        : t('settings.proxyHint')}
    >
      <Select
        label={t('settings.proxy')}
        value={s.proxy.mode}
        onchange={(v) => setProxyMode(v)}
        options={[
          { value: 'system', label: t('proxy.system') },
          { value: 'none', label: t('proxy.none') },
          { value: 'custom', label: t('proxy.custom') },
          { value: 'tor', label: t('proxy.tor') },
        ]}
      />
    </SettingRow>
    {#if s.proxy.mode === 'custom'}
      <SettingRow label={t('settings.proxyUrl')} description={t('settings.proxyUrlHint')} stacked>
        <form
          class="proxy"
          onsubmit={(e) => {
            e.preventDefault();
            void saveProxyUrl();
          }}
        >
          <TextInput
            label={t('settings.proxyUrl')}
            mono
            placeholder="socks5h://127.0.0.1:1080"
            bind:value={proxyUrl}
            invalid={proxyError !== null}
          />
          <Button size="sm" type="submit">{t('common.save')}</Button>
        </form>
        {#if proxyError}
          <span class="error">{t('proxy.invalid')}</span>
        {:else if !s.proxy.url}
          <span class="error">{t('proxy.needed')}</span>
        {/if}
      </SettingRow>
    {:else if s.proxy.mode === 'tor'}
      <p class="note"><Icon name="shieldLock" />{` ${t('proxy.torHint')}`}</p>
    {/if}
    <SettingRow label={t('settings.userAgent')} description={t('settings.userAgentHint')}>
      <code class="ua selectable" data-tip={app.info?.userAgent}>{app.info?.userAgent}</code>
    </SettingRow>
  </SettingSection>

  <SettingSection
    id="s-background"
    title={t('settings.background')}
    words={t('settings.words.background')}
  >
    {#if android}
      <!-- What Android allows the app, and where to change it. -->
      <SettingRow label={t('settings.fileAccess')} description={t('settings.fileAccessHint')}>
        {#if device.storage}
          <span class="granted"><Icon name="checkCircle" />{t('settings.allowed')}</span>
        {:else}
          <Button size="sm" variant="primary" onclick={askStorage}>{t('settings.allow')}</Button>
        {/if}
      </SettingRow>
      <SettingRow
        label={t('settings.notifyPermission')}
        description={t('settings.notifyPermissionHint')}
      >
        {#if device.notifications}
          <span class="granted"><Icon name="checkCircle" />{t('settings.allowed')}</span>
        {:else}
          <Button size="sm" variant="primary" onclick={() => void allowNotifications()}>
            {t('settings.allow')}
          </Button>
        {/if}
      </SettingRow>
      <SettingRow label={t('settings.siteLinks')} description={t('settings.siteLinksHint')}>
        {#if device.links}
          <span class="granted"><Icon name="checkCircle" />{t('settings.allowed')}</span>
        {:else}
          <Button
            size="sm"
            icon="external"
            onclick={() => api.openLinkSettings().catch((e) => toast(describeError(e), 'error'))}
          >
            {t('settings.openSystemSettings')}
          </Button>
        {/if}
      </SettingRow>
    {:else}
      <SettingRow label={t('settings.closeToTray')} description={t('settings.closeToTrayHint')}>
        <Switch
          label={t('settings.closeToTray')}
          checked={s.closeToTray}
          onchange={(v) => set('closeToTray', v)}
        />
      </SettingRow>
      <SettingRow label={t('settings.launchAtLogin')} description={t('settings.launchAtLoginHint')}>
        <Switch
          label={t('settings.launchAtLogin')}
          checked={s.launchAtLogin}
          disabled={!inTauri}
          onchange={(v) => set('launchAtLogin', v)}
        />
      </SettingRow>
      <SettingRow
        label={t('settings.startMinimized')}
        description={t('settings.startMinimizedHint')}
      >
        <Switch
          label={t('settings.startMinimized')}
          checked={s.startMinimized}
          onchange={(v) => set('startMinimized', v)}
        />
      </SettingRow>
      <SettingRow
        label={t('settings.watchClipboard')}
        description={t('settings.watchClipboardHint')}
      >
        <Switch
          label={t('settings.watchClipboard')}
          checked={s.watchClipboard}
          onchange={(v) => set('watchClipboard', v)}
        />
      </SettingRow>
    {/if}
    <SettingRow
      label={t('settings.privateNotifications')}
      description={t('settings.privateNotificationsHint')}
    >
      <Switch
        label={t('settings.privateNotifications')}
        checked={s.privateNotifications}
        onchange={(v) => set('privateNotifications', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.notifications')}>
      <Select
        label={t('settings.notifications')}
        value={s.notifications}
        onchange={(v) => set('notifications', v)}
        options={[
          { value: 'all', label: t('notify.all') },
          { value: 'errors', label: t('notify.errors') },
          { value: 'none', label: t('notify.none') },
        ]}
      />
    </SettingRow>
    <SettingRow label={t('settings.watchInterval')} description={t('settings.watchIntervalHint')}>
      <Select
        label={t('settings.watchInterval')}
        value={s.watchIntervalMinutes}
        onchange={(v) => set('watchIntervalMinutes', v)}
        options={WATCH_INTERVALS.map((n) => ({ value: n, label: t(`interval.${n}`) }))}
      />
    </SettingRow>
    <SettingRow label={t('settings.checkUpdates')} description={t('settings.checkUpdatesHint')}>
      <Switch
        label={t('settings.checkUpdates')}
        checked={s.checkUpdates}
        onchange={(v) => set('checkUpdates', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.recordHistory')} description={t('settings.recordHistoryHint')}>
      <Switch
        label={t('settings.recordHistory')}
        checked={s.recordHistory}
        onchange={(v) => set('recordHistory', v)}
      />
    </SettingRow>
    <SettingRow label={t('settings.logLevel')}>
      <Segmented
        label={t('settings.logLevel')}
        size="sm"
        pairs="narrow"
        value={s.logLevel}
        onchange={(v) => set('logLevel', v)}
        options={[
          { value: 'debug', label: t('logs.debug') },
          { value: 'info', label: t('logs.info') },
          { value: 'warn', label: t('logs.warn') },
          { value: 'error', label: t('logs.error') },
        ]}
      />
    </SettingRow>
  </SettingSection>

  {#snippet keyRow(keys: readonly string[], label: string)}
    <SettingRow label={t(label)}>
      <span class="keys">
        {#each keys as key, i (i)}<kbd>{key}</kbd>{/each}
      </span>
    </SettingRow>
  {/snippet}

  {#if !android}
    <SettingSection
      id="s-shortcuts"
      title={t('settings.shortcuts')}
      description={t('settings.shortcutsHint')}
    >
      {#each shortcuts as [keys, label] (label)}{@render keyRow(keys, label)}{/each}
      <h3 class="viewers">{t('shortcut.viewers')}</h3>
      {#each VIEWER as [keys, label] (label)}{@render keyRow(keys, label)}{/each}
    </SettingSection>

    <SettingSection
      id="s-bridge"
      title={t('settings.bridge')}
      description={t('settings.bridgeHint')}
    >
      <BridgeSettings />
    </SettingSection>

    <AddonSettings />
  {/if}

  <SettingSection id="s-data" title={t('settings.data')} words={t('settings.words.data')}>
    <SettingRow label={t('settings.exportSettings')} description={t('settings.exportHint')}>
      <Button size="sm" icon="export" onclick={exportFile}>{t('common.export')}</Button>
      <Button size="sm" icon="import" onclick={importFile}>{t('common.import')}</Button>
    </SettingRow>
    <SettingRow label={t('settings.backup')} description={t('settings.backupHint')}>
      <Button
        size="sm"
        icon="export"
        loading={saving}
        disabled={restore.busy}
        onclick={exportBackup}
      >
        {t('settings.backupSave')}
      </Button>
      <Button
        size="sm"
        icon="import"
        loading={restore.busy}
        disabled={saving}
        onclick={() => void askRestore()}
      >
        {t('settings.backupRestore')}
      </Button>
    </SettingRow>
    <!-- On Android the app's own folder is out of reach of file managers. -->
    {#if !android}
      <SettingRow label={t('settings.dataFolder')} description={t('settings.dataFolderHint')}>
        <Button
          size="sm"
          icon="openFolder"
          disabled={!app.info}
          onclick={() => app.info && api.openPath(app.info.dataDir)}
        >
          {t('settings.open')}
        </Button>
      </SettingRow>
    {/if}
    <SettingRow
      label={t('settings.knownFiles')}
      description={t('settings.knownFilesHint', {
        files: t('library.files', { count: counts?.files ?? 0 }),
        posts: t('library.posts', { count: counts?.posts ?? 0 }),
      })}
    >
      <Button
        size="sm"
        variant="ghost"
        icon="restore"
        disabled={!counts?.files && !counts?.posts}
        onclick={() => (forgetOpen = true)}
      >
        {t('settings.forget')}
      </Button>
    </SettingRow>
    <ThumbnailRow />
    <SettingRow label={t('settings.reset')} description={t('settings.resetHint')}>
      <Button size="sm" variant="danger" icon="restore" onclick={() => (resetOpen = true)}>
        {t('settings.reset')}
      </Button>
    </SettingRow>
  </SettingSection>

  <Dialog
    open={resetOpen}
    title={t('settings.resetTitle')}
    confirmLabel={t('settings.reset')}
    danger
    onconfirm={() => reset().catch(showError)}
    oncancel={() => (resetOpen = false)}
  >
    <p>{t('settings.resetBody')}</p>
  </Dialog>

  <Dialog
    open={forgetOpen}
    title={t('settings.forgetTitle')}
    confirmLabel={t('settings.forget')}
    danger
    onconfirm={() => forget().catch(showError)}
    oncancel={() => (forgetOpen = false)}
  >
    <p>{t('settings.forgetBody')}</p>
  </Dialog>

  <Dialog
    open={folderOpen}
    title={t('settings.downloadDir')}
    confirmLabel={t('common.save')}
    busy={folderBusy}
    onconfirm={saveFolder}
    oncancel={() => (folderOpen = false)}
  >
    <form
      class="folder-form"
      onsubmit={(e) => {
        e.preventDefault();
        void saveFolder();
      }}
    >
      <TextInput
        label={t('settings.folderPath')}
        mono
        placeholder="/storage/emulated/0/Download/Pawchive"
        bind:value={folderInput}
        invalid={folderError !== null}
        oninput={() => (folderError = null)}
      />
      {#if folderError}<span class="error">{folderError}</span>{/if}
    </form>
  </Dialog>
</div>

<style>
  .granted {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--success);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  .folder-form {
    display: grid;
    gap: 8px;
  }
  .clock {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .clock {
    flex-wrap: wrap;
  }
  .filters {
    padding: 8px 0;
  }
  .folder-row {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 560px;
  }
  /* Phones: the path on its own line, the buttons below it. */
  @media (max-width: 760px) {
    .folder-row {
      flex-wrap: wrap;
      min-width: 0;
      max-width: 100%;
    }
    .folder-row .path {
      flex: 1 1 100%;
      max-width: 100%;
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
  .path,
  .ua {
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 320px;
  }
  .net-help {
    margin-bottom: 18px;
  }
  .proxy {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .proxy :global(> :first-child) {
    flex: 1;
  }
  .error {
    color: var(--danger);
    font-size: var(--fs-xs);
  }
  .note {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 8px 0;
    color: var(--text-dim);
  }
  /* The parts to jump to on the left, staying there; the settings beside. */
  .settings {
    display: grid;
    grid-template-columns: 210px minmax(0, 860px);
    column-gap: 48px;
    align-items: start;
  }
  .settings > :global(*) {
    grid-column: 2;
    min-width: 0;
  }
  .find {
    display: flex;
    align-items: center;
    gap: 12px;
    max-width: 560px;
    margin-bottom: 40px;
  }
  .find :global(.field) {
    flex: 1;
  }
  .settings :global([id^='s-']) {
    scroll-margin-top: 72px;
  }
  .settings > .jump {
    position: sticky;
    top: 0;
    grid-column: 1;
    grid-row: 1 / span 40;
    --row: grid;
    --row-width: auto;
    margin-left: calc(-1 * var(--pad, 0px));
  }
  .jump.hidden {
    visibility: hidden;
  }
  .jump a {
    padding: 9px 12px 9px var(--pad, 0px);
    color: var(--text);
    font-size: 16px;
    font-weight: 600;
    text-decoration: none;
  }
  .jump a {
    color: var(--text-dim);
  }
  .jump a:hover,
  .jump a.here {
    color: var(--text);
  }
  .jump a.here {
    box-shadow: inset 6px 0 var(--second);
    font-weight: 800;
  }
  /* No room beside: one row that scrolls sideways, on top. */
  @media (max-width: 1000px) {
    .settings {
      grid-template-columns: minmax(0, 1fr);
    }
    .settings > :global(*),
    .settings > .jump {
      grid-column: 1;
      grid-row: auto;
    }
    .settings > .jump {
      top: -24px;
      z-index: 5;
      --row: flex;
      --row-width: max-content;
      --row-pad: 0 calc(var(--pad, 0px) - 10px);
      margin: 0 calc(-1 * var(--pad, 0px)) 28px;
      background: var(--bg);
    }
    .jump.hidden {
      display: none;
    }
    .jump a {
      flex: none;
      padding: 12px 10px;
      white-space: nowrap;
    }
    .jump a.here {
      box-shadow: inset 0 -4px var(--second);
    }
    .find {
      margin-bottom: 18px;
    }
  }
  .themes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 3px;
  }
  /* Phones: a set number of columns. With auto-fill the row was sized for
     one column, and the cards sat in the middle of a large empty space. */
  @media (max-width: 760px) {
    .themes {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  .overridden {
    opacity: 0.55;
  }
  /* What a look or a theme makes of a page: the menu, the title, the button. */
  .look-preview {
    --look-line: var(--hello-text);
    position: relative;
    display: grid;
    place-items: center;
    height: 104px;
    padding-left: 18%;
    background: linear-gradient(90deg, var(--frame) 18%, var(--hello) 18%);
    overflow: hidden;
  }
  .look-preview::after {
    content: '';
    position: absolute;
    left: 18%;
    right: 0;
    bottom: 0;
    height: 8px;
    background: var(--act);
  }
  .look-preview[data-look='riso'] {
    --look-2: #ffc9bf;
    --act: #1a1160;
  }
  .theme-swatch {
    display: grid;
    padding: 0;
    border: 0;
    background: var(--bg-elev);
    color: var(--text);
    font-weight: 700;
    text-align: left;
  }
  .theme-swatch > :global(span:last-child) {
    padding: 10px 12px;
  }
  .theme-swatch:hover {
    background: var(--bg-elev-3);
  }
  .theme-swatch.active {
    background: var(--text);
    color: var(--bg);
  }
  .preview {
    display: grid;
  }
  .mini {
    grid-area: 1 / 1;
    display: grid;
    grid-template: 26px 1fr 8px / 18% 1fr;
    height: 88px;
    background: var(--bg);
  }
  .mini + .mini {
    clip-path: polygon(100% 0, 100% 100%, 0 100%);
  }
  .m-frame {
    grid-row: 1 / -1;
    background: var(--frame);
  }
  .m-title {
    background: var(--hello);
  }
  .m-row {
    margin: 14px 30% 14px 12px;
    background: linear-gradient(var(--text) 7px, transparent 7px 16px, var(--text-faint) 16px 21px);
  }
  .m-act {
    background: var(--act);
  }
  .accents {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
    align-items: center;
  }
  .accent {
    position: relative;
    width: 44px;
    height: 44px;
    border: 0;
    background: var(--c);
    padding: 0;
    transition:
      transform var(--dur) var(--ease-spring),
      box-shadow var(--dur-fast) var(--ease);
  }
  .accent:hover {
    transform: scale(1.12);
  }
  .accent.active {
    box-shadow:
      inset 0 0 0 4px var(--c),
      inset 0 0 0 8px var(--bg);
  }
  .custom {
    display: grid;
    place-items: center;
    background: var(--bg-elev-3);
    color: var(--text-dim);
    cursor: default;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .example {
    display: grid;
    gap: 6px;
    padding: 8px 0 14px;
  }
  code {
    font-family: var(--font);
    color: var(--second);
    word-break: break-all;
  }
  .keys {
    display: inline-flex;
    gap: 4px;
  }
  .viewers {
    margin: 24px 0 4px;
    font-size: var(--fs-lg);
    font-weight: 800;
  }
  kbd {
    font-family: var(--font);
    font-size: var(--fs-sm);
    font-weight: 700;
    padding: 5px 11px;
    background: var(--bg-elev-3);
  }
</style>
