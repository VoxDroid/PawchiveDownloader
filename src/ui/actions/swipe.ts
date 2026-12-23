/** What a finger may do on a picture that is not zoomed, or on a video. */
export interface Swipes {
  /** Across: 1 for the next one, -1 for the one before. */
  onswipe?: ((direction: 1 | -1) => void) | undefined;
  /** Down, as to put it away. */
  ondown?: (() => void) | undefined;
  /** A tap, once it is clear that it is not the first of two. */
  ontap?: (() => void) | undefined;
}

/** Two taps within this time are a double tap. */
export const TAP_MS = 260;

/** Clearly one way, and far enough to be meant. */
export function swipeOf(dx: number, dy: number): 'next' | 'previous' | 'down' | null {
  if (Math.abs(dx) > 60 && Math.abs(dx) > 1.5 * Math.abs(dy)) return dx < 0 ? 'next' : 'previous';
  if (dy > 90 && dy > 1.5 * Math.abs(dx)) return 'down';
  return null;
}

export function told(way: ReturnType<typeof swipeOf>, to: Swipes): void {
  if (way === 'down') to.ondown?.();
  else if (way) to.onswipe?.(way === 'next' ? 1 : -1);
}

/** The controls the system draws at the bottom of a video keep their touches. */
const VIDEO_CONTROLS = 110;

/** Swipes and taps on a video. */
export function swipes(node: HTMLElement, to: Swipes) {
  let from: { id: number; x: number; y: number } | null = null;
  const down = (e: PointerEvent) => {
    const free = e.clientY < node.getBoundingClientRect().bottom - VIDEO_CONTROLS;
    // A second finger is no swipe.
    from =
      e.pointerType === 'touch' && !from && free
        ? { id: e.pointerId, x: e.clientX, y: e.clientY }
        : null;
  };
  const up = (e: PointerEvent) => {
    if (from?.id !== e.pointerId) return;
    const dx = e.clientX - from.x;
    const dy = e.clientY - from.y;
    from = null;
    if (Math.hypot(dx, dy) < 10) to.ontap?.();
    else told(swipeOf(dx, dy), to);
  };
  const cancel = () => (from = null);
  node.addEventListener('pointerdown', down);
  node.addEventListener('pointerup', up);
  node.addEventListener('pointercancel', cancel);
  return {
    update: (next: Swipes) => (to = next),
    destroy() {
      node.removeEventListener('pointerdown', down);
      node.removeEventListener('pointerup', up);
      node.removeEventListener('pointercancel', cancel);
    },
  };
}
