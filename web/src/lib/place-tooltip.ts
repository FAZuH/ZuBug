// Where a tooltip goes: above its anchor and centred, below when there is no
// room, never closer than the margin to the window's edges, on whole pixels.

const GAP = 6;
const MARGIN = 8;

interface Size {
  width: number;
  height: number;
}

interface Anchor extends Size {
  left: number;
  top: number;
}

/** A value inside [MARGIN, end - MARGIN - length]; MARGIN when it cannot fit. */
function within(value: number, length: number, end: number): number {
  return Math.max(MARGIN, Math.min(value, Math.floor(end - MARGIN - length)));
}

export function placeTooltip(anchor: Anchor, tip: Size, view: Size): { left: number; top: number } {
  const left = within(Math.round(anchor.left + anchor.width / 2 - tip.width / 2), tip.width, view.width);
  const above = Math.floor(anchor.top - GAP - tip.height);
  const below = Math.ceil(anchor.top + anchor.height + GAP);
  const roomAbove = anchor.top;
  const roomBelow = view.height - anchor.top - anchor.height;
  let top = above;
  if (above < MARGIN) top = below + tip.height <= view.height - MARGIN || roomBelow > roomAbove ? below : above;
  return { left, top: within(top, tip.height, view.height) };
}
