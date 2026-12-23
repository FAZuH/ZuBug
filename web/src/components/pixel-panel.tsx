import { forwardRef, type CSSProperties, type HTMLAttributes } from "react";

import type { AgentStateId } from "@/lib/agent-machine";
import { cn } from "@/lib/utils";

interface PixelPanelProps extends HTMLAttributes<HTMLElement> {
  as?: "div" | "section" | "li";
  /** Tint fill and border with this state's colour. */
  tint?: AgentStateId;
}

/**
 * A box with stair-stepped corners at any size (the shape is in index.css).
 * Set --panel-fill or --panel-border to override the colours.
 */
export const PixelPanel = forwardRef<HTMLElement, PixelPanelProps>(function PixelPanel(
  { as = "div", tint, className, style, ...rest },
  ref,
) {
  const Tag = as as "div";
  const colors = tint
    ? ({
        "--panel-fill": `color-mix(in oklab, var(--state-${tint}) 9%, #0f0f12)`,
        "--panel-border": `color-mix(in oklab, var(--state-${tint}) 60%, #27272a)`,
      } as CSSProperties)
    : undefined;
  return (
    <Tag
      ref={ref as React.Ref<HTMLDivElement>}
      className={cn("pixel-panel", className)}
      style={{ ...colors, ...style }}
      {...rest}
    />
  );
});
