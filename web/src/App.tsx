import { useCallback, useEffect, useRef, useState } from "react";
import zubugMark from "./assets/zubug-mark.svg";
import type { FormEvent } from "react";
import type { ReactNode } from "react";

import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { cn } from "@/lib/utils";
import { Combobox, MultiSelect, SortableHead } from "@/components/filter-controls";
import {
  ALL_FILTER,
  PAGE_SIZE,
  expiryInfo,
  findingsParams,
  laneGroup,
  type LaneGroupKey,
} from "@/lib/lanes";
import {
  appendMulti,
  appendSort,
  multiValues,
  sortOf,
  writeMulti,
} from "@/lib/filters";
import { agentLanesText, type AgentControlAction } from "@/lib/agents";
import { Link, currentScrollY, parseRoute, replacePath, updateSearch, useLocation } from "@/lib/router";
import { serverVersionOf, type ServerVersion } from "@/lib/version";
import type { RouteName } from "@/lib/router";
import { Bug } from "@/components/bug";
import {
  ActiveIcon,
  AgentsIcon,
  BoardIcon,
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  EventsIcon,
  FindingsIcon,
  HuntsIcon,
  OverviewIcon,
  ProgramsIcon,
  SettingsIcon,
  type IconProps,
} from "@/components/icons";
import {
  EYEBROW_CLASS,
  ErrorAlert,
  Eyebrow,
  LoadingRows,
  RefreshButton,
  SeverityBadge,
  ViewTitle,
  findingHref,
  findingStateClass,
  huntDate,
  huntSlug,
  huntStateClass,
  huntStateDot,
} from "@/components/shared";
import { AGENT_STATES, ROSTER_ORDER } from "@/lib/agent-machine";
import { UNAUTH_EVENT, enc, getJSON, getLanes, isAbortError, postJSON, s, type AnyObj } from "@/lib/api";
import { applyPresence, refreshLive, useLive } from "@/lib/live";
import { useAgentControl } from "@/lib/use-agent-control";
import { ActiveView } from "@/views/active/active-view";
import { OverviewView } from "@/views/overview/overview-view";
import { ReviewView } from "@/views/review/review-view";
import { reviewPath } from "@/lib/review";
import { drafts } from "@/lib/drafts";

function pageOf(search: string): number {
  const raw = parseInt(new URLSearchParams(search).get("page") ?? "1", 10);
  return Number.isFinite(raw) && raw >= 1 ? raw : 1;
}

function pageRangeText(shown: number, page: number, total: number, noun: string): string {
  if (total === 0) return "0 " + noun;
  const start = (page - 1) * PAGE_SIZE + 1;
  const end = (page - 1) * PAGE_SIZE + shown;
  return start + "–" + end + " of " + total + " " + noun;
}

/** Text input bound to a query param: debounced writes, external sync. */
function useParamText(key: string, search: string): [string, (v: string) => void] {
  const param = new URLSearchParams(search).get(key) ?? "";
  const [value, setValue] = useState(param);
  const written = useRef(param);
  useEffect(() => {
    if (param !== written.current) {
      written.current = param;
      setValue(param);
    }
  }, [param]);
  useEffect(() => {
    if (value === written.current) return;
    const t = setTimeout(() => {
      written.current = value;
      updateSearch((p) => {
        if (value) p.set(key, value);
        else p.delete(key);
        p.delete("page");
      });
    }, 250);
    return () => clearTimeout(t);
  }, [value, key]);
  return [value, setValue];
}

function setParam(key: string, value: string) {
  updateSearch((p) => {
    if (value) p.set(key, value);
    else p.delete(key);
    p.delete("page");
  });
}

/** Token filter write: repeated URL params, page reset (single value stays one param). */
function setMultiParam(key: string, values: string[]) {
  updateSearch((p) => {
    writeMulti(p, key, values);
    p.delete("page");
  });
}

function clearParams(keys: string[]) {
  updateSearch((p) => {
    for (const k of keys) p.delete(k);
    p.delete("page");
  });
}

/** Clamp ?page= into range once the total is known. */
function usePageClamp(page: number, total: number | null) {
  const totalPages = total === null ? 1 : Math.max(1, Math.ceil(total / PAGE_SIZE));
  useEffect(() => {
    if (total !== null && total > 0 && page > totalPages) {
      updateSearch((p) => p.set("page", String(totalPages)));
    }
  }, [page, total, totalPages]);
  return totalPages;
}

function Pager({
  page,
  totalPages,
  onPage,
}: {
  page: number;
  totalPages: number;
  onPage: (page: number) => void;
}) {
  return (
    <div className="flex items-center gap-3">
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={page <= 1}
        onClick={() => onPage(page - 1)}
      >
        <ChevronLeftIcon className="size-3.5" /> Prev
      </Button>
      <span className="text-sm text-muted-foreground tabular-nums" aria-live="polite">
        Page {page} of {totalPages}
      </span>
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={page >= totalPages}
        onClick={() => onPage(page + 1)}
      >
        Next <ChevronRightIcon className="size-3.5" />
      </Button>
    </div>
  );
}

function setPage(page: number) {
  updateSearch((p) => {
    if (page <= 1) p.delete("page");
    else p.set("page", String(page));
  });
}

