import { useLayoutEffect, useState } from "react";

function contentWidth(element: HTMLElement): number {
  const style = getComputedStyle(element);
  return Math.floor(element.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight));
}

/**
 * The content width of an element in whole px, known before the first paint.
 * 0 until the element has had a width. A later 0 keeps the last width: a
 * hidden element shows nothing anyway, and full-page captures report it.
 */
export function useWidth<T extends HTMLElement = HTMLDivElement>(): [(element: T | null) => void, number] {
  const [element, setElement] = useState<T | null>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    if (!element) return;
    const read = () => {
      const next = contentWidth(element);
      if (next > 0) setWidth(next);
    };
    read();
    const observer = new ResizeObserver(read);
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return [setElement, width];
}
