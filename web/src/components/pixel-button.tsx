import { forwardRef, type ButtonHTMLAttributes, type CSSProperties, type ReactNode } from "react";

import { PixelIcon, type IconName } from "@/components/pixel-icon";
import type { AgentStateId } from "@/lib/agent-machine";
import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { cn } from "@/lib/utils";

// 9 device px beside 13px text is too small at 125%: 12 draws 18 there.
const ICON = 12;

export interface PixelButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  icon?: IconName;
  /** Tint fill and border with this state's colour. */
  tint?: AgentStateId;
  /** A command is on its way: ignores clicks but keeps the focus. */
  busy?: boolean;
}

export const PixelButton = forwardRef<HTMLButtonElement, PixelButtonProps>(function PixelButton(
  { icon, tint, busy = false, className, style, onClick, children, ...rest },
  ref,
) {
  const look = {
    "--panel-step": snap(2, useDevicePixelRatio()) + "px",
    ...(tint && { "--btn-tint": `var(--state-${tint})` }),
  } as CSSProperties;
  return (
    <button
      ref={ref}
      type="button"
      data-tint={tint}
      aria-busy={busy || undefined}
      aria-disabled={busy || undefined}
      className={cn(
        "pixel-panel pixel-button inline-flex min-h-[33px] max-w-full items-center justify-center gap-2 px-3 py-1 text-left text-[13px] leading-4 [overflow-wrap:anywhere] pointer-coarse:min-h-11",
        // Pushed down by 2px, unless there is nothing to push.
        !busy && "enabled:active:pt-1.5 enabled:active:pb-0.5",
        className,
      )}
      style={{ ...look, ...style }}
      onClick={busy ? (e) => e.preventDefault() : onClick}
      {...rest}
    >
      {busy ? <PixelIcon name="clock" size={ICON} /> : icon && <PixelIcon name={icon} size={ICON} />}
      {children}
    </button>
  );
});

export interface PixelToggleProps extends PixelButtonProps {
  pressed: boolean;
  /** Before the label, for example a coloured square. */
  mark?: ReactNode;
  count?: number;
}

/** A filter or a switch. Pressed has a bright double border, not only a colour. */
export function PixelToggle({ pressed, mark, count, className, children, ...rest }: PixelToggleProps) {
  return (
    <PixelButton
      aria-pressed={pressed}
      className={cn("pixel-toggle", count === 0 && !pressed && "text-muted-foreground", className)}
      {...rest}
    >
      {mark && (
        <span aria-hidden="true" className="inline-flex shrink-0">
          {mark}
        </span>
      )}
      <span className="min-w-0 [overflow-wrap:anywhere]">{children}</span>
      {count !== undefined && (
        <span className={cn("font-pixel text-[11px] leading-[14px]", count === 0 && !pressed && "text-muted-foreground")}>{count}</span>
      )}
    </PixelButton>
  );
}
