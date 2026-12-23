// Placeholder for the timeline: the claims of the last 24 hours as a list.
import { SectionHeader } from "@/components/page-header";
import { clock } from "@/lib/format";
import { useHistory } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import { useNow } from "@/lib/use-now";

import type { Selection } from "./selection";

export interface ClaimTimelineProps {
  live: LiveSnapshot;
  search: string;
  selection: Selection;
  onSelect: (selection: Selection) => void;
}

const DAY_MS = 24 * 3_600_000;
const SHOWN = 8;

export function ClaimTimeline({ onSelect }: ClaimTimelineProps) {
  const history = useHistory();
  const now = useNow(60_000);
  const recent = (history.spans ?? []).filter((s) => s.end === null || s.end >= now - DAY_MS).reverse();
  return (
    <section id="history" aria-labelledby="history-title" className="flex min-w-0 flex-col gap-2">
      <SectionHeader id="history-title" title="Last 24 hours" />
      {history.error && (
        <p className="text-sm text-destructive">
          {history.spans ? "Couldn't refresh the claims." : "Couldn't load the claims."}
        </p>
      )}
      {history.spans === null ? (
        !history.error && <p className="text-sm text-muted-foreground">Loading claims.</p>
      ) : recent.length === 0 ? (
        <p className="text-sm text-muted-foreground">No claims in the last 24 hours.</p>
      ) : (
        <ul className="flex flex-col divide-y divide-border">
          {recent.slice(0, SHOWN).map((span) => (
            <li key={span.workId + span.agent + span.start + span.end} className="flex flex-wrap gap-x-3 py-1.5 text-sm">
              <button
                type="button"
                className="min-w-0 font-pixel text-[11px] [overflow-wrap:anywhere] hover:underline"
                onClick={() => onSelect({ kind: "agent", name: span.agent })}
              >
                {span.agent}
              </button>
              <span>{span.kind}</span>
              <span className="text-muted-foreground">
                {span.start === null ? "earlier" : clock(span.start)} to {span.end === null ? "now" : clock(span.end)},{" "}
                {span.outcome === "open" ? "still held" : span.outcome === "unknown" ? "end not logged" : span.outcome === "lapsed" ? "lease ran out" : span.outcome}
              </span>
            </li>
          ))}
        </ul>
      )}
      {recent.length > SHOWN && (
        <p className="font-pixel text-[11px] text-muted-foreground">+{recent.length - SHOWN} more</p>
      )}
    </section>
  );
}
