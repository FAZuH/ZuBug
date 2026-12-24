// "Who did what in the last day, and did it work out?" One row per agent, one
// bar per claim, from claim to result.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { Bug } from "@/components/bug";
import { SectionHeader } from "@/components/page-header";
import { PixelButton, PixelToggle } from "@/components/pixel-button";
import { PixelPanel } from "@/components/pixel-panel";
import { PixelTooltip, useTooltip } from "@/components/pixel-tooltip";
import { clock, plural } from "@/lib/format";
import { useHistory } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import { updateSearch } from "@/lib/router";
import { useMedia } from "@/lib/use-media";
import { useNow } from "@/lib/use-now";
import { useWidth } from "@/lib/use-width";
import type { ClaimSpan } from "@/lib/work";

import type { Selection } from "./selection";
import {
  NOW_LABEL,
  OUTCOME_WORDS,
  axisTicks,
  spanSentence,
  spanTimes,
  tally,
  timeWindow,
  timelineRows,
  unloadedWidth,
  type Days,
  type Tally,
  type Tick,
} from "./timeline-layout";
import { OutcomeMark } from "./timeline-marks";
import { ClaimRow, LABEL_WIDTH } from "./timeline-row";

import "./timeline.css";

export interface ClaimTimelineProps {
  live: LiveSnapshot;
  search: string;
  selection: Selection;
  onSelect: (selection: Selection) => void;
}

const SHOWN = 8;
/** Below this the names stand above the bars. */
const STACK_UNDER = 560;
const OUTCOMES = ["done", "blocked", "failed", "canceled", "lapsed", "open", "unknown"] as const;

/** The numbers of the window; the signs beside them are the key to the bars. */
function Summary({ counts }: { counts: Tally }) {
  return (
    <span className="flex flex-wrap items-center gap-x-4 gap-y-1">
      <span className="text-foreground">{plural(counts.total, "claim", "claims")}</span>
      {OUTCOMES.filter((o) => counts[o] > 0).map((outcome) => (
        <span key={outcome} className="flex items-center gap-1.5">
          <OutcomeMark outcome={outcome} />
          <span>
            <span className="font-pixel text-[11px] text-foreground">{counts[outcome]}</span> {OUTCOME_WORDS[outcome]}
          </span>
        </span>
      ))}
    </span>
  );
}

function Axis({ ticks, width }: { ticks: Tick[]; width: number }) {
  return (
    <div aria-hidden="true" className="relative h-[22px] shrink-0 font-pixel text-[11px] leading-[14px]" style={{ width }}>
      {ticks.map(
        (tick) =>
          tick.labelX !== null && (
            <span
              key={tick.at}
              className={"tl-axis-label " + (tick.major ? "text-foreground" : "text-muted-foreground")}
              style={{ left: tick.labelX }}
            >
              {tick.label}
            </span>
          ),
      )}
      <span className="tl-axis-label text-foreground" style={{ left: width - NOW_LABEL }}>
        now
      </span>
    </div>
  );
}

/** Dotted lines behind the bars: the hours, and a brighter one for now. */
function Grid({ ticks, width, left }: { ticks: Tick[]; width: number; left: number }) {
  return (
    <svg
      aria-hidden="true"
      className="pointer-events-none absolute top-0 h-full overflow-visible"
      style={{ left, width }}
      shapeRendering="crispEdges"
    >
      {ticks.map((tick) => (
        <line
          key={tick.at}
          x1={tick.x + 0.5}
          x2={tick.x + 0.5}
          y1="0"
          y2="100%"
          stroke={tick.major ? "#52525b" : "#2e2e35"}
          strokeDasharray="2 4"
        />
      ))}
      <line x1={width - 0.5} x2={width - 0.5} y1="0" y2="100%" stroke="#a1a1aa" strokeDasharray="2 2" />
    </svg>
  );
}

