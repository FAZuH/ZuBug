import { useEffect, useState } from "react";
import type { ComponentProps, KeyboardEvent } from "react";

import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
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

const API = "http://127.0.0.1:3100";

type AnyObj = Record<string, unknown>;

async function getJSON(path: string): Promise<AnyObj> {
  const r = await fetch(API + path);
  if (!r.ok) throw new Error(r.status + " " + path + ": " + (await r.text()));
  return (await r.json()) as AnyObj;
}

// Lanes errors: surface the API's {error} message, not the raw envelope.
async function getLanes(): Promise<AnyObj> {
  const r = await fetch(API + "/api/lanes");
  if (!r.ok) {
    let msg = r.status + " /api/lanes";
    try {
      const body = (await r.json()) as AnyObj;
      if (typeof body.error === "string" && body.error) msg = body.error;
    } catch {
      msg += ": " + r.statusText;
    }
    throw new Error(msg);
  }
  return (await r.json()) as AnyObj;
}

function s(v: unknown): string {
  if (v == null) return "";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

function trunc(v: unknown, n: number): string {
  const t = s(v);
  return t.length > n ? t.slice(0, n) + "..." : t;
}

function onRowKey(handler: () => void) {
  return (e: KeyboardEvent<HTMLTableRowElement>) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      handler();
    }
  };
}

// ------- tiny inline icons (hand-written, lucide-style strokes) -------

type IconProps = ComponentProps<"svg">;

function svgBase(props: IconProps) {
  return {
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.75,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
    ...props,
  };
}

function BoardIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <rect x="3" y="3" width="7" height="9" rx="1" />
      <rect x="14" y="3" width="7" height="5" rx="1" />
      <rect x="14" y="12" width="7" height="9" rx="1" />
      <rect x="3" y="16" width="7" height="5" rx="1" />
    </svg>
  );
}

function ProgramsIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <circle cx="12" cy="12" r="9" />
      <circle cx="12" cy="12" r="5" />
      <circle cx="12" cy="12" r="1" fill="currentColor" stroke="none" />
    </svg>
  );
}

function FindingsIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <path d="M12 22s8-3.6 8-10V5l-8-3-8 3v7c0 6.4 8 10 8 10" />
      <circle cx="12" cy="10" r="2.5" />
    </svg>
  );
}

function HuntsIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <circle cx="12" cy="12" r="7" />
      <path d="M12 2v3M12 19v3M2 12h3M19 12h3" />
    </svg>
  );
}

function ChevronLeftIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <path d="m15 18-6-6 6-6" />
    </svg>
  );
}

function AlertIcon(props: IconProps) {
  return (
    <svg {...svgBase(props)}>
      <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" />
      <path d="M12 9v4" />
      <path d="M12 17h.01" />
    </svg>
  );
}

// ------- shared bits -------

function Eyebrow({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <div
      className={cn(
        "font-mono text-[11px] font-medium uppercase tracking-[0.14em] text-muted-foreground",
        className
      )}
    >
      {children}
    </div>
  );
}

function sevBadgeClass(bucket: string): string {
  switch (bucket) {
    case "critical":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "high":
      return "border-orange-500/40 bg-orange-500/15 text-orange-300";
    case "medium":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "low":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "info":
      return "border-zinc-500/40 bg-zinc-500/15 text-zinc-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground";
  }
}

function SeverityBadge({ label, bucket }: { label: string; bucket: string }) {
  return (
    <Badge variant="outline" className={cn("font-mono text-[11px]", sevBadgeClass(bucket))} title={label}>
      <span className="sr-only">severity {bucket}: </span>
      {trunc(label, 28)}
    </Badge>
  );
}

