// The only file that knows where work comes from. Today it is `/api/lanes` and
// the lane_* events; board tasks (#301) replace both here and nowhere else.
import type { AnyObj } from "./api";

export type WorkState =
  | "ready"
  | "waiting"
  | "claimed"
  | "blocked"
  | "done"
  | "failed"
  | "canceled"
  | "other";

export interface WorkItem {
  id: string;
  hunt: string;
  kind: string;
  /** "1/2" for one part of split work, else "". */
  part: string;
  title: string;
  program: string;
  state: WorkState;
  reason: "" | "parked" | "lease ended";
  /** Set only while the claim is live. */
  holder: { agent: string; machine: string } | null;
  /** Who held the claim that ran out, and when it did (epoch ms). */
  lapsed: { agent: string; at: number | null } | null;
  /** Epoch ms, counted from the fetch time. */
  leaseEndsAt: number | null;
  expiring: boolean;
  priority: "high" | "normal" | "low";
  focus: string;
  note: string;
}

export interface ClaimSpan {
  agent: string;
  workId: string;
  kind: string;
  hunt: string;
  /** null: the claim is older than the loaded events. */
  start: number | null;
  /** null: still held. */
  end: number | null;
  /** "lapsed": the lease ran out. */
  outcome: "done" | "blocked" | "open" | "lapsed" | "unknown";
  note: string;
}

function obj(v: unknown): AnyObj | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

/** `<hunt>/<kind>` or `<hunt>/<kind>#<i>/<n>`. */
export function parseWorkId(id: string): { hunt: string; kind: string; part: string } {
  const split = /#(\d+\/\d+)$/.exec(id);
  const base = split ? id.slice(0, split.index) : id;
  const slash = base.lastIndexOf("/");
  return {
    hunt: slash < 0 ? "" : base.slice(0, slash),
    kind: base.slice(slash + 1),
    part: split ? split[1] : "",
  };
}

// Same fallback the Board uses when the server computed no board_note.
function noteOf(row: AnyObj): string {
  if (str(row.board_note)) return str(row.board_note);
  if (typeof row.handoff === "string") return row.handoff;
  const h = obj(row.handoff);
  if (!h) return "";
  return str(h.note ?? h.text ?? h.message) || JSON.stringify(h).slice(0, 160);
}

function classify(
  display: string,
  available: unknown,
  over: boolean,
): { state: WorkState; reason: WorkItem["reason"] } {
  switch (display) {
    case "done":
    case "blocked":
    case "failed":
      return { state: display, reason: "" };
    case "cancelled":
    case "canceled":
      return { state: "canceled", reason: "" };
    case "claimed":
    case "working":
      return over || available === true
        ? { state: "ready", reason: "lease ended" }
        : { state: "claimed", reason: "" };
    case "expired":
      return { state: "ready", reason: "lease ended" };
    case "open":
    case "parked":
      if (available === false) return { state: "waiting", reason: "" };
      return { state: "ready", reason: display === "parked" ? "parked" : "" };
    default:
      return { state: "other", reason: "" };
  }
}

/** One item per row that names a piece of work; split parents are dropped. */
export function workFromLanes(rows: unknown, fetchedAt: number): WorkItem[] {
  if (!Array.isArray(rows)) return [];
  const out: WorkItem[] = [];
  for (const raw of rows) {
    const row = obj(raw);
    const id = str(row?.lane);
    if (!row || !id) continue;
    const display = str(row.display_state) || str(row.state);
    if (display === "split") continue;
    const seconds = num(row.expires_in_seconds);
    const over = seconds !== null && seconds <= 0;
    const { state, reason } = classify(display, row.available, over);
    const live = (state === "claimed" || state === "other") && !over;
    const claim = obj(row.claim);
    const agent = str(claim?.agent) || str(row.agent);
    const parsed = parseWorkId(id);
    const priority = str(row.priority);
    out.push({
      id,
      hunt: parsed.hunt,
      kind: str(row.kind) || parsed.kind,
      part: parsed.part,
      title: str(row.title) || id,
      program: str(row.program),
      state,
      reason,
      holder: live && agent.trim() ? { agent, machine: str(claim?.machine ?? row.machine) } : null,
      lapsed:
        reason === "lease ended" && agent.trim()
          ? { agent, at: over ? fetchedAt + seconds * 1000 : null }
          : null,
      leaseEndsAt: live && seconds !== null ? fetchedAt + seconds * 1000 : null,
      expiring: live && row.expiring === true,
      priority: priority === "high" || priority === "low" ? priority : "normal",
      focus: str(row.focus),
      note: noteOf(row),
    });
  }
  return out;
}

/** True while the claim on this item still holds at `now`. */
export function claimLive(item: WorkItem, now: number): boolean {
  return item.holder !== null && (item.leaseEndsAt === null || item.leaseEndsAt > now);
}

/** Who holds what, as one string to compare two work lists with. */
export function holders(work: WorkItem[]): string {
  return work
    .filter((w) => w.holder)
    .map((w) => w.id + "\n" + w.holder!.agent)
    .sort()
    .join("\n");
}

/**
 * A lease can end between two polls. Returns the same array when nothing
 * lapsed, so callers can compare by identity.
 */
