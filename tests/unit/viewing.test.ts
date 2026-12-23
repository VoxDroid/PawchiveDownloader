import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../src/lib/api';
import { swipeOf, swipes, told, type Swipes } from '../../src/ui/actions/swipe';
import { app } from '../../src/ui/state/app.svelte';
import { shell } from '../../src/ui/state/layout.svelte';
import { Viewing } from '../../src/ui/state/viewing.svelte';
import { startEffect } from './effect.svelte';

describe('swipes', () => {
  it('are clearly one way, and far enough', () => {
    expect(swipeOf(-80, 10)).toBe('next');
    expect(swipeOf(80, 10)).toBe('previous');
    expect(swipeOf(10, 120)).toBe('down');
    for (const [dx, dy] of [
      [50, 0],
      [80, 70],
      [0, 80],
      [90, 100],
      [0, -200],
    ] as const)
      expect(swipeOf(dx, dy), `${dx}, ${dy}`).toBeNull();
  });

  it('do what they stand for, if anything', () => {
    const to = { onswipe: vi.fn(), ondown: vi.fn() };
    told('next', to);
    told('previous', to);
    told(null, to);
    expect(to.onswipe.mock.calls).toEqual([[1], [-1]]);
    expect(to.ondown).not.toHaveBeenCalled();
    told('down', to);
    expect(to.ondown).toHaveBeenCalledOnce();
    expect(() => (['next', 'down'] as const).forEach((way) => told(way, {}))).not.toThrow();
  });
});

describe('fingers on a video', () => {
  let node: HTMLElement;
  let to: Required<{ [K in keyof Swipes]: ReturnType<typeof vi.fn> }>;
  let action: ReturnType<typeof swipes>;
  const send = (type: string, id: number, x: number, y: number, pointerType = 'touch') => {
    const e = new MouseEvent(type, { clientX: x, clientY: y });
    node.dispatchEvent(Object.assign(e, { pointerId: id, pointerType }));
  };

  beforeEach(() => {
    node = document.createElement('div');
    node.getBoundingClientRect = () => new DOMRect(0, 0, 400, 800);
    to = { onswipe: vi.fn(), ondown: vi.fn(), ontap: vi.fn() };
    action = swipes(node, to as Swipes);
  });
  const nothing = () => {
    for (const heard of Object.values(to)) expect(heard).not.toHaveBeenCalled();
  };

  it('swipe, tap, and pull it down', () => {
    send('pointerdown', 1, 300, 300);
    send('pointerup', 1, 100, 310);
    expect(to.onswipe).toHaveBeenLastCalledWith(1);
    send('pointerdown', 2, 300, 300);
    send('pointerup', 2, 304, 303);
    expect(to.ontap).toHaveBeenCalledOnce();
    send('pointerdown', 3, 300, 300);
    send('pointerup', 3, 300, 500);
    expect(to.ondown).toHaveBeenCalledOnce();
    // Nobody has to listen for a tap.
    action.update({});
    send('pointerdown', 4, 300, 300);
    send('pointerup', 4, 300, 300);
    expect(to.ontap).toHaveBeenCalledOnce();
  });

  it('are not a mouse, two fingers, the controls, or a touch the system took', () => {
    send('pointerdown', 1, 300, 300, 'mouse');
    send('pointerup', 1, 100, 300, 'mouse');
    send('pointerdown', 1, 300, 300);
    send('pointerdown', 2, 320, 300);
    send('pointerup', 1, 100, 300);
    send('pointerdown', 1, 300, 750);
    send('pointerup', 1, 100, 750);
    send('pointerdown', 1, 300, 300);
    send('pointercancel', 1, 300, 300);
    send('pointerup', 1, 100, 300);
    nothing();
  });

  it('are left alone once it is gone', () => {
    action.destroy();
    send('pointerdown', 1, 300, 300);
    send('pointerup', 1, 100, 300);
    nothing();
  });
});

describe('a viewer', () => {
  let see: (seen: boolean) => void;
  const disconnect = vi.fn();
  let stop: (() => void) | undefined;
  let immersive: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(tell: (all: { isIntersecting: boolean }[]) => void) {
          see = (isIntersecting) => {
            tell([{ isIntersecting }]);
            flushSync();
          };
        }
        observe = vi.fn();
        disconnect = disconnect;
      },
    );
    immersive = vi.spyOn(api, 'setImmersive').mockResolvedValue(undefined);
  });
  afterEach(() => {
    stop?.();
    stop = undefined;
    vi.useRealTimers();
    vi.unstubAllGlobals();
    shell.fullscreen = false;
    app.info = null;
    document.body.replaceChildren();
  });

  const open = (box: HTMLElement | undefined, moves = false) => {
    let view!: Viewing;
    stop = startEffect(() => {
      view = new Viewing(
        () => box,
        () => moves,
      );
    });
    return view;
  };
  const page = () => {
    document.body.innerHTML = '<div><header><button>Close</button></header></div>';
    return document.body.firstElementChild as HTMLElement;
  };
  const wait = (ms: number) => {
    vi.advanceTimersByTime(ms);
    flushSync();
  };
  const onPhone = () => (app.info = { platform: 'android' } as typeof app.info);

  it('keeps its controls in a window', () => {
    const view = open(page());
    see(true);
    wait(10_000);
    expect([view.full, view.bare]).toEqual([false, false]);
    expect(immersive).not.toHaveBeenCalled();
  });

  it('that is closed does nothing', () => {
    shell.fullscreen = true;
    const view = open(undefined);
    wait(10_000);
    expect(view.bare).toBe(false);
  });

  it('shows only the picture in full screen, until the mouse moves', () => {
    shell.fullscreen = true;
    const view = open(page());
    see(true);
    wait(3000);
    expect(view.bare).toBe(true);
    const move = (pointerType: string) => {
      view.onpointermove({ pointerType } as PointerEvent);
      flushSync();
    };
    move('touch');
    expect(view.bare).toBe(true);
    move('mouse');
    expect(view.bare).toBe(false);
    wait(2000);
    move('mouse');
    wait(2000);
    expect(view.bare).toBe(false);
    wait(1000);
    expect(view.bare).toBe(true);
  });

  it('keeps the controls under the keyboard', () => {
    shell.fullscreen = true;
    const box = page();
    const found = vi.spyOn(box, 'querySelector').mockReturnValue(box);
    const view = open(box);
    see(true);
    wait(3000);
    expect(view.bare).toBe(false);
    found.mockReturnValue(null);
    wait(3000);
    expect(view.bare).toBe(true);
  });

  it('has the whole screen of a phone while it is seen', () => {
    onPhone();
    immersive.mockRejectedValueOnce(new Error('no'));
    const view = open(page());
    expect(immersive).not.toHaveBeenCalled();
    see(true);
    expect(immersive).toHaveBeenLastCalledWith(true);
    // A picture's controls go with a tap only.
    wait(10_000);
    expect(view.bare).toBe(false);
    view.toggle();
    expect(view.bare).toBe(true);
    view.toggle();
    expect(view.bare).toBe(false);
    see(false);
    expect(immersive).toHaveBeenLastCalledWith(false);
    see(true);
    stop!();
    stop = undefined;
    expect(immersive).toHaveBeenLastCalledWith(false);
    expect(disconnect).toHaveBeenCalled();
  });

  it('lets the controls of a playing video leave on a phone', () => {
    onPhone();
    const view = open(page(), true);
    see(true);
    wait(3000);
    expect(view.bare).toBe(true);
  });
});
