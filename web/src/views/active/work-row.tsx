// One piece of work: what it is, who has it or why nobody does, and its note.
import { memo, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";

import { Bug } from "@/components/bug";
import { LifeBar } from "@/components/life-bar";
import { PixelIcon, type IconName } from "@/components/pixel-icon";
import type { AgentStateId } from "@/lib/agent-machine";
import { snap, useDevicePixelRatio } from "@/lib/device-pixels";
import { enc } from "@/lib/api";
import { ago, reopensIn, timeLeft } from "@/lib/format";
import { Link } from "@/lib/router";
import { useNow } from "@/lib/use-now";
import { cn } from "@/lib/utils";
import type { WorkItem, WorkState } from "@/lib/work";

import { filterOf, type Filter } from "./work-order";

export const FILTER_LOOK: Record<Filter, { label: string; icon: IconName; color: string }> = {
  ready: { label: "Ready", icon: "arrow-right", color: "var(--state-idle)" },
  waiting: { label: "Waiting", icon: "clock", color: "#a1a1aa" },
  claimed: { label: "Claimed", icon: "square", color: "var(--state-working)" },
  blocked: { label: "Blocked", icon: "cross", color: "var(--sev-critical)" },
  failed: { label: "Failed", icon: "cross", color: "var(--sev-high)" },
  done: { label: "Done", icon: "tick", color: "#a1a1aa" },
  canceled: { label: "Canceled", icon: "hollow", color: "#71717a" },
  other: { label: "Other", icon: "hollow", color: "#a1a1aa" },
};

const OTHER_STATES: Partial<Record<WorkState, { label: string; icon: IconName }>> = {
  waiting: { label: "Waiting", icon: "clock" },
  failed: { label: "Failed", icon: "cross" },
  canceled: { label: "Canceled", icon: "hollow" },
  other: { label: "Unknown state", icon: "hollow" },
};

/** The agent a row names, "" for none: it can be selected from there. */
export function rowAgent(item: WorkItem): string {
  return item.holder?.agent ?? item.lapsed?.agent ?? (item.stuck || item.ended?.by || "");
}

export interface WorkRowProps {
  item: WorkItem;
  /** The state of the agent this row names: who holds it, or whose lease ran out. */
  agentState: AgentStateId;
  selected: boolean;
  /** Width of the list, to measure notes again when it changes. */
  width: number;
  onAgent: (name: string) => void;
}

function StateSquare({ item }: { item: WorkItem }) {
  const look = FILTER_LOOK[filterOf(item)];
  const other = OTHER_STATES[item.state];
  // Odd, so the mark sits on a whole px in it.
  const side = snap(21, useDevicePixelRatio());
  return (
    <span
      className="pixel-panel work-square flex shrink-0 items-center justify-center"
      data-state={item.state}
      style={{ "--work-color": look.color, width: side, height: side } as CSSProperties}
    >
      <PixelIcon name={other?.icon ?? look.icon} size={12} />
      <span className="sr-only">{other?.label ?? look.label}: </span>
    </span>
  );
}

function Meta({ item }: { item: WorkItem }) {
  const slash = item.program.indexOf("/");
  const link = "work-link inline-block py-0.5 pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center";
  return (
    <p className="flex flex-wrap items-center gap-x-3 font-pixel text-[11px] leading-[14px] text-muted-foreground [overflow-wrap:anywhere]">
      {item.priority === "high" && (
        <span className="flex items-center gap-1 text-sev-high">
          <PixelIcon name="arrow-up" />
          high priority
        </span>
      )}
      <span className="text-foreground">{item.kind}</span>
      {/* The work id is hunt and kind: the kind stands before it already. */}
      {item.hunt ? (
        <Link to={"/hunts?q=" + enc(item.hunt)} className={link} title={"Work " + item.id}>
          {item.hunt}
        </Link>
      ) : (
        item.id !== item.kind && <span>{item.id}</span>
      )}
      {slash > 0 ? (
        <Link to={"/programs/" + enc(item.program.slice(0, slash)) + "/" + enc(item.program.slice(slash + 1))} className={link}>
          {item.program}
        </Link>
      ) : (
        item.program && <span>{item.program}</span>
      )}
      {item.focus && <span>focus {item.focus}</span>}
    </p>
  );
}

function AgentButton({ name, state, onAgent }: { name: string; state: AgentStateId; onAgent: WorkRowProps["onAgent"] }) {
  return (
    <button
      type="button"
      className="work-agent inline-flex min-h-[22px] max-w-full cursor-pointer items-center gap-1.5 text-left align-middle pointer-coarse:min-h-11"
      onClick={() => onAgent(name)}
    >
      <span className="flex shrink-0">
        <Bug name={name} state={state} scale={2} still />
      </span>
      <span className="work-name min-w-0 font-pixel text-[11px] leading-[14px] text-foreground [overflow-wrap:anywhere]">
        {name}
      </span>
    </button>
  );
}

function Lease({ endsAt, expiring }: { endsAt: number; expiring: boolean }) {
  const now = useNow(10_000);
  const left = endsAt - now;
  const tone = left < 5 * 60_000 ? "text-sev-critical" : expiring ? "text-state-paused" : "text-state-working";
  return (
    <span className={cn("flex flex-wrap items-center gap-x-2 font-pixel text-[11px] leading-[14px]", tone)}>
      <LifeBar endsAt={endsAt} expiring={expiring} now={now} />
      <span>{timeLeft(left)} left</span>
    </span>
  );
}

function Ran({ at }: { at: number | null }) {
  const now = useNow(30_000);
  return at === null ? null : <> {ago(now - at)} ago</>;
}

function Reopens({ at }: { at: number }) {
  const now = useNow(30_000);
  return <Reason icon="clock">{reopensIn(at - now)}</Reason>;
}

function Reason({ icon, tone = "text-muted-foreground", children }: { icon: IconName; tone?: string; children: ReactNode }) {
  return (
    <p className={cn("flex items-center gap-1.5 text-[13px] leading-[21px]", tone)}>
      <PixelIcon name={icon} size={12} />
      <span className="min-w-0 [overflow-wrap:anywhere]">{children}</span>
    </p>
  );
}

/** An agent after a word: "on", "by". */
function Named({ word, name, ...props }: { word: string; name: string } & Pick<WorkRowProps, "agentState" | "onAgent">) {
  return (
    <div className="flex min-w-0 max-w-full items-center gap-1.5 text-[13px] text-muted-foreground">
      {word}
      <AgentButton name={name} state={props.agentState} onAgent={props.onAgent} />
    </div>
  );
}

const WAITS_SHOWN = 3;

function waitsFor(titles: string[]): string {
  const more = titles.length - WAITS_SHOWN;
  return "Waits for " + titles.slice(0, WAITS_SHOWN).join(", ") + (more > 0 ? " and " + more + " more" : "");
}

/** How work ended, when and by whom; only board tasks say. */
function ending(item: WorkItem & { ended: NonNullable<WorkItem["ended"]> }, props: Pick<WorkRowProps, "agentState" | "onAgent">): ReactNode {
  const look = FILTER_LOOK[filterOf(item)];
  const { by, you, at } = item.ended;
  return (
    <>
      <Reason icon={look.icon} tone={item.state === "failed" ? "text-sev-high" : undefined}>
        {look.label}
        <Ran at={at} />
        {you && " by you"}
      </Reason>
      {by && <Named word="by" name={by} {...props} />}
    </>
  );
}

/** Who has it, or why it is here; null when there is nothing to say. */
function who({ item, agentState, onAgent }: WorkRowProps): ReactNode {
  if (item.holder) {
    return (
      <>
        <AgentButton name={item.holder.agent} state={agentState} onAgent={onAgent} />
        {item.leaseEndsAt !== null && <Lease endsAt={item.leaseEndsAt} expiring={item.expiring} />}
      </>
    );
  }
  if (item.reason === "lease ended") {
    return (
      <>
        <Reason icon="clock" tone="text-state-paused">
          Lease ran out
          {item.lapsed && <Ran at={item.lapsed.at} />}
        </Reason>
        {item.lapsed && <Named word="on" name={item.lapsed.agent} agentState={agentState} onAgent={onAgent} />}
      </>
    );
  }
  if (item.ended) return ending({ ...item, ended: item.ended }, { agentState, onAgent });
  if (item.stuck || item.reopensAt !== undefined) {
    return (
      <>
        {item.stuck && <Named word="got stuck:" name={item.stuck} agentState={agentState} onAgent={onAgent} />}
        {item.reopensAt !== undefined && <Reopens at={item.reopensAt} />}
      </>
    );
  }
  if (item.state === "waiting") {
    return <Reason icon="clock">{item.waitsFor?.length ? waitsFor(item.waitsFor) : "Waiting, not claimable yet"}</Reason>;
  }
  return null;
}

/** Free text: two lines, then a button for the rest. */
function Note({ text, width, strong }: { text: string; width: number; strong: boolean }) {
  const ref = useRef<HTMLParagraphElement>(null);
  const [open, setOpen] = useState(false);
  const [cut, setCut] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && !open) setCut(el.scrollHeight > el.clientHeight + 1);
  }, [text, width, open]);
  return (
    <div className="flex min-w-0 flex-col items-start">
      <p
        ref={ref}
        className={cn(
          "w-full text-[13px] leading-[18px] [overflow-wrap:anywhere]",
          strong ? "text-foreground" : "text-muted-foreground",
          !open && "line-clamp-2",
        )}
      >
        {text}
      </p>
      {cut && (
        <button
          type="button"
          className="work-more work-link cursor-pointer font-pixel text-[11px] leading-[22px] text-muted-foreground pointer-coarse:min-h-11"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          {open ? "Show less" : "Read all"}
        </button>
      )}
    </div>
  );
}

