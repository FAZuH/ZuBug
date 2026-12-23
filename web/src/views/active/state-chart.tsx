// Placeholder for the chart: the six states with their bugs, so the page works.
import { Bug } from "@/components/bug";
import { PixelPanel } from "@/components/pixel-panel";
import { AGENT_STATES, STATE_ORDER } from "@/lib/agent-machine";
import type { HistorySnapshot } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import type { AgentControl } from "@/lib/use-agent-control";

import type { Selection } from "./selection";

export interface StateChartProps {
  live: LiveSnapshot;
  history: HistorySnapshot;
  selection: Selection;
  onSelect: (selection: Selection) => void;
  control: AgentControl;
}

const OFFLINE_SHOWN = 12;

export function StateChart({ live, selection, onSelect }: StateChartProps) {
  return (
    <section aria-label="Agent states" className="grid min-w-0 grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3">
      {STATE_ORDER.map((id) => {
        const here = (live.agents ?? []).filter((a) => a.state === id);
        if (id === "offline") here.sort((a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0));
        const shown = id === "offline" ? here.slice(0, OFFLINE_SHOWN) : here;
        return (
          <PixelPanel key={id} tint={here.length ? id : undefined} className="min-w-0 p-3">
            <button
              type="button"
              aria-pressed={selection?.kind === "state" && selection.id === id}
              onClick={() => onSelect({ kind: "state", id })}
              className="flex w-full items-baseline justify-between gap-3 font-pixel text-[22px] leading-[28px]"
            >
              <span style={{ color: here.length ? `var(--state-${id})` : "var(--state-offline)" }}>
                {AGENT_STATES[id].label}
              </span>
              <span>{live.agents ? here.length : "…"}</span>
            </button>
            <p className="text-xs text-muted-foreground">{AGENT_STATES[id].means}</p>
            <ul className="mt-2 flex flex-col gap-1">
              {shown.map((agent) => (
                <li key={agent.name}>
                  <button
                    type="button"
                    aria-label={agent.name + ", " + AGENT_STATES[id].label}
                    aria-pressed={selection?.kind === "agent" && selection.name === agent.name}
                    onClick={() => onSelect({ kind: "agent", name: agent.name })}
                    className="flex w-full min-w-0 items-center gap-2 p-1 text-left aria-pressed:bg-accent"
                  >
                    <Bug name={agent.name} state={agent.state} />
                    <span className="min-w-0 truncate font-pixel text-[11px] leading-[14px]">{agent.name}</span>
                  </button>
                </li>
              ))}
            </ul>
            {here.length > shown.length && (
              <p className="mt-1 font-pixel text-[11px] text-muted-foreground">+{here.length - shown.length} older</p>
            )}
          </PixelPanel>
        );
      })}
    </section>
  );
}
