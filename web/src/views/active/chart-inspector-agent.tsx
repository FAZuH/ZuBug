// A selected agent: who it is, what you can tell it, what it can do next, what
// it holds and what it did today.
import { useEffect, useState, type ReactNode } from "react";

import { LifeBar } from "@/components/life-bar";
import { PixelButton } from "@/components/pixel-button";
import type { IconName } from "@/components/pixel-icon";
import { PixelPanel } from "@/components/pixel-panel";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { AGENT_STATES, nextMoves, type LiveAgent, type NextMove } from "@/lib/agent-machine";
import type { AgentControlAction, AgentControlArgs } from "@/lib/agents";
import { ago, clock, timeLeft } from "@/lib/format";
import { spansOf, type HistorySnapshot } from "@/lib/history";
import type { LiveSnapshot } from "@/lib/live";
import { Link } from "@/lib/router";
import type { AgentControl } from "@/lib/use-agent-control";
import { useNow } from "@/lib/use-now";
import type { ClaimSpan } from "@/lib/work";

import { CrispBug, CrispIcon } from "./chart-crisp";
import { Heading, StateWord, WorkLink, stateText } from "./chart-inspector-rows";
import { ActorMark } from "./chart-inspector-state";
import { UNREADABLE } from "./chart-model";

const DAY_MS = 24 * 3_600_000;
const CLAIMS_SHOWN = 8;
const SILENCE_MS = 120_000;

function Sentence({ agent, now }: { agent: LiveAgent; now: number }) {
  const [first, ...rest] = agent.work;
  const more = rest.length > 0 ? " and " + rest.length + " more" : "";
  const lease = first?.leaseEndsAt != null ? " The lease ends in " + timeLeft(first.leaseEndsAt - now) + "." : "";
  if (agent.broken) return <>Its presence record can't be read, so its state is unknown.</>;
  if (!agent.reports) {
    return (
      <>
        This agent sends no heartbeat. It is shown here because it holds a claim
        {first?.leaseEndsAt != null ? " that is valid until " + clock(first.leaseEndsAt) : ""}.
      </>
    );
  }
  switch (agent.state) {
    case "working":
      return (
        <>
          Working on {first.title}
          {more}.{lease}
        </>
      );
    case "holding":
      return (
        <>
          Holds {first.title}
          {more} but is not running.{lease}
        </>
      );
    case "busy":
      return <>Running, and holds no work.</>;
    case "idle":
      return <>Not running, and holds no work.</>;
    case "paused":
      return (
        <>
          {agent.stopped
            ? "Stopped by you: it was told to stop and report where it stopped."
            : "Paused by you. Its tools that change things are refused until you resume it."}
          {first && " It holds " + first.title + more + "." + lease}
        </>
      );
    default:
      return (
        <>
          {agent.lastSeen === null ? "No heartbeat." : "No heartbeat for " + ago(now - agent.lastSeen) + "."}
          {first && " It still holds " + first.title + more + "." + lease}
        </>
      );
  }
}

/** When the clock will make a move, in words. */
function clockNote(move: NextMove, agent: LiveAgent, now: number): string {
  if (move.edge === "expire") {
    const ends = agent.work[0]?.leaseEndsAt;
    return ends != null ? "lease ends in " + timeLeft(ends - now) : "when the lease ends";
  }
  return agent.lastSeen === null ? "after 2 min of silence" : "after " + timeLeft(agent.lastSeen + SILENCE_MS - now) + " of silence";
}

