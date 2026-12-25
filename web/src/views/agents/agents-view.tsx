// /agents: every agent as a row, narrowed by the filters in the URL.
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { MultiSelect } from "@/components/filter-controls";
import { LifeBar } from "@/components/life-bar";
import { PageHeader } from "@/components/page-header";
import { PixelButton, PixelToggle } from "@/components/pixel-button";
import { ErrorAlert, LoadingRows } from "@/components/shared";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  facetValues,
  FILTER_PARAMS,
  hasStatus,
  narrow,
  queryOf,
  SEEN_FILTERS,
  sortAgents,
  SORTS,
  STATUS_FILTERS,
  STATUS_LABELS,
  statusCounts,
  type AgentQuery,
  type StatusFilter,
} from "@/lib/agent-list";
import { statusSentence, type LiveAgent } from "@/lib/agent-machine";
import type { AgentControlAction, AgentControlArgs } from "@/lib/agents";
import { writeMulti } from "@/lib/filters";
import { ago, plural, timeLeft } from "@/lib/format";
import { applyPresence, NO_BOARD, refreshLive, useFastLive, useLive } from "@/lib/live";
import { Link, updateSearch } from "@/lib/router";
import { useAgentControl } from "@/lib/use-agent-control";
import { useNow } from "@/lib/use-now";
import { cn } from "@/lib/utils";
import { CrispBug } from "@/views/active/chart-crisp";
import { StateWord, WorkLink } from "@/views/active/chart-inspector-rows";

const NOTICE_MS = 6_000;

function setFilter(key: string, value: string, unset: string) {
  updateSearch((p) => {
    if (value === unset) p.delete(key);
    else p.set(key, value);
  });
}

function clearFilters() {
  updateSearch((p) => FILTER_PARAMS.forEach((key) => p.delete(key)));
}

