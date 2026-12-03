import { describe, expect, it, vi } from 'vitest';
import { closeOnBack } from '../../src/ui/state/back';

const tick = () => new Promise((resolve) => setTimeout(resolve, 20));
const layer = () => (history.state as { layer?: number } | null)?.layer;

describe('closeOnBack', () => {
  it('closes the open layer on Back and leaves the page alone', async () => {
    const start = history.length;
    const close = vi.fn();
    const release = closeOnBack(close);
    await tick();
    expect(history.length).toBe(start + 1);
    expect(layer()).toBeDefined();

    history.back();
    await tick();
    expect(close).toHaveBeenCalledOnce();
    expect(layer()).toBeUndefined();
    // Closing after Back takes nothing more back.
    release();
    await tick();
    expect(layer()).toBeUndefined();
  });

  it('takes its entry back when closed by its own buttons', async () => {
    const close = vi.fn();
    const release = closeOnBack(close);
    await tick();
    const opened = layer();
    expect(opened).toBeDefined();

    release();
    await tick();
    expect(layer()).toBeUndefined();
    expect(close).not.toHaveBeenCalled();
  });

  it('closes only the top layer when two are open', async () => {
    const below = vi.fn();
    const top = vi.fn();
    const releaseBelow = closeOnBack(below);
    await tick();
    const releaseTop = closeOnBack(top);
    await tick();

    history.back();
    await tick();
    expect(top).toHaveBeenCalledOnce();
    expect(below).not.toHaveBeenCalled();
    releaseTop();
    releaseBelow();
    await tick();
    expect(layer()).toBeUndefined();
  });

  it('opens a new layer only after the entry of the last one is gone', async () => {
    const first = vi.fn();
    const second = vi.fn();
    const releaseFirst = closeOnBack(first);
    await tick();
    // Closed and another opened at once, as when one dialog leads to the next.
    releaseFirst();
    const releaseSecond = closeOnBack(second);
    await tick();
    expect(second).not.toHaveBeenCalled();
    expect(layer()).toBeDefined();

    history.back();
    await tick();
    expect(second).toHaveBeenCalledOnce();
    expect(first).not.toHaveBeenCalled();
    releaseSecond();
  });
});