export const WorkRow = memo(function WorkRow(props: WorkRowProps) {
  const { item, selected, width } = props;
  const blocked = item.state === "blocked";
  const holder = who(props);
  return (
    <li
      className="work-row grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 py-2 pl-2 pr-1 @min-[760px]:grid-cols-[auto_minmax(0,1.8fr)_minmax(0,232px)_minmax(0,1fr)] @min-[760px]:gap-x-4"
      data-selected={selected || undefined}
      style={{ "--work-mark": FILTER_LOOK[filterOf(item)].color } as CSSProperties}
    >
      <StateSquare item={item} />
      <div className="flex min-w-0 flex-col gap-0.5">
        {/* A canceled task steps back. */}
        <p className={cn("text-sm leading-[22px] [overflow-wrap:anywhere]", filterOf(item) === "canceled" && "text-muted-foreground")}>
          {/* The thread is a page of the board, another app: a plain link. */}
          {item.thread ? (
            <a href={item.thread} className="work-link pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center">
              {item.title}
            </a>
          ) : (
            item.title
          )}
        </p>
        <Meta item={item} />
      </div>
      {holder && (
        <div className="col-start-2 flex min-w-0 flex-col items-start gap-0.5 @min-[760px]:col-start-3">{holder}</div>
      )}
      {item.note && (
        <div
          className={cn(
            "col-start-2 min-w-0 @min-[760px]:col-start-4",
            // Nobody holds blocked work: its reason takes the room.
            blocked && !holder && "@min-[760px]:col-span-2 @min-[760px]:col-start-3",
          )}
        >
          <Note text={item.note} width={width} strong={blocked || item.state === "failed"} />
        </div>
      )}
    </li>
  );
});