function programStateClass(state: string): string {
  switch (state) {
    case "open":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "paused":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "ineligible":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
}

function linkify(text: string): ReactNode {
  const parts = text.split(/(https?:\/\/[^\s<>"']+)/g);
  return parts.map((part, i) =>
    /^https?:\/\//.test(part) ? (
      <a
        key={i}
        href={part}
        target="_blank"
        rel="noreferrer"
        className="break-all text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary"
      >
        {part}
      </a>
    ) : (
      <span key={i}>{part}</span>
    ),
  );
}

function MetaRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-6 py-2">
      <dt className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground pt-0.5">{label}</dt>
      <dd className="min-w-0 text-right text-sm [overflow-wrap:anywhere]">{children}</dd>
    </div>
  );
}

function BackLink({ to, children }: { to: string; children: ReactNode }) {
  return (
    <Link
      to={to}
      data-nav-link
      className={cn(
        buttonVariants({ variant: "ghost", size: "sm" }),
        "-ml-2 w-fit text-muted-foreground hover:text-foreground",
      )}
    >
      <ChevronLeftIcon className="size-3.5" /> {children}
    </Link>
  );
}

function EmptyFiltersRow({
  colSpan,
  filtered,
  filteredText,
  emptyText,
  onClear,
}: {
  colSpan: number;
  filtered: boolean;
  filteredText: string;
  emptyText: string;
  onClear: () => void;
}) {
  return (
    <TableRow>
      <TableCell colSpan={colSpan} className="py-8 text-center text-muted-foreground">
        <p>{filtered ? filteredText : emptyText}</p>
        {filtered && (
          <Button type="button" variant="outline" size="sm" className="mt-3" onClick={onClear}>
            Clear filters
          </Button>
        )}
      </TableCell>
    </TableRow>
  );
}

// ------- Board (lanes) -------

function agentOf(lane: AnyObj): string {
  const claim = lane.claim as AnyObj | undefined;
  return s(lane.agent ?? claim?.agent);
}

function handoffText(lane: AnyObj): string {
  const h = lane.handoff;
  if (h == null) return "";
  if (typeof h === "string") return h;
  if (typeof h === "object") {
    const o = h as AnyObj;
    return s(o.note ?? o.text ?? o.message) || JSON.stringify(o).slice(0, 160);
  }
  return s(h);
}

// board_note is computed API-side with zb's chain (handoff -> progress ->
// result -> parts); fall back to the raw handoff shape when absent.
function boardNoteText(lane: AnyObj): string {
  const bn = lane.board_note;
  if (typeof bn === "string" && bn) return bn;
  return handoffText(lane);
}

function laneGroupBadgeClass(group: LaneGroupKey): string {
  switch (group) {
    case "claimable":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "working":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
}

const NOTE_LIMIT = 180;

function LaneCard({ lane, elapsedSeconds }: { lane: AnyObj; elapsedSeconds: number }) {
  const [expanded, setExpanded] = useState(false);
  const group = laneGroup(lane);
  const displayState = s(lane.display_state ?? lane.state);
  const expiry = expiryInfo(lane, elapsedSeconds);
  const note = boardNoteText(lane);
  const priority = s(lane.priority);
  const showSubBadge =
    group === "claimable" &&
    (displayState === "expired" || displayState === "parked" || displayState === "open");
  const noteTruncated = note.length > NOTE_LIMIT;
  const noteShown = expanded || !noteTruncated ? note : note.slice(0, NOTE_LIMIT) + "…";
  return (
    <Card className={cn("min-w-0 gap-0 py-0 shadow-none", group === "claimable" && "border-emerald-500/30")}>
      <div className="flex flex-col gap-2.5 p-4">
        <div className="flex flex-wrap items-center gap-2">
          <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", laneGroupBadgeClass(group))}>
            {group === "claimable" ? "claimable" : displayState || "lane"}
          </Badge>
          {showSubBadge && (
            <Badge variant="outline" className="font-mono text-[11px] whitespace-normal text-muted-foreground">
              {displayState}
            </Badge>
          )}
          {priority && (
            <Badge
              variant="outline"
              title={priority}
              className={cn(
                "max-w-full min-w-0 shrink font-mono text-[11px] whitespace-normal break-all",
                priority === "high"
                  ? "border-orange-500/40 bg-orange-500/10 text-orange-300"
                  : "text-muted-foreground"
              )}
            >
              {priority}
            </Badge>
          )}
          <span className="flex-1" />
          {expiry && (
            <Badge
              variant="outline"
              className={cn(
                "max-w-full min-w-0 shrink font-mono text-[11px] whitespace-normal break-all tabular-nums",
                expiry.level === "urgent" &&
                  "border-red-500/50 bg-red-500/20 text-red-200",
                expiry.level === "soon" &&
                  "border-amber-500/50 bg-amber-500/15 text-amber-300",
                expiry.level === "normal" && "text-muted-foreground"
              )}
            >
              {expiry.text}
            </Badge>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="min-w-0 text-[15px] font-semibold tracking-tight break-all" title={s(lane.program) || undefined}>{s(lane.program) || "(no program)"}</span>
          {s(lane.focus) && (
            <Badge variant="secondary" title={s(lane.focus)} className="max-w-full min-w-0 shrink font-mono text-[11px] whitespace-normal break-all">
              {s(lane.focus)}
            </Badge>
          )}
        </div>
        {s(lane.title) ? (
          <p className="text-sm leading-snug break-words text-foreground/90">{s(lane.title)}</p>
        ) : (
          <p className="font-mono text-xs break-all text-muted-foreground">{s(lane.lane) || s(lane.id)}</p>
        )}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-xs text-muted-foreground">
          <span className="min-w-0 break-all">{agentOf(lane) ? "agent " + agentOf(lane) : "unclaimed"}</span>
          {s(lane.lane) && s(lane.title) && <span className="break-all">{s(lane.lane)}</span>}
        </div>
        {note && (
          <div className="border-l-2 border-zinc-700 pl-2.5">
            <p className="text-xs leading-relaxed break-words text-muted-foreground">{noteShown}</p>
            {noteTruncated && (
              <button
                type="button"
                className="mt-1 font-mono text-[11px] text-primary underline-offset-2 hover:underline"
                aria-expanded={expanded}
                onClick={() => setExpanded((v) => !v)}
              >
                {expanded ? "Show less" : "Show more"}
              </button>
            )}
          </div>
        )}
      </div>
    </Card>
  );
}

const LANE_GROUPS: { key: LaneGroupKey; label: string; empty: string }[] = [
  { key: "claimable", label: "Claimable now", empty: "None claimable right now." },
  { key: "working", label: "Working", empty: "Nothing in progress." },
  { key: "blocked", label: "Blocked", empty: "Nothing blocked." },
  { key: "other", label: "Other", empty: "No other lanes." },
];

function Board() {
  const [lanes, setLanes] = useState<AnyObj[] | null>(null);
  const [fetchedAt, setFetchedAt] = useState(0);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    getLanes(ctrl.signal)
      .then((d) => {
        setLanes((d.lanes as AnyObj[]) ?? []);
        setFetchedAt(Date.now());
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [reloadTick]);

  // Poll every 60s while visible; refetch when the tab becomes visible again.
  useEffect(() => {
    const iv = setInterval(() => {
      if (document.visibilityState === "visible") setReloadTick((t) => t + 1);
    }, 60000);
    const onVis = () => {
      if (document.visibilityState === "visible") setReloadTick((t) => t + 1);
    };
    document.addEventListener("visibilitychange", onVis);
    return () => {
      clearInterval(iv);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, []);

  // 1s ticker so expiry labels count down between polls.
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);

  const elapsedSeconds = fetchedAt > 0 ? Math.max(0, Math.floor((now - fetchedAt) / 1000)) : 0;
  const retry = () => setReloadTick((t) => t + 1);

  if (err && lanes === null) {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <ViewTitle>Board</ViewTitle>
        </div>
        <ErrorAlert title="Couldn't load lanes right now." onRetry={retry}>
          <p>Programs, Findings and Hunts are unaffected.</p>
        </ErrorAlert>
      </div>
    );
  }

  if (lanes === null) {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <ViewTitle>Board</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground">Loading lanes…</p>
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
          {[0, 1, 2, 3, 4, 5].map((i) => (
            <Skeleton key={i} className="h-36 w-full" />
          ))}
        </div>
      </div>
    );
  }

  const groups: Record<LaneGroupKey, AnyObj[]> = { claimable: [], working: [], blocked: [], other: [] };
  for (const lane of lanes) groups[laneGroup(lane)].push(lane);

  return (
    <div className="flex flex-col gap-7">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <ViewTitle>Board</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {lanes.length} lanes · {groups.claimable.length} claimable now
          </p>
        </div>
        <RefreshButton onClick={retry} />
      </div>
      {err && (
        <ErrorAlert title="Couldn't refresh lanes." onRetry={retry}>
          <p>Showing the last loaded lanes.</p>
        </ErrorAlert>
      )}
      {lanes.length === 0 ? (
        <p className="text-sm text-muted-foreground">No lanes right now.</p>
      ) : (
        LANE_GROUPS.map((g) => (
          <section key={g.key} aria-label={g.label} className="flex flex-col gap-3">
            <div className="flex items-center gap-3">
              <h3 className={cn(EYEBROW_CLASS, g.key === "claimable" && "text-emerald-400")}>{g.label}</h3>
              <span className="text-xs text-muted-foreground tabular-nums">{groups[g.key].length}</span>
              <Separator className="flex-1" />
            </div>
            {groups[g.key].length === 0 ? (
              <p className="text-sm text-muted-foreground">{g.empty}</p>
            ) : (
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
                {groups[g.key].map((lane, i) => (
                  <LaneCard key={i} lane={lane} elapsedSeconds={elapsedSeconds} />
                ))}
              </div>
            )}
          </section>
        ))
      )}
    </div>
  );
}

// ------- Programs -------

const PROGRAM_STATES = ["open", "paused", "closed", "unknown", "ineligible"];

function gateText(gate: unknown): string {
  if (gate == null) return "-";
  if (typeof gate === "string") return gate;
  if (typeof gate === "object") {
    const st = (gate as AnyObj).state;
    return st != null ? String(st) : "-";
  }
  return "-";
}

function ProgramsView({ search }: { search: string }) {
  const params = new URLSearchParams(search);
  const stateP = multiValues(params, "state");
  const platformP = params.get("platform") ?? "";
  const bountiesP = params.get("bounties") ?? "";
  const tagP = params.get("tag") ?? "";
  const qP = params.get("q") ?? "";
  const sort = sortOf(params, "platform", "asc");
  const page = pageOf(search);
  const [qInput, setQInput] = useParamText("q", search);
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const totalPages = usePageClamp(page, total);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    const qs = new URLSearchParams({
      limit: String(PAGE_SIZE),
      offset: String((page - 1) * PAGE_SIZE),
    });
    appendMulti(qs, "state", stateP);
    if (platformP) qs.set("platform", platformP);
    if (bountiesP === "true" || bountiesP === "false") qs.set("bounties", bountiesP);
    if (tagP) qs.set("tag", tagP);
    if (qP) qs.set("q", qP);
    appendSort(qs, sort);
    getJSON("/api/programs?" + qs.toString(), ctrl.signal)
      .then((d) => {
        setItems((d.programs as AnyObj[]) ?? []);
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [search, reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);
  const filtersActive = Boolean(stateP.length || platformP || bountiesP || tagP || qP);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Eyebrow>Catalog</Eyebrow>
          <ViewTitle>Programs</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {items === null || total === null ? "Loading…" : pageRangeText(items.length, page, total, "programs")}
          </p>
        </div>
        <RefreshButton onClick={retry} />
      </div>
      <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
        <div className="flex flex-col gap-1.5">
          <label htmlFor="prog-state" className={EYEBROW_CLASS}>State</label>
          <MultiSelect id="prog-state" label="states" paramKey="state" search={search} options={PROGRAM_STATES} />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="prog-platform" className={EYEBROW_CLASS}>Platform</label>
          <Combobox id="prog-platform" label="platform" paramKey="platform" search={search} field="platforms" placeholder="bugcrowd" />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="prog-bounties" className={EYEBROW_CLASS}>Bounties</label>
          <Select value={bountiesP || ALL_FILTER} onValueChange={(v) => setParam("bounties", v === ALL_FILTER ? "" : v)}>
            <SelectTrigger id="prog-bounties" className="w-36" aria-label="Filter programs by bounty offering">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL_FILTER}>All</SelectItem>
              <SelectItem value="true">Yes</SelectItem>
              <SelectItem value="false">No</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="prog-tag" className={EYEBROW_CLASS}>Tag</label>
          <Combobox id="prog-tag" label="tag" paramKey="tag" search={search} field="tags" placeholder="tag" />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="prog-q" className={EYEBROW_CLASS}>Search</label>
          <Input
            id="prog-q"
            value={qInput}
            onChange={(e) => setQInput(e.target.value)}
            placeholder="name or handle…"
            className="w-52"
          />
        </div>
      </div>
      {err ? (
        <ErrorAlert title="Couldn't load programs." onRetry={retry}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      ) : items === null ? (
        <LoadingRows />
      ) : (
        <>
          <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Programs table">
            <Table>
              <TableHeader>
                <TableRow>
                  <SortableHead column="name" sort={sort}>Name</SortableHead>
                  <SortableHead column="state" sort={sort}>State</SortableHead>
                  <SortableHead column="scope_count" sort={sort} className="hidden text-right sm:table-cell">Scope</SortableHead>
                  <TableHead>Bounties</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((p, i) => (
                  <TableRow key={i}>
                    <TableCell className="font-medium whitespace-normal">
                      <Link
                        to={`/programs/${enc(s(p.platform))}/${enc(s(p.handle))}`}
                        title={s(p.name) || undefined}
                        className="break-all hover:text-primary hover:underline underline-offset-2"
                      >
                        {s(p.name)}
                      </Link>
                    </TableCell>
                    <TableCell>
                      <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", programStateClass(s(p.state)))}>
                        {s(p.state) || "unknown"}
                      </Badge>
                    </TableCell>
                    <TableCell className="hidden text-right tabular-nums sm:table-cell">
                      {p.scope_count == null ? "—" : String(p.scope_count)}
                    </TableCell>
                    <TableCell>
                      {p.offers_bounties == null ? (
                        <span className="text-muted-foreground">—</span>
                      ) : p.offers_bounties ? (
                        <span className="font-medium text-emerald-300">Yes</span>
                      ) : (
                        <span className="text-muted-foreground">No</span>
                      )}
                    </TableCell>
                  </TableRow>
                ))}
                {items.length === 0 && (
                  <EmptyFiltersRow
                    colSpan={4}
                    filtered={filtersActive}
                    filteredText="No programs match those filters."
                    emptyText="No programs yet."
                    onClear={() => clearParams(["state", "platform", "bounties", "tag", "q"])}
                  />
                )}
              </TableBody>
            </Table>
          </Card>
          <Pager page={page} totalPages={totalPages} onPage={setPage} />
        </>
      )}
    </div>
  );
}

function ProgramDetailView({ platform, handle }: { platform: string; handle: string }) {
  const [detail, setDetail] = useState<AnyObj | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const [showAllScope, setShowAllScope] = useState(false);
  const [policyExpanded, setPolicyExpanded] = useState(false);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    setDetail(null);
    getJSON(`/api/programs/${enc(platform)}/${enc(handle)}`, ctrl.signal)
      .then(setDetail)
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [platform, handle, reloadTick]);

  useEffect(() => {
    document.title = detail ? `${s(detail.name ?? detail.handle)} · zb web` : "Program · zb web";
  }, [detail]);

  const retry = () => setReloadTick((t) => t + 1);

  if (err) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/programs">Programs</BackLink>
        <ErrorAlert title="Couldn't load this program." onRetry={retry}>
          <p>It may not exist under that address.</p>
        </ErrorAlert>
      </div>
    );
  }

  if (detail === null) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/programs">Programs</BackLink>
        <LoadingRows count={4} />
      </div>
    );
  }

  const scope: AnyObj[] = Array.isArray(detail.scope) ? (detail.scope as AnyObj[]) : [];
  const tags: unknown[] = Array.isArray(detail.tags) ? (detail.tags as unknown[]) : [];
  const policy = detail.policy;
  const policyFull =
    typeof policy === "string" ? policy : policy != null ? JSON.stringify(policy, null, 2) : "";
  const policyLimit = typeof policy === "string" ? 900 : 1400;
  const policyTruncated = policyFull.length > policyLimit;
  const policyText = policyExpanded || !policyTruncated ? policyFull : policyFull.slice(0, policyLimit) + "…";
  const scopeShown = scope.slice(0, showAllScope ? 500 : 50);
  const scopeHidden = scope.length - scopeShown.length;

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-3">
        <BackLink to="/programs">Programs</BackLink>
        <div className="flex flex-wrap items-center gap-3">
          <h1 tabIndex={-1} data-view-title className="text-2xl font-semibold tracking-tight outline-none">
            {s(detail.name ?? detail.handle)}
          </h1>
          <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", programStateClass(s(detail.state)))}>
            {s(detail.state) || "unknown"}
          </Badge>
        </div>
        <p className="font-mono text-xs text-muted-foreground">
          {s(detail.platform)}/{s(detail.handle)}
        </p>
      </div>
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
        <Card className="gap-0 py-0 shadow-none">
          <CardHeader className="pt-5">
            <Eyebrow>Meta</Eyebrow>
          </CardHeader>
          <CardContent className="pb-5">
            <dl className="divide-y divide-border">
              <MetaRow label="State">{s(detail.state) || "-"}</MetaRow>
              <MetaRow label="Gate">{gateText(detail.gate)}</MetaRow>
              <MetaRow label="Bounties">
                {detail.offers_bounties == null ? "-" : detail.offers_bounties ? "Yes" : "No"}
              </MetaRow>
              <MetaRow label="Scope entries">
                <span className="tabular-nums">{scope.length}</span>
              </MetaRow>
              <MetaRow label="Tags">
                {tags.length > 0 ? (
                  <span className="flex flex-wrap justify-end gap-1.5">
                    {tags.map((t, i) => (
                      <Badge key={i} variant="secondary" title={s(t) || undefined} className="max-w-full font-mono text-[11px] whitespace-normal break-all">
                        {s(t)}
                      </Badge>
                    ))}
                  </span>
                ) : (
                  "-"
                )}
              </MetaRow>
              {s(detail.vendor) && <MetaRow label="Vendor">{s(detail.vendor)}</MetaRow>}
              {s(detail.url) && (
                <MetaRow label="URL">
                  <span className="block max-w-56 font-mono text-xs break-all text-muted-foreground">{linkify(s(detail.url))}</span>
                </MetaRow>
              )}
            </dl>
          </CardContent>
        </Card>
        <Card className="gap-0 py-0 shadow-none lg:col-span-2">
          <CardHeader className="pt-5">
            <div className="flex items-baseline gap-2.5">
              <Eyebrow>Scope entries</Eyebrow>
              <span className="text-xs text-muted-foreground tabular-nums">{scope.length}</span>
            </div>
          </CardHeader>
          <CardContent className="pb-5">
            {scope.length === 0 ? (
              <p className="text-sm text-muted-foreground">No scope entries yet.</p>
            ) : (
              <>
                <ul className="divide-y divide-border">
                  {scopeShown.map((entry, i) => {
                    const e = entry && typeof entry === "object" ? (entry as AnyObj) : null;
                    return (
                      <li key={i} className="flex items-start justify-between gap-4 py-2.5">
                        <span className="min-w-0 text-sm break-words">{e ? s(e.asset) || "—" : s(entry)}</span>
                        <span className="flex shrink-0 flex-col items-end gap-1">
                          {e && e.bounty != null && (
                            <Badge
                              variant="outline"
                              className={cn(
                                "font-mono text-[10px] whitespace-normal",
                                e.bounty
                                  ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-300"
                                  : "text-muted-foreground"
                              )}
                            >
                              {e.bounty ? "bounty" : "no bounty"}
                            </Badge>
                          )}
                          {e && e.submission != null && (
                            <Badge variant="outline" className="font-mono text-[10px] whitespace-normal text-muted-foreground">
                              {e.submission ? "submission" : "no submission"}
                            </Badge>
                          )}
                          {e && s(e.payout_row) && (
                            <span className="block max-w-48 font-mono text-[11px] break-all text-right text-muted-foreground">{s(e.payout_row)}</span>
                          )}
                        </span>
                      </li>
                    );
                  })}
                </ul>
                {scopeHidden > 0 && (
                  <p className="pt-3 text-xs text-muted-foreground">
                    {showAllScope
                      ? `Showing first ${scopeShown.length} of ${scope.length} entries.`
                      : `+${scopeHidden} more entries`}
                  </p>
                )}
                {(scope.length > 50) && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="mt-3"
                    aria-expanded={showAllScope}
                    onClick={() => setShowAllScope((v) => !v)}
                  >
                    {showAllScope ? "Show fewer" : `Show all ${scope.length} entries`}
                  </Button>
                )}
              </>
            )}
          </CardContent>
        </Card>
        <Card className="gap-0 py-0 shadow-none lg:col-span-3">
          <CardHeader className="pt-5">
            <Eyebrow>Policy</Eyebrow>
          </CardHeader>
          <CardContent className="flex flex-col gap-3 pb-5">
            {s(detail.policy_url) && (
              <p className="font-mono text-xs text-muted-foreground">{linkify(s(detail.policy_url))}</p>
            )}
            {policyText ? (
              <>
                <pre
                  tabIndex={0}
                  aria-label="Program policy"
                  className="max-h-64 overflow-auto overscroll-contain rounded-lg border bg-zinc-900/60 p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-zinc-300"
                >
                  {policyText}
                </pre>
                {policyTruncated && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="w-fit"
                    aria-expanded={policyExpanded}
                    onClick={() => setPolicyExpanded((v) => !v)}
                  >
                    {policyExpanded ? "Show less" : "Show full policy"}
                  </Button>
                )}
              </>
            ) : (
              <p className="text-sm text-muted-foreground">No policy text yet.</p>
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  );
}