/** The part of the window that is not loaded: never to be read as quiet hours. */
function Unloaded({ width, left, failed }: { width: number; left: number; failed: boolean }) {
  const text = failed ? "Not loaded" : "Loading";
  return (
    <div className="pointer-events-none absolute inset-y-0 flex items-start justify-center pt-2.5" style={{ left, width }}>
      <svg aria-hidden="true" className="absolute inset-0 h-full w-full" shapeRendering="crispEdges">
        <defs>
          <pattern id="tl-unloaded" width="8" height="8" patternUnits="userSpaceOnUse">
            <rect width="2" height="2" fill="#3f3f46" />
            <rect x="4" y="4" width="2" height="2" fill="#3f3f46" />
          </pattern>
        </defs>
        <rect width="100%" height="100%" fill="url(#tl-unloaded)" />
      </svg>
      {width >= text.length * 7 + 8 && (
        <span className="relative bg-[#0c0c0f] px-1 font-pixel text-[11px] leading-[14px] text-muted-foreground">{text}</span>
      )}
    </div>
  );
}

/** Loading and empty stand in the same frame, under the same hours. */
function Blank({ children, bug }: { children: string; bug?: boolean }) {
  return (
    <div className="relative flex min-h-[132px] flex-col items-center justify-center gap-2 border-t border-dotted border-[#232327]">
      {bug && <Bug name="nobody" state="offline" scale={3} still />}
      <p className="bg-[#0c0c0f] px-2 py-1 text-sm text-muted-foreground">{children}</p>
    </div>
  );
}

function daysFrom(search: string): Days {
  return new URLSearchParams(search).get("days") === "7" ? 7 : 1;
}

export function ClaimTimeline({ live, search, selection, onSelect }: ClaimTimelineProps) {
  const days = daysFrom(search);
  const history = useHistory(days);
  const now = useNow(60_000);
  const coarse = useMedia("(pointer: coarse)");
  const tip = useTooltip<ClaimSpan>();
  const [measure, width] = useWidth();
  const [all, setAll] = useState(false);
  /** A tapped claim: a finger gets no tooltip, so it is written under its row. */
  const [picked, setPicked] = useState<ClaimSpan | null>(null);

  // A fresh answer may be newer than the last tick of the clock.
  const view = useMemo(() => timeWindow(Math.max(now, history.at), days), [now, history.at, days]);
  const rows = useMemo(
    () => timelineRows(history.spans ?? [], live.agents ?? [], view),
    [history.spans, live.agents, view],
  );
  const counts = useMemo(() => tally(rows), [rows]);
  // A lane moved to the board is not in the list, but its claims are still drawn.
  const programs = useMemo(() => new Map((live.work ?? []).flatMap((w) => [[w.movedFrom ?? w.id, w.program], [w.id, w.program]])), [live.work]);

  const stacked = width > 0 && width < STACK_UNDER;
  const left = stacked ? 0 : LABEL_WIDTH;
  const plot = Math.max(0, width - left);
  const ticks = useMemo(() => axisTicks(view, plot), [view, plot]);
  const unloaded = unloadedWidth(view, history.from, plot);

  const chosen = (name: string, state: string) =>
    selection !== null && (selection.kind === "agent" ? selection.name === name : selection.id === state);
  const anyChosen = rows.some((r) => chosen(r.agent, r.state));
  let shown = rows;
  if (!all && rows.length > SHOWN) {
    // A selected agent further down joins the first eight.
    shown = rows.filter((r, i) => i < SHOWN || (selection?.kind === "agent" && selection.name === r.agent));
  }

  // The callback must stay the same, or every row renders for every change here.
  const select = useRef(onSelect);
  select.current = onSelect;
  const onPick = useCallback((agent: string, span?: ClaimSpan) => {
    setPicked(span ?? null);
    select.current({ kind: "agent", name: agent });
  }, []);
  useEffect(() => {
    if (selection === null) setPicked(null);
  }, [selection]);

  const setDays = (next: Days) =>
    updateSearch((p) => {
      if (next === 7) p.set("days", "7");
      else p.delete("days");
    });

  const title = days === 1 ? "Last 24 hours" : "Last 7 days";
  const empty = days === 1 ? "No claims in the last 24 hours." : "No claims in the last 7 days.";

  return (
    <section id="history" aria-labelledby="history-title" className="flex min-w-0 flex-col gap-3">
      <SectionHeader
        id="history-title"
        title={title}
        summary={history.spans && rows.length > 0 ? <Summary counts={counts} /> : undefined}
      >
        <div role="group" aria-label="Time shown" className="flex gap-2">
          <PixelToggle pressed={days === 1} onClick={() => setDays(1)}>
            24 h
          </PixelToggle>
          <PixelToggle pressed={days === 7} onClick={() => setDays(7)}>
            7 days
          </PixelToggle>
        </div>
      </SectionHeader>
      {history.error && history.spans !== null && (
        <p role="status" className="text-sm text-destructive">
          Couldn't refresh the claims. Showing data from {clock(history.at)}.
        </p>
      )}
      {days === 7 && history.boardError && (
        <p role="status" className="text-sm text-amber-200">
          Couldn't read older work from the board. Some of this week may be missing.
        </p>
      )}
      <PixelPanel className="tl-frame px-3 pb-2 pt-3">
        <div ref={measure} className="min-w-0">
          {plot > 0 && (
            <>
              <div className="flex justify-end">
                <Axis ticks={ticks} width={plot} />
              </div>
              <div className="relative">
                <Grid ticks={ticks} width={plot} left={left} />
                {history.spans === null ? (
                  <Blank>{history.error ? "Not loaded. The claims could not be fetched." : "Loading claims."}</Blank>
                ) : rows.length === 0 ? (
                  <Blank bug>{empty}</Blank>
                ) : (
                  <ul className="relative">
                    {shown.map((row) => (
                      <ClaimRowWithNote
                        key={row.agent}
                        picked={coarse && picked?.agent === row.agent ? picked : null}
                        program={picked ? (programs.get(picked.workId) ?? "") : ""}
                        row={row}
                        view={view}
                        width={plot}
                        stacked={stacked}
                        coarse={coarse}
                        known={live.agents !== null}
                        selected={chosen(row.agent, row.state)}
                        dim={anyChosen && !chosen(row.agent, row.state)}
                        now={view.end}
                        programs={programs}
                        onSelect={onPick}
                        show={tip.show}
                        hide={tip.hide}
                      />
                    ))}
                  </ul>
                )}
                {unloaded > 0 && history.spans !== null && (
                  <Unloaded width={unloaded} left={left} failed={history.error !== ""} />
                )}
              </div>
            </>
          )}
        </div>
        {history.spans !== null && rows.length > SHOWN && (
          <div className="flex justify-center border-t border-dotted border-[#232327] pt-2">
            <PixelButton aria-expanded={all} onClick={() => setAll((v) => !v)}>
              {all ? "Show fewer" : "Show all " + rows.length + " agents"}
            </PixelButton>
          </div>
        )}
      </PixelPanel>
      <PixelTooltip tip={tip}>
        {(span) => <Details span={span} now={view.end} program={programs.get(span.workId) ?? ""} />}
      </PixelTooltip>
    </section>
  );
}

