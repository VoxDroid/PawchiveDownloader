import type { AddonInfo } from './types';

/**
 * What the Add-ons part of Settings says and offers for an add-on, from where
 * it stands. No page code here, so every state is tested on its own.
 */

export type AddonAct =
  | 'get'
  | 'again'
  | 'pause'
  | 'resume'
  | 'workPause'
  | 'workResume'
  | 'workRetry'
  | 'retry'
  | 'newer'
  | 'stop'
  | 'remove';

export interface AddonView {
  /** What is going on, one sentence a line. */
  lines: string[];
  /** The first line tells of something wrong. */
  warn: boolean;
  bar: { value: number; indeterminate: boolean; muted: boolean; label: string } | null;
  /** The button that stays in its place while its words change. */
  main: AddonAct | null;
  others: AddonAct[];
  /** Whether it can be switched off and on. */
  switches: boolean;
  /** For screen readers: the state without its numbers, said when it changes. */
  spoken: string;
}

type Params = Record<string, string | number>;

export function addonView(
  info: AddonInfo,
  say: (key: string, params?: Params) => string,
  bytes: (n: number) => string,
): AddonView {
  const own = (key: string, params?: Params) => say(`addons.${info.id}.${key}`, params);
  const view: AddonView = {
    lines: [],
    warn: false,
    bar: null,
    main: null,
    others: [],
    switches: info.kept && info.state !== 'removing',
    spoken: '',
  };
  const remove: AddonAct[] = info.installed > 0 ? ['remove'] : [];
  /** Until it is here, leaving a download is stopping it. */
  const leave: AddonAct = info.kept ? 'remove' : 'stop';
  const line = (words: string, warn = false) => {
    view.lines = [words];
    view.spoken = words;
    view.warn = warn;
  };
  const bar = (done: number, total: number, muted: boolean, label: string) => {
    view.bar = { value: total ? done / total : 0, indeterminate: false, muted, label };
  };
  const busy = (label: string) => {
    view.bar = { value: 0, indeterminate: true, muted: false, label };
  };
  const download = () => say('addons.downloadProgress', { name: own('name') });

  switch (info.state) {
    case 'notHere':
      line(say('addons.notHere'));
      view.others = remove;
      break;
    case 'absent':
      if (info.kept) line(say('addons.notThereYet'));
      view.main = 'get';
      view.others = remove;
      break;
    case 'fetching': {
      const { done, total, offline } = info;
      line(say('addons.downloading', { done: bytes(done), total: bytes(total) }));
      view.spoken = say('addons.spoken.downloading');
      if (offline) line(say('addons.offline'));
      bar(done, total, offline, download());
      view.main = 'pause';
      view.others = [leave];
      break;
    }
    case 'paused': {
      const { done, total, why } = info;
      if (why) line(say(`addons.why.${why}`), true);
      else {
        line(say('addons.paused', { done: bytes(done), total: bytes(total) }));
        view.spoken = say('addons.spoken.paused');
      }
      bar(done, total, true, download());
      view.main = 'resume';
      view.others = why === 'gone' ? ['newer', leave] : [leave];
      break;
    }
    case 'checking':
      line(say('addons.checking'));
      busy(download());
      view.others = [leave];
      break;
    case 'updateThere':
      line(say('addons.getAgain'));
      view.main = 'again';
      view.others = remove;
      break;
    case 'damaged':
      line(say(`addons.damage.${info.why}`), true);
      view.main = 'again';
      view.others = remove;
      break;
    case 'removing':
      if (info.stuck) {
        line(say('addons.stuck'), true);
        view.main = 'retry';
      } else {
        line(say('addons.removing'));
        busy(say('addons.removing'));
      }
      break;
    case 'ready': {
      view.others = remove;
      const { work } = info;
      const label = own('progressLabel');
      if (!info.on) line(own('off'));
      else if (!work) {
        line(own('looking'));
        busy(label);
        view.main = 'workPause';
      } else if (work.waiting === 'trouble') {
        line(own('trouble'), true);
        view.main = 'workRetry';
      } else if (work.total === 0 && work.waiting) {
        // Before the pictures were counted.
        const paused = work.waiting === 'paused';
        line(paused ? say('addons.spoken.paused') : own(`wait.${work.waiting}`));
        view.main = paused ? 'workResume' : 'workPause';
      } else if (work.total === 0) line(own('none'));
      else {
        const { done, total, waiting } = work;
        const so = { done, count: total };
        if (waiting === 'paused') {
          line(own('paused', so));
          view.spoken = say('addons.spoken.paused');
          bar(done, total, true, label);
          view.main = 'workResume';
        } else if (done >= total) {
          line(own('all', { count: total }));
          view.spoken = own('done');
        } else {
          if (waiting) {
            line(own(`wait.${waiting}`));
            view.lines.push(own('progress', so));
          } else {
            line(own('progress', so));
            view.spoken = own('working');
          }
          bar(done, total, waiting !== null, label);
          view.main = 'workPause';
        }
        if (work.failed > 0) view.lines.push(own('failed', { count: work.failed }));
      }
      break;
    }
  }
  return view;
}

/** What has to be asked before a button does it, if anything. */
export function confirmFor(info: AddonInfo, act: AddonAct): 'remove' | 'stop' | null {
  if (act === 'remove') return info.kept ? 'remove' : null;
  if (act !== 'stop') return null;
  // Nothing fetched yet, nothing to lose.
  return (info.state === 'fetching' || info.state === 'paused') && info.done === 0 ? null : 'stop';
}