// ------- Findings -------

const FINDING_STATES = ["reportable", "provisional", "verified", "poc_verified", "poc", "not_applicable", "blocked", "submitted", "duplicate", "draft", "resolved", "stale", "informative"];
const SEVERITY_BUCKETS = ["critical", "high", "medium", "low", "info", "unknown"];
const ALL = ALL_FILTER;

function normalizedOf(f: AnyObj): AnyObj {
  const n = f.severity_normalized;
  return n && typeof n === "object" ? (n as AnyObj) : {};
}

function FindingsView({ search }: { search: string }) {
  const params = new URLSearchParams(search);
  const stateP = multiValues(params, "state");
  const sevP = multiValues(params, "severity");
  const progP = params.get("program") ?? "";
  const sort = sortOf(params, "program", "asc");
  const page = pageOf(search);
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const totalPages = usePageClamp(page, total);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    const qs = findingsParams(
      {
        state: stateP,
        severity: sevP,
        program: progP,
        sort: sort.explicit ? sort.column : undefined,
        dir: sort.explicit ? sort.dir : undefined,
      },
      page,
    );
    getJSON("/api/findings?" + qs.toString(), ctrl.signal)
      .then((d) => {
        setItems((d.findings as AnyObj[]) ?? []);
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [search, reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);
  const filtersActive = Boolean(stateP.length || sevP.length || progP);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Eyebrow>Triage</Eyebrow>
          <ViewTitle>Findings</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {items === null || total === null ? "Loading…" : pageRangeText(items.length, page, total, "matching")}
          </p>
        </div>
        <RefreshButton onClick={retry} />
      </div>
      <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
        <div className="flex flex-col gap-1.5">
          <label htmlFor="find-state" className={EYEBROW_CLASS}>State</label>
          <MultiSelect id="find-state" label="states" paramKey="state" search={search} options={FINDING_STATES} />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="find-severity" className={EYEBROW_CLASS}>Severity</label>
          <MultiSelect id="find-severity" label="severities" paramKey="severity" search={search} options={SEVERITY_BUCKETS} />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="find-program" className={EYEBROW_CLASS}>Program</label>
          <Combobox id="find-program" label="program" paramKey="program" search={search} field="programs" placeholder="platform/handle" />
        </div>
      </div>
      {err ? (
        <ErrorAlert title="Couldn't load findings." onRetry={retry}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      ) : items === null ? (
        <LoadingRows />
      ) : (
        <>
          <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Findings table">
            <Table>
              <TableHeader>
                <TableRow>
                  <SortableHead column="severity" defaultDir="desc" sort={sort}>Severity</SortableHead>
                  <SortableHead column="state" sort={sort}>State</SortableHead>
                  <SortableHead column="title" sort={sort}>Title</SortableHead>
                  <SortableHead column="program" sort={sort} className="hidden sm:table-cell">Program</SortableHead>
                  <TableHead className="hidden sm:table-cell">CWE</TableHead>
                  <SortableHead column="submitted" defaultDir="desc" sort={sort} className="hidden md:table-cell">Submitted</SortableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((f, i) => {
                  const norm = normalizedOf(f);
                  const label = s(norm.label) || s(f.severity_raw) || "-";
                  const bucket = s(norm.bucket) || "unknown";
                  const score = typeof norm.score === "number" ? norm.score.toFixed(1) : undefined;
                  const vector = s(norm.vector) || undefined;
                  const href = findingHref(f);
                  return (
                    <TableRow key={i}>
                      <TableCell>
                        <SeverityBadge label={label} bucket={bucket} score={score} vector={vector} />
                      </TableCell>
                      <TableCell>
                        <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", findingStateClass(s(f.state)))}>
                          {s(f.state)}
                        </Badge>
                      </TableCell>
                      <TableCell className="max-w-[420px] font-medium whitespace-normal">
                        <Link to={href.to} state={href.state} className="break-all hover:text-primary hover:underline underline-offset-2">
                          {s(f.title ?? f.id)}
                        </Link>
                      </TableCell>
                      <TableCell className="hidden font-mono text-xs whitespace-normal break-all text-muted-foreground sm:table-cell" title={s(f.program) || undefined}>{s(f.program)}</TableCell>
                      <TableCell className="hidden font-mono text-xs whitespace-normal break-all text-muted-foreground sm:table-cell" title={s(f.cwe) || undefined}>{s(f.cwe) || "—"}</TableCell>
                      <TableCell className="hidden font-mono text-xs whitespace-nowrap text-muted-foreground md:table-cell" title={s(f.submitted) || undefined}>
                        {s(f.submitted) ? s(f.submitted).slice(0, 16).replace("T", " ") : "—"}
                      </TableCell>
                    </TableRow>
                  );
                })}
                {items.length === 0 && (
                  <EmptyFiltersRow
                    colSpan={6}
                    filtered={filtersActive}
                    filteredText="No findings match those filters."
                    emptyText="No findings yet."
                    onClear={() => clearParams(["state", "severity", "program"])}
                  />
                )}
              </TableBody>
            </Table>
          </Card>
          <Pager page={page} totalPages={totalPages} onPage={setPage} />
        </>
      )}
    </div>
  );
}

