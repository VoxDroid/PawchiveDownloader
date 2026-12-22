/**
 * Shows an element somewhere else on the page (the link field in the title
 * bar) while it stays part of its component. Without a target it is back
 * where it was written.
 */
export function portal(node: HTMLElement, target: HTMLElement | null) {
  const place = document.createComment('');
  node.before(place);
  const move = (to: HTMLElement | null) => {
    if (to) to.append(node);
    else place.after(node);
  };
  move(target);
  return {
    update: move,
    destroy() {
      place.remove();
      node.remove();
    },
  };
}
