// One agent on the chart: a button with its bug, and beside or under it what
// there is room for.
import { memo, type ButtonHTMLAttributes, type Ref } from "react";

import { Bug } from "@/components/bug";
import { LifeBar } from "@/components/life-bar";
import type { LiveAgent } from "@/lib/agent-machine";
import { ago } from "@/lib/format";
import { useNow } from "@/lib/use-now";

import { CHAR } from "./chart-layout";
import { shortName, spoken, workShort } from "./chart-model";

/** A heartbeat this old makes the bug fade, step by step, until Offline. */
const QUIET_MS = 60_000;

function fadeOf(agent: LiveAgent, now: number): number {
  if (agent.state === "offline" || agent.lastSeen === null) return 1;
  const quiet = now - agent.lastSeen - QUIET_MS;
  return quiet < 0 ? 1 : Math.max(0.45, 0.8 - Math.floor(quiet / 20_000) * 0.15);
}

/** Where there is little room the age alone has to do. */
const SHORT_BELOW = 130;

function Heartbeat({ at, short }: { at: number; short: boolean }) {
  const now = useNow();
  return (
    <>
      {!short && "last heartbeat "}
      {ago(now - at)} ago
    </>
  );
}

/** The line under a name. */
function Doing({ agent, short }: { agent: LiveAgent; short: boolean }) {
  const [first, ...rest] = agent.work;
  if (agent.broken) return <>can't be read</>;
  if (!first) return agent.lastSeen === null ? <>no heartbeat</> : <Heartbeat at={agent.lastSeen} short={short} />;
  return (
    <>
      {workShort(first)}
      {rest.length > 0 && " +" + rest.length}
    </>
  );
}

/** Four corner brackets around the selected bug. */
function Reticle({ width, height }: { width: number; height: number }) {
  const [w, h] = [width + 8, height + 8];
  return (
    <svg width={w} height={h} className="pointer-events-none absolute -top-1 -left-1" shapeRendering="crispEdges" fill="#fafafa">
      <path
        d={`M0 0h8v2h-6v6h-2zM${w} 0v8h-2v-6h-6v-2zM0 ${h}v-8h2v6h6v2zM${w} ${h}h-8v-2h6v-6h2z`}
      />
    </svg>
  );
}

export interface ChartBugProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "name"> {
  agent: LiveAgent;
  labelled: boolean;
  scale: 2 | 3 | 4;
  left: number;
  top: number;
  width: number;
  height: number;
  selected: boolean;
  faded: boolean;
  buttonRef: Ref<HTMLButtonElement>;
}

export const ChartBug = memo(function ChartBug({
  agent,
  labelled,
  scale,
  left,
  top,
  width,
  height,
  selected,
  faded,
  buttonRef,
  ...button
}: ChartBugProps) {
  const now = useNow(5_000);
  const spriteW = 11 * scale;
  const spriteH = 10 * scale;
  const spriteX = labelled ? 0 : Math.round((width - spriteW) / 2);
  const ghost = agent.state === "offline";
  const [first] = agent.work;
  const lease = first?.leaseEndsAt != null ? first : null;
  // Under the smallest bugs a full bar is noise: show only leases that run out.
  const bar = lease && (scale > 2 || lease.expiring);
  return (
    <button
      ref={buttonRef}
      type="button"
      data-bug={agent.name}
      aria-label={spoken(agent, now)}
      aria-pressed={selected}
      className="chart-bug"
      style={{ left, top, width, height }}
      {...button}
    >
      <span className="absolute top-0" style={{ left: spriteX, width: spriteW, height: spriteH }}>
        {selected && <Reticle width={spriteW} height={spriteH} />}
        {!agent.reports && (
          <span className="absolute -inset-1 border border-dashed border-zinc-400" aria-hidden="true" />
        )}
        <span
          className="chart-sprite block"
          data-sprite
          style={{ opacity: (faded ? 0.4 : 1) * (ghost ? 0.75 : fadeOf(agent, now)), transformOrigin: `${scale * 5.5}px ${scale * 5.5}px` }}
        >
          <Bug name={agent.name} state={agent.state} scale={scale} />
        </span>
      </span>
      {labelled ? (
        <span
          className="chart-still absolute top-px block min-w-0"
          style={{ left: spriteW + 11, width: width - spriteW - 11, opacity: faded ? 0.75 : 1 }}
        >
          <span className="chart-name block truncate font-pixel text-[11px] leading-[14px] text-foreground">
            {shortName(agent.name, Math.floor((width - spriteW - 11) / CHAR))}
          </span>
          <span className="block truncate text-xs leading-4 text-muted-foreground">
            <Doing agent={agent} short={width - spriteW - 11 < SHORT_BELOW} />
          </span>
          {lease && (
            <span className="mt-1 flex leading-[0]" style={{ color: `var(--state-${agent.state})` }}>
              <LifeBar endsAt={lease.leaseEndsAt} expiring={lease.expiring} now={now} size={4} />
            </span>
          )}
        </span>
      ) : (
        bar && (
          <span
            className="chart-still absolute flex justify-center leading-[0]"
            style={{
              left: spriteX,
              width: spriteW,
              top: spriteH + 3,
              color: `var(--state-${agent.state})`,
              opacity: faded ? 0.4 : 1,
            }}
          >
            <LifeBar endsAt={lease.leaseEndsAt} expiring={lease.expiring} now={now} size={scale === 4 ? 3 : scale === 3 ? 2 : 1} />
          </span>
        )
      )}
      <span
        aria-hidden="true"
        data-tag
        className="chart-tag pointer-events-none absolute bottom-full mb-1 -translate-x-1/2 border bg-zinc-900 px-1 font-pixel text-[11px] leading-[14px] whitespace-nowrap text-foreground"
        style={{ left: spriteX + spriteW / 2, borderColor: `var(--state-${agent.state})` }}
      >
        {shortName(agent.name, 18)}
      </span>
    </button>
  );
});