function FindingDetailView({
  platform,
  handle,
  slug,
  findingId,
  viaById,
}: {
  platform: string;
  handle: string;
  slug: string;
  findingId: string;
  viaById: boolean;
}) {
  const [detail, setDetail] = useState<AnyObj | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const [showFull, setShowFull] = useState(false);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    setDetail(null);
    const load = async (): Promise<AnyObj> => {
      if (viaById && findingId) {
        return getJSON("/api/findings/by-id/" + enc(findingId), ctrl.signal);
      }
      try {
        return await getJSON(
          "/api/findings/" + enc(platform) + "/" + enc(handle) + "/" + enc(slug),
          ctrl.signal,
        );
      } catch (e) {
        // Slug lookup missed (e.g. no slug on the record): fall back to the
        // row id carried in history state.
        const msg = e instanceof Error ? e.message : String(e);
        if (!isAbortError(e) && findingId && msg.startsWith("404")) {
          return getJSON("/api/findings/by-id/" + enc(findingId), ctrl.signal);
        }
        throw e;
      }
    };
    load()
      .then(setDetail)
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [platform, handle, slug, findingId, viaById, reloadTick]);

  useEffect(() => {
    document.title = detail ? `${s(detail.title ?? detail.id)} · zb web` : "Finding · zb web";
  }, [detail]);

  const retry = () => setReloadTick((t) => t + 1);

  if (err) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/findings">Findings</BackLink>
        <ErrorAlert title="Couldn't load this finding." onRetry={retry}>
          <p>It may not exist under that address.</p>
        </ErrorAlert>
      </div>
    );
  }

  if (detail === null) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/findings">Findings</BackLink>
        <p className="sr-only">Loading finding…</p>
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
          <Skeleton className="h-80 w-full" />
          <div className="flex flex-col gap-4 lg:col-span-2">
            <Skeleton className="h-48 w-full" />
            <Skeleton className="h-48 w-full" />
          </div>
        </div>
      </div>
    );
  }

  const norm = normalizedOf(detail);
  const bucket = s(norm.bucket) || "unknown";
  const progRef = s(detail.program);
  const slash = progRef.indexOf("/");
  const progTo =
    slash > 0
      ? "/programs/" + enc(progRef.slice(0, slash)) + "/" + enc(progRef.slice(slash + 1))
      : "/programs";

  const asObj = (v: unknown): AnyObj => (v && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : {});
  const report = asObj(detail.report);
  const fingerprint = asObj(report.fingerprint);

  // Scalar rendering for narrative text: strings as-is, numbers/bools
  // stringified, arrays joined one item per line. Objects are skipped —
  // they stay reachable through the full record.
  const scalarText = (v: unknown): string => {
    if (v == null) return "";
    if (typeof v === "string") return v.trim() ? v : "";
    if (typeof v === "number" || typeof v === "boolean") return String(v);
    if (Array.isArray(v)) {
      return v
        .map((item) =>
          typeof item === "string" ? item : item == null ? "" : JSON.stringify(item),
        )
        .filter((line) => line.trim() !== "")
        .join("\n");
    }
    return "";
  };

  const summary = scalarText(detail.summary ?? detail.overview ?? report.summary);
  const narrative: { label: string; value: string }[] = [];
  const addNarrative = (label: string, v: unknown) => {
    const text = scalarText(v);
    if (text) narrative.push({ label, value: text });
  };
  addNarrative("Summary", summary);
  addNarrative("Impact", fingerprint.impact);
  addNarrative("Root cause", fingerprint.root_cause);
  addNarrative("Sink", fingerprint.sink);
  addNarrative("Entry point", fingerprint.entry_point);
  addNarrative("Prerequisites", fingerprint.prerequisites);
  addNarrative("Component", fingerprint.component);
  addNarrative("Target", fingerprint.target);
  addNarrative("Affected version", report.affected_version);
  addNarrative("Classification", report.classification);
  addNarrative("Remediation", report.remediation);
  addNarrative("Negative controls", report.negative_controls);
  addNarrative("Limitations", report.limitations);
  addNarrative("Duplicate search", report.duplicate_search);

  const sevObj = asObj(detail.severity);
  const cvssVector = scalarText(sevObj.vector) || scalarText(detail.cvss_vector);
  const cvssVersion = scalarText(sevObj.version);
  const cvssLine = cvssVector ? ("CVSS " + (cvssVersion ? cvssVersion + " " : "") + cvssVector).trim() : "";

  const cwe = s(detail.cwe) || s(fingerprint.cwe);
  const duplicateOf = s(detail.duplicate_of);

  // Remaining scalar fields not already shown above, as a fallback list.
  const CONSUMED = new Set([
    "title", "id", "state", "severity", "severity_normalized", "severity_raw",
    "severity_type", "cvss_vector", "program", "cwe", "hunt", "asset",
    "fingerprint", "payout", "report_id", "submitted", "closed",
    "duplicate_of", "report", "summary", "overview", "platform", "handle",
    "slug", "view_sha256",
  ]);
  const humanize = (key: string) =>
    key
      .split("_")
      .map((w) => (w ? w[0].toUpperCase() + w.slice(1) : w))
      .join(" ");
  const detailRows: { key: string; label: string; value: string }[] = [];
  for (const [k, v] of Object.entries(detail)) {
    if (CONSUMED.has(k)) continue;
    const text = scalarText(v);
    if (text) detailRows.push({ key: "top-" + k, label: humanize(k), value: text });
  }
  const FP_CONSUMED = new Set([
    "impact", "root_cause", "sink", "entry_point", "prerequisites",
    "component", "target", "cwe",
  ]);
  for (const [k, v] of Object.entries(fingerprint)) {
    if (FP_CONSUMED.has(k)) continue;
    const text = scalarText(v);
    if (text) detailRows.push({ key: "fp-" + k, label: "Fingerprint: " + humanize(k), value: text });
  }
  for (const [k, v] of Object.entries(report)) {
    if (k === "fingerprint" || k === "view_sha256" || k === "summary") continue;
    const text = scalarText(v);
    if (text) detailRows.push({ key: "report-" + k, label: "Report: " + humanize(k), value: text });
  }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-3">
        <BackLink to="/findings">Findings</BackLink>
        <h1 tabIndex={-1} data-view-title className="max-w-3xl text-2xl font-semibold tracking-tight outline-none">
          {s(detail.title ?? detail.id)}
        </h1>
        <div className="flex flex-wrap items-center gap-2">
          <SeverityBadge label={s(norm.label) || s(detail.severity_raw ?? detail.severity) || "-"} bucket={bucket} score={typeof norm.score === "number" ? norm.score.toFixed(1) : undefined} vector={s(norm.vector) || cvssVector || undefined} />
          <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", findingStateClass(s(detail.state)))}>
            {s(detail.state) || "-"}
          </Badge>
          <span className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">
            severity {bucket}
          </span>
          {s(detail.slug) && (
            <Link
              to={reviewPath(s(detail.platform), s(detail.handle), s(detail.slug))}
              data-nav-link
              className={cn(buttonVariants({ size: "sm" }), "pointer-coarse:min-h-11")}
            >
              Review
            </Link>
          )}
        </div>
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
        <Card className="gap-0 py-0 shadow-none">
          <CardHeader className="pt-5">
            <Eyebrow>Meta</Eyebrow>
          </CardHeader>
          <CardContent className="pb-5">
            <dl className="divide-y divide-border">
              <MetaRow label="Severity">
                <SeverityBadge label={s(norm.label) || s(detail.severity_raw ?? detail.severity) || "-"} bucket={bucket} score={typeof norm.score === "number" ? norm.score.toFixed(1) : undefined} vector={s(norm.vector) || cvssVector || undefined} />
              </MetaRow>
              <MetaRow label="State">
                <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", findingStateClass(s(detail.state)))}>
                  {s(detail.state) || "-"}
                </Badge>
              </MetaRow>
              {progRef && (
                <MetaRow label="Program">
                  <Link to={progTo} className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline">
                    {progRef}
                  </Link>
                </MetaRow>
              )}
              {cvssLine && (
                <MetaRow label="CVSS">
                  <span className="font-mono text-xs break-all">{cvssLine}</span>
                </MetaRow>
              )}
              {cwe && (
                <MetaRow label="CWE">
                  <span className="font-mono text-xs break-all">{cwe}</span>
                </MetaRow>
              )}
              {s(detail.hunt) && (
                <MetaRow label="Hunt">
                  <Link to={"/hunts?q=" + enc(s(detail.hunt))} className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline">
                    {s(detail.hunt)}
                  </Link>
                </MetaRow>
              )}
              {s(detail.asset) && (
                <MetaRow label="Asset">
                  <span className="block max-w-56 break-all font-mono text-xs text-muted-foreground">{linkify(s(detail.asset))}</span>
                </MetaRow>
              )}
              {typeof detail.fingerprint === "string" && s(detail.fingerprint) && (
                <MetaRow label="Fingerprint">
                  <span className="block max-w-56 break-all font-mono text-xs text-muted-foreground">{s(detail.fingerprint)}</span>
                </MetaRow>
              )}
              {scalarText(detail.payout) && (
                <MetaRow label="Payout">
                  <span className="text-sm break-all tabular-nums">{s(detail.payout)}</span>
                </MetaRow>
              )}
              {s(detail.report_id) && (
                <MetaRow label="Report ID">
                  <span className="font-mono text-xs break-all">{s(detail.report_id)}</span>
                </MetaRow>
              )}
              {s(detail.submitted) && (
                <MetaRow label="Submitted">
                  <span className="font-mono text-xs break-all">{s(detail.submitted)}</span>
                </MetaRow>
              )}
              {s(detail.closed) && (
                <MetaRow label="Closed">
                  <span className="font-mono text-xs break-all">{s(detail.closed)}</span>
                </MetaRow>
              )}
              {duplicateOf && (
                <MetaRow label="Duplicate of">
                  <Link to={"/findings/by-id/" + enc(duplicateOf)} className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline">
                    {duplicateOf}
                  </Link>
                </MetaRow>
              )}
              {s(detail.id) && (
                <MetaRow label="ID">
                  <span className="font-mono text-xs break-all text-muted-foreground">{s(detail.id)}</span>
                </MetaRow>
              )}
            </dl>
          </CardContent>
        </Card>

        <div className="flex flex-col gap-4 lg:col-span-2">
          {narrative.length > 0 && (
            <Card className="gap-0 py-0 shadow-none">
              <CardHeader className="pt-5">
                <Eyebrow>Report</Eyebrow>
              </CardHeader>
              <CardContent className="flex flex-col gap-5 pb-5">
                {narrative.map((sec) => (
                  <section key={sec.label} className="flex flex-col gap-1.5">
                    <h2 className="text-sm font-semibold tracking-tight">{sec.label}</h2>
                    <p className="text-sm leading-relaxed whitespace-pre-wrap break-words text-foreground/90">{sec.value}</p>
                  </section>
                ))}
              </CardContent>
            </Card>
          )}

          {detailRows.length > 0 && (
            <Card className="gap-0 py-0 shadow-none">
              <CardHeader className="pt-5">
                <Eyebrow>Details</Eyebrow>
              </CardHeader>
              <CardContent className="pb-5">
                <dl className="divide-y divide-border">
                  {detailRows.map((row) => (
                    <MetaRow key={row.key} label={row.label}>
                      <span className="block max-w-xl text-left whitespace-pre-wrap break-words text-sm text-foreground/90">
                        {row.value}
                      </span>
                    </MetaRow>
                  ))}
                </dl>
              </CardContent>
            </Card>
          )}

          {narrative.length === 0 && detailRows.length === 0 && (
            <Card className="gap-0 py-0 shadow-none">
              <CardHeader className="pt-5">
                <Eyebrow>Report</Eyebrow>
              </CardHeader>
              <CardContent className="pb-5">
                <p className="text-sm text-muted-foreground">No narrative sections recorded for this finding.</p>
              </CardContent>
            </Card>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-3">
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-expanded={showFull}
            onClick={() => setShowFull((v) => !v)}
          >
            {showFull ? "Hide full record" : "Show full record"}
          </Button>
        </div>
        {showFull && (
          <pre
            tabIndex={0}
            aria-label="Full record"
            className="max-h-[55vh] overflow-auto overscroll-contain rounded-lg border bg-zinc-900/60 p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-zinc-300"
          >
            {JSON.stringify(detail, null, 2)}
          </pre>
        )}
      </div>
    </div>
  );
}

