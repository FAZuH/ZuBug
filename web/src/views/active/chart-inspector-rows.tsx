// Pieces the three inspector modes share.
import type { ReactNode } from "react";

import { AGENT_STATES, type AgentStateId, type LiveAgent } from "@/lib/agent-machine";
import { ago, timeLeft } from "@/lib/format";
import { Link } from "@/lib/router";
import { useNow } from "@/lib/use-now";
import type { WorkItem } from "@/lib/work";
import { cn } from "@/lib/utils";

import { CrispBug } from "./chart-crisp";

/** The colour a state's word is written in: offline grey is too dark for text. */
export const stateText = (id: AgentStateId) => (id === "offline" ? "#a1a1aa" : `var(--state-${id})`);

export function StateWord({ id }: { id: AgentStateId }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span aria-hidden="true" className="size-2 shrink-0" style={{ background: `var(--state-${id})` }} />
      <span style={{ color: stateText(id) }}>{AGENT_STATES[id].label}</span>
    </span>
  );
}

export function Heading({ id, children }: { id?: string; children: ReactNode }) {
  return (
    <h3 id={id} className="font-pixel text-[11px] leading-4 text-muted-foreground">
      {children}
    </h3>
  );
}

/** A word inside a sentence that selects or leads somewhere. */
export const INLINE =
  "inline text-left text-foreground underline decoration-zinc-500 decoration-dotted underline-offset-[3px] [overflow-wrap:anywhere] hover:decoration-solid hover:decoration-foreground pointer-coarse:!min-h-0 pointer-coarse:py-1";

export function huntHref(item: { hunt: string }): string {
  return "/hunts?q=" + encodeURIComponent(item.hunt);
}

export function WorkLink({ work, clamp = false }: { work: WorkItem; clamp?: boolean }) {
  // Clamped for a list row: two lines at most, and a full touch target.
  const look = clamp
    ? "flex items-center text-left underline decoration-zinc-500 decoration-dotted underline-offset-[3px] hover:decoration-solid hover:decoration-foreground pointer-coarse:min-h-11"
    : INLINE + " py-px";
  const title = clamp ? <span className="line-clamp-2 min-w-0 [overflow-wrap:anywhere]">{work.title}</span> : work.title;
  // A task's thread is a page of the board, another app: a plain link.
  if (work.thread) {
    return (
      <a href={work.thread} className={look} title={clamp ? work.title : undefined}>
        {title}
      </a>
    );
  }
  if (!work.hunt) {
    return (
      <span className={clamp ? "block" : "[overflow-wrap:anywhere]"} title={clamp ? work.title : undefined}>
        {title}
      </span>
    );
  }
  return (
    <Link to={huntHref(work)} className={look} title={clamp ? work.title : undefined}>
      {title}
    </Link>
  );
}

/** Time left on a lease, or since the last heartbeat: what a row ends with. */
function Trailing({ agent }: { agent: LiveAgent }) {
  const now = useNow(5_000);
  const [first] = agent.work;
  if (agent.state !== "offline" && first?.leaseEndsAt != null) {
    return (
      <span className={cn(first.expiring ? "text-state-paused" : "text-muted-foreground")}>
        {timeLeft(first.leaseEndsAt - now)} left
      </span>
    );
  }
  return agent.lastSeen === null ? null : <span className="text-muted-foreground">{ago(now - agent.lastSeen)} ago</span>;
}

/** One agent in a list: the whole row selects it. */
export function AgentRow({ agent, onSelect }: { agent: LiveAgent; onSelect: (name: string) => void }) {
  const [first, ...rest] = agent.work;
  return (
    <li>
      <button
        type="button"
        data-row={agent.name}
        onClick={() => onSelect(agent.name)}
        className="flex h-10 w-full min-w-0 items-center gap-3 px-1 text-left hover:bg-zinc-800/70 focus-visible:bg-zinc-800/70 pointer-coarse:h-12"
      >
        <span className="mt-2 w-6 shrink-0 self-start">
          <CrispBug name={agent.name} state={agent.state} scale={2} />
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-baseline justify-between gap-2">
            <span className="min-w-0 truncate font-pixel text-[11px] leading-[14px]">{agent.name}</span>
            <span className="shrink-0 font-pixel text-[11px] leading-[14px]">
              <Trailing agent={agent} />
            </span>
          </span>
          <span className="block truncate text-xs leading-4 text-muted-foreground">
            <span style={{ color: stateText(agent.state) }}>{AGENT_STATES[agent.state].label}</span>
            {!agent.reports && " · no heartbeat"}
            {first && " · " + first.title}
            {rest.length > 0 && " +" + rest.length}
          </span>
        </span>
      </button>
    </li>
  );
}
