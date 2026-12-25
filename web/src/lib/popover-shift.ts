// A popover opens at its button's left edge. On a phone that can push it past the
// right edge of the window, which makes the whole page scroll sideways.

const MARGIN = 8;

/** How far to move it (0 or negative) so it stays inside the window. */
export function popoverShift(left: number, width: number, view: number): number {
  const over = left + width - (view - MARGIN);
  return over > 0 ? -Math.min(over, left - MARGIN) : 0;
}
