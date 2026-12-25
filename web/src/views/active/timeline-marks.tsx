// The signs for how a claim ended: the same in the bars, the key and the tooltip.
import { PixelIcon } from "@/components/pixel-icon";
import type { ClaimSpan } from "@/lib/work";

import { CHIP, endsInBlock } from "./timeline-layout";

export function OutcomeMark({ outcome }: { outcome: ClaimSpan["outcome"] }) {
  if (outcome === "done") return <PixelIcon name="tick" className="text-state-idle" />;
  if (outcome === "canceled") return <PixelIcon name="hollow" className="text-zinc-500" />;
  if (endsInBlock(outcome)) {
    return (
      <span aria-hidden="true" className="tl-chip !static shrink-0" data-outcome={outcome} style={{ width: CHIP, height: CHIP }}>
        <PixelIcon name={outcome === "lapsed" ? "clock" : "cross"} />
      </span>
    );
  }
  return (
    <span aria-hidden="true" className="relative inline-block h-[11px] w-[18px] shrink-0">
      <span className="tl-fill" data-outcome={outcome} />
    </span>
  );
}
