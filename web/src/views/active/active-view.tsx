import { useCallback, useEffect } from "react";

import { PageHeader } from "@/components/page-header";
import { ErrorAlert } from "@/components/shared";
import { statusSentence } from "@/lib/agent-machine";
import { clock } from "@/lib/format";
import { useHistory } from "@/lib/history";
import { applyPresence, refreshLive, useFastLive, useLive } from "@/lib/live";
import { updateSearch } from "@/lib/router";
import { useAgentControl } from "@/lib/use-agent-control";

import { ClaimTimeline } from "./claim-timeline";
import { Inspector } from "./inspector";
import { selectionFromSearch, writeSelection, type Selection } from "./selection";
import { StateChart } from "./state-chart";
import { WorkList } from "./work-list";

export function ActiveView({ search }: { search: string }) {
  const live = useLive();
  useFastLive();
  const history = useHistory();
  const control = useAgentControl((agent, result) => {
    if (result.presence) applyPresence(agent, result.presence);
    void refreshLive();
  });
  const selection = selectionFromSearch(search);
  const onSelect = useCallback((next: Selection) => updateSearch((p) => writeSelection(p, next)), []);
  const selected = selection !== null;

  useEffect(() => {
    if (!selected) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
      onSelect(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selected, onSelect]);

  const retry = () => void refreshLive();
  const since = (at: number) => (at > 0 ? "Showing data from " + clock(at) + "." : "Try again in a moment.");
  const boardMissing = live.boardError !== "" && live.boardAt === 0;

  return (
    <div className="@container/page flex flex-col gap-6">
      <PageHeader
        title="Active"
        sentence={live.agents === null && live.agentsError ? "" : statusSentence(live.agents, live.work, boardMissing)}
        updatedAt={live.agentsAt}
        onRefresh={retry}
      />
      {live.agentsError && (
        <ErrorAlert title={live.agentsAt ? "Couldn't refresh agents." : "Couldn't load agents."} onRetry={retry}>
          <p>{since(live.agentsAt)}</p>
        </ErrorAlert>
      )}
      {live.workError && (
        <ErrorAlert title={live.workAt ? "Couldn't refresh the work." : "Couldn't load the work."} onRetry={retry}>
          <p>{live.workAt ? since(live.workAt) : "Agents that hold work may show as Busy or Idle."}</p>
        </ErrorAlert>
      )}
      {/* Quiet: the rest of the page is current. */}
      {live.boardError && (
        <p role="status" className="text-sm text-amber-200">
          {boardMissing
            ? "Couldn't read the board. Its work is missing here."
            : "Couldn't refresh work from the board. It is shown as of " + clock(live.boardAt) + "."}
        </p>
      )}
      {/* The buttons show errors beside themselves; this only tells screen readers. */}
      <p role="status" className="sr-only">
        {control.notice}
      </p>
      <div className="grid grid-cols-1 gap-4 @min-[1080px]/page:grid-cols-[minmax(0,1fr)_340px]">
        <StateChart live={live} history={history} selection={selection} onSelect={onSelect} control={control} />
        {/* Side by side the inspector takes the chart's height and scrolls inside. */}
        <div className="relative min-w-0">
          <div className="@min-[1080px]/page:absolute @min-[1080px]/page:inset-0">
            <Inspector live={live} history={history} selection={selection} onSelect={onSelect} control={control} />
          </div>
        </div>
      </div>
      <ClaimTimeline live={live} search={search} selection={selection} onSelect={onSelect} />
      <WorkList live={live} search={search} onSelect={onSelect} />
    </div>
  );
}