function StatusTabs({ query, agents }: { query: AgentQuery; agents: LiveAgent[] }) {
  const counts = statusCounts(agents);
  const row = useRef<HTMLDivElement>(null);
  // On a phone the tabs scroll: a link must not leave the chosen one out of sight.
  useEffect(() => {
    row.current?.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [query.status]);
  return (
    <div ref={row} role="group" aria-label="Status" className="-mx-1 flex gap-2 overflow-x-auto px-1 py-1 md:flex-wrap">
      {STATUS_FILTERS.map((status: StatusFilter) => (
        <PixelToggle
          key={status}
          className="shrink-0 whitespace-nowrap"
          pressed={query.status === status}
          count={counts[status]}
          mark={
            status !== "all" && status !== "online" ? (
              <span className="size-2" style={{ background: `var(--state-${status})` }} />
            ) : undefined
          }
          onClick={() => setFilter("status", status, "all")}
        >
          {STATUS_LABELS[status]}
        </PixelToggle>
      ))}
    </div>
  );
}

function Pick<T extends string>({
  label,
  value,
  options,
  onPick,
  prefix,
  className,
}: {
  label: string;
  value: T;
  options: [T, string][];
  onPick: (value: T) => void;
  /** Said before the value where no label stands beside the control. */
  prefix?: string;
  className?: string;
}) {
  return (
    <Select value={value} onValueChange={(v) => onPick(v as T)}>
      <SelectTrigger aria-label={label} className={cn("min-w-0", className)}>
        {prefix && <span className="text-muted-foreground md:hidden">{prefix}</span>}
        <span className="min-w-0 flex-1 truncate text-left">
          <SelectValue />
        </span>
      </SelectTrigger>
      <SelectContent>
        {options.map(([id, text]) => (
          <SelectItem key={id} value={id}>
            {text}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function Filters({ query, agents, search }: { query: AgentQuery; agents: LiveAgent[]; search: string }) {
  const machines = facetValues(agents, "machine", query.machines);
  const projects = facetValues(agents, "project", query.projects);
  return (
    <div className="grid grid-cols-2 gap-2 md:flex md:flex-wrap md:items-center">
      <Input
        type="search"
        aria-label="Search agents"
        placeholder="Search name, machine, work…"
        value={query.q}
        onChange={(e) => setFilter("q", e.target.value, "")}
        className="col-span-2 h-9 md:w-64"
      />
      {(machines.length > 1 || query.machines.length > 0) && (
        <MultiSelect label="machines" paramKey="machine" search={search} options={machines} />
      )}
      {(projects.length > 1 || query.projects.length > 0) && (
        <MultiSelect label="projects" paramKey="project" search={search} options={projects} />
      )}
      <Pick
        label="Last seen"
        value={query.seen}
        options={Object.entries(SEEN_FILTERS).map(([id, f]) => [id as AgentQuery["seen"], f.label])}
        onPick={(v) => setFilter("seen", v, "any")}
        className="w-full md:w-auto"
      />
      <span className="flex min-w-0 items-center gap-2 md:ml-auto">
        <span className="hidden text-xs text-muted-foreground md:inline">Sort</span>
        <Pick
          label="Sort by"
          prefix="Sort:"
          value={query.sort}
          options={Object.entries(SORTS).map(([id, text]) => [id as AgentQuery["sort"], text])}
          onPick={(v) => setFilter("sort", v, "status")}
          className="w-full md:w-40"
        />
      </span>
    </div>
  );
}

function Chips({ query }: { query: AgentQuery }) {
  const drop = (key: "machine" | "project", values: string[], value: string) =>
    updateSearch((p) => writeMulti(p, key, values.filter((v) => v !== value)));
  const chips = [
    ...query.machines.map((v) => ({ text: "Machine: " + v, remove: () => drop("machine", query.machines, v) })),
    ...query.projects.map((v) => ({ text: "Project: " + v, remove: () => drop("project", query.projects, v) })),
    ...(query.seen === "any" ? [] : [{ text: SEEN_FILTERS[query.seen].label, remove: () => setFilter("seen", "any", "any") }]),
  ];
  if (!chips.length && !query.q && query.status === "all") return null;
  return (
    <div className="flex flex-wrap items-center gap-2 text-xs">
      {chips.map((chip) => (
        <button
          key={chip.text}
          type="button"
          onClick={chip.remove}
          aria-label={"Remove filter " + chip.text}
          className="inline-flex max-w-full items-center gap-2 rounded-full border bg-secondary px-3 py-1 hover:border-zinc-400"
        >
          <span className="min-w-0 truncate">{chip.text}</span>
          <span aria-hidden="true" className="text-muted-foreground">
            ×
          </span>
        </button>
      ))}
      <button type="button" onClick={clearFilters} className="px-1 text-muted-foreground underline underline-offset-2 hover:text-foreground">
        Clear filters
      </button>
    </div>
  );
}

// A table where the list itself is wide enough, else one card a row.
const COLUMNS = "@4xl:grid-cols-[minmax(0,1.2fr)_7rem_minmax(0,1.4fr)_17.5rem]";

interface RowProps {
  agent: LiveAgent;
  /** The server lists no work, so "none" must not be said. */
  noBoard: boolean;
  now: number;
  busy: AgentControlAction | null;
  /** A command is on its way: no second one can be sent. */
  sending: boolean;
  onCommand: (agent: LiveAgent, action: AgentControlAction) => void;
}

function Row({ agent, noBoard, now, busy, sending, onCommand }: RowProps) {
  const where = [agent.machine, agent.project].filter(Boolean).join(" · ");
  const [first, ...rest] = agent.work;
  const paused = agent.state === "paused";
  // Without a readable heartbeat there is nobody to tell.
  const commands = agent.reports && !agent.broken;
  return (
    <li data-agent={agent.name} className={"grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-2 px-4 py-3 " + COLUMNS}>
      {/* Name and machine are one link: a full touch target without a gap between them. */}
      <Link to={"/active?agent=" + encodeURIComponent(agent.name)} className="group flex min-w-0 items-center gap-3 pointer-coarse:min-h-11">
        <span className="w-9 shrink-0">
          <CrispBug name={agent.name} state={agent.state} scale={3} />
        </span>
        <span className="min-w-0">
          <span className="line-clamp-2 font-pixel text-[11px] leading-5 underline-offset-2 [overflow-wrap:anywhere] group-hover:underline" title={agent.name}>
            {agent.name}
          </span>
          {where && (
            <span className="line-clamp-2 text-xs text-muted-foreground [overflow-wrap:anywhere]" title={where}>
              {where}
            </span>
          )}
        </span>
      </Link>
      <div className="self-start text-right @4xl:self-center @4xl:text-left">
        <div className="font-pixel text-[11px] leading-5">
          <StateWord id={agent.state} />
        </div>
        <div className="whitespace-nowrap text-xs text-muted-foreground">
          {agent.lastSeen === null ? "never seen" : "seen " + ago(now - agent.lastSeen) + " ago"}
        </div>
      </div>
      <div className="col-span-2 min-w-0 text-[13px] leading-5 @4xl:col-span-1">
        {first ? (
          <>
            <WorkLink work={first} clamp />
            <span className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
              {first.leaseEndsAt !== null && (
                <>
                  <LifeBar endsAt={first.leaseEndsAt} expiring={first.expiring} now={now} />
                  <span>lease ends in {timeLeft(first.leaseEndsAt - now)}</span>
                </>
              )}
              {rest.length > 0 && <span>+{plural(rest.length, "more claim", "more claims")}</span>}
            </span>
          </>
        ) : (
          !noBoard && <span className="text-muted-foreground">No claim</span>
        )}
      </div>
      {commands ? (
        <div className="col-span-2 grid max-w-md grid-cols-[1fr_1.1fr_0.8fr] gap-2 @4xl:col-span-1 @4xl:grid-cols-[5.75rem_6.25rem_4.5rem] [&>button]:gap-1.5 [&>button]:whitespace-nowrap [&>button]:px-2">
          <PixelButton
            icon={paused ? "play" : "pause"}
            tint={paused ? (agent.resumeTo ?? "idle") : undefined}
            busy={busy === "pause" || busy === "resume"}
            disabled={sending && busy !== "pause" && busy !== "resume"}
            onClick={() => onCommand(agent, paused ? "resume" : "pause")}
            aria-label={(paused ? "Resume " : "Pause ") + agent.name}
          >
            {paused ? "Resume" : "Pause"}
          </PixelButton>
          <PixelButton icon="message" onClick={() => onCommand(agent, "message")} aria-label={"Message " + agent.name}>
            Message
          </PixelButton>
          <PixelButton
            icon="stop"
            busy={busy === "stop"}
            disabled={agent.stopped || (sending && busy !== "stop")}
            onClick={() => onCommand(agent, "stop")}
            aria-label={"Stop " + agent.name}
          >
            Stop
          </PixelButton>
        </div>
      ) : (
        <p className="col-span-2 text-xs text-muted-foreground @4xl:col-span-1">
          {agent.broken ? "Its heartbeat could not be read." : "No heartbeat, so it takes no commands."}
        </p>
      )}
    </li>
  );
}

/** The open dialog; `tried` once it has sent its command. */
type Asking = { agent: LiveAgent; action: "message" | "stop"; tried: boolean } | null;

export function AgentsView({ search }: { search: string }) {
  useFastLive();
  const { agents, work, noBoard, workError, agentsAt, agentsError } = useLive();
  const now = useNow(5_000);
  const query = queryOf(search);
  const [sent, setSent] = useState<{ agent: string; action: AgentControlAction } | null>(null);
  const [asking, setAsking] = useState<Asking>(null);
  // Radix keeps the content mounted through the exit animation: keep what it
  // showed instead of rendering the null state while it closes.
  const lastAsking = useRef<Asking>(null);
  if (asking) lastAsking.current = asking;
  const shownAsking = asking ?? lastAsking.current;
  const [text, setText] = useState("");
  const [toast, setToast] = useState(false);
  // Where the focus goes back to when a dialog closes.
  const opener = useRef<{ button: HTMLElement; agent: string } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  // The agent of the last command the server took.
  const [done, setDone] = useState<{ agent: string } | null>(null);

  /** The button that was used may be disabled now, or gone with its row. */
  const focusBack = (agent: string, button?: HTMLElement) => {
    if (button?.isConnected && !button.matches(":disabled")) return button.focus();
    const row = list.current?.querySelector(`[data-agent="${CSS.escape(agent)}"]`);
    (row?.querySelector<HTMLElement>("button:not(:disabled)") ?? list.current)?.focus({ preventScroll: true });
  };

  // A row that moves takes the focus off its button, and so does disabling it.
  const focused = document.activeElement;
  useLayoutEffect(() => {
    if (!(focused instanceof HTMLElement) || !list.current?.contains(focused)) return;
    const lost = document.activeElement === document.body || (document.activeElement === focused && focused.matches(":disabled"));
    const agent = focused.closest("[data-agent]")?.getAttribute("data-agent");
    // Waiting for an answer disables buttons for a moment only.
    if (lost && !control.pending) focusBack(agent ?? "", focused);
  });
  useLayoutEffect(() => {
    if (done && document.activeElement === document.body) focusBack(done.agent);
  }, [done]);

  const control = useAgentControl((agent, result) => {
    if (result.presence) applyPresence(agent, result.presence);
    void refreshLive();
    setAsking((open) => (open?.tried && open.agent.name === agent ? null : open));
    setDone({ agent });
  });

  const send = (agent: string, action: AgentControlAction, args?: AgentControlArgs) => {
    if (control.pending) return;
    setSent({ agent, action });
    setToast(true);
    void control.run(agent, action, args);
  };

  const onCommand = (agent: LiveAgent, action: AgentControlAction) => {
    if (action !== "message" && action !== "stop") return send(agent.name, action);
    opener.current = { button: document.activeElement as HTMLElement, agent: agent.name };
    setText("");
    setToast(false);
    setAsking({ agent, action, tried: false });
  };

  const closeDialog = () => {
    // An error was shown in the dialog, or before it: do not bring it back.
    if (control.error) setToast(false);
    setAsking(null);
  };

  useEffect(() => {
    if (!toast || !control.notice) return;
    const timer = setTimeout(() => setToast(false), NOTICE_MS);
    return () => clearTimeout(timer);
  }, [toast, control.notice]);

  const narrowed = narrow(agents ?? [], query, now);
  const shown = sortAgents(
    narrowed.filter((a) => hasStatus(a, query.status)),
    query.sort,
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        title="Agents"
        sentence={agents === null && agentsError ? "No agents to show." : statusSentence(agents, work)}
        updatedAt={agentsAt}
        onRefresh={() => void refreshLive()}
      />
      {agentsError && (
        <ErrorAlert title="Couldn't load agents." onRetry={() => void refreshLive()}>
          <p>{agents ? "Showing what was loaded last." : "Try again in a moment."}</p>
        </ErrorAlert>
      )}
      {workError && <ErrorAlert title="Couldn't load the work." onRetry={() => void refreshLive()}>
          <p>Agents that hold a claim may show as Busy or Idle.</p>
        </ErrorAlert>}
      {noBoard && agents !== null && <p className="text-sm text-muted-foreground">{NO_BOARD}</p>}
      {agents === null ? (
        !agentsError && <LoadingRows />
      ) : (
        <>
          {agents.length > 0 && (
            <>
              <StatusTabs query={query} agents={narrowed} />
              <Filters query={query} agents={agents} search={search} />
              <Chips query={query} />
              <p className="text-xs text-muted-foreground" aria-live="polite">
                {shown.length === agents.length
                  ? plural(agents.length, "agent", "agents")
                  : shown.length + " of " + plural(agents.length, "agent", "agents")}
              </p>
            </>
          )}
          <div ref={list} tabIndex={-1} className="@container overflow-hidden rounded-lg border bg-card">
            <div aria-hidden="true" className={"hidden gap-x-4 border-b px-4 py-2 text-xs text-muted-foreground @4xl:grid " + COLUMNS}>
              <span>Agent</span>
              <span>Status</span>
              <span>{noBoard ? "" : "Current claim"}</span>
              <span />
            </div>
            {shown.length === 0 ? (
              <div className="flex flex-col items-center gap-3 px-4 py-10 text-center text-sm text-muted-foreground">
                {agents.length === 0 ? (
                  "No agents have reported in yet."
                ) : (
                  <>
                    No agents match these filters.
                    <PixelButton onClick={clearFilters}>Clear filters</PixelButton>
                  </>
                )}
              </div>
            ) : (
              <ul aria-label="Agents" className="divide-y">
                {shown.map((agent) => (
                  <Row
                    key={agent.name}
                    agent={agent}
                    noBoard={noBoard}
                    now={now}
                    busy={control.pending && sent?.agent === agent.name ? sent.action : null}
                    sending={control.pending}
                    onCommand={onCommand}
                  />
                ))}
              </ul>
            )}
          </div>
        </>
      )}

      {toast && !asking && (control.error || control.notice) && (
        <div
          role={control.error ? "alert" : "status"}
          className="fixed inset-x-4 bottom-4 z-40 flex items-start gap-3 rounded-lg border bg-popover p-3 text-sm shadow-lg md:left-auto md:max-w-md"
        >
          <span className={"min-w-0 flex-1 [overflow-wrap:anywhere] " + (control.error ? "text-red-300" : "")}>
            {control.error || control.notice}
          </span>
          <button type="button" aria-label="Dismiss" onClick={() => setToast(false)} className="shrink-0 px-2 text-muted-foreground hover:text-foreground pointer-coarse:-my-2 pointer-coarse:min-w-11">
            ×
          </button>
        </div>
      )}

      <Dialog open={asking !== null} onOpenChange={(open) => !open && closeDialog()}>
        <DialogContent
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            if (opener.current) focusBack(opener.current.agent, opener.current.button);
          }}
        >
          <DialogHeader>
            <DialogTitle className="px-8 leading-5 sm:pl-0">{shownAsking?.action === "stop" ? "Stop this agent?" : "Message the agent"}</DialogTitle>
            <DialogDescription className="[overflow-wrap:anywhere]">
              {shownAsking?.action === "stop"
                ? (shownAsking.agent.name ?? "") + " is told to stop and report where it got to. You can resume it."
                : (shownAsking?.agent.name ?? "") + " gets it in its session."}
              {shownAsking?.agent.state === "offline" && " It is offline, so it gets this when it reports again."}
            </DialogDescription>
          </DialogHeader>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              if (!asking || control.pending || (asking.action === "message" && !text.trim())) return;
              setAsking({ ...asking, tried: true });
              if (asking.action === "stop") send(asking.agent.name, "stop");
              else send(asking.agent.name, "message", { text });
            }}
          >
            {shownAsking?.action === "message" && (
              <Input autoFocus value={text} onChange={(e) => setText(e.target.value)} placeholder="what should the agent do next?" aria-label="Message text" />
            )}
            {shownAsking?.tried && control.error && (
              <p role="alert" className="text-sm text-red-300 [overflow-wrap:anywhere]">
                {control.error}
              </p>
            )}
            <div className="flex flex-wrap justify-end gap-2">
              <PixelButton onClick={closeDialog}>Cancel</PixelButton>
              <PixelButton
                type="submit"
                icon={shownAsking?.action === "stop" ? "stop" : "message"}
                busy={control.pending && shownAsking?.tried}
                disabled={(control.pending && !shownAsking?.tried) || (shownAsking?.action === "message" && !text.trim())}
              >
                {shownAsking?.action === "stop" ? "Stop agent" : "Send message"}
              </PixelButton>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
