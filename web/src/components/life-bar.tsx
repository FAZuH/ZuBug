import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { cn } from "@/lib/utils";

const NOTCHES = 12;
const NOTCH_MS = 10 * 60_000;
const URGENT_MS = 5 * 60_000;

interface LifeBarProps {
  endsAt: number | null;
  expiring: boolean;
  now: number;
  /** Notch size in px. */
  size?: number;
  className?: string;
}

/**
 * Lease left as 12 notches of 10 minutes. Takes the text colour around it,
 * amber when expiring, red under 5 minutes. Decoration: write the time too.
 */
export function LifeBar({ endsAt, expiring, now, size = 4, className }: LifeBarProps) {
  const dpr = useDevicePixelRatio();
  if (endsAt === null) return null;
  const notch = snap(size, dpr);
  const left = endsAt - now;
  const full = Math.max(0, Math.min(NOTCHES, Math.ceil(left / NOTCH_MS)));
  return (
    <span
      aria-hidden="true"
      className={cn(
        "inline-flex",
        left < URGENT_MS ? "text-sev-critical" : expiring && "text-state-paused",
        className,
      )}
      style={{ gap: snap(1, dpr) }}
    >
      {Array.from({ length: NOTCHES }, (_, i) => (
        <span
          key={i}
          className={i < full ? "bg-current" : "bg-zinc-800"}
          style={{ width: notch, height: notch }}
        />
      ))}
    </span>
  );
}