function Details({ span, now, program }: { span: ClaimSpan; now: number; program: string }) {
  return (
    <span className="flex flex-col gap-0.5">
      <span className="flex items-center gap-2 font-pixel text-[11px] leading-[14px]">
        <OutcomeMark outcome={span.outcome} />
        <span>
          {span.kind}: {OUTCOME_WORDS[span.outcome]}
        </span>
      </span>
      <span>{spanTimes(span, now)}</span>
      <span className="font-pixel text-[11px] leading-[14px] text-muted-foreground">{span.workId}</span>
      {program && <span className="text-muted-foreground">{program}</span>}
      {span.note && <span>{span.note}</span>}
    </span>
  );
}

type RowArgs = React.ComponentProps<typeof ClaimRow> & { picked: ClaimSpan | null; program: string };

function ClaimRowWithNote({ picked, program, ...row }: RowArgs) {
  return (
    <>
      <ClaimRow {...row} />
      {picked && (
        <li className="flex list-none gap-2 px-2 pb-2 text-[13px] leading-[18px] [overflow-wrap:anywhere]" aria-live="polite">
          <span className="flex h-[18px] shrink-0 items-center">
            <OutcomeMark outcome={picked.outcome} />
          </span>
          <span className="min-w-0">{spanSentence(picked, row.now, program)}</span>
        </li>
      )}
    </>
  );
}
