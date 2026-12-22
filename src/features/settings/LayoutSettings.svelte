<script lang="ts">
  /** Which parts of the window are there, as presets and one by one. */
  import { PRESET_NAMES, type LayoutParts, type Preset } from '../../lib/layout';
  import { POST_VIEWS } from '../../lib/types';
  import { app, isAndroid, t } from '../../ui/state/app.svelte';
  import { currentPreset, setLayout, usePreset } from '../../ui/state/layout.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';
  import Switch from '../../ui/components/Switch.svelte';
  import SettingRow from '../../ui/layout/SettingRow.svelte';
  import SettingSection from '../../ui/layout/SettingSection.svelte';

  /** Each layout in small: the window, its parts, the main button. */
  const DRAWING: Record<Preset, { frame: string; parts: string; main: string; second: string }> = {
    simple: {
      frame: 'M28 2h30v54H28z',
      parts: 'M32 16h22v26H32z',
      main: 'M32 46h22v6H32z',
      second: 'M32 7h14v4H32z',
    },
    standard: {
      frame: 'M2 4h82v50H2z',
      parts: 'M24 12h32v5H24zM24 21h32v5H24zM24 30h32v5H24zM24 39h32v5H24zM62 10h18v20H62z',
      main: 'M62 42h18v7H62z',
      second: 'M6 12h12v4H6z',
    },
    power: {
      frame: 'M2 4h82v50H2z',
      parts:
        'M22 9h36v2H22zM22 14h36v2H22zM22 19h36v2H22zM22 24h36v2H22zM22 29h36v2H22zM22 34h36v2H22zM64 9h16v14H64z',
      main: 'M64 30h16v5H64z',
      second: 'M6 10h11v3H6zM6 42h50v3H6zM6 48h30v3H6z',
    },
    gallery: {
      frame: 'M2 4h82v50H2z',
      parts:
        'M23 9h17v15H23zM43 9h17v15H43zM63 9h17v15H63zM23 27h17v15H23zM43 27h17v15H43zM63 27h17v15H63z',
      main: 'M62 46h18v5H62z',
      second: 'M6 10h11v3H6z',
    },
  };

  const SWITCHES = [
    ['sideMenu', 'layout.sideMenu'],
    ['detailsPanel', 'layout.details'],
    ['downloadList', 'layout.downloadList'],
  ] as const;

  const now = $derived(currentPreset());
  const failed = (e: unknown) => toast(describeError(e), 'error');
  const change = (parts: Partial<LayoutParts>) => void setLayout(parts).catch(failed);
</script>

<SettingSection
  id="s-layout"
  icon="thumbnails"
  title={t('layout.title')}
  description={isAndroid() ? undefined : t('layout.hint')}
>
  <!-- A phone or tablet has one arrangement; how posts look is still a choice. -->
  {#if !isAndroid()}
    <div class="presets">
      {#each PRESET_NAMES as name (name)}
        {@const d = DRAWING[name]}
        <button
          class="preset"
          class:on={now === name}
          aria-pressed={now === name}
          onclick={() => void usePreset(name).catch(failed)}
        >
          <svg viewBox="0 0 86 58" aria-hidden="true">
            <path class="frame" d={d.frame} />
            <path class="parts" d={d.parts} />
            <path class="main" d={d.main} />
            <path class="second" d={d.second} />
          </svg>
          <span>
            <strong>{t(`layout.${name}`)}</strong>
            <span class="muted">{t(`layout.${name}Hint`)}</span>
          </span>
        </button>
      {/each}
    </div>
    {#each SWITCHES as [part, name] (part)}
      <SettingRow label={t(name)}>
        <Switch
          label={t(name)}
          checked={app.settings[part]}
          onchange={(on) => change({ [part]: on })}
        />
      </SettingRow>
    {/each}
  {/if}
  <SettingRow label={t('layout.posts')}>
    <Segmented
      size="sm"
      label={t('layout.posts')}
      value={app.settings.postView}
      onchange={(postView) => change({ postView })}
      options={POST_VIEWS.map((value) => ({ value, label: t(`layout.${value}`) }))}
    />
  </SettingRow>
</SettingSection>

<style>
  .presets {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(340px, 100%), 1fr));
    gap: 10px;
    padding: 14px;
    border-bottom: 1px solid var(--border);
  }
  .preset {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 12px;
    border: 2px solid transparent;
    border-radius: 11px 7px 12px 6px;
    background: var(--bg-elev-2);
    text-align: left;
    transition:
      border-color var(--dur) var(--ease),
      background-color var(--dur) var(--ease),
      transform var(--dur) var(--spring);
  }
  .preset:hover {
    background: var(--bg-elev-3);
  }
  .preset:active {
    transform: scale(0.97);
  }
  .on {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 12%, var(--bg-elev-2));
  }
  svg {
    width: 86px;
    flex: none;
  }
  .frame {
    fill: var(--border-strong);
  }
  .parts {
    fill: var(--text-dim);
  }
  .main {
    fill: var(--accent);
  }
  .second {
    fill: var(--second);
  }
  .preset > span,
  .preset strong {
    display: grid;
    gap: 2px;
  }
  .muted {
    font-size: var(--fs-sm);
  }
</style>
