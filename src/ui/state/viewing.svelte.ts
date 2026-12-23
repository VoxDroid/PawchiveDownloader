import { api } from '../../lib/api';
import { isAndroid } from './app.svelte';
import { shell } from './layout.svelte';

/** The controls over a playing video, or a computer's full screen, stay this long. */
const IDLE_MS = 2800;

/**
 * A viewer that has the whole screen, as a phone's gallery does: the picture
 * fills it, the controls lie over the picture and go away. On a phone every
 * viewer is one, without the system's bars; on a computer it is with F.
 */
export class Viewing {
  readonly full = $derived(isAndroid() || shell.fullscreen);
  #controls = $state(true);
  /** Only the picture. */
  readonly bare = $derived(this.full && !this.#controls);
  /** On the screen: Browse keeps the pages behind the one on show. */
  #seen = $state(false);
  /** Counts every sign of life, so the wait starts again. */
  #signs = $state(0);

  /**
   * `box` is the viewer while it is open. `moves`: something plays, so the
   * controls leave by themselves.
   */
  constructor(box: () => HTMLElement | undefined, moves: () => boolean) {
    $effect(() => {
      const el = box();
      if (!el) return;
      const io = new IntersectionObserver((all) => (this.#seen = all.at(-1)!.isIntersecting));
      io.observe(el);
      return () => {
        io.disconnect();
        this.#seen = false;
      };
    });
    $effect(() => {
      if (!this.#seen) return;
      this.#controls = true;
      if (!isAndroid()) return;
      const take = (on: boolean) => void api.setImmersive(on).catch(() => undefined);
      take(true);
      return () => take(false);
    });
    $effect(() => {
      void this.#signs;
      if (!this.#seen || !this.full || !this.#controls || (isAndroid() && !moves())) return;
      const timer = setTimeout(() => {
        // Not from under the keyboard.
        if (
          box()?.querySelector(
            ':is(header, .under, .nav):focus-within :focus-visible, .nav:focus-visible',
          )
        )
          this.wake();
        else this.#controls = false;
      }, IDLE_MS);
      return () => clearTimeout(timer);
    });
  }

  /** The controls come back, and stay a while. */
  wake = (): void => {
    this.#controls = true;
    this.#signs += 1;
  };

  /** A tap on the picture. */
  toggle = (): void => {
    this.#controls = !this.#controls;
  };

  /** A mouse that moves brings them back; a finger taps. */
  onpointermove = (e: PointerEvent): void => {
    if (e.pointerType === 'mouse') this.wake();
  };
}
