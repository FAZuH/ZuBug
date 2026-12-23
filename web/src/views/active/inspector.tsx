// Placeholder for the inspector: enough to read a selection and to pause or
// resume an agent.
import { Bug } from "@/components/bug";
import { LifeBar } from "@/components/life-bar";
import { PixelPanel } from "@/components/pixel-panel";
import { Button } from "@/components/ui/button";
import { AGENT_STATES, needsYou, type LiveAgent } from "@/lib/agent-machine";
import { clock, plural, timeLeft } from "@/lib/format";
import type { HistorySnapshot } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import type { AgentControl } from "@/lib/use-agent-control";
import { useNow } from "@/lib/use-now";

import type { Selection } from "./selection";

export interface InspectorProps {
  live: LiveSnapshot;
  history: HistorySnapshot;
  selection: Selection;
  onSelect: (selection: Selection) => void;
  control: AgentControl;
}

function AgentCard({ agent, control, now }: { agent: LiveAgent; control: AgentControl; now: number }) {
  const action = agent.state === "paused" ? "resume" : "pause";
  return (
    <div className="flex flex-col gap-3">
      <Bug name={agent.name} state={agent.state} scale={6} />
      <h2 className="font-pixel text-[22px] leading-[28px] [overflow-wrap:anywhere]">{agent.name}</h2>
      <p className="text-sm text-muted-foreground">
        {AGENT_STATES[agent.state].label}, {AGENT_STATES[agent.state].means}.
      </p>
      {!agent.reports && (
        <p className="text-sm">
          This agent sends no heartbeat. It is shown here because it holds a claim
          {agent.work[0]?.leaseEndsAt ? " that is valid until " + clock(agent.work[0].leaseEndsAt) : ""}.
        </p>
      )}
      {agent.reports && !agent.broken && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="w-fit"
          disabled={control.pending}
          onClick={() => void control.run(agent.name, action)}
        >
          {action === "pause" ? "Pause" : "Resume"}
        </Button>
      )}
      <ul className="flex flex-col gap-2">
        {agent.work.map((w) => (
          <li key={w.id} className="text-sm [overflow-wrap:anywhere]">
            {w.title}
            {w.leaseEndsAt !== null && (
              <span className="flex items-center gap-2 text-muted-foreground">
                <LifeBar endsAt={w.leaseEndsAt} expiring={w.expiring} now={now} />
                {timeLeft(w.leaseEndsAt - now)} left
              </span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function Inspector({ live, selection, onSelect, control }: InspectorProps) {
  const now = useNow();
  let body;
  if (selection?.kind === "agent") {
    const agent = live.agents?.find((a) => a.name === selection.name);
    body = agent ? (
      <AgentCard agent={agent} control={control} now={now} />
    ) : (
      <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">
        {live.agents ? "No agent named " + selection.name + "." : "Loading agents."}
      </p>
    );
  } else if (selection?.kind === "state") {
    const state = AGENT_STATES[selection.id];
    const here = (live.agents ?? []).filter((a) => a.state === selection.id).length;
    body = (
      <div className="flex flex-col gap-2">
        <h2 className="font-pixel text-[22px] leading-[28px]">{state.label}</h2>
        <p className="text-sm text-muted-foreground">
          {plural(here, "agent", "agents")} {here === 1 ? "is" : "are"} here: {state.means}.
        </p>
      </div>
    );
  } else if (live.agents?.length === 0) {
    body = (
      <p className="text-sm text-muted-foreground">
        No agent has reported yet. An agent shows up here after its first heartbeat.
      </p>
    );
  } else {
    const items = needsYou(live.agents, live.work, now);
    body = (
      <div className="flex flex-col gap-2">
        {items.length > 0 && <h2 className="font-pixel text-[22px] leading-[28px]">Needs you</h2>}
        <ul className="flex flex-col gap-2 text-sm [overflow-wrap:anywhere]">
          {items.slice(0, 8).map((item) => (
            <li key={item.kind + item.work.id}>
              {item.kind === "blocked" ? (
                <>Blocked: {item.work.title}</>
              ) : item.kind === "lease-ended" ? (
                <>{item.work.lapsed!.agent}: lease ran out on {item.work.title}</>
              ) : (
                <button type="button" className="text-left underline-offset-2 hover:underline" onClick={() => onSelect({ kind: "agent", name: item.agent.name })}>
                  {item.agent.name}: {item.kind === "lease-ending" ? "lease ends soon on " : "offline, holds "}
                  {item.work.title}
                </button>
              )}
            </li>
          ))}
        </ul>
        {items.length > 8 && <p className="font-pixel text-[11px] text-muted-foreground">+{items.length - 8} more</p>}
        <p className="text-sm text-muted-foreground">Select an agent or a state.</p>
      </div>
    );
  }
  return (
    <PixelPanel as="section" aria-label="Inspector" className="min-h-full p-4">
      {body}
    </PixelPanel>
  );
}