// ------- Hunts -------

function HuntsView({ search }: { search: string }) {
  const params = new URLSearchParams(search);
  const stateP = multiValues(params, "state");
  const progP = params.get("program") ?? "";
  const qP = params.get("q") ?? "";
  const sort = sortOf(params, "date", "desc");
  const page = pageOf(search);
  const [qInput, setQInput] = useParamText("q", search);
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [byState, setByState] = useState<Record<string, number>>({});
  const [total, setTotal] = useState<number | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const totalPages = usePageClamp(page, total);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    const qs = new URLSearchParams({
      limit: String(PAGE_SIZE),
      offset: String((page - 1) * PAGE_SIZE),
    });
    appendMulti(qs, "state", stateP);
    if (progP) qs.set("program", progP);
    if (qP) qs.set("q", qP);
    appendSort(qs, sort);
    getJSON("/api/hunts?" + qs.toString(), ctrl.signal)
      .then((d) => {
        setItems((d.hunts as AnyObj[]) ?? []);
        setByState((d.by_state as Record<string, number>) ?? {});
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [search, reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);
  const states = Object.keys(byState).sort();
  const allCount = Object.values(byState).reduce((a, b) => a + b, 0);
  const filtersActive = Boolean(stateP.length || progP || qP);
  const toggleState = (x: string) =>
    setMultiParam("state", stateP.includes(x) ? stateP.filter((v) => v !== x) : [...stateP, x]);

  const stateCard = (label: string, count: number, active: boolean, onClick: () => void, dot?: string) => (
    <button
      key={label}
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={cn(
        "rounded-xl border bg-card p-4 text-left shadow-sm transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 [-webkit-tap-highlight-color:transparent]",
        active ? "border-emerald-500/50 bg-emerald-500/10 ring-1 ring-emerald-500/40" : "border-border"
      )}
    >
      <span className="flex items-center gap-2">
        {dot && <span aria-hidden="true" className={cn("size-1.5 shrink-0 rounded-full", dot)} />}
        {active && <CheckIcon className="size-3.5 shrink-0 text-emerald-300" />}
        <span className={cn("font-mono text-[11px] font-medium uppercase tracking-[0.12em] text-muted-foreground", active && "font-semibold text-foreground")}>
          {label}
        </span>
      </span>
      <span className="mt-2 block text-2xl font-semibold tracking-tight tabular-nums [overflow-wrap:anywhere]">{count.toLocaleString()}</span>
    </button>
  );

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <Eyebrow>History</Eyebrow>
          <ViewTitle>Hunts</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {items === null || total === null ? "Loading…" : pageRangeText(items.length, page, total, "hunts")}
          </p>
        </div>
        <div className="flex min-w-0 flex-wrap items-end gap-3">
          <div className="flex flex-col gap-1.5">
            <label htmlFor="hunts-program" className={EYEBROW_CLASS}>Program</label>
            <Combobox id="hunts-program" label="program" paramKey="program" search={search} field="programs" placeholder="platform/handle" />
          </div>
          <div className="flex flex-col gap-1.5">
            <label htmlFor="hunts-q" className={EYEBROW_CLASS}>Search</label>
            <Input
              id="hunts-q"
              value={qInput}
              onChange={(e) => setQInput(e.target.value)}
              placeholder="id, name or asset…"
              className="w-52"
            />
          </div>
          <RefreshButton onClick={retry} />
        </div>
      </div>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-6">
        {stateCard("All hunts", allCount, stateP.length === 0, () => setMultiParam("state", []))}
        {states.map((x) => stateCard(x, byState[x], stateP.includes(x), () => toggleState(x), huntStateDot(x)))}
      </div>
      {err ? (
        <ErrorAlert title="Couldn't load hunts." onRetry={retry}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      ) : items === null ? (
        <LoadingRows />
      ) : (
        <>
          <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Hunts table">
            <Table>
              <TableHeader>
                <TableRow>
                  <SortableHead column="date" defaultDir="desc" sort={sort}>Hunt</SortableHead>
                  <TableHead>Program</TableHead>
                  <TableHead className="hidden sm:table-cell">Asset</TableHead>
                  <SortableHead column="state" sort={sort}>State</SortableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((h, i) => {
                  const date = huntDate(h);
                  return (
                    <TableRow key={i}>
                      <TableCell className="max-w-[340px] whitespace-normal">
                        <span className="font-medium break-words" title={s(h.name) || undefined}>
                          {huntSlug(h)}
                        </span>
                        {date && (
                          <span className="block font-mono text-[11px] text-muted-foreground tabular-nums">{date}</span>
                        )}
                        {s(h.asset) && (
                          <span className="block font-mono text-xs break-words whitespace-normal text-muted-foreground sm:hidden">
                            {s(h.asset)}
                          </span>
                        )}
                      </TableCell>
                      <TableCell className="font-mono text-xs whitespace-normal break-all text-muted-foreground">{s(h.program)}</TableCell>
                      <TableCell className="hidden max-w-[260px] font-mono text-xs whitespace-normal break-words text-muted-foreground sm:table-cell">
                        {s(h.asset) || "—"}
                      </TableCell>
                      <TableCell>
                        <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", huntStateClass(s(h.state)))}>
                          {s(h.state)}
                        </Badge>
                      </TableCell>
                    </TableRow>
                  );
                })}
                {items.length === 0 && (
                  <EmptyFiltersRow
                    colSpan={4}
                    filtered={filtersActive}
                    filteredText="No hunts match those filters."
                    emptyText="No hunts yet."
                    onClear={() => clearParams(["state", "program", "q"])}
                  />
                )}
              </TableBody>
            </Table>
          </Card>
          <Pager page={page} totalPages={totalPages} onPage={setPage} />
        </>
      )}
    </div>
  );
}

// ------- Agents -------

function agentStateClass(state: string): string {
  switch (state) {
    case "busy":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "paused":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "idle":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground";
  }
}

function agentTime(ts: string): string {
  return ts ? ts.slice(0, 16).replace("T", " ") : "-";
}

const CONTROL_BUTTONS: { action: AgentControlAction; label: string }[] = [
  { action: "pause", label: "Pause" },
  { action: "resume", label: "Resume" },
  { action: "stop", label: "Stop" },
];

