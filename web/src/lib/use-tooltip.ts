// The state of one tooltip: who it is about and which element it points at.
import { useCallback, useState, type FocusEvent, type PointerEvent } from "react";

interface Open<T> {
  id: number;
  anchor: Element;
  item: T;
}

export interface Tooltip<T> {
  open: Open<T> | null;
  /** Handlers for one anchor: `<button {...tip.bind(id)} />`. */
  bind: (item: T) => {
    onPointerEnter: (e: PointerEvent) => void;
    onPointerLeave: () => void;
    onFocus: (e: FocusEvent) => void;
    onBlur: () => void;
  };
  /** For delegation. On focus, call it only for a `:focus-visible` element. */
  show: (anchor: Element, item: T) => void;
  hide: () => void;
}

// One tooltip in the whole app, whoever owns it.
let hideCurrent: (() => void) | null = null;
let touch = false;
let opened = 0;
if (typeof window !== "undefined") {
  const note = (e: globalThis.PointerEvent) => (touch = e.pointerType === "touch");
  window.addEventListener("pointerover", note, true);
  window.addEventListener("pointerdown", note, true);
}

export function useTooltip<T>(): Tooltip<T> {
  const [open, setOpen] = useState<Open<T> | null>(null);
  const hide = useCallback(() => setOpen(null), []);
  const show = useCallback(
    (anchor: Element, item: T) => {
      if (touch && !anchor.matches(":focus-visible")) return;
      if (hideCurrent !== hide) hideCurrent?.();
      hideCurrent = hide;
      setOpen({ id: ++opened, anchor, item });
    },
    [hide],
  );
  const bind = (item: T) => ({
    onPointerEnter: (e: PointerEvent) => {
      if (e.pointerType !== "touch") show(e.currentTarget, item);
    },
    onPointerLeave: hide,
    onFocus: (e: FocusEvent) => {
      if (e.currentTarget.matches(":focus-visible")) show(e.currentTarget, item);
    },
    onBlur: hide,
  });
  return { open, bind, show, hide };
}
