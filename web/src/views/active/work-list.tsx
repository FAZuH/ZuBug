// Placeholder for the work list: everything not done, without filters.
import { Bug } from "@/components/bug";
import { LifeBar } from "@/components/life-bar";
import { SectionHeader } from "@/components/page-header";
import { timeLeft } from "@/lib/format";
import type { LiveSnapshot } from "@/lib/live";
import { useNow } from "@/lib/use-now";

import type { Selection } from "./selection";

export interface WorkListProps {
  live: LiveSnapshot;
  /** The URL query; `work=` and `kind=` are the list's filters. */
  search: string;
  onSelect: (selection: Selection) => void;
}

const SHOWN = 20;

export function WorkList({ live, onSelect }: WorkListProps) {
  const now = useNow();
  const open = (live.work ?? []).filter((w) => w.state !== "done");
  return (
    <section id="work" aria-labelledby="work-title" className="flex min-w-0 flex-col gap-2">
      <SectionHeader id="work-title" title="Work" />
      {live.work === null ? (
        <p className="text-sm text-muted-foreground">{live.workError ? "No work to show." : "Loading work."}</p>
      ) : open.length === 0 ? (
        <p className="text-sm text-muted-foreground">No open work.</p>
      ) : (
        <ul className="flex flex-col divide-y divide-border">
          {open.slice(0, SHOWN).map((item) => (
            <li key={item.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 py-1.5 text-sm">
              <span className="w-16 font-pixel text-[11px] text-muted-foreground">{item.state}</span>
              <span className="min-w-0 [overflow-wrap:anywhere]">{item.title}</span>
              {item.holder && (
                <button
                  type="button"
                  className="flex min-w-0 items-center gap-1.5 font-pixel text-[11px] [overflow-wrap:anywhere] hover:underline"
                  onClick={() => onSelect({ kind: "agent", name: item.holder!.agent })}
                >
                  <Bug
                    name={item.holder.agent}
                    state={live.agents?.find((a) => a.name === item.holder!.agent)?.state ?? "working"}
                    scale={2}
                  />
                  {item.holder.agent}
                </button>
              )}
              {item.leaseEndsAt !== null && (
                <span className="flex items-center gap-2 text-muted-foreground">
                  <LifeBar endsAt={item.leaseEndsAt} expiring={item.expiring} now={now} />
                  {timeLeft(item.leaseEndsAt - now)}
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      {open.length > SHOWN && (
        <p className="font-pixel text-[11px] text-muted-foreground">+{open.length - SHOWN} more</p>
      )}
    </section>
  );
}
