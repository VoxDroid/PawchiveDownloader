import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { addonView, confirmFor, type AddonAct } from '../../src/lib/addons';
import type { AddonInfo, AddonState, AddonWork } from '../../src/lib/types';

const info = (state: AddonState, more: Partial<AddonInfo> = {}): AddonInfo =>
  ({
    id: 'ai-tags',
    version: 1,
    download: 0,
    installed: 0,
    license: 'Apache-2.0',
    source: 'huggingface.co',
    on: false,
    kept: false,
    work: null,
    ...state,
    ...more,
  }) as AddonInfo;

/** Says the key and what goes into it, so each state can be told apart. */
const say = (key: string, params?: Record<string, string | number>) =>
  params
    ? `${key.replace('addons.', '')} ${Object.values(params).join(' ')}`
    : key.replace('addons.', '');
const view = (i: AddonInfo) => addonView(i, say, (n) => `${n}B`);
const kept = { kept: true, installed: 5, on: true };
const ready = (work: Partial<AddonWork> | null, on = true) =>
  info(
    { state: 'ready' },
    { ...kept, on, work: work && { done: 0, total: 0, failed: 0, waiting: null, ...work } },
  );

describe('what an add-on says and offers', () => {
  it('offers Get when it is not there, and says when tags are kept', () => {
    expect(view(info({ state: 'absent' }))).toMatchObject({
      lines: [],
      main: 'get',
      others: [],
      switches: false,
      bar: null,
      spoken: '',
    });
    // Leftovers of a download.
    expect(view(info({ state: 'absent' }, { installed: 3 })).others).toEqual(['remove']);
    expect(view(info({ state: 'absent' }, kept))).toMatchObject({
      lines: ['notThereYet'],
      main: 'get',
      others: ['remove'],
      switches: true,
    });
  });

  it('offers nothing but Remove where it cannot run', () => {
    expect(view(info({ state: 'notHere' }))).toMatchObject({ lines: ['notHere'], others: [] });
    expect(view(info({ state: 'notHere' }, kept))).toMatchObject({
      main: null,
      others: ['remove'],
      switches: true,
    });
  });

  it('shows a download as it goes, to pause or to stop', () => {
    const fetching = info({ state: 'fetching', done: 1, total: 4, offline: false });
    expect(view(fetching)).toMatchObject({
      lines: ['downloading 1B 4B'],
      spoken: 'spoken.downloading',
      main: 'pause',
      others: ['stop'],
      bar: { value: 0.25, muted: false, indeterminate: false },
    });
    const offline = info({ state: 'fetching', done: 1, total: 4, offline: true }, kept);
    expect(view(offline)).toMatchObject({
      lines: ['offline'],
      spoken: 'offline',
      others: ['remove'],
      bar: { muted: true },
    });
  });

  it('says why a download stopped', () => {
    const paused = (why: 'full' | 'cannotWrite' | 'network' | 'checksum' | 'gone' | null) =>
      view(info({ state: 'paused', done: 2, total: 0, why }));
    expect(paused(null)).toMatchObject({
      lines: ['paused 2B 0B'],
      spoken: 'spoken.paused',
      warn: false,
      main: 'resume',
      others: ['stop'],
      bar: { value: 0, muted: true },
    });
    for (const why of ['full', 'cannotWrite', 'network', 'checksum'] as const) {
      expect(paused(why)).toMatchObject({ lines: [`why.${why}`], warn: true, others: ['stop'] });
    }
    expect(paused('gone').others).toEqual(['newer', 'stop']);
  });

  it('checks, repairs, renews and removes', () => {
    expect(view(info({ state: 'checking' }))).toMatchObject({
      lines: ['checking'],
      main: null,
      others: ['stop'],
      bar: { indeterminate: true },
    });
    expect(view(info({ state: 'updateThere' }, kept))).toMatchObject({
      lines: ['getAgain'],
      main: 'again',
      others: ['remove'],
    });
    for (const why of ['files', 'missing'] as const) {
      expect(view(info({ state: 'damaged', why }, kept))).toMatchObject({
        lines: [`damage.${why}`],
        warn: true,
        main: 'again',
        others: ['remove'],
      });
    }
    expect(view(info({ state: 'removing', stuck: false }, kept))).toMatchObject({
      lines: ['removing'],
      main: null,
      others: [],
      switches: false,
      bar: { indeterminate: true },
    });
    expect(view(info({ state: 'removing', stuck: true }, kept))).toMatchObject({
      lines: ['stuck'],
      warn: true,
      main: 'retry',
      others: [],
      bar: null,
    });
  });

  it('tells how far the pictures are', () => {
    expect(view(ready({ total: 9 }, false))).toMatchObject({
      lines: ['ai-tags.off'],
      main: null,
      others: ['remove'],
      switches: true,
      bar: null,
    });
    expect(view(ready(null))).toMatchObject({
      lines: ['ai-tags.looking'],
      main: 'workPause',
      bar: { indeterminate: true },
    });
    expect(view(ready({}))).toMatchObject({ lines: ['ai-tags.none'], main: null, bar: null });
    expect(view(ready({ done: 1, total: 4 }))).toMatchObject({
      lines: ['ai-tags.progress 1 4'],
      spoken: 'ai-tags.working',
      main: 'workPause',
      bar: { value: 0.25, muted: false },
    });
    expect(view(ready({ done: 1, total: 4, waiting: 'paused' }))).toMatchObject({
      lines: ['ai-tags.paused 1 4'],
      spoken: 'spoken.paused',
      main: 'workResume',
      bar: { muted: true },
    });
    // Paused before anything was counted, and in trouble at any time.
    expect(view(ready({ waiting: 'paused' }))).toMatchObject({
      lines: ['spoken.paused'],
      spoken: 'spoken.paused',
      main: 'workResume',
      bar: null,
    });
    expect(view(ready({ waiting: 'busy' }))).toMatchObject({
      lines: ['ai-tags.wait.busy'],
      main: 'workPause',
      bar: null,
    });
    for (const done of [0, 1]) {
      expect(view(ready({ done, total: done * 4, waiting: 'trouble' }))).toMatchObject({
        lines: ['ai-tags.trouble'],
        spoken: 'ai-tags.trouble',
        warn: true,
        main: 'workRetry',
        others: ['remove'],
        bar: null,
      });
    }
    for (const waiting of ['downloads', 'battery', 'busy'] as const) {
      expect(view(ready({ done: 1, total: 4, waiting }))).toMatchObject({
        lines: [`ai-tags.wait.${waiting}`, 'ai-tags.progress 1 4'],
        spoken: `ai-tags.wait.${waiting}`,
        main: 'workPause',
        bar: { muted: true },
      });
    }
    expect(view(ready({ done: 4, total: 4, failed: 2 }))).toMatchObject({
      lines: ['ai-tags.all 4', 'ai-tags.failed 2'],
      spoken: 'ai-tags.done',
      main: null,
      bar: null,
    });
  });

  it('asks before it deletes what is worth something', () => {
    const fetching = (done: number) => info({ state: 'fetching', done, total: 4, offline: false });
    const ask = (i: AddonInfo, act: AddonAct) => confirmFor(i, act);
    expect(ask(info({ state: 'ready' }, kept), 'remove')).toBe('remove');
    expect(ask(info({ state: 'absent' }, { installed: 3 }), 'remove')).toBeNull();
    expect(ask(fetching(1), 'stop')).toBe('stop');
    expect(ask(fetching(0), 'stop')).toBeNull();
    expect(ask(info({ state: 'paused', done: 0, total: 4, why: null }), 'stop')).toBeNull();
    expect(ask(info({ state: 'checking' }), 'stop')).toBe('stop');
    expect(ask(fetching(1), 'pause')).toBeNull();
  });
});