export function expireWork(work: WorkItem[], now: number): WorkItem[] {
  let changed = false;
  const out = work.map((item): WorkItem => {
    if (item.leaseEndsAt === null || item.leaseEndsAt > now) return item;
    changed = true;
    return {
      ...item,
      state: item.state === "claimed" ? "ready" : item.state,
      reason: "lease ended",
      holder: null,
      lapsed: item.holder ? { agent: item.holder.agent, at: item.leaseEndsAt } : null,
      leaseEndsAt: null,
      expiring: false,
    };
  });
  return changed ? out : work;
}

interface LaneEvent {
  at: number;
  seq: number;
  event: "lane_claimed" | "lane_done" | "lane_blocked";
  lane: string;
  kind: string;
  agent: string;
  attempt: number | null;
  expiresAt: number | null;
  note: string;
}

function laneEvent(raw: unknown): LaneEvent | null {
  const row = obj(raw);
  const data = obj(row?.data);
  if (!row || !data) return null;
  const event = row.event;
  if (event !== "lane_claimed" && event !== "lane_done" && event !== "lane_blocked") return null;
  const at = Date.parse(str(row.ts));
  const lane = str(data.lane);
  if (!Number.isFinite(at) || !lane) return null;
  const expiresAt = Date.parse(str(data.expires_at));
  return {
    at,
    seq: num(row.seq) ?? 0,
    event,
    lane,
    kind: str(data.kind) || parseWorkId(lane).kind,
    agent: str(data.agent),
    attempt: num(data.attempt),
    expiresAt: Number.isFinite(expiresAt) ? expiresAt : null,
    note: str(data.note),
  };
}

function span(event: LaneEvent, start: number | null): ClaimSpan {
  return {
    agent: event.agent,
    workId: event.lane,
    kind: event.kind,
    hunt: parseWorkId(event.lane).hunt,
    start,
    end: null,
    outcome: "open",
    note: "",
  };
}

/**
 * Pairs claims with their results. Plain releases and ended leases are not
 * logged: `work` says which claims are still held and which ran out, any other
 * claim without a result ends at its expiry or at the next claim of the work.
 */
export function claimHistory(events: unknown, work: WorkItem[], now: number): ClaimSpan[] {
  const ordered = (Array.isArray(events) ? events : [])
    .map(laneEvent)
    .filter((e): e is LaneEvent => e !== null)
    .sort((a, b) => a.at - b.at || a.seq - b.seq);
  const out: ClaimSpan[] = [];
  const open = new Map<string, { span: ClaimSpan; expiresAt: number | null; attempt: number | null }>();

  const unknownEnd = (claim: { span: ClaimSpan; expiresAt: number | null }, latest: number) => {
    claim.span.outcome = "unknown";
    claim.span.end = Math.max(claim.span.start ?? 0, Math.min(claim.expiresAt ?? latest, latest));
    out.push(claim.span);
  };

  for (const event of ordered) {
    const claim = open.get(event.lane);
    if (event.event === "lane_claimed") {
      if (!event.agent) continue;
      // A renewal of the same claim keeps one span.
      if (
        claim &&
        claim.span.agent === event.agent &&
        claim.attempt === event.attempt &&
        (claim.expiresAt === null || event.at <= claim.expiresAt)
      ) {
        claim.expiresAt = event.expiresAt ?? claim.expiresAt;
        continue;
      }
      if (claim) unknownEnd(claim, event.at);
      open.set(event.lane, { span: span(event, event.at), expiresAt: event.expiresAt, attempt: event.attempt });
      continue;
    }
    const result = event.event === "lane_done" ? "done" : "blocked";
    let ended: ClaimSpan | null = null;
    if (claim && (!event.agent || claim.span.agent === event.agent)) {
      ended = claim.span;
    } else {
      if (claim) unknownEnd(claim, event.at);
      if (event.agent) ended = span(event, null);
    }
    open.delete(event.lane);
    if (!ended) continue;
    ended.end = event.at;
    ended.outcome = result;
    ended.note = event.note;
    out.push(ended);
  }

  const held = new Map<string, string>();
  const lapsed = new Map<string, WorkItem>();
  for (const item of work) {
    if (claimLive(item, now)) held.set(item.id, item.holder!.agent);
    if (item.lapsed) lapsed.set(item.id, item);
  }
  for (const [lane, claim] of open) {
    const ran = lapsed.get(lane)?.lapsed;
    if (held.get(lane) === claim.span.agent) {
      held.delete(lane);
      out.push(claim.span);
    } else {
      unknownEnd(claim, now);
      if (ran?.agent !== claim.span.agent) continue;
      claim.span.outcome = "lapsed";
      // Renewals are not logged: the row knows the end better than the event.
      if (ran.at !== null) claim.span.end = Math.max(claim.span.start ?? 0, ran.at);
    }
  }
  // Held, but the claim is older than the loaded events.
  for (const item of work) {
    const agent = held.get(item.id);
    if (agent === undefined) continue;
    held.delete(item.id);
    out.push({ agent, workId: item.id, kind: item.kind, hunt: item.hunt, start: null, end: null, outcome: "open", note: "" });
  }
  // Ran out, and the claim is older than the loaded events.
  const claimed = new Set(ordered.filter((e) => e.event === "lane_claimed").map((e) => e.lane + "\n" + e.agent));
  for (const item of lapsed.values()) {
    const { agent, at } = item.lapsed!;
    if (claimed.has(item.id + "\n" + agent)) continue;
    out.push({ agent, workId: item.id, kind: item.kind, hunt: item.hunt, start: null, end: at ?? now, outcome: "lapsed", note: "" });
  }
  return out.sort((a, b) => (a.start ?? a.end ?? 0) - (b.start ?? b.end ?? 0));
}
