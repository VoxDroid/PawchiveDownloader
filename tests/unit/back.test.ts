import { describe, expect, it, vi } from 'vitest';
import { closeOnBack } from '../../src/ui/state/back';

const tick = () => new Promise((resolve) => setTimeout(resolve, 20));
const layer = () => (history.state as { layer?: number } | null)?.layer;
/** Back takes as long as it takes, more on a busy computer. */
const until = (check: () => void) => vi.waitFor(check, 5000);

describe('closeOnBack', () => {
  it('closes the open layer on Back and leaves the page alone', async () => {
    const start = history.length;
    const close = vi.fn();
    const release = closeOnBack(close);
    await until(() => expect(layer()).toBeDefined());
    expect(history.length).toBe(start + 1);

    history.back();
    await until(() => expect(close).toHaveBeenCalledOnce());
    expect(layer()).toBeUndefined();
    // Closing after Back takes nothing more back.
    release();
    await tick();
    expect(layer()).toBeUndefined();
  });

  it('takes its entry back when closed by its own buttons', async () => {
    const close = vi.fn();
    const release = closeOnBack(close);
    await until(() => expect(layer()).toBeDefined());

    release();
    await until(() => expect(layer()).toBeUndefined());
    expect(close).not.toHaveBeenCalled();
  });

  it('closes only the top layer when two are open', async () => {
    const below = vi.fn();
    const top = vi.fn();
    const releaseBelow = closeOnBack(below);
    await until(() => expect(layer()).toBeDefined());
    const bottom = layer();
    const releaseTop = closeOnBack(top);
    await until(() => expect(layer()).not.toBe(bottom));

    history.back();
    await until(() => expect(top).toHaveBeenCalledOnce());
    expect(below).not.toHaveBeenCalled();
    releaseTop();
    releaseBelow();
    await until(() => expect(layer()).toBeUndefined());
  });

  it('opens a new layer only after the entry of the last one is gone', async () => {
    const first = vi.fn();
    const second = vi.fn();
    const releaseFirst = closeOnBack(first);
    await until(() => expect(layer()).toBeDefined());
    const old = layer();
    // Closed and another opened at once, as when one dialog leads to the next.
    releaseFirst();
    const releaseSecond = closeOnBack(second);
    await until(() => {
      expect(layer()).toBeDefined();
      expect(layer()).not.toBe(old);
    });
    expect(second).not.toHaveBeenCalled();

    history.back();
    await until(() => expect(second).toHaveBeenCalledOnce());
    expect(first).not.toHaveBeenCalled();
    releaseSecond();
  });
});
