<script lang="ts">
  /**
   * One button that says whether the sites can be reached, and when they
   * cannot, one that looks for Tor or a VPN program on this computer and sets
   * it up. Nothing changes until "Use this" is pressed.
   */
  import { slide } from 'svelte/transition';
  import { api } from '../../lib/api';
  import type { FoundProxy, Settings, SiteCheck } from '../../lib/types';
  import { siteName } from '../../lib/urls';
  import { app, t, updateSettings } from '../../ui/state/app.svelte';
  import { describeError } from '../../ui/state/errors';
  import { toast } from '../../ui/state/toasts.svelte';
  import { spring } from '../../ui/motion';
  import Button from '../../ui/components/Button.svelte';
  import Icon from '../../ui/components/Icon.svelte';

  /** `reached` is null for one that was not tried. */
  type Way = FoundProxy & { name: string; reached: number | null; proxy: Settings['proxy'] };

  let busy = $state<'check' | 'find' | null>(null);
  let sites = $state<SiteCheck[] | null>(null);
  let script = $state(false);
  let ways = $state<Way[] | null>(null);
  // Whoever chose Tor or a proxy gets nothing tried through another program:
  // it could connect directly and give them away.
  const careful = $derived(['tor', 'custom'].includes(app.settings.proxy.mode));
  const wrong = $derived(!!sites?.some((s) => s.problem));

  async function run(what: 'check' | 'find', work: () => Promise<void>) {
    busy = what;
    try {
      await work();
    } catch (e) {
      toast(describeError(e), 'error');
    } finally {
      busy = null;
    }
  }

  const check = () =>
    run('check', async () => {
      ways = null;
      ({ sites, script } = await api.checkConnection());
    });

  function nameOf(port: number): string {
    if (port === 9050) return t('net.tor');
    if (port === 9150) return t('net.torBrowser');
    return t('net.local', { port: String(port) });
  }

  const find = () =>
    run('find', async () => {
      ways = null;
      const found = await api.findProxies();
      const tried = await Promise.all(
        found.map(async (f): Promise<Way> => {
          const proxy: Settings['proxy'] =
            f.port === 9050 ? { mode: 'tor', url: '' } : { mode: 'custom', url: f.url };
          const reached = careful
            ? null
            : (await api.checkConnection(proxy)).sites.filter((s) => !s.problem).length;
          return { ...f, name: nameOf(f.port), reached, proxy };
        }),
      );
      ways = tried.sort((a, b) => (b.reached ?? 0) - (a.reached ?? 0));
    });

  async function use(way: Way) {
    try {
      await updateSettings({ proxy: way.proxy });
    } catch (e) {
      toast(describeError(e), 'error');
      return;
    }
    toast(t('net.used', { name: way.name }), 'success');
    await check();
  }
</script>

<section class="help" aria-label={t('net.title')}>
  <div class="ask">
    <div>
      <strong>{t('net.title')}</strong>
      <span class="muted">{t('net.body')}</span>
    </div>
    <Button icon="network" loading={busy === 'check'} disabled={busy !== null} onclick={check}>
      {busy === 'check' ? t('net.checking') : t('net.check')}
    </Button>
  </div>

  <div aria-live="polite">
    {#if sites}
      <ul transition:slide={{ duration: 320, easing: spring }}>
        {#each sites as s (s.site)}
          <li class:bad={s.problem}>
            <Icon name={s.problem ? 'close' : 'check'} />
            <span class="name">{siteName(s.site)}</span>
            <span class="muted">
              {s.problem ? t(`net.problem.${s.problem}`) : t('net.works', { ms: String(s.ms) })}
            </span>
          </li>
        {/each}
      </ul>
      {#if script}<p class="muted">{t('net.script')}</p>{/if}
      {#if wrong}
        <div class="next">
          <Button
            variant="primary"
            icon="search"
            loading={busy === 'find'}
            disabled={busy !== null}
            onclick={find}
          >
            {t('net.find')}
          </Button>
          {#if busy === 'find'}<span class="muted">{t('net.finding')}</span>{/if}
        </div>
      {:else}
        <p class="good">{t('net.allGood')}</p>
      {/if}
    {/if}

    {#if ways?.length}
      <ul transition:slide={{ duration: 320, easing: spring }}>
        {#each ways as way (way.port)}
          <li class:bad={way.reached === 0}>
            <Icon name={way.reached === 0 ? 'close' : 'check'} />
            <span class="name">{way.name}</span>
            <span class="muted">
              {way.reached === null
                ? t('net.untried')
                : t('net.reaches', {
                    count: String(way.reached),
                    total: String(sites!.length),
                  })}
            </span>
            {#if way.reached !== 0}
              <Button size="sm" disabled={busy !== null} onclick={() => void use(way)}>
                {t('net.use')}
              </Button>
            {/if}
          </li>
        {/each}
      </ul>
    {:else if ways}
      <p class="muted">{t('net.none')}</p>
    {/if}
  </div>
</section>

<style>
  .ask {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px 18px;
  }
  .ask > div {
    flex: 1 1 260px;
    display: grid;
    gap: 3px;
  }
  .ask strong {
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  ul {
    list-style: none;
    margin: 12px 0 0;
    padding: 0;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    min-height: 48px;
  }
  li > :global(.icon) {
    color: var(--success);
  }
  li.bad > :global(.icon) {
    color: var(--danger);
  }
  .name {
    min-width: 110px;
    font-size: var(--fs-lg);
    font-weight: 700;
  }
  li > .muted {
    flex: 1;
  }
  .next {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    margin-top: 10px;
  }
  p {
    margin: 10px 0 0;
  }
  .good {
    color: var(--success);
  }
</style>