function AgentsView({ search }: { search: string }) {
  const [agents, setAgents] = useState<AnyObj[] | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const [dialog, setDialog] = useState<{ agent: string; action: "message" | "focus_lane" } | null>(
    null,
  );
  const [dialogText, setDialogText] = useState("");

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    getJSON("/api/agents", ctrl.signal)
      .then((d) => setAgents((d.agents as AnyObj[]) ?? []))
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [reloadTick]);

  // Presence reports arrive every ~30s; poll on the same cadence while visible.
  useEffect(() => {
    const iv = setInterval(() => {
      if (document.visibilityState === "visible") setReloadTick((t) => t + 1);
    }, 30000);
    const onVis = () => {
      if (document.visibilityState === "visible") setReloadTick((t) => t + 1);
    };
    document.addEventListener("visibilitychange", onVis);
    return () => {
      clearInterval(iv);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, []);

  const retry = () => setReloadTick((t) => t + 1);

  // Presence is one small list loaded in full (no pagination), so search and
  // sort run client-side; the URL still carries them for deep links.
  const params = new URLSearchParams(search);
  const qP = params.get("q") ?? "";
  const sort = sortOf(params, "name", "asc");
  const [qInput, setQInput] = useParamText("q", search);
  const needle = qP.trim().toLowerCase();
  const visibleAgents = (agents ?? [])
    .filter((a) => {
      if (!needle) return true;
      return [a.agent, a.id, a.machine].some((v) => s(v).toLowerCase().includes(needle));
    })
    .sort((a, b) => {
      const key = (row: AnyObj): string => {
        if (sort.column === "state") return s(row.state);
        if (sort.column === "last_seen") return s(row.last_seen);
        return s(row.agent);
      };
      const cmp = key(a).localeCompare(key(b)) || s(a.agent).localeCompare(s(b.agent));
      return sort.dir === "asc" ? cmp : -cmp;
    });

  const {
    pending,
    notice,
    error: commandErr,
    run,
  } = useAgentControl((agent, result) => {
    // The 200 carries the updated presence: apply it so the panel shows the
    // effect even in snapshot mode, where a reload would not see it.
    const presence = result.presence;
    if (presence) {
      setAgents((rows) =>
        (rows ?? []).map((row) => (s(row.agent) === agent ? { ...row, ...presence } : row)),
      );
      // The sidebar reads the live store: it must not contradict this table.
      applyPresence(agent, presence);
    }
    void refreshLive();
    setDialog(null);
    retry();
  });

  const openDialog = (agent: string, action: "message" | "focus_lane") => {
    setDialogText("");
    setDialog({ agent, action });
  };

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <Eyebrow>Agent presence</Eyebrow>
          <ViewTitle>Agents</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {agents === null
              ? "Loading…"
              : visibleAgents.length === agents.length
                ? agents.length === 1
                  ? "1 agent"
                  : agents.length + " agents"
                : visibleAgents.length + " of " + agents.length + " agents"}
          </p>
        </div>
        <div className="flex min-w-0 items-end gap-3">
          <div className="flex min-w-0 flex-col gap-1.5">
            <label htmlFor="agents-q" className={EYEBROW_CLASS}>Search</label>
            <Input
              id="agents-q"
              value={qInput}
              onChange={(e) => setQInput(e.target.value)}
              placeholder="agent, machine…"
              className="w-52"
            />
          </div>
          <RefreshButton onClick={retry} />
        </div>
      </div>
      {(notice || commandErr) && (
        <p
          role={commandErr ? "alert" : "status"}
          className={cn("text-sm", commandErr ? "text-destructive" : "text-muted-foreground")}
        >
          {commandErr || notice}
        </p>
      )}
      {err ? (
        <ErrorAlert title="Couldn't load agents." onRetry={retry}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      ) : agents === null ? (
        <LoadingRows />
      ) : (
        <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Agents table">
          <Table>
            <TableHeader>
              <TableRow>
                <SortableHead column="name" sort={sort}>Agent</SortableHead>
                <SortableHead column="state" sort={sort}>State</SortableHead>
                <TableHead className="hidden md:table-cell">Lanes</TableHead>
                <SortableHead column="last_seen" defaultDir="desc" sort={sort} className="hidden sm:table-cell">Last seen</SortableHead>
                <TableHead>Controls</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {visibleAgents.map((a, i) => {
                const name = s(a.agent);
                // A corrupt presence row can have no agent name; a command
                // would POST to /api/agents//control and 404, so block it.
                const blocked = pending || name.trim() === "";
                return (
                  <TableRow key={name || i}>
                    <TableCell className="font-mono text-xs whitespace-normal break-all" title={name}>
                      {name}
                      {s(a.machine) && (
                        <span className="block text-[11px] text-muted-foreground">{s(a.machine)}</span>
                      )}
                    </TableCell>
                    <TableCell>
                      <Badge
                        variant="outline"
                        className={cn(
                          "font-mono text-[11px] whitespace-normal",
                          agentStateClass(s(a.state)),
                        )}
                      >
                        {s(a.state) || "unknown"}
                      </Badge>
                    </TableCell>
                    <TableCell className="hidden max-w-[220px] font-mono text-xs whitespace-normal break-all md:table-cell">
                      {agentLanesText(a)}
                    </TableCell>
                    <TableCell
                      className="hidden font-mono text-xs whitespace-nowrap text-muted-foreground sm:table-cell"
                      title={s(a.last_seen)}
                    >
                      {agentTime(s(a.last_seen))}
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap gap-1.5">
                        {CONTROL_BUTTONS.map(({ action, label }) => (
                          <Button
                            key={action}
                            type="button"
                            variant="outline"
                            size="sm"
                            disabled={blocked}
                            onClick={() => void run(name, action)}
                          >
                            {label}
                          </Button>
                        ))}
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={blocked}
                          onClick={() => openDialog(name, "message")}
                        >
                          Message
                        </Button>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={blocked}
                          onClick={() => openDialog(name, "focus_lane")}
                        >
                          Focus lane
                        </Button>
                      </div>
                    </TableCell>
                  </TableRow>
                );
              })}
              {visibleAgents.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="py-8 text-center text-muted-foreground">
                    {agents.length === 0
                      ? "No agents have reported presence yet."
                      : "No agents match that search."}
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </Card>
      )}
      <Dialog
        open={dialog !== null}
        onOpenChange={(open) => {
          if (!open) setDialog(null);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {dialog?.action === "focus_lane" ? "Focus a lane" : "Message the agent"}
            </DialogTitle>
            <DialogDescription>
              {dialog?.agent} - queued as a control event the plugin injects into its session.
            </DialogDescription>
          </DialogHeader>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              if (!dialog || !dialogText.trim()) return;
              void run(
                dialog.agent,
                dialog.action,
                dialog.action === "message" ? { text: dialogText } : { lane: dialogText },
              );
            }}
          >
            <Input
              autoFocus
              value={dialogText}
              onChange={(e) => setDialogText(e.target.value)}
              placeholder={dialog?.action === "focus_lane" ? "hunt1/video" : "what should the agent do next?"}
              aria-label={dialog?.action === "focus_lane" ? "Lane to focus" : "Message text"}
            />
            <Button type="submit" disabled={pending || !dialogText.trim()} className="w-fit">
              Queue {dialog?.action === "focus_lane" ? "focus" : "message"}
            </Button>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}

// ------- Events -------

function eventTime(ts: string): string {
  return ts ? ts.slice(0, 16).replace("T", " ") : "-";
}

function EventsView({ search }: { search: string }) {
  const params = new URLSearchParams(search);
  const progP = params.get("program") ?? "";
  const eventP = multiValues(params, "event");
  const actorP = multiValues(params, "actor");
  const sort = sortOf(params, "seq", "desc");
  const page = pageOf(search);
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const [expandedSeq, setExpandedSeq] = useState<number | null>(null);
  const totalPages = usePageClamp(page, total);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    const qs = new URLSearchParams({
      limit: String(PAGE_SIZE),
      offset: String((page - 1) * PAGE_SIZE),
    });
    if (progP.trim()) qs.set("program", progP.trim());
    appendMulti(qs, "event", eventP);
    appendMulti(qs, "actor", actorP);
    appendSort(qs, sort);
    getJSON("/api/events?" + qs.toString(), ctrl.signal)
      .then((d) => {
        setItems((d.events as AnyObj[]) ?? []);
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(String(e));
      });
    return () => ctrl.abort();
  }, [search, reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);
  const filtersActive = Boolean(progP || eventP.length || actorP.length);

  const findingCell = (ref: string) => {
    if (!ref) return <span className="text-muted-foreground">-</span>;
    const parts = ref.split("/");
    if (parts.filter(Boolean).length >= 3) {
      const to = "/findings/" + parts.slice(0, 3).map(enc).join("/");
      return (
        <Link to={to} className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline">
          {ref}
        </Link>
      );
    }
    return (
      <Link to={"/findings/by-id/" + enc(ref)} className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline">
        {ref}
      </Link>
    );
  };

  const programCell = (program: string) => {
    if (!program) return <span className="text-muted-foreground">-</span>;
    const slash = program.indexOf("/");
    if (slash > 0) {
      return (
        <Link
          to={"/programs/" + enc(program.slice(0, slash)) + "/" + enc(program.slice(slash + 1))}
          className="font-mono text-xs break-all text-primary underline-offset-2 hover:underline"
        >
          {program}
        </Link>
      );
    }
    return <span className="font-mono text-xs break-all">{program}</span>;
  };

  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Eyebrow>Activity log</Eyebrow>
          <ViewTitle>Events</ViewTitle>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums" aria-live="polite">
            {items === null || total === null ? "Loading…" : pageRangeText(items.length, page, total, "events")}
          </p>
        </div>
        <RefreshButton onClick={retry} />
      </div>
      <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
        <div className="flex flex-col gap-1.5">
          <label htmlFor="ev-program" className={EYEBROW_CLASS}>Program</label>
          <Combobox id="ev-program" label="program" paramKey="program" search={search} field="programs" placeholder="platform/handle" />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="ev-event" className={EYEBROW_CLASS}>Event</label>
          <MultiSelect id="ev-event" label="events" paramKey="event" search={search} field="events" />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor="ev-actor" className={EYEBROW_CLASS}>Actor</label>
          <MultiSelect id="ev-actor" label="actors" paramKey="actor" search={search} field="actors" />
        </div>
        {filtersActive && (
          <Button type="button" variant="outline" size="sm" onClick={() => clearParams(["program", "event", "actor"])}>
            Clear filters
          </Button>
        )}
      </div>
      {err ? (
        <ErrorAlert title="Couldn't load events." onRetry={retry}>
          <p>Try again in a moment.</p>
        </ErrorAlert>
      ) : items === null ? (
        <Card className="gap-0 py-0 shadow-none" aria-label="Events table loading">
          <div className="flex flex-col gap-2 p-4">
            <p className="sr-only">Loading events…</p>
            {[0, 1, 2, 3, 4].map((i) => (
              <Skeleton key={i} className="h-10 w-full" />
            ))}
          </div>
        </Card>
      ) : (
        <>
          <Card className="gap-0 overflow-hidden py-0 shadow-none" role="region" aria-label="Events table">
            <Table>
              <TableHeader>
                <TableRow>
                  <SortableHead column="seq" defaultDir="desc" sort={sort}>Time</SortableHead>
                  <TableHead>Event</TableHead>
                  <TableHead className="hidden sm:table-cell">Actor</TableHead>
                  <TableHead className="hidden md:table-cell">Program</TableHead>
                  <TableHead>Finding</TableHead>
                  <TableHead>
                    <span className="sr-only">Payload</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((ev, i) => {
                  const seq = typeof ev.seq === "number" ? ev.seq : i;
                  const expanded = expandedSeq === seq;
                  return [
                    <TableRow key={seq}>
                      <TableCell className="font-mono text-xs whitespace-nowrap text-muted-foreground" title={s(ev.ts)}>
                        {eventTime(s(ev.ts))}
                      </TableCell>
                      <TableCell>
                        <Badge variant="outline" title={s(ev.event) || undefined} className="max-w-full font-mono text-[11px] whitespace-normal break-all">{s(ev.event) || "-"}</Badge>
                      </TableCell>
                      <TableCell className="hidden max-w-[220px] font-mono text-xs whitespace-normal break-all sm:table-cell" title={s(ev.actor) || undefined}>{s(ev.actor) || "-"}</TableCell>
                      <TableCell className="hidden max-w-[220px] whitespace-normal md:table-cell">{programCell(s(ev.program))}</TableCell>
                      <TableCell className="max-w-[260px] whitespace-normal">{findingCell(s(ev.finding))}</TableCell>
                      <TableCell>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          aria-expanded={expanded}
                          aria-label={(expanded ? "Hide" : "Show") + " payload for event " + ev.event}
                          onClick={() => setExpandedSeq(expanded ? null : seq)}
                        >
                          {expanded ? "Hide" : "Payload"}
                        </Button>
                      </TableCell>
                    </TableRow>,
                    expanded && (
                      <TableRow key={seq + "-payload"}>
                        <TableCell colSpan={6} className="bg-zinc-900/40">
                          <pre
                            tabIndex={0}
                            aria-label="Event payload"
                            className="max-h-80 overflow-auto overscroll-contain rounded-lg border bg-zinc-900/60 p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-zinc-300"
                          >
                            {JSON.stringify(ev.data ?? null, null, 2)}
                          </pre>
                        </TableCell>
                      </TableRow>
                    ),
                  ];
                })}
                {items.length === 0 && (
                  <EmptyFiltersRow
                    colSpan={6}
                    filtered={filtersActive}
                    filteredText="No events match those filters."
                    emptyText="No events yet."
                    onClear={() => clearParams(["program", "event", "actor"])}
                  />
                )}
              </TableBody>
            </Table>
          </Card>
          <Pager page={page} totalPages={totalPages} onPage={setPage} />
        </>
      )}
    </div>
  );
}

