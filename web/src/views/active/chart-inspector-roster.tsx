// Nothing selected: what needs you, who is around, and what has moved.
import { useState, type ReactNode } from "react";

import { PixelButton } from "@/components/pixel-button";
import type { IconName } from "@/components/pixel-icon";
import { AGENT_STATES, ROSTER_ORDER, needsYou, type LiveAgent, type NeedsYou } from "@/lib/agent-machine";
import { ago, clock, timeLeft } from "@/lib/format";
import type { AgentMove, LiveSnapshot } from "@/lib/live";
import { useNow } from "@/lib/use-now";
import { cn } from "@/lib/utils";

import { CrispBug, CrispIcon } from "./chart-crisp";
import { AgentRow, Heading, INLINE, WorkLink } from "./chart-inspector-rows";
import { needsYouFirst } from "./chart-model";

const SHOWN = 5;
const ONLINE_SHOWN = 8;
const GONE_SHOWN = 5;
const MOVES_SHOWN = 12;
const DAY_MS = 24 * 3_600_000;

type Pick = (name: string) => void;

function Who({ name, onSelect }: { name: string; onSelect: Pick }) {
  return (
    <button type="button" className={cn(INLINE, "align-baseline font-pixel text-[11px] leading-4")} onClick={() => onSelect(name)}>
      {name}
    </button>
  );
}

/** The mark, its colour and one plain sentence about what is the matter. */
function describe(item: NeedsYou, now: number, onSelect: Pick): { icon: IconName; tone: string; sentence: ReactNode } {
  const work = <WorkLink work={item.work} />;
  if (item.kind === "offline-holding") {
    return {
      icon: "cross",
      tone: "text-state-paused",
      sentence: (
        <>
          <Who name={item.agent.name} onSelect={onSelect} /> went offline and still holds {work}.
        </>
      ),
    };
  }
  if (item.kind === "lease-ending") {
    const how = { holding: "is not running", paused: "is paused", offline: "is offline" }[item.agent.state as "holding"];
    return {
      icon: "clock",
      tone: "text-state-paused",
      sentence: (
        <>
          <Who name={item.agent.name} onSelect={onSelect} /> {how}, and its lease on {work} ends in{" "}
          {timeLeft(item.work.leaseEndsAt! - now)}.
        </>
      ),
    };
  }
  if (item.kind === "lease-ended") {
    const { agent: name, at } = item.work.lapsed!;
    const stuck = item.agent?.state === "busy";
    return {
      icon: "clock",
      tone: stuck ? "text-sev-critical" : "text-state-paused",
      sentence: (
        <>
          The lease of {item.agent ? <Who name={name} onSelect={onSelect} /> : name} on {work} ran out
          {at === null ? "" : " " + ago(now - at) + " ago"}. Nobody has it now.
          {stuck && <strong className="block font-medium text-red-300">It is still running, so it is probably stuck.</strong>}
        </>
      ),
    };
  }
  return {
    icon: "stop",
    tone: "text-sev-critical",
    sentence: (
      <>
        {work} is blocked{item.work.note ? ": " + item.work.note.replace(/\.?$/, ".") : "."}
      </>
    ),
  };
}

function Attention({ item, onSelect }: { item: NeedsYou; onSelect: Pick }) {
  const now = useNow(30_000);
  const { icon, tone, sentence } = describe(item, now, onSelect);
  const agent = "agent" in item ? item.agent : null;
  return (
    <li className="flex min-w-0 gap-3 py-2">
      <span aria-hidden="true" className="flex w-6 shrink-0 flex-col gap-1">
        {agent && <CrispBug name={agent.name} state={agent.state} scale={2} />}
        {/* The mark sits under the bug, or in its place when nobody is known. */}
        <span className={cn("block h-4 pt-1 pl-2", tone)}>
          <CrispIcon name={icon} />
        </span>
      </span>
      <p className="min-w-0 text-[13px] leading-5 [overflow-wrap:anywhere]">{sentence}</p>
    </li>
  );
}

function moveLine(move: AgentMove) {
  return (
    <>
      {move.from ? AGENT_STATES[move.from].label : "new"} → <span className="text-foreground">{AGENT_STATES[move.to].label}</span>
      {move.leaseEnded && ", its lease ran out"}
    </>
  );
}

export interface OpenLists {
  online: boolean;
  gone: boolean;
}

