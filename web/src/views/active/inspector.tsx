// The panel beside the chart: the roster, one agent, or one state.
import { useLayoutEffect, useMemo, useRef, useState } from "react";

import { PixelButton } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";
import type { HistorySnapshot } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import type { AgentControl } from "@/lib/use-agent-control";

import { useDeviceNudge } from "./chart-crisp";
import { AgentPanel } from "./chart-inspector-agent";
import { Roster } from "./chart-inspector-roster";
import { StatePanel } from "./chart-inspector-state";
import { shownAgents } from "./chart-model";
import type { Selection } from "./selection";

export interface InspectorProps {
  live: LiveSnapshot;
  history: HistorySnapshot;
  selection: Selection;
  onSelect: (selection: Selection) => void;
  control: AgentControl;
}

export function Inspector({ live, history, selection, onSelect, control }: InspectorProps) {
  const agents = useMemo(() => live.agents && shownAgents(live.agents), [live.agents]);
  const [openedAt] = useState(() => Date.now());
  const [openLists, setOpenLists] = useState({ online: false, gone: false });
  const panel = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const inside = useRef(false);
  const last = useRef<Selection>(selection);
  const mode = selection === null ? "" : selection.kind + ":" + (selection.kind === "agent" ? selection.name : selection.id);
  const pick = (name: string) => onSelect({ kind: "agent", name });

  const nudge = useDeviceNudge(panel, "parent");

  // A new mode starts at the top, and the focus does not fall off the page.
  useLayoutEffect(() => {
    const el = panel.current;
    const from = last.current;
    last.current = selection;
    if (!el) return;
    if (scroller.current) scroller.current.scrollTop = 0;
    if (!inside.current || el.contains(document.activeElement)) return;
    const row =
      selection === null && from?.kind === "agent"
        ? [...el.querySelectorAll<HTMLElement>("[data-row]")].find((r) => r.dataset.row === from.name)
        : null;
    (row ?? el.querySelector<HTMLElement>("[data-back]") ?? el).focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode]);

  const agent = selection?.kind === "agent" ? agents?.find((a) => a.name === selection.name) : undefined;

  let body;
  if (!agents) {
    body = (
      <p className="text-[13px] text-muted-foreground">
        {live.agentsError ? "No agents to show until the server answers." : "Loading agents."}
      </p>
    );
  } else if (selection?.kind === "agent") {
    body = agent ? (
      <AgentPanel key={agent.name} agent={agent} live={live} history={history} control={control} />
    ) : (
      <p className="text-[13px] text-muted-foreground [overflow-wrap:anywhere]">No agent named {selection.name}.</p>
    );
  } else if (selection?.kind === "state") {
    body = <StatePanel key={selection.id} id={selection.id} agents={agents} onSelect={pick} />;
  } else if (agents.length === 0) {
    body = (
      <div className="flex flex-col gap-2">
        <h2 className="font-pixel text-[22px] leading-[28px]">No agents yet</h2>
        <p className="text-[13px] leading-[18px] text-muted-foreground">
          No agent has reported yet. An agent shows up here after its first heartbeat.
        </p>
      </div>
    );
  } else {
    body = (
      <Roster
        live={live}
        agents={agents}
        openedAt={openedAt}
        open={openLists}
        onToggle={(list) => setOpenLists((v) => ({ ...v, [list]: !v[list] }))}
        onSelect={pick}
      />
    );
  }

  return (
    <PixelPanel
      as="section"
      ref={panel}
      tabIndex={-1}
      aria-label="Inspector"
      // Under the chart it keeps a height, so a shorter mode does not pull the page up.
      // With no agents at all there is no other mode to keep the height for.
      className={
        "@container flex flex-col py-2 outline-none @min-[1080px]/page:h-full @min-[1080px]/page:min-h-0" +
        (agents?.length === 0 && !selection ? "" : " min-h-[520px]")
      }
      style={nudge}
      onFocus={() => (inside.current = true)}
      onBlur={(e) => {
        if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget as Node)) inside.current = false;
      }}
    >
      {/* The frame stands still; beside the chart what is in it scrolls. */}
      <div ref={scroller} className="flex min-h-0 flex-1 flex-col gap-3 px-4 py-2 @min-[1080px]/page:overflow-y-auto">
        {selection && (
          <PixelButton data-back="" icon="arrow-left" className="min-h-8 shrink-0 self-start" onClick={() => onSelect(null)}>
            All agents
          </PixelButton>
        )}
        {body}
      </div>
    </PixelPanel>
  );
}