describe('the add-ons as the page knows them', () => {
  const calls: string[] = [];
  let listed: AddonInfo[] = [];
  let send: (list: AddonInfo[]) => void = () => undefined;
  let fail: string | null = null;
  /** Sent while the list is still being read. */
  let early: AddonInfo[] | null = null;

  beforeEach(() => {
    vi.resetModules();
    calls.length = 0;
    fail = null;
    early = null;
    listed = [info({ state: 'ready' }, kept)];
  });
  afterEach(() => vi.restoreAllMocks());

  async function load() {
    const api = await import('../../src/lib/api');
    api.setBackend({
      invoke: async (command) => {
        calls.push(command);
        if (fail) throw fail;
        if (early) send(early);
        return listed as never;
      },
      listen: async (_event, handler) => {
        send = handler as typeof send;
        return () => undefined;
      },
    });
    const app = await import('../../src/ui/state/app.svelte');
    return { app, state: await import('../../src/ui/state/addons.svelte') };
  }

  it('are read once, and follow what is sent', async () => {
    const { state } = await load();
    await state.startAddons();
    await state.startAddons();
    expect(calls).toEqual(['addons_list']);
    expect(state.addons.list).toEqual(listed);
    send([]);
    expect(state.addons.list).toEqual([]);
  });

  it('keep what was sent while the list was on its way', async () => {
    const { state } = await load();
    early = [];
    await state.startAddons();
    expect(state.addons.list).toEqual([]);
  });

  it('stay empty when they cannot be read', async () => {
    const { state } = await load();
    fail = 'boom';
    await state.startAddons();
    expect(state.addons.list).toEqual([]);
  });

  it('show their tags while on and kept, on computers only', async () => {
    const { app, state } = await load();
    const shown = (i: AddonInfo) => {
      state.addons.list = [i];
      return state.tagsShown();
    };
    expect(shown(info({ state: 'ready' }, kept))).toBe(true);
    expect(shown(info({ state: 'damaged', why: 'files' }, kept))).toBe(true);
    expect(shown(info({ state: 'updateThere' }, kept))).toBe(true);
    expect(shown(info({ state: 'ready' }, { ...kept, on: false }))).toBe(false);
    expect(shown(info({ state: 'absent' }, { on: true }))).toBe(false);
    expect(shown(info({ state: 'removing', stuck: true }, kept))).toBe(false);
    expect(shown({ ...info({ state: 'ready' }, kept), id: 'other' })).toBe(false);
    app.app.info = { platform: 'android' } as never;
    expect(shown(info({ state: 'ready' }, kept))).toBe(false);
  });

  it('switch at once, and back when the core says no', async () => {
    const { state } = await load();
    const other = { ...info({ state: 'absent' }), id: 'other' };
    state.addons.list = [info({ state: 'ready' }, kept), other];
    await state.setAddonOn('ai-tags', false);
    expect(state.addons.list.map((a) => a.on)).toEqual([false, false]);
    fail = 'busy';
    await expect(state.setAddonOn('ai-tags', true)).rejects.toBe('busy');
    expect(state.addons.list.map((a) => a.on)).toEqual([false, false]);
  });

  it('say in plain words why a button did not work', async () => {
    const { state } = await load();
    expect(state.addonError('unknown-addon')).toBe('The app does not know this add-on.');
    expect(state.addonError('not-supported')).toBe('Not available on this system.');
    expect(state.addonError('busy')).toBe('It is still being removed. Try again in a moment.');
    expect(state.addonError('remove-failed')).toContain('Some files are still in use.');
    expect(state.addonError(new Error('demo-only'))).toContain('demo');
    expect(state.addonError('something else')).toBe('something else');
  });

  it('are asked for by their id', async () => {
    const asked: unknown[] = [];
    const { api, setBackend } = await import('../../src/lib/api');
    setBackend({
      invoke: async (command, args) => {
        asked.push([command, args]);
        return undefined as never;
      },
      listen: async () => () => undefined,
    });
    await api.addonsList();
    await api.addonGet('ai-tags');
    await api.addonPause('ai-tags');
    await api.addonSetOn('ai-tags', true);
    await api.addonRemove('ai-tags');
    await api.addonWorkPause('ai-tags', false);
    await api.aiTags(['a']);
    await api.librarySearch('x', { x: ['rain'] });
    await api.libraryFoundIn('x', ['p'], ['rain']);
    expect(asked).toEqual([
      ['addons_list', undefined],
      ['addon_get', { id: 'ai-tags' }],
      ['addon_pause', { id: 'ai-tags' }],
      ['addon_set_on', { id: 'ai-tags', on: true }],
      ['addon_remove', { id: 'ai-tags' }],
      ['addon_work_pause', { id: 'ai-tags', paused: false }],
      ['ai_tags', { ids: ['a'] }],
      ['library_search', { query: 'x', tags: { x: ['rain'] } }],
      ['library_found_in', { query: 'x', posts: ['p'], tags: ['rain'] }],
    ]);
  });
});