interface AgentListProps {
  agents: LiveAgent[];
  shown: number;
  open: boolean;
  onToggle: () => void;
  onSelect: Pick;
}

function AgentList({ agents, shown, open, onToggle, onSelect }: AgentListProps) {
  return (
    <>
      <ul>
        {(open ? agents : agents.slice(0, shown)).map((agent) => (
          <AgentRow key={agent.name} agent={agent} onSelect={onSelect} />
        ))}
      </ul>
      {agents.length > shown && (
        <PixelButton className="mt-1 min-h-8" aria-expanded={open} onClick={onToggle}>
          {open ? "Show fewer" : "and " + (agents.length - shown) + " more"}
        </PixelButton>
      )}
    </>
  );
}

interface RosterProps {
  /** Which of the long lists show everyone; kept while an agent is looked at. */
  open: OpenLists;
  onToggle: (list: keyof OpenLists) => void;
  live: LiveSnapshot;
  agents: LiveAgent[];
  openedAt: number;
  onSelect: Pick;
}

export function Roster({ live, agents, openedAt, open, onToggle, onSelect }: RosterProps) {
  const [all, setAll] = useState(false);
  const now = useNow(30_000);
  const needs = needsYouFirst(needsYou(agents, live.work, now));
  const online = ROSTER_ORDER.filter((s) => s !== "offline").flatMap((s) => agents.filter((a) => a.state === s));
  const gone = agents
    .filter((a) => a.state === "offline" && a.lastSeen !== null && now - a.lastSeen <= DAY_MS)
    .sort((a, b) => b.lastSeen! - a.lastSeen!);
  const moves = live.moves.filter((m) => m.at >= openedAt).reverse();

  return (
    <div className="grid grid-cols-1 gap-x-8 gap-y-6 @min-[640px]:grid-cols-2">
      {needs.length > 0 && (
        <section aria-labelledby="needs-title" className="min-w-0 @min-[640px]:col-span-2">
          <h2 id="needs-title" className="font-pixel text-[22px] leading-[28px]">
            Needs you
          </h2>
          <ul className="mt-1 divide-y divide-zinc-800">
            {(all ? needs : needs.slice(0, SHOWN)).map((item) => (
              <Attention key={item.kind + item.work.id} item={item} onSelect={onSelect} />
            ))}
          </ul>
          {needs.length > SHOWN && (
            <PixelButton className="min-h-8" aria-expanded={all} onClick={() => setAll(!all)}>
              {all ? "Show fewer" : "and " + (needs.length - SHOWN) + " more"}
            </PixelButton>
          )}
        </section>
      )}

      <section aria-labelledby="online-title" className="min-w-0">
        <h2 id="online-title" className="mb-1 font-pixel text-[22px] leading-[28px]">
          Online
        </h2>
        {online.length === 0 ? (
          <p className="text-[13px] leading-5 text-muted-foreground">No agent is online right now.</p>
        ) : (
          <AgentList agents={online} shown={ONLINE_SHOWN} open={open.online} onToggle={() => onToggle("online")} onSelect={onSelect} />
        )}
        {gone.length > 0 && (
          <>
            <div className="mt-3 mb-1">
              <Heading>Offline in the last 24 h</Heading>
            </div>
            <AgentList agents={gone} shown={GONE_SHOWN} open={open.gone} onToggle={() => onToggle("gone")} onSelect={onSelect} />
          </>
        )}
      </section>

      <section aria-labelledby="moves-title" className="min-w-0">
        <Heading id="moves-title">Since you opened this page</Heading>
        {moves.length === 0 ? (
          <p className="mt-1.5 text-[13px] leading-5 text-muted-foreground">
            Nothing has moved yet. Each change of state is listed here.
          </p>
        ) : (
          <ol className="mt-1.5 flex flex-col gap-1.5 text-xs leading-4">
            {moves.slice(0, MOVES_SHOWN).map((move) => (
              <li key={move.id} className="flex min-w-0 gap-2">
                <time dateTime={new Date(move.at).toISOString()} className="shrink-0 font-pixel text-[11px] leading-4 text-muted-foreground">
                  {clock(move.at)}
                </time>
                <span className="min-w-0 text-muted-foreground [overflow-wrap:anywhere]">
                  <Who name={move.agent} onSelect={onSelect} />: {moveLine(move)}
                </span>
              </li>
            ))}
          </ol>
        )}
      </section>
    </div>
  );
}
