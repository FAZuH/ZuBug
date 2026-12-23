import { useDevicePixelRatio } from "@/lib/device-pixels";
import { ICON_SIZE, iconPath, type IconName } from "@/lib/pixel-icons";
import { cn } from "@/lib/utils";

export type { IconName };

interface PixelIconProps {
  name: IconName;
  /** Side of the layout box in CSS px; 9, 18 and 27 suit the grid. */
  size?: number;
  className?: string;
}

/** Decoration in the text colour around it: name the action in text. */
export function PixelIcon({ name, size = ICON_SIZE, className }: PixelIconProps) {
  const dpr = useDevicePixelRatio();
  // Unlike `snap` a tie goes up: at 150% an icon would else shrink by a third.
  const drawn = (Math.max(1, Math.round((size / ICON_SIZE) * dpr)) / dpr) * ICON_SIZE;
  return (
    <svg
      width={drawn}
      height={drawn}
      viewBox={`0 0 ${ICON_SIZE} ${ICON_SIZE}`}
      fill="currentColor"
      shapeRendering="crispEdges"
      aria-hidden="true"
      focusable="false"
      className={cn("inline-block shrink-0", className)}
      style={{ margin: (size - drawn) / 2 }}
    >
      <path d={iconPath(name)} />
    </svg>
  );
}
