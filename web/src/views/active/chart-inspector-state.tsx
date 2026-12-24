// A selected state: what it means, the ways in and out, and who is in it.
import { useState } from "react";

import { PixelButton } from "@/components/pixel-button";
import type { IconName } from "@/components/pixel-icon";
import { AGENT_STATES, type Actor, type AgentStateId, type LiveAgent } from "@/lib/agent-machine";

import { CrispIcon } from "./chart-crisp";
import { AgentRow, Heading, stateText } from "./chart-inspector-rows";
import { waysIn, waysOut, type Way } from "./chart-model";

const PAGE = 40;

const ACTOR: Record<Actor, { icon: IconName | null; text: string }> = {
  agent: { icon: null, text: "the agent" },
  you: { icon: "you", text: "you" },
  clock: { icon: "clock", text: "the clock" },
};

export function ActorMark({ who }: { who: Actor }) {
  const { icon, text } = ACTOR[who];
  return (
    <span className="inline-flex items-start gap-1">
      {icon && (
        <span className="inline-block pt-1 leading-[0]">
          <CrispIcon name={icon} />
        </span>
      )}
      {text}
    </span>
  );
}

function Ways({ title, side, ways }: { title: string; side: "from" | "to"; ways: Way[] }) {
  return (
    <section className="min-w-0">
      <Heading>{title}</Heading>
      <ul className="mt-1.5 flex flex-col gap-2">
        {ways.map((w) => (
          <li key={w.name + w.text} className="min-w-0 text-[13px] leading-5">
            <span className="block [overflow-wrap:anywhere]">{w.text}</span>
            <span className="flex flex-wrap items-start gap-x-2 text-xs leading-4 text-muted-foreground">
              {/* First, where its icon starts on the pixel grid. */}
              <ActorMark who={w.who} />
              <span aria-hidden="true">·</span>
              <span>
                {side} <span style={{ color: w.state ? stateText(w.state) : undefined }}>{w.name}</span>
              </span>
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

interface StatePanelProps {
  id: AgentStateId;
  agents: LiveAgent[];
  onSelect: (name: string) => void;
}

export function StatePanel({ id, agents, onSelect }: StatePanelProps) {
  const [shown, setShown] = useState(PAGE);
  const here = agents.filter((a) => a.state === id);
  if (id === "offline") here.sort((a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0));
  const { label, means } = AGENT_STATES[id];
  return (
    <div className="flex flex-col gap-6">
      <div>
        <h2 className="flex items-baseline justify-between gap-3 font-pixel text-[22px] leading-[28px]">
          <span style={{ color: stateText(id) }}>{label}</span>
          <span>{here.length}</span>
        </h2>
        <p className="mt-1 text-[13px] leading-5 text-muted-foreground first-letter:uppercase">{means}.</p>
        {id === "holding" && (
          <p className="mt-2 text-[13px] leading-5">
            Normal between turns. If it stays, the lease runs out and others can claim the work.
          </p>
        )}
      </div>
      <div className="grid grid-cols-1 gap-x-8 gap-y-6 @min-[640px]:grid-cols-2">
        <Ways title="How agents get here" side="from" ways={waysIn(id)} />
        <Ways title="How they leave" side="to" ways={waysOut(id)} />
      </div>
      <section className="min-w-0">
        <Heading>Who is here</Heading>
        {here.length === 0 ? (
          <p className="mt-1.5 text-[13px] leading-5 text-muted-foreground">Nobody right now.</p>
        ) : (
          <ul className="mt-1">
            {here.slice(0, shown).map((agent) => (
              <AgentRow key={agent.name} agent={agent} onSelect={onSelect} />
            ))}
          </ul>
        )}
        {here.length > shown && (
          <PixelButton className="mt-2 min-h-8" onClick={() => setShown(shown + PAGE)}>
            Show {Math.min(PAGE, here.length - shown)} more
          </PixelButton>
        )}
      </section>
    </div>
  );
}