function Next({ agent, now }: { agent: LiveAgent; now: number }) {
  const moves = nextMoves(agent);
  if (!moves.length) return null;
  return (
    <section aria-labelledby="next-title">
      <Heading id="next-title">What can happen next</Heading>
      <ul className="mt-2 flex flex-col gap-2">
        {moves.map((move) => {
          const to = move.to === "online" || move.to === "initial" ? null : move.to;
          // A silent minute is normal between heartbeats; count down only after it.
          const quiet = move.edge === "lost" && agent.lastSeen !== null && now - agent.lastSeen < 60_000;
          return (
            <li key={move.edge} className="flex min-w-0 gap-3">
              <span className="pt-1 leading-[0]" style={{ color: to ? `var(--state-${to})` : "#a1a1aa" }}>
                <CrispIcon name="arrow-right" />
              </span>
              <span className="min-w-0 text-[13px] leading-5">
                <span className="block [overflow-wrap:anywhere]">{move.sentence}</span>
                <span className="flex flex-wrap items-start gap-x-2 text-xs leading-4 text-muted-foreground">
                  <ActorMark who={move.who} />
                  <span aria-hidden="true">·</span>
                  <span style={{ color: to ? stateText(to) : undefined }}>{to ? AGENT_STATES[to].label : "back online"}</span>
                  {move.who === "clock" && !quiet && (
                    <>
                      <span aria-hidden="true">·</span>
                      <span>{clockNote(move, agent, now)}</span>
                    </>
                  )}
                </span>
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

const OUTCOME: Record<ClaimSpan["outcome"], { icon: IconName; tone: string; text: string }> = {
  done: { icon: "tick", tone: "text-emerald-400", text: "done" },
  blocked: { icon: "cross", tone: "text-sev-critical", text: "blocked" },
  failed: { icon: "cross", tone: "text-sev-high", text: "failed" },
  canceled: { icon: "hollow", tone: "text-zinc-500", text: "canceled" },
  lapsed: { icon: "clock", tone: "text-state-paused", text: "lease ran out" },
  open: { icon: "square", tone: "text-state-working", text: "still held" },
  unknown: { icon: "hollow", tone: "text-zinc-400", text: "end not logged" },
};

function Today({ history, name, now }: { history: HistorySnapshot; name: string; now: number }) {
  const spans = spansOf(history.spans, name)
    .filter((s) => s.end === null || s.end >= now - DAY_MS)
    .reverse();
  return (
    <section aria-labelledby="today-title">
      <Heading id="today-title">Last 24 hours</Heading>
      {history.spans === null ? (
        <p className="mt-2 text-[13px] leading-5 text-muted-foreground">{history.error ? "Couldn't load the claims." : "Loading claims."}</p>
      ) : spans.length === 0 ? (
        <p className="mt-2 text-[13px] leading-5 text-muted-foreground">No claims.</p>
      ) : (
        <ul className="mt-2 flex flex-col gap-2 text-xs leading-4">
          {spans.slice(0, CLAIMS_SHOWN).map((span) => {
            const { icon, tone, text } = OUTCOME[span.outcome];
            return (
              <li key={span.workId + span.start + span.end} className="flex min-w-0 gap-2">
                <span className={"pt-1 leading-[0] " + tone}>
                  <CrispIcon name={icon} />
                </span>
                <span className="shrink-0 font-pixel text-[11px] leading-4 text-muted-foreground">
                  {span.start === null ? "earlier" : clock(span.start)}
                  {" – "}
                  {span.end === null ? "now" : clock(span.end)}
                </span>
                <span className="min-w-0 truncate" title={span.note || undefined}>
                  {span.kind}
                  <span className="text-muted-foreground">, {text}</span>
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {spans.length > CLAIMS_SHOWN && (
        <p className="mt-2 font-pixel text-[11px] leading-4 text-muted-foreground">+{spans.length - CLAIMS_SHOWN} more in the list below</p>
      )}
    </section>
  );
}

function Held({ agent, live, now }: { agent: LiveAgent; live: LiveSnapshot; now: number }) {
  const lapsed = (live.work ?? []).filter(
    (w) => w.lapsed?.agent === agent.name && (w.lapsed.at === null || now - w.lapsed.at <= DAY_MS),
  );
  if (!agent.work.length && !lapsed.length) return null;
  return (
    <section aria-labelledby="held-title">
      <Heading id="held-title">Work it holds</Heading>
      {!agent.work.length && <p className="mt-2 text-[13px] leading-5 text-muted-foreground">Nothing now.</p>}
      <ul className="mt-2 flex flex-col gap-3">
        {agent.work.map((w) => (
          <li key={w.id} className="min-w-0 text-[13px] leading-5 [overflow-wrap:anywhere]">
            <WorkLink work={w} />
            <span className="block text-xs leading-4 text-muted-foreground">
              {w.kind}
              {w.part && " " + w.part}
              {w.program && " · "}
              {w.program && (
                <Link to={"/programs/" + w.program.split("/").map(encodeURIComponent).join("/")} className="underline-offset-2 hover:underline">
                  {w.program}
                </Link>
              )}
            </span>
            {w.leaseEndsAt !== null && (
              <span className="mt-1 flex h-4 items-center gap-2 text-xs" style={{ color: stateText(agent.state) }}>
                <LifeBar endsAt={w.leaseEndsAt} expiring={w.expiring} now={now} />
                <span className="font-pixel text-[11px] text-foreground">{timeLeft(w.leaseEndsAt - now)} left</span>
              </span>
            )}
          </li>
        ))}
        {lapsed.map((w) => (
          <li key={w.id} className="flex min-w-0 gap-2 text-xs leading-4 text-muted-foreground">
            <span className="pt-1 leading-[0] text-state-paused">
              <CrispIcon name="clock" />
            </span>
            <span className="min-w-0 [overflow-wrap:anywhere]">
              Its lease on <WorkLink work={w} /> ran out{w.lapsed!.at === null ? "" : ", " + ago(now - w.lapsed!.at) + " ago"}.
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

function Facts({ agent, now }: { agent: LiveAgent; now: number }) {
  const rows: [string, ReactNode][] = [
    ["Machine", agent.machine],
    ["Session", agent.session],
    ["Project", agent.project],
    ["First seen", agent.firstSeen === null ? "" : ago(now - agent.firstSeen) + " ago"],
    ["Last heartbeat", agent.lastSeen === null ? "none" : ago(now - agent.lastSeen) + " ago"],
  ];
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 border-t border-zinc-800 pt-3 text-xs leading-4">
      {rows
        .filter(([, value]) => value)
        .map(([term, value]) => (
          <div key={term} className="contents">
            <dt className="text-muted-foreground">{term}</dt>
            <dd className="[overflow-wrap:anywhere]">{value}</dd>
          </div>
        ))}
    </dl>
  );
}

function Commands({ agent, control }: { agent: LiveAgent; control: AgentControl }) {
  const [sent, setSent] = useState<AgentControlAction | null>(null);
  const [writing, setWriting] = useState(false);
  const [text, setText] = useState("");
  const paused = agent.state === "paused";
  const run = (action: AgentControlAction, args?: AgentControlArgs) => {
    setSent(action);
    void control.run(agent.name, action, args);
  };
  const busy = (action: AgentControlAction) => control.pending && sent === action;

  // The dialog stays open until the server took the message.
  useEffect(() => {
    if (sent !== "message" || control.pending || control.error || !control.notice) return;
    setWriting(false);
    setText("");
  }, [sent, control.pending, control.error, control.notice]);

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap gap-2">
        <PixelButton
          className="min-h-8"
          icon={paused ? "play" : "pause"}
          tint={paused ? (agent.resumeTo ?? "idle") : "paused"}
          busy={busy("pause") || busy("resume")}
          onClick={() => run(paused ? "resume" : "pause")}
        >
          {paused ? "Resume" : "Pause"}
        </PixelButton>
        <PixelButton className="min-h-8" icon="stop" busy={busy("stop")} disabled={agent.stopped} onClick={() => run("stop")}>
          Stop
        </PixelButton>
        <PixelButton className="min-h-8" icon="message" onClick={() => setWriting(true)}>
          Message
        </PixelButton>
      </div>
      {agent.state === "offline" && (
        <p className="text-xs leading-4 text-muted-foreground">It gets the command when it reports again.</p>
      )}
      {sent && control.error && (
        <p role="alert" className="text-[13px] leading-[18px] text-red-300 [overflow-wrap:anywhere]">
          {control.error}
        </p>
      )}
      {sent && !control.error && control.notice && (
        <p className="text-xs leading-4 text-muted-foreground [overflow-wrap:anywhere]">{control.notice}</p>
      )}

      <Dialog open={writing} onOpenChange={setWriting}>
        <DialogContent className="rounded-none">
          <DialogHeader>
            <DialogTitle className="leading-5">Message the agent</DialogTitle>
            <DialogDescription className="[overflow-wrap:anywhere]">
              {agent.name} gets it in its session.
            </DialogDescription>
          </DialogHeader>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              if (text.trim()) run("message", { text });
            }}
          >
            <Input
              autoFocus
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder="what should the agent do next?"
              aria-label="Message text"
            />
            {sent === "message" && control.error && (
              <p role="alert" className="text-sm text-red-300 [overflow-wrap:anywhere]">
                {control.error}
              </p>
            )}
            <PixelButton type="submit" icon="message" className="w-fit" busy={busy("message")} disabled={!text.trim()}>
              Queue message
            </PixelButton>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}

interface AgentPanelProps {
  agent: LiveAgent;
  live: LiveSnapshot;
  history: HistorySnapshot;
  control: AgentControl;
}

export function AgentPanel({ agent, live, history, control }: AgentPanelProps) {
  const now = useNow(5_000);
  const known = agent.name !== UNREADABLE;
  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-3">
        <PixelPanel tint={agent.state === "offline" ? undefined : agent.state} className="h-[108px] shrink-0 p-6">
          {/* From the left, not centred: half of an odd width is half a pixel. */}
          <CrispBug name={agent.name} state={agent.state} scale={6} still={false} />
        </PixelPanel>
        <div className="min-w-0">
          <h2 className="font-pixel text-[22px] leading-[28px] [overflow-wrap:anywhere]">{agent.name}</h2>
          <p className="font-pixel text-[11px] leading-4">
            <StateWord id={agent.state} />
          </p>
        </div>
        <p className="text-sm leading-5 [overflow-wrap:anywhere]">
          <Sentence agent={agent} now={now} />
        </p>
        {known && agent.reports && !agent.broken && <Commands key={agent.name} agent={agent} control={control} />}
      </div>
      <Next agent={agent} now={now} />
      <Held agent={agent} live={live} now={now} />
      {known && <Today history={history} name={agent.name} now={now} />}
      {agent.reports && !agent.broken && <Facts agent={agent} now={now} />}
    </div>
  );
}
