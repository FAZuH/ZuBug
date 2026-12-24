// A small echo of the state chart: the six states with their bugs.
import type { CSSProperties } from "react";

import { Bug } from "@/components/bug";
import { SectionHeader } from "@/components/page-header";
import { AGENT_STATES, ROSTER_ORDER, type LiveAgent } from "@/lib/agent-machine";
import { SPRITE_COLUMNS, SPRITE_ROWS } from "@/lib/bug-sprite";
import { pixelBox, useDevicePixelRatio } from "@/lib/device-pixels";
import { useLive } from "@/lib/live";
import { Link } from "@/lib/router";
import { useWidth } from "@/lib/use-width";
import { cn } from "@/lib/utils";

const NAME = 80;
const COUNT = 44;
const MORE = 36;
/** 32 px from bug to bug is a whole number of device pixels at any common scale. */
const BUG = 22 + 10;
const RECENT_MS = 24 * 3_600_000;

/** Offline agents that left long ago stay a number, as on /active. */
function shown(agents: LiveAgent[], now: number): LiveAgent[] {
  return agents
    .filter((a) => a.state !== "offline" || a.work.length > 0 || now - (a.lastSeen ?? 0) < RECENT_MS)
    .sort((a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0));
}

const WORK: [string, string][] = [
  ["ready", "ready"],
  ["claimed", "claimed"],
  ["blocked", "blocked"],
];

/**
 * `Bug` centres its drawing with a margin, which at 125% is not a whole number
 * of device pixels: this moves it sideways onto the next one. In rows of 32 or
 * 48 px its top already falls on one.
 */
function useNudge(): CSSProperties {
  const dpr = useDevicePixelRatio();
  const box = pixelBox(SPRITE_COLUMNS, SPRITE_ROWS, 2, dpr);
  return { position: "relative", left: Math.round(box.marginX * dpr) / dpr - box.marginX };
}

export function RightNow() {
  const nudge = useNudge();
  const { agents, work, agentsError, workError, boardError, boardAt, agentsAt } = useLive();
  const [ref, width] = useWidth<HTMLUListElement>();
  const room = Math.max(0, width - NAME - COUNT - 22);

  return (
    <section aria-labelledby="ov-now" className="flex min-w-0 flex-col gap-3">
      <div className="flex min-h-8 items-center">
        <SectionHeader id="ov-now" title="Right now" />
      </div>
      {agentsError && (
        <p role="alert" className="text-sm text-amber-200">
          {agents ? "Couldn't refresh the agents." : "Couldn't load the agents."}
        </p>
      )}
      <ul ref={ref} className="flex flex-col border-t border-zinc-800">
        {ROSTER_ORDER.map((state) => {
          const here = (agents ?? []).filter((a) => a.state === state);
          const bugs = shown(here, agentsAt);
          const fits = Math.floor(room / BUG);
          const drawn = bugs.slice(0, bugs.length === here.length && bugs.length <= fits ? fits : Math.floor((room - MORE) / BUG));
          const rest = here.length - drawn.length;
          const label = AGENT_STATES[state].label;
          return (
            <li key={state} className="border-b border-zinc-800">
              <Link
                to={"/active?state=" + state}
                className="group flex h-8 items-center pointer-coarse:h-12"
                aria-label={label + (agents ? ", " + here.length + (here.length === 1 ? " agent" : " agents") : "")}
              >
                <span
                  className={cn("shrink-0 font-pixel text-[11px] leading-[14px] group-hover:underline")}
                  style={{ width: NAME, color: here.length ? (state === "offline" ? "#a1a1aa" : `var(--state-${state})`) : "#8b8b94" }}
                >
                  {label}
                </span>
                <span className="flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden">
                  {drawn.map((a) => (
                    <span key={a.name} className="flex shrink-0" style={nudge}>
                      <Bug name={a.name} state={a.state} scale={2} />
                    </span>
                  ))}
                  {rest > 0 && (
                    <span className="shrink-0 font-pixel text-[11px] leading-[14px] text-muted-foreground">+{rest}</span>
                  )}
                </span>
                <span
                  className={cn(
                    "shrink-0 text-right font-pixel text-[22px] leading-[28px]",
                    !here.length && "text-muted-foreground",
                  )}
                  style={{ width: COUNT }}
                >
                  {agents ? here.length : "·"}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
      {work === null ? (
        <p className="text-sm text-muted-foreground" role={workError ? "alert" : undefined}>
          {workError ? "Couldn't load the work. Agents that hold work may show as Busy or Idle." : "Loading work."}
        </p>
      ) : (
        <p className="flex flex-wrap items-baseline gap-x-1.5 text-sm text-muted-foreground">
          <span>Work:</span>
          {WORK.map(([state, word], i) => (
            <span key={state}>
              <Link to={"/active?work=" + state} className="ov-textlink">
                <span className="font-pixel text-[11px]">{work.filter((w) => w.state === state).length}</span> {word}
              </Link>
              {i < WORK.length - 1 ? "," : ""}
            </span>
          ))}
          {workError && <span className="basis-full text-amber-200">Couldn't refresh the work.</span>}
          {boardError && (
            <span className="basis-full text-amber-200">
              {boardAt ? "Work from the board is old." : "Work from the board is missing."}
            </span>
          )}
        </p>
      )}
    </section>
  );
}
