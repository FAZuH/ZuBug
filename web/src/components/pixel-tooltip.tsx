import { useCallback, useEffect, useLayoutEffect, useRef, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { placeTooltip } from "@/lib/place-tooltip";
import type { Tooltip } from "@/lib/use-tooltip";

export { useTooltip, type Tooltip } from "@/lib/use-tooltip";

function Box({ anchor, hide, children }: { anchor: Element; hide: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const placed = useRef(false);
  const step = snap(2, useDevicePixelRatio()) + "px";

  const place = useCallback(() => {
    const box = ref.current;
    if (!box) return;
    const page = document.documentElement;
    const at = placeTooltip(anchor.getBoundingClientRect(), box.getBoundingClientRect(), {
      width: page.clientWidth,
      height: page.clientHeight,
    });
    box.style.left = at.left + "px";
    box.style.top = at.top + "px";
    box.style.visibility = "visible";
    placed.current = true;
  }, [anchor]);

  // The content may change while open: live data has new numbers.
  useLayoutEffect(() => {
    if (placed.current) place();
  });

  useEffect(() => {
    const escape = (e: KeyboardEvent) => e.key === "Escape" && hide();
    const gone = new MutationObserver(() => !anchor.isConnected && hide());
    // A frame later: focusing an anchor out of view scrolls to it first.
    const frame = requestAnimationFrame(() => {
      if (!anchor.isConnected) return hide();
      place();
      window.addEventListener("scroll", hide, true);
    });
    window.addEventListener("resize", hide);
    window.addEventListener("keydown", escape, true);
    gone.observe(document.body, { childList: true, subtree: true });
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("resize", hide);
      window.removeEventListener("keydown", escape, true);
      gone.disconnect();
    };
  }, [anchor, hide, place]);

  return createPortal(
    <div
      ref={ref}
      aria-hidden="true"
      className="pixel-panel pixel-tooltip pointer-events-none fixed z-50 w-max px-2.5 py-1.5 text-[13px] leading-[18px] [overflow-wrap:anywhere]"
      style={{ left: 0, top: 0, visibility: "hidden", "--panel-step": step } as CSSProperties}
    >
      {children}
    </div>,
    document.body,
  );
}

/** Repeats what the anchor's accessible name already says, so it is hidden from it. */
export function PixelTooltip<T>({ tip, children }: { tip: Tooltip<T>; children: (item: T) => ReactNode }) {
  if (!tip.open) return null;
  const content = children(tip.open.item);
  if (content === null || content === undefined || content === false) return null;
  return (
    <Box key={tip.open.id} anchor={tip.open.anchor} hide={tip.hide}>
      {content}
    </Box>
  );
}