// ------- Finding by-id resolver -------

function FindingByIdResolverView({ id }: { id: string }) {
  const [err, setErr] = useState("");
  const [reloadTick, setReloadTick] = useState(0);

  useEffect(() => {
    const ctrl = new AbortController();
    setErr("");
    getJSON("/api/findings/by-id/" + enc(id), ctrl.signal)
      .then((detail) => {
        const p = s(detail.platform);
        const h = s(detail.handle);
        const slug = s(detail.slug);
        if (p && h && slug) {
          replacePath("/findings/" + enc(p) + "/" + enc(h) + "/" + enc(slug), {
            state: { findingId: s(detail.id) || id },
          });
        } else if (p && h) {
          replacePath("/findings/" + enc(p) + "/" + enc(h) + "/" + enc(s(detail.id) || id), {
            state: { findingId: s(detail.id) || id, viaById: true },
          });
        } else {
          setErr("404 /api/findings/by-id/" + id);
        }
      })
      .catch((e) => {
        if (!isAbortError(e)) setErr(e instanceof Error ? e.message : String(e));
      });
    return () => ctrl.abort();
  }, [id, reloadTick]);

  const retry = () => setReloadTick((t) => t + 1);

  if (err && !err.startsWith("404")) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/findings">Findings</BackLink>
        <ErrorAlert title="Couldn't load this finding." onRetry={retry}>
          <p>It may not exist under that address.</p>
        </ErrorAlert>
      </div>
    );
  }

  if (err) {
    return (
      <div className="flex flex-col gap-4">
        <BackLink to="/findings">Findings</BackLink>
        <h1 tabIndex={-1} data-view-title className="text-2xl font-semibold tracking-tight outline-none">
          Finding not found
        </h1>
        <p className="text-sm text-muted-foreground">
          No finding is stored under id <span className="font-mono break-all">{id}</span>.
        </p>
        <div>
          <Link to="/findings" className={cn(buttonVariants({ variant: "outline", size: "sm" }))}>
            Browse findings
          </Link>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <BackLink to="/findings">Findings</BackLink>
      <h1 tabIndex={-1} data-view-title className="sr-only outline-none">
        Loading finding
      </h1>
      <p className="text-sm text-muted-foreground">Resolving finding…</p>
      <Skeleton className="h-64 w-full" />
    </div>
  );
}
// ------- Login + settings -------

function LoginView({ needsSetup, onSuccess }: { needsSetup: boolean; onSuccess: () => void }) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError("");
    if (needsSetup && password !== confirm) {
      setError("Passwords do not match.");
      return;
    }
    setBusy(true);
    try {
      const { status, data } = await postJSON(needsSetup ? "/api/auth/setup" : "/api/auth/login", {
        password,
      });
      if (status >= 200 && status < 300) {
        onSuccess();
        return;
      }
      setError(
        typeof data.error === "string" && data.error
          ? data.error
          : "Request failed (" + status + ")",
      );
    } catch {
      setError("Could not reach the server.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex min-h-screen items-center justify-center bg-background px-4 text-foreground">
      <div className="w-full max-w-sm space-y-4 rounded-lg border bg-card p-6 shadow-sm">
        <Brand />
        <div>
          <h1 className="text-lg font-semibold">
            {needsSetup ? "Set the web password" : "Log in to zb web"}
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            {needsSetup
              ? "First run: choose the single-operator password for this console. It must be at least 8 characters."
              : "Enter the console password to continue."}
          </p>
        </div>
        <form onSubmit={submit} className="space-y-3">
          <div className="space-y-1.5">
            <label htmlFor="login-password" className="text-sm font-medium">
              Password
            </label>
            <Input
              id="login-password"
              type="password"
              autoComplete={needsSetup ? "new-password" : "current-password"}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              required
              autoFocus
            />
          </div>
          {needsSetup && (
            <div className="space-y-1.5">
              <label htmlFor="login-confirm" className="text-sm font-medium">
                Confirm password
              </label>
              <Input
                id="login-confirm"
                type="password"
                autoComplete="new-password"
                value={confirm}
                onChange={(e) => setConfirm(e.target.value)}
                required
              />
            </div>
          )}
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          <Button type="submit" className="w-full" disabled={busy}>
            {busy ? "Working…" : needsSetup ? "Set password" : "Log in"}
          </Button>
        </form>
      </div>
    </div>
  );
}

