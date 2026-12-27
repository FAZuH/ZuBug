// What waits for the operator: the page's header and the strip under it. Only
// this part follows the live store, so a poll does not redraw the whole page.
import { useMemo } from "react";

import { PageHeader } from "@/components/page-header";
import { needsYou } from "@/lib/agent-machine";
import { useLive } from "@/lib/live";
import { summarySentence, waitingItems, type Waiting } from "@/lib/overview";
import { Link } from "@/lib/router";
import { useNow } from "@/lib/use-now";
import { useWaitingCount } from "@/views/permissions/data";

export interface FindingCounts {
  /** null while unknown. */
  ready: number | null;
  blockedFindings: number | null;
  blockedHunts: number | null;
}

interface NeedsYouProps {
  counts: FindingCounts;
  /** Both requests of the page have answered or failed. */
  settled: boolean;
  updatedAt: number;
  onRefresh: () => void;
}

export function NeedsYou({ counts, settled, updatedAt, onRefresh }: NeedsYouProps) {
  const { agents, work, noBoard, workError, agentsError } = useLive();
  const requests = useWaitingCount();
  const now = useNow(10_000);
  const live = useMemo(() => {
    const items = needsYou(agents, work, now);
    const names = items.map((i) =>
      i.kind === "blocked" ? null : i.kind === "lease-ended" ? i.work.lapsed!.agent : i.agent.name,
    );
    return {
      blockedWork: items.filter((i) => i.kind === "blocked").length,
      agents: new Set(names.filter((n) => n !== null)).size,
    };
  }, [agents, work, now]);

  const waiting: Waiting = {
    requests: requests ?? 0,
    ready: counts.ready ?? 0,
    blockedFindings: counts.blockedFindings ?? 0,
    blockedHunts: counts.blockedHunts ?? 0,
    ...live,
  };
  const items = waitingItems(waiting);
  const loading = !settled || (work === null && !workError && !noBoard) || (agents === null && !agentsError);
  const unknown =
    Object.values(counts).includes(null) || requests === null || work === null || agents === null;
  // "Nothing is waiting" is only said when everything has been counted.
  const sentence = loading ? "Loading overview." : items.length || !unknown ? summarySentence(waiting) : "";

  return (
    <>
      {/* With the strip on screen the sentence would say it twice: it stays for screen readers. */}
      <div className={loading || items.length > 0 ? "ov-header-quiet" : undefined}>
        <PageHeader title="Overview" sentence={sentence} updatedAt={updatedAt} onRefresh={onRefresh} />
      </div>
      {loading ? (
        <div className="ov-strip" aria-hidden="true">
          <div className="ov-strip-item">
            <span className="h-[42px] w-full max-w-40 bg-zinc-900" />
          </div>
        </div>
      ) : (
        items.length > 0 && (
          <nav aria-label="Needs you">
            <ul className="ov-strip" data-n={items.length}>
              {items.map((item) => (
                <li key={item.id} className="ov-strip-cell">
                  <Link to={item.to} className="ov-strip-item group">
                    <span className={"font-pixel text-[33px] leading-[42px] ov-tone-" + item.id}>{item.n}</span>{" "}
                    <span className="max-w-32 text-sm leading-[18px] text-foreground group-hover:underline">
                      {item.words}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          </nav>
        )
      )}
    </>
  );
}
