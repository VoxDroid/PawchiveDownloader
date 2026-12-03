let layers = 0;
/** Settles once the last entry taken back is gone (history.back is async). */
let settled: Promise<void> = Promise.resolve();

function takeBack() {
  settled = new Promise((resolve) => addEventListener('popstate', () => resolve(), { once: true }));
  history.back();
}

/**
 * Lets Back close an open dialog or viewer instead of leaving the page under
 * it: Android's Back button goes back in the page's history, so while the
 * layer is open it has a history entry of its own. Call when the layer opens; the returned function, called when it
 * closes, takes the entry back unless Back already did.
 */
export function closeOnBack(close: () => void): () => void {
  const layer = ++layers;
  const ours = () => (history.state as { layer?: number } | null)?.layer === layer;
  let closed = false;
  let pushed = false;
  let gone = false;
  const onpopstate = () => {
    if (gone || ours()) return;
    // Back left this layer's entry. A layer opened on top of this one has
    // an entry of its own, so this only happens to the top one.
    gone = true;
    close();
  };
  // After an entry still being taken back, or it would go back from ours.
  void settled.then(() => {
    if (closed) return;
    history.pushState({ layer }, '', location.hash);
    pushed = true;
    addEventListener('popstate', onpopstate);
  });
  return () => {
    closed = true;
    if (!pushed) return;
    removeEventListener('popstate', onpopstate);
    // Closed by its own buttons: the entry goes, so the next Back leaves
    // the page. A page opened from the layer put its own entry on top; that
    // one stays.
    if (!gone && ours()) takeBack();
  };
}