function SettingsView({ onLoggedOut }: { onLoggedOut: () => void }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [newToken, setNewToken] = useState("");
  const [copied, setCopied] = useState(false);
  const tokenRef = useRef<HTMLInputElement>(null);

  async function resetToken() {
    setBusy(true);
    setError("");
    try {
      const { status, data } = await postJSON("/api/settings/mcp-token", {});
      if (status >= 200 && status < 300 && typeof data.token === "string" && data.token) {
        setNewToken(data.token);
        setCopied(false);
        setConfirming(false);
        return;
      }
      setError(
        typeof data.error === "string" && data.error
          ? data.error
          : "Reset failed (" + status + ")",
      );
    } catch {
      setError("Could not reach the server.");
    } finally {
      setBusy(false);
    }
  }

  async function copyToken() {
    try {
      await navigator.clipboard.writeText(newToken);
      setCopied(true);
    } catch {
      tokenRef.current?.select();
    }
  }

  async function logout() {
    try {
      await postJSON("/api/auth/logout", {});
    } catch {
      // The server-side session is dropped either way on next check.
    }
    drafts.clear();
    onLoggedOut();
  }

  return (
    <div className="space-y-6">
      <ViewTitle>Settings</ViewTitle>
      <section className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
        <h2 className="text-base font-semibold">MCP bearer token</h2>
        <p className="text-sm text-muted-foreground">
          MCP and git clients authenticate with the token from the serve token file. Resetting
          generates a new token, writes it to that file, and the old token stops working
          immediately. Update your clients with the new token right away.
        </p>
        {newToken ? (
          <div className="space-y-2">
            <p role="alert" className="text-sm font-medium text-destructive">
              Copy the new token now. It is shown only once.
            </p>
            <div className="flex gap-2">
              <Input
                ref={tokenRef}
                readOnly
                value={newToken}
                onFocus={(e) => e.target.select()}
                aria-label="New MCP bearer token"
                className="font-mono"
              />
              <Button type="button" variant="outline" onClick={copyToken}>
                {copied ? "Copied" : "Copy"}
              </Button>
            </div>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => setNewToken("")}
            >
              Done, hide token
            </Button>
          </div>
        ) : confirming ? (
          <div className="space-y-3">
            <p role="alert" className="text-sm text-destructive">
              The old token will stop working as soon as you confirm.
            </p>
            <div className="flex gap-2">
              <Button
                type="button"
                variant="destructive"
                onClick={resetToken}
                disabled={busy}
              >
                {busy ? "Resetting…" : "Reset token now"}
              </Button>
              <Button
                type="button"
                variant="outline"
                onClick={() => setConfirming(false)}
                disabled={busy}
              >
                Cancel
              </Button>
            </div>
          </div>
        ) : (
          <Button type="button" variant="outline" onClick={() => setConfirming(true)}>
            Reset MCP token
          </Button>
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
      </section>
      <section className="max-w-xl space-y-3 rounded-lg border bg-card p-5">
        <h2 className="text-base font-semibold">Session</h2>
        <p className="text-sm text-muted-foreground">
          Log out ends this browser session. The console password is unchanged.
        </p>
        <Button type="button" variant="outline" onClick={logout}>
          Log out
        </Button>
      </section>
    </div>
  );
}

// ------- App shell -------

const NAV: { id: RouteName; label: string; to: string; Icon: (props: IconProps) => ReactNode }[] = [
  { id: "overview", label: "Overview", to: "/overview", Icon: OverviewIcon },
  { id: "board", label: "Board", to: "/", Icon: BoardIcon },
  { id: "active", label: "Active", to: "/active", Icon: ActiveIcon },
  { id: "agents", label: "Agents", to: "/agents", Icon: AgentsIcon },
  { id: "programs", label: "Programs", to: "/programs", Icon: ProgramsIcon },
  { id: "findings", label: "Findings", to: "/findings", Icon: FindingsIcon },
  { id: "hunts", label: "Hunts", to: "/hunts", Icon: HuntsIcon },
  { id: "events", label: "Events", to: "/events", Icon: EventsIcon },
  { id: "settings", label: "Settings", to: "/settings", Icon: SettingsIcon },
];

function navMatches(id: RouteName, route: RouteName): boolean {
  if (id === "programs") return route === "programs" || route === "programDetail";
  if (id === "findings")
    return route === "findings" || route === "findingDetail" || route === "findingReview" || route === "findingById";
  return id === route;
}

function Brand() {
  return (
    <div className="flex items-center gap-2.5">
      <img src={zubugMark} alt="ZuBug" className="size-8 rounded-md" />
      <div className="flex flex-col leading-tight">
        <span className="text-[15px] font-semibold tracking-tight">zb web</span>
        <span className="font-mono text-[10px] uppercase tracking-[0.14em] text-muted-foreground">ops console</span>
      </div>
    </div>
  );
}

function SidebarVersion() {
  const [version, setVersion] = useState<ServerVersion | null>(null);

  useEffect(() => {
    const ctrl = new AbortController();
    const probe = async (path: string): Promise<unknown> => {
      try {
        const r = await fetch(path, { signal: ctrl.signal, credentials: "same-origin" });
        if (!r.ok) return null;
        return await r.json();
      } catch {
        return null;
      }
    };
    void (async () => {
      for (const path of ["/api/version", "/api/health"]) {
        const parsed = serverVersionOf(await probe(path));
        if (parsed) {
          if (!ctrl.signal.aborted) setVersion(parsed);
          return;
        }
        if (ctrl.signal.aborted) return;
      }
    })();
    return () => ctrl.abort();
  }, []);

  if (!version) return null;
  const title =
    "zb api " + version.apiVersion + (version.protocolVersion ? " · protocol " + version.protocolVersion : "");
  return (
    <p
      data-server-version
      title={title}
      className="mt-4 font-mono text-[11px] text-muted-foreground tabular-nums"
    >
      v{version.apiVersion}
    </p>
  );
}

const ROUTE_TITLES: Record<RouteName, string> = {
  board: "Board · zb web",
  overview: "Overview · zb web",
  active: "Active · zb web",
  agents: "Agents · zb web",
  programs: "Programs · zb web",
  programDetail: "Program · zb web",
  findings: "Findings · zb web",
  findingDetail: "Finding · zb web",
  findingReview: "Review · zb web",
  findingById: "Finding · zb web",
  hunts: "Hunts · zb web",
  events: "Events · zb web",
  settings: "Settings · zb web",
};

// The sidebar and the phone bar read the live store on their own, so a poll
// re-renders them and not the whole page.
function SidebarLive() {
  const { agents, work, agentsError, workError, boardError, boardAt } = useLive();
  const count = (state: string) => (work ?? []).filter((w) => w.state === state).length;
  const online = (agents ?? [])
    .filter((a) => a.state !== "offline")
    .sort((a, b) => ROSTER_ORDER.indexOf(a.state) - ROSTER_ORDER.indexOf(b.state) || a.name.localeCompare(b.name));
  return (
    <div className="flex flex-col gap-4">
      <div>
        <Eyebrow className="mb-2.5">Live work</Eyebrow>
        {work === null ? (
          workError ? (
            <p className="text-xs text-muted-foreground">Work stats unavailable right now.</p>
          ) : (
            <>
              <div className="flex flex-col gap-2" aria-hidden="true">
                {[0, 1, 2].map((i) => (
                  <Skeleton key={i} className="h-4 w-full" />
                ))}
              </div>
              <span className="sr-only">Loading work stats…</span>
            </>
          )
        ) : (
          <dl className="flex flex-col gap-1.5">
            {[
              ["Ready", "ready"],
              ["Claimed", "claimed"],
              ["Blocked", "blocked"],
            ].map(([label, state]) => (
              <div key={state} className="flex items-baseline justify-between gap-4">
                <dt className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">{label}</dt>
                <dd className="text-sm font-medium tabular-nums">{count(state)}</dd>
              </div>
            ))}
          </dl>
        )}
        {boardError && (
          <p role="status" className="mt-1.5 text-xs text-muted-foreground">
            {boardAt ? "Work from the board is old." : "Work from the board is missing."}
          </p>
        )}
      </div>
      <div className="flex flex-col gap-1.5">
        <Eyebrow>Online agents{agents === null ? "" : " (" + online.length + ")"}</Eyebrow>
        {agents === null ? (
          <p className="text-xs text-muted-foreground">
            {agentsError ? "Agents unavailable right now." : "Loading agents…"}
          </p>
        ) : online.length === 0 ? (
          <p className="text-xs text-muted-foreground">No agents online right now.</p>
        ) : (
          <ul className="flex flex-col gap-1">
            {online.slice(0, 5).map((agent) => (
              <li key={agent.name} className="flex items-center gap-2">
                <Bug name={agent.name} state={agent.state} scale={2} />
                <span className="min-w-0 flex-1 truncate font-mono text-[11px]" title={agent.name}>
                  {agent.name}
                </span>
                <span className="font-mono text-[11px] text-muted-foreground">{AGENT_STATES[agent.state].label}</span>
              </li>
            ))}
            {online.length > 5 && (
              <li className="font-mono text-[11px] text-muted-foreground">+{online.length - 5} more</li>
            )}
          </ul>
        )}
      </div>
    </div>
  );
}

function ReadyCount() {
  const { work, workError } = useLive();
  return (
    <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
      {work === null
        ? workError
          ? "Work unavailable"
          : "Loading work…"
        : work.filter((w) => w.state === "ready").length + " ready"}
    </span>
  );
}

function AppShell({ onLoggedOut }: { onLoggedOut: () => void }) {
  const loc = useLocation();
  const route = parseRoute(loc.pathname);
  useEffect(() => {
    document.title = ROUTE_TITLES[route.name];
  }, [route.name]);

  // PUSH: scroll top + focus the view title. POP: restore saved scroll.
  // REPLACE (filter/page edits): leave scroll and focus alone.
  useEffect(() => {
    if (loc.navType === "replace") return;
    if (loc.navType === "pop") {
      window.scrollTo(0, currentScrollY(loc.state));
      return;
    }
    window.scrollTo(0, 0);
    const raf = requestAnimationFrame(() => {
      document.querySelector<HTMLElement>("[data-view-title]")?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(raf);
  }, [loc.pathname, loc.search, loc.navType, loc.state]);

  const findingId = typeof loc.state?.findingId === "string" ? loc.state.findingId : "";
  const viaById = loc.state?.viaById === true;

  return (
    <div className="flex min-h-screen flex-col bg-background text-foreground lg:flex-row">
      {/* Mobile top bar. The review page has its own header and bottom tabs. */}
      <header
        className={cn(
          "sticky top-0 z-40 border-b border-border bg-background/95 backdrop-blur lg:hidden",
          route.name === "findingReview" && "hidden",
        )}
      >
        <div className="flex items-center justify-between gap-3 px-4 py-3">
          <Brand />
          <ReadyCount />
        </div>
        <nav className="flex gap-1 overflow-x-auto px-4 pb-3" aria-label="Views">
          {NAV.map(({ id, label, to, Icon }) => {
            const active = navMatches(id, route.name);
            return (
              <Link
                key={id}
                to={to}
                data-nav-link
                aria-current={active ? "page" : undefined}
                className={cn(
                  buttonVariants({ variant: active ? "default" : "ghost", size: "sm" }),
                  !active && "text-muted-foreground",
                )}
              >
                <Icon className="size-4" />
                {label}
              </Link>
            );
          })}
        </nav>
      </header>

      {/* Sidebar (desktop) */}
      <aside className="sticky top-0 hidden h-screen w-60 shrink-0 flex-col border-r border-border bg-zinc-950 lg:flex">
        <div className="px-4 pt-5 pb-3">
          <Brand />
        </div>
        <nav className="flex flex-col gap-1 px-3 py-2" aria-label="Views">
          {NAV.map(({ id, label, to, Icon }) => {
            const active = navMatches(id, route.name);
            return (
              <Link
                key={id}
                to={to}
                data-nav-link
                aria-current={active ? "page" : undefined}
                className={cn(
                  buttonVariants({ variant: active ? "default" : "ghost", size: "sm" }),
                  "w-full justify-start",
                  !active && "text-muted-foreground hover:text-foreground",
                )}
              >
                <Icon className="size-4" />
                {label}
              </Link>
            );
          })}
        </nav>
        <div className="flex-1" />
        <div className="px-4 pb-5">
          <Separator className="mb-4" />
          <SidebarLive />
          <SidebarVersion />
        </div>
      </aside>

      <main
        className={cn(
          "mx-auto w-full min-w-0 flex-1 px-4 py-6 lg:px-8 lg:py-8",
          route.name === "active" || route.name === "overview" || route.name === "findingReview" ? "max-w-[1480px]" : "max-w-6xl",
        )}
      >
        {route.name === "overview" && <OverviewView />}
        {route.name === "board" && <Board />}
        {route.name === "active" && <ActiveView search={loc.search} />}
        {route.name === "agents" && <AgentsView search={loc.search} />}
        {route.name === "programs" && <ProgramsView search={loc.search} />}
        {route.name === "programDetail" && (
          <ProgramDetailView
            key={route.platform + "/" + route.handle}
            platform={route.platform ?? ""}
            handle={route.handle ?? ""}
          />
        )}
        {route.name === "findings" && <FindingsView search={loc.search} />}
        {route.name === "findingDetail" && (
          <FindingDetailView
            key={route.platform + "/" + route.handle + "/" + route.slug}
            platform={route.platform ?? ""}
            handle={route.handle ?? ""}
            slug={route.slug ?? ""}
            findingId={findingId}
            viaById={viaById}
          />
        )}
        {route.name === "findingReview" && (
          <ReviewView
            key={route.platform + "/" + route.handle + "/" + route.slug}
            platform={route.platform ?? ""}
            handle={route.handle ?? ""}
            slug={route.slug ?? ""}
          />
        )}
        {route.name === "findingById" && (
          <FindingByIdResolverView key={route.slug} id={route.slug ?? ""} />
        )}
        {route.name === "hunts" && <HuntsView search={loc.search} />}
        {route.name === "events" && <EventsView search={loc.search} />}
        {route.name === "settings" && <SettingsView onLoggedOut={onLoggedOut} />}
      </main>
    </div>
  );
}
export default function App() {
  const [authState, setAuthState] = useState<"loading" | "in" | "out">("loading");
  const [needsSetup, setNeedsSetup] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const r = await fetch("/api/auth/me", { credentials: "same-origin" });
      const data = (await r.json()) as AnyObj;
      setNeedsSetup(data.needs_setup === true || data.credential_exists === false);
      setAuthState(data.authenticated === true ? "in" : "out");
    } catch {
      setNeedsSetup(false);
      setAuthState("out");
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const onUnauth = () => {
      void refresh();
    };
    window.addEventListener(UNAUTH_EVENT, onUnauth);
    return () => window.removeEventListener(UNAUTH_EVENT, onUnauth);
  }, [refresh]);

  if (authState === "loading") {
    return (
      <div className="flex min-h-screen items-center justify-center bg-background text-foreground">
        <p className="text-sm text-muted-foreground">Loading…</p>
      </div>
    );
  }
  if (authState === "out") {
    return <LoginView needsSetup={needsSetup} onSuccess={() => setAuthState("in")} />;
  }
  return <AppShell onLoggedOut={() => void refresh()} />;
}