function findingStateClass(state: string): string {
  switch (state) {
    case "reportable":
    case "submitted":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "verified":
    case "poc_verified":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "provisional":
    case "poc":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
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

function huntStateDot(state: string): string {
  switch (state) {
    case "open":
      return "bg-emerald-400";
    case "blocked":
      return "bg-red-400";
    case "closed-positive":
      return "bg-sky-400";
    case "closed-duplicate":
      return "bg-amber-400";
    case "closed-negative":
      return "bg-zinc-500";
    default:
      return "bg-zinc-400";
  }
}

function huntStateClass(state: string): string {
  switch (state) {
    case "open":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "closed-positive":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "closed-duplicate":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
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

type ExpiryInfo = { text: string; level: "normal" | "soon" | "urgent" };

function expiryInfo(lane: AnyObj): ExpiryInfo | null {
  const secs = lane.expires_in_seconds;
  if (typeof secs === "number" && secs <= 0) return { text: "expired", level: "urgent" };
  if (typeof secs === "number") {
    let text: string;
    if (secs >= 3600) text = "expires in " + (secs / 3600).toFixed(1) + "h";
    else if (secs >= 60) text = "expires in " + Math.round(secs / 60) + "m";
    else text = "expires in " + secs + "s";
    const level: ExpiryInfo["level"] = secs < 300 ? "urgent" : secs < 900 ? "soon" : "normal";
    return { text, level };
  }
  if (lane.expiring === true) return { text: "expiring soon", level: "soon" };
  return null;
}

function laneStateBadgeClass(displayState: string, available: boolean): string {
  if (available)
    return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
  switch (displayState) {
    case "working":
    case "claimed":
      return "border-sky-500/40 bg-sky-500/15 text-sky-300";
    case "blocked":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    case "done":
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-zinc-300";
  }
}

function LaneCard({ lane }: { lane: AnyObj }) {
  const available = lane.available === true;
  const displayState = s(lane.display_state ?? lane.state);
  const expiry = expiryInfo(lane);
  const handoff = handoffText(lane);
  const priority = s(lane.priority);
  return (
    <Card
      className={cn(
        "gap-0 py-0 shadow-none transition-colors hover:bg-accent/40",
        available && "border-emerald-500/30"
      )}
    >
      <div className="flex flex-col gap-2.5 p-4">
        <div className="flex items-center gap-2">
          <Badge variant="outline" className={cn("font-mono text-[11px]", laneStateBadgeClass(displayState, available))}>
            {available ? "claimable" : displayState || "lane"}
          </Badge>
          {priority && (
            <Badge
              variant="outline"
              className={cn(
                "font-mono text-[11px]",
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
                "font-mono text-[11px] tabular-nums",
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
          <span className="text-[15px] font-semibold tracking-tight">{s(lane.program) || "(no program)"}</span>
          {s(lane.focus) && (
            <Badge variant="secondary" className="font-mono text-[11px]">
              {s(lane.focus)}
            </Badge>
          )}
        </div>
        {s(lane.title) ? (
          <p className="text-sm leading-snug text-foreground/90">{s(lane.title)}</p>
        ) : (
          <p className="font-mono text-xs break-all text-muted-foreground">{s(lane.lane) || s(lane.id)}</p>
        )}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-xs text-muted-foreground">
          <span>{agentOf(lane) ? "agent " + agentOf(lane) : "unclaimed"}</span>
          {s(lane.lane) && s(lane.title) && <span className="break-all">{s(lane.lane)}</span>}
        </div>
        {handoff && (
          <p className="border-l-2 border-zinc-700 pl-2.5 text-xs leading-relaxed text-muted-foreground">
            handoff: {trunc(handoff, 180)}
          </p>
        )}
      </div>
    </Card>
  );
}

type LaneGroupKey = "claimable" | "working" | "blocked" | "other";

function laneGroup(lane: AnyObj): LaneGroupKey {
  if (lane.available === true) return "claimable";
  const ds = s(lane.display_state ?? lane.state);
  if (ds === "working" || ds === "claimed") return "working";
  if (ds === "blocked") return "blocked";
  return "other";
}

const LANE_GROUPS: { key: LaneGroupKey; label: string; empty: string }[] = [
  { key: "claimable", label: "Claimable now", empty: "None claimable right now." },
  { key: "working", label: "Working", empty: "Nothing in progress." },
  { key: "blocked", label: "Blocked", empty: "Nothing blocked." },
  { key: "other", label: "Other", empty: "No other lanes." },
];

function Board() {
  const [lanes, setLanes] = useState<AnyObj[] | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    getLanes()
      .then((d) => setLanes((d.lanes as AnyObj[]) ?? []))
      .catch((e) => setErr(String(e)));
  }, []);

  if (err) {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <h2 className="mt-1 text-2xl font-semibold tracking-tight">Board</h2>
        </div>
        <Alert variant="destructive">
          <AlertIcon />
          <AlertTitle>Could not load lanes from zb</AlertTitle>
          <AlertDescription>
            <p className="font-mono text-xs break-all">{err}</p>
            <p>
              Lanes come from zb serve via the API server (ZUBUG_SERVE_URL and the serve token file
              configured there). Programs, Findings and Hunts read the store directly and keep working.
            </p>
          </AlertDescription>
        </Alert>
      </div>
    );
  }

  if (lanes === null) {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <h2 className="mt-1 text-2xl font-semibold tracking-tight">Board</h2>
          <p className="mt-1 text-sm text-muted-foreground">Loading lanes…</p>
        </div>
        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
          {[0, 1, 2, 3, 4, 5].map((i) => (
            <Skeleton key={i} className="h-36 w-full" />
          ))}
        </div>
      </div>
    );
  }

  if (lanes.length === 0) {
    return (
      <div className="flex flex-col gap-4">
        <div>
          <Eyebrow>Work board</Eyebrow>
          <h2 className="mt-1 text-2xl font-semibold tracking-tight">Board</h2>
          <p className="mt-1 text-sm text-muted-foreground">No lanes returned by zb lane_list.</p>
        </div>
      </div>
    );
  }

  const availableCount = lanes.filter((l) => l.available === true).length;
  const groups: Record<LaneGroupKey, AnyObj[]> = { claimable: [], working: [], blocked: [], other: [] };
  for (const lane of lanes) groups[laneGroup(lane)].push(lane);

  return (
    <div className="flex flex-col gap-7">
      <div>
        <Eyebrow>Work board</Eyebrow>
        <h2 className="mt-1 text-2xl font-semibold tracking-tight">Board</h2>
        <p className="mt-1 text-sm text-muted-foreground tabular-nums">
          {lanes.length} lanes · {availableCount} claimable now (from zb lane_list)
        </p>
      </div>
      {LANE_GROUPS.map((g) => (
        <section key={g.key} className="flex flex-col gap-3">
          <div className="flex items-center gap-3">
            <Eyebrow className={g.key === "claimable" ? "text-emerald-400" : undefined}>{g.label}</Eyebrow>
            <span className="text-xs text-muted-foreground tabular-nums">{groups[g.key].length}</span>
            <Separator className="flex-1" />
          </div>
          {groups[g.key].length === 0 ? (
            <p className="text-sm text-muted-foreground">{g.empty}</p>
          ) : (
            <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
              {groups[g.key].map((lane, i) => (
                <LaneCard key={i} lane={lane} />
              ))}
            </div>
          )}
        </section>
      ))}
    </div>
  );
}

// ------- Programs -------

function gateText(gate: unknown): string {
  if (gate == null) return "-";
  if (typeof gate === "string") return gate;
  if (typeof gate === "object") {
    const st = (gate as AnyObj).state;
    return st != null ? String(st) : "-";
  }
  return "-";
}

function MetaRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-6 py-2">
      <dt className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground pt-0.5">{label}</dt>
      <dd className="min-w-0 text-right text-sm">{children}</dd>
    </div>
  );
}

function Programs() {
  const [list, setList] = useState<AnyObj[] | null>(null);
  const [detail, setDetail] = useState<AnyObj | null>(null);
  const [err, setErr] = useState("");
  const [search, setSearch] = useState("");
  useEffect(() => {
    getJSON("/api/programs").then((d) => setList((d.programs as AnyObj[]) ?? [])).catch((e) => setErr(String(e)));
  }, []);

  const openProgram = (p: AnyObj) => {
    getJSON("/api/programs/" + encodeURIComponent(s(p.platform)) + "/" + encodeURIComponent(s(p.handle)))
      .then(setDetail)
      .catch((e) => setErr(String(e)));
  };

  if (detail) {
    const scope: AnyObj[] = Array.isArray(detail.scope) ? (detail.scope as AnyObj[]) : [];
    const tags: unknown[] = Array.isArray(detail.tags) ? (detail.tags as unknown[]) : [];
    const policy = detail.policy;
    const policyFull =
      typeof policy === "string" ? policy : policy != null ? JSON.stringify(policy, null, 2) : "";
    const policyLimit = typeof policy === "string" ? 900 : 1400;
    const policyTruncated = policyFull.length > policyLimit;
    const policyText = policyTruncated ? policyFull.slice(0, policyLimit) + "…" : policyFull;
    return (
      <div className="flex flex-col gap-5">
        <div className="flex flex-col gap-3">
          <Button variant="ghost" size="sm" className="w-fit -ml-2 text-muted-foreground hover:text-foreground" onClick={() => setDetail(null)}>
            <ChevronLeftIcon /> Programs
          </Button>
          <div className="flex flex-wrap items-center gap-3">
            <h2 className="text-2xl font-semibold tracking-tight">{s(detail.name ?? detail.handle)}</h2>
            <Badge variant="outline" className={cn("font-mono text-[11px]", programStateClass(s(detail.state)))}>
              {s(detail.state) || "unknown"}
            </Badge>
          </div>
          <p className="font-mono text-xs text-muted-foreground">
            {s(detail.platform)}/{s(detail.handle)}
          </p>
        </div>
        <div className="grid gap-4 lg:grid-cols-3">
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
                        <Badge key={i} variant="secondary" className="font-mono text-[11px]">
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
                    <span className="block max-w-56 break-all font-mono text-xs text-muted-foreground">{s(detail.url)}</span>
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
                <p className="text-sm text-muted-foreground">No scope entries stored.</p>
              ) : (
                <ul className="divide-y divide-border">
                  {scope.slice(0, 50).map((entry, i) => {
                    const e = entry && typeof entry === "object" ? (entry as AnyObj) : null;
                    return (
                      <li key={i} className="flex items-start justify-between gap-4 py-2.5">
                        <span className="min-w-0 text-sm break-words">{e ? s(e.asset) || "—" : s(entry)}</span>
                        <span className="flex shrink-0 flex-col items-end gap-1">
                          {e && e.bounty != null && (
                            <Badge
                              variant="outline"
                              className={cn(
                                "font-mono text-[10px]",
                                e.bounty
                                  ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-300"
                                  : "text-muted-foreground"
                              )}
                            >
                              {e.bounty ? "bounty" : "no bounty"}
                            </Badge>
                          )}
                          {e && e.submission != null && (
                            <Badge variant="outline" className="font-mono text-[10px] text-muted-foreground">
                              {e.submission ? "submission" : "no submission"}
                            </Badge>
                          )}
                          {e && s(e.payout_row) && (
                            <span className="font-mono text-[11px] text-muted-foreground">{s(e.payout_row)}</span>
                          )}
                        </span>
                      </li>
                    );
                  })}
                </ul>
              )}
              {scope.length > 50 && (
                <p className="pt-3 text-xs text-muted-foreground">+{scope.length - 50} more entries</p>
              )}
            </CardContent>
          </Card>
          <Card className="gap-0 py-0 shadow-none lg:col-span-3">
            <CardHeader className="pt-5">
              <Eyebrow>Policy</Eyebrow>
            </CardHeader>
            <CardContent className="flex flex-col gap-3 pb-5">
              {s(detail.policy_url) && (
                <p className="font-mono text-xs break-all text-muted-foreground">{s(detail.policy_url)}</p>
              )}
              {policyText ? (
                <>
                  <pre className="max-h-64 overflow-auto overscroll-contain rounded-lg border bg-zinc-900/60 p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap text-zinc-300">
                    {policyText}
                  </pre>
                  {policyTruncated && <p className="text-xs text-muted-foreground">+ truncated</p>}
                </>
              ) : (
                <p className="text-sm text-muted-foreground">No policy snapshot stored.</p>
              )}
            </CardContent>
          </Card>
        </div>
      </div>
    );
  }

  const q = search.trim().toLowerCase();
  const filtered =
    list === null
      ? null
      : list.filter(
          (p) =>
            !q ||
            s(p.name).toLowerCase().includes(q) ||
            s(p.handle).toLowerCase().includes(q) ||
            s(p.platform).toLowerCase().includes(q)
        );

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <Eyebrow>Catalog</Eyebrow>
          <h2 className="mt-1 text-2xl font-semibold tracking-tight">Programs</h2>
          <p className="mt-1 text-sm text-muted-foreground tabular-nums">
            {filtered === null ? "Loading…" : filtered.length + " of " + list!.length + " programs"}
          </p>
        </div>
        <Input
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder="Search name or handle…"
          className="w-full sm:w-64"
          aria-label="Search programs"
        />
      </div>
      {err && <p className="text-sm text-red-300">Error: {err}</p>}
      {filtered === null ? (
        <div className="flex flex-col gap-2">
          {[0, 1, 2, 3, 4].map((i) => (
            <Skeleton key={i} className="h-11 w-full" />
          ))}
        </div>
      ) : (
        <Card className="gap-0 overflow-hidden py-0 shadow-none">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Platform/Handle</TableHead>
                <TableHead>State</TableHead>
                <TableHead className="text-right">Scope</TableHead>
                <TableHead>Bounties</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filtered.map((p, i) => (
                <TableRow
                  key={i}
                  tabIndex={0}
                  className="cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 focus-visible:ring-inset"
                  onClick={() => openProgram(p)}
                  onKeyDown={onRowKey(() => openProgram(p))}
                >
                  <TableCell className="font-medium">{s(p.name)}</TableCell>
                  <TableCell className="font-mono text-xs text-muted-foreground">
                    {s(p.platform)}/{s(p.handle)}
                  </TableCell>
                  <TableCell>
                    <Badge variant="outline" className={cn("font-mono text-[11px]", programStateClass(s(p.state)))}>
                      {s(p.state) || "unknown"}
                    </Badge>
                  </TableCell>
                  <TableCell className="text-right tabular-nums">{String(p.scope_count ?? "-")}</TableCell>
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
              {filtered.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="py-8 text-center text-muted-foreground">
                    No programs match that search.
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </Card>
      )}
    </div>
  );
}

// ------- Findings -------

const FINDING_STATES = ["reportable", "provisional", "verified", "poc_verified", "poc", "not_applicable", "blocked", "submitted", "duplicate", "draft", "resolved", "stale", "informative"];
const SEVERITY_BUCKETS = ["critical", "high", "medium", "low", "info", "unknown"];
const ALL = "all";

function normalizedOf(f: AnyObj): AnyObj {
  const n = f.severity_normalized;
  return n && typeof n === "object" ? (n as AnyObj) : {};
}

function Findings() {
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [total, setTotal] = useState(0);
  const [stateF, setStateF] = useState("");
  const [sevF, setSevF] = useState("");
  const [progF, setProgF] = useState("");
  const [detail, setDetail] = useState<AnyObj | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    const qs = new URLSearchParams();
    qs.set("limit", "5000");
    if (stateF) qs.set("state", stateF);
    if (sevF) qs.set("severity", sevF);
    if (progF) qs.set("program", progF);
    getJSON("/api/findings?" + qs.toString())
      .then((d) => {
        setItems((d.findings as AnyObj[]) ?? []);
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => setErr(String(e)));
  }, [stateF, sevF, progF]);

  const openFinding = (f: AnyObj) => {
    getJSON(
      "/api/findings/" +
        encodeURIComponent(s(f.platform)) +
        "/" +
        encodeURIComponent(s(f.handle)) +
        "/" +
        encodeURIComponent(s(f.slug))
    )
      .then(setDetail)
      .catch((e) => setErr(String(e)));
  };

  if (detail) {
    const norm = normalizedOf(detail);
    return (
      <div className="flex flex-col gap-5">
        <div className="flex flex-col gap-3">
          <Button variant="ghost" size="sm" className="w-fit -ml-2 text-muted-foreground hover:text-foreground" onClick={() => setDetail(null)}>
            <ChevronLeftIcon /> Findings
          </Button>
          <h2 className="max-w-3xl text-2xl font-semibold tracking-tight">{s(detail.title ?? detail.id)}</h2>
        </div>
        <div className="grid gap-4 lg:grid-cols-3">
          <Card className="gap-0 py-0 shadow-none">
            <CardHeader className="pt-5">
              <Eyebrow>Meta</Eyebrow>
            </CardHeader>
            <CardContent className="pb-5">
              <dl className="divide-y divide-border">
                <MetaRow label="Severity">
                  <SeverityBadge label={s(norm.label) || s(detail.severity_raw ?? detail.severity) || "-"} bucket={s(norm.bucket) || "unknown"} />
                </MetaRow>
                <MetaRow label="State">
                  <Badge variant="outline" className={cn("font-mono text-[11px]", findingStateClass(s(detail.state)))}>
                    {s(detail.state) || "-"}
                  </Badge>
                </MetaRow>
                <MetaRow label="Program">
                  <span className="font-mono text-xs break-all">{s(detail.program) || "-"}</span>
                </MetaRow>
                <MetaRow label="CWE">
                  <span className="font-mono text-xs">{s(detail.cwe) || "-"}</span>
                </MetaRow>
                {s(detail.hunt) && (
                  <MetaRow label="Hunt">
                    <span className="font-mono text-xs break-all">{s(detail.hunt)}</span>
                  </MetaRow>
                )}
                {s(detail.asset) && (
                  <MetaRow label="Asset">
                    <span className="block max-w-56 break-all font-mono text-xs text-muted-foreground">{s(detail.asset)}</span>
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
          <Card className="gap-0 py-0 shadow-none lg:col-span-2">
            <CardHeader className="pt-5">
              <Eyebrow>Raw record</Eyebrow>
            </CardHeader>
            <CardContent className="pb-5">
              <pre className="max-h-[55vh] overflow-auto overscroll-contain rounded-lg border bg-zinc-900/60 p-4 font-mono text-xs leading-relaxed text-zinc-300">
                {JSON.stringify(detail, null, 2)}
              </pre>
            </CardContent>
          </Card>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-5">
      <div>
        <Eyebrow>Triage</Eyebrow>
        <h2 className="mt-1 text-2xl font-semibold tracking-tight">Findings</h2>
        <p className="mt-1 text-sm text-muted-foreground tabular-nums">
          {items === null ? "Loading…" : items.length + " shown / " + total + " matching"}
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex items-center gap-2">
          <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">State</span>
          <Select value={stateF === "" ? ALL : stateF} onValueChange={(v) => setStateF(v === ALL ? "" : v)}>
            <SelectTrigger className="w-40" aria-label="Filter by state">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>(all)</SelectItem>
              {FINDING_STATES.map((x) => (
                <SelectItem key={x} value={x}>
                  {x}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex items-center gap-2">
          <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Severity</span>
          <Select value={sevF === "" ? ALL : sevF} onValueChange={(v) => setSevF(v === ALL ? "" : v)}>
            <SelectTrigger className="w-36" aria-label="Filter by severity">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>(all)</SelectItem>
              {SEVERITY_BUCKETS.map((x) => (
                <SelectItem key={x} value={x}>
                  {x}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex items-center gap-2">
          <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Program</span>
          <Input
            value={progF}
            onChange={(e) => setProgF(e.target.value)}
            placeholder="platform/handle"
            className="w-48"
            aria-label="Filter by program"
          />
        </div>
      </div>
      {err && <p className="text-sm text-red-300">Error: {err}</p>}
      {items === null ? (
        <div className="flex flex-col gap-2">
          {[0, 1, 2, 3, 4].map((i) => (
            <Skeleton key={i} className="h-11 w-full" />
          ))}
        </div>
      ) : (
        <Card className="gap-0 overflow-hidden py-0 shadow-none">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Severity</TableHead>
                <TableHead>State</TableHead>
                <TableHead>Title</TableHead>
                <TableHead>Program</TableHead>
                <TableHead>CWE</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {items.map((f, i) => {
                const norm = normalizedOf(f);
                const label = s(norm.label) || trunc(f.severity_raw, 40) || "-";
                const bucket = s(norm.bucket) || "unknown";
                return (
                  <TableRow
                    key={i}
                    tabIndex={0}
                    className="cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 focus-visible:ring-inset"
                    onClick={() => openFinding(f)}
                    onKeyDown={onRowKey(() => openFinding(f))}
                  >
                    <TableCell>
                      <SeverityBadge label={label} bucket={bucket} />
                    </TableCell>
                    <TableCell>
                      <Badge variant="outline" className={cn("font-mono text-[11px]", findingStateClass(s(f.state)))}>
                        {s(f.state)}
                      </Badge>
                    </TableCell>
                    <TableCell className="max-w-[420px] font-medium whitespace-normal">
                      <span className="line-clamp-2">{s(f.title ?? f.id)}</span>
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">{s(f.program)}</TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">{s(f.cwe) || "—"}</TableCell>
                  </TableRow>
                );
              })}
              {items.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="py-8 text-center text-muted-foreground">
                    No findings match those filters.
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </Card>
      )}
    </div>
  );
}

// ------- Hunts -------

function Hunts() {
  const [items, setItems] = useState<AnyObj[] | null>(null);
  const [byState, setByState] = useState<Record<string, number>>({});
  const [total, setTotal] = useState(0);
  const [stateF, setStateF] = useState("");
  const [err, setErr] = useState("");
  useEffect(() => {
    const qs = new URLSearchParams({ limit: "5000" });
    if (stateF) qs.set("state", stateF);
    getJSON("/api/hunts?" + qs.toString())
      .then((d) => {
        setItems((d.hunts as AnyObj[]) ?? []);
        setByState((d.by_state as Record<string, number>) ?? {});
        setTotal(Number(d.total ?? 0));
      })
      .catch((e) => setErr(String(e)));
  }, [stateF]);

  const states = Object.keys(byState).sort();
  const allCount = Object.values(byState).reduce((a, b) => a + b, 0);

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
        {dot && <span className={cn("size-1.5 shrink-0 rounded-full", dot)} />}
        <span className="font-mono text-[11px] font-medium uppercase tracking-[0.12em] text-muted-foreground">{label}</span>
      </span>
      <span className="mt-2 block text-2xl font-semibold tracking-tight tabular-nums">{count.toLocaleString()}</span>
    </button>
  );

  return (
    <div className="flex flex-col gap-5">
      <div>
        <Eyebrow>History</Eyebrow>
        <h2 className="mt-1 text-2xl font-semibold tracking-tight">Hunts</h2>
        <p className="mt-1 text-sm text-muted-foreground tabular-nums">
          {items === null ? "Loading…" : items.length + " shown / " + total + " total hunts"}
          <span className="text-muted-foreground/70"> · grouped by stored state (secondary view; the Board shows lanes)</span>
        </p>
      </div>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-6">
        {stateCard("All hunts", allCount, stateF === "", () => setStateF(""))}
        {states.map((x) => stateCard(x, byState[x], stateF === x, () => setStateF(x), huntStateDot(x)))}
      </div>
      {err && <p className="text-sm text-red-300">Error: {err}</p>}
      {items === null ? (
        <div className="flex flex-col gap-2">
          {[0, 1, 2, 3, 4].map((i) => (
            <Skeleton key={i} className="h-11 w-full" />
          ))}
        </div>
      ) : (
        <Card className="gap-0 overflow-hidden py-0 shadow-none">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Hunt</TableHead>
                <TableHead>Program</TableHead>
                <TableHead className="hidden sm:table-cell">Asset</TableHead>
                <TableHead>State</TableHead>
                <TableHead>Date</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {items.map((h, i) => (
                <TableRow key={i}>
                  <TableCell className="max-w-[300px] whitespace-normal">
                    <span className="line-clamp-1 font-medium">{s(h.id ?? h.name)}</span>
                    {s(h.name) && s(h.name) !== s(h.id) && (
                      <span className="block line-clamp-1 font-mono text-[11px] text-muted-foreground">{s(h.name)}</span>
                    )}
                  </TableCell>
                  <TableCell className="font-mono text-xs text-muted-foreground">{s(h.program)}</TableCell>
                  <TableCell className="hidden max-w-[240px] font-mono text-xs whitespace-normal text-muted-foreground sm:table-cell">
                    <span className="line-clamp-2">{s(h.asset) || "—"}</span>
                  </TableCell>
                  <TableCell>
                    <Badge variant="outline" className={cn("font-mono text-[11px]", huntStateClass(s(h.state)))}>
                      {s(h.state)}
                    </Badge>
                  </TableCell>
                  <TableCell className="font-mono text-xs text-muted-foreground tabular-nums">{s(h.date) || "—"}</TableCell>
                </TableRow>
              ))}
              {items.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="py-8 text-center text-muted-foreground">
                    No hunts in this state.
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </Card>
      )}
    </div>
  );
}

// ------- App shell -------

type View = "board" | "programs" | "findings" | "hunts";

const NAV: { id: View; label: string; Icon: (props: IconProps) => React.ReactNode }[] = [
  { id: "board", label: "Board", Icon: BoardIcon },
  { id: "programs", label: "Programs", Icon: ProgramsIcon },
  { id: "findings", label: "Findings", Icon: FindingsIcon },
  { id: "hunts", label: "Hunts", Icon: HuntsIcon },
];

function Brand() {
  return (
    <div className="flex items-center gap-2.5">
      <div className="flex size-8 items-center justify-center rounded-md bg-primary font-mono text-[13px] font-bold text-primary-foreground">
        zb
      </div>
      <div className="flex flex-col leading-tight">
        <span className="text-[15px] font-semibold tracking-tight">zb web</span>
        <span className="font-mono text-[10px] uppercase tracking-[0.14em] text-muted-foreground">ops console</span>
      </div>
    </div>
  );
}

export default function App() {
  const [view, setView] = useState<View>("board");
  const [stats, setStats] = useState<AnyObj | null>(null);
  useEffect(() => {
    getJSON("/api/stats").then(setStats).catch(() => setStats({ error: "unreachable" }));
  }, []);

  return (
    <div className="flex min-h-screen flex-col bg-background text-foreground md:flex-row">
      {/* Mobile top bar */}
      <header className="sticky top-0 z-40 border-b border-border bg-background/95 backdrop-blur md:hidden">
        <div className="flex items-center justify-between gap-3 px-4 py-3">
          <Brand />
          <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
            {stats && !stats.error ? Object.values(stats).length + " tables" : "…"}
          </span>
        </div>
        <nav className="flex gap-1 overflow-x-auto px-4 pb-3" aria-label="Views">
          {NAV.map(({ id, label, Icon }) => (
            <Button
              key={id}
              size="sm"
              variant={view === id ? "default" : "ghost"}
              className={cn(view !== id && "text-muted-foreground")}
              onClick={() => setView(id)}
              aria-current={view === id ? "page" : undefined}
            >
              <Icon className="size-4" />
              {label}
            </Button>
          ))}
        </nav>
      </header>

      {/* Sidebar (desktop) */}
      <aside className="sticky top-0 hidden h-screen w-60 shrink-0 flex-col border-r border-border bg-zinc-950 md:flex">
        <div className="px-4 pt-5 pb-3">
          <Brand />
        </div>
        <nav className="flex flex-col gap-1 px-3 py-2" aria-label="Views">
          {NAV.map(({ id, label, Icon }) => (
            <Button
              key={id}
              variant={view === id ? "default" : "ghost"}
              className={cn(
                "w-full justify-start",
                view !== id && "text-muted-foreground hover:text-foreground"
              )}
              onClick={() => setView(id)}
              aria-current={view === id ? "page" : undefined}
            >
              <Icon className="size-4" />
              {label}
            </Button>
          ))}
        </nav>
        <div className="flex-1" />
        <div className="px-4 pb-5">
          <Separator className="mb-4" />
          <Eyebrow className="mb-2.5">Store</Eyebrow>
          {stats && !stats.error ? (
            <dl className="flex flex-col gap-1.5">
              {Object.entries(stats).map(([k, v]) => (
                <div key={k} className="flex items-baseline justify-between gap-4">
                  <dt className="font-mono text-[11px] uppercase tracking-[0.1em] text-muted-foreground">{k}</dt>
                  <dd className="text-sm font-medium tabular-nums">{String(v)}</dd>
                </div>
              ))}
            </dl>
          ) : (
            <p className="text-xs text-muted-foreground">
              {stats ? "stats unreachable" : "loading stats…"}
            </p>
          )}
        </div>
      </aside>

      <main className="mx-auto w-full min-w-0 max-w-6xl flex-1 px-4 py-6 md:px-8 md:py-8">
        {view === "board" && <Board />}
        {view === "programs" && <Programs />}
        {view === "findings" && <Findings />}
        {view === "hunts" && <Hunts />}
      </main>
    </div>
  );
}