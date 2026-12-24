// The only file that knows where work comes from: `/api/lanes` with the lane_*
// events, and the tasks of the board (#301), which will replace both.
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
  /** Lanes only: a claim on it is still running. */
  claimRuns?: boolean;
  // Only board tasks have what follows.
  /** The address of the task's thread, "" if it has none. */
  thread?: string;
  /** Waiting work: titles of the open work it needs. */
  waitsFor?: string[];
  /** Blocked work: who got stuck on it, "" if it does not say. */
  stuck?: string;
  /** Done, failed or canceled work. `you`: ended by the operator, on the board's page. */
  ended?: { by: string; you: boolean; at: number | null };
  /**
   * The newest claim, as the task itself records it; absent: the claim events
   * do. `end` null and not "open": the time is not known.
   */
  claim?: { agent: string; start: number | null; end: number | null; outcome: ClaimSpan["outcome"] } | null;
  /** The lane `scripts/lanes-to-board.py` made this task from. */
  movedFrom?: string;
  /** The key of the lane's `<hunt>/<kind>` work that the task was made under. */
  key?: string;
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
  outcome: "done" | "blocked" | "failed" | "canceled" | "open" | "lapsed" | "unknown";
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
      ...(claim || agent ? { claimRuns: !over } : {}),
    });
  }
  return out;
}

const PRINCIPAL = "zubug:user:hunt";
/** The name `scripts/lanes-to-board.py` claims lanes and posts tasks under. */
const SWITCH_AGENT = "switch";
const SWITCH = PRINCIPAL + "+" + SWITCH_AGENT;
/** The release note it closes a moved lane with, as `board_note` shows it. */
const MOVED_NOTE = /^moved to board task #\d+$/;
const EXPIRING_MS = 10 * 60_000;
const HALF_CHARACTER = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;
const ENDED = new Map<string, "done" | "failed" | "canceled">([
  ["completed", "done"],
  ["failed", "failed"],
  ["canceled", "canceled"],
]);

/** Text from the board is anyone's: bounded, and with no half character, which would break a link. */
function boardText(v: unknown, max = 100): string {
  return str(v).slice(0, max).replace(HALF_CHARACTER, "\uFFFD");
}

/** Where a task's thread is read: a page of the board, on this origin. */
export function threadHref(channel: string, id: string): string {
  const part = (v: string) => encodeURIComponent(v.replace(HALF_CHARACTER, "\uFFFD"));
  // "." and ".." would leave the path.
  const path = channel.split("/").filter((p) => p !== "" && p !== "." && p !== "..");
  return path.length && id ? "/board/c/" + path.map(part).join("/") + "?thread=" + part(id) : "";
}

/** The agent an actor is, "" for the operator or a stranger. `known` keeps the capitals of a label. */
function agentOf(actor: unknown, known: string): string {
  const id = boardText(actor, 200);
  if (!id.startsWith(PRINCIPAL + "+")) return "";
  const name = id.slice(PRINCIPAL.length + 1);
  return known.toLowerCase() === name ? known : name;
}

interface Card {
  message: AnyObj;
  task: AnyObj;
}

/** What `lib/board.ts` read: entries of `/board/api/tasks` and events of `/board/api/events`. */
export interface BoardRead {
  tasks: unknown[];
  events: unknown[];
}

/**
 * One item per task, from every answer that names it; an ending wins over open
 * work. `skew` is how far the board's clock is ahead of `now`'s.
 */
export function workFromBoard(read: BoardRead, now: number, skew = 0): WorkItem[] {
  const time = (v: unknown): number | null => {
    const t = Date.parse(str(v));
    return Number.isFinite(t) ? t - skew : null;
  };
  const cards = new Map<string, Card>();
  const add = (raw: unknown) => {
    const message = obj(obj(raw)?.message);
    const task = obj(message?.task);
    const id = boardText(message?.id, 40);
    if (!message || !task || !id) return;
    const old = cards.get(id);
    if (!old || !ENDED.has(str(old.task.state)) || ENDED.has(str(task.state))) cards.set(id, { message, task });
  };
  /** The newest event of each type for each task. */
  const events = new Map<string, { at: number; actor: string }>();
  for (const raw of read.events) {
    const event = obj(raw);
    const type = str(event?.type);
    // A reply or a label says nothing about a task that is not listed anyway.
    if (!event || !type.startsWith("task.")) continue;
    add(event);
    const id = boardText(obj(event.payload)?.id, 40);
    const at = time(event.createdAt);
    const key = type + "\n" + id;
    if (at !== null && !(events.get(key)?.at! >= at)) events.set(key, { at, actor: str(obj(event.actor)?.id) });
  }
  for (const raw of read.tasks) add(raw);

  const titleOf = (id: string, card: Card) => boardText(boardText(card.message.text, 2000).split("\n")[0].trim(), 300) || "#" + id;

  return [...cards].map(([id, card]) => {
    const { message, task } = card;
    const labels = obj(message.labels) ?? {};
    const label = (key: string) => boardText(labels[key]);
    const stored = str(task.state);
    const claimedBy = label("claimed-by");
    const claimedAt = time(labels["claimed-at"]);
    const priority = label("priority");
    const item: WorkItem = {
      id: "#" + id,
      hunt: label("hunt"),
      kind: label("kind") || "task",
      part: "",
      title: titleOf(id, card),
      program: label("program"),
      state: "other",
      reason: "",
      holder: null,
      lapsed: null,
      leaseEndsAt: null,
      expiring: false,
      priority: priority === "high" || priority === "low" ? priority : "normal",
      focus: label("focus"),
      note: boardText(labels.progress, 2000),
      thread: threadHref(str(message.channel), id),
      claim: null,
    };
    const lane = str(labels.hunt) + "/" + str(labels.kind);
    // The board says who made the task and only that one can edit its text; anyone can change labels.
    if (task.by === SWITCH && str(message.text).split("\n").includes(`Moved from lane ${lane}.`)) item.movedFrom = lane;
    const key = str(labels.key);
    if (key === lane || key.startsWith(lane + "/")) item.key = key;
    const record = (agent: string, end: number | null, outcome: ClaimSpan["outcome"]) => {
      if (!agent) return;
      const start = claimedAt !== null && (end === null || claimedAt <= end) ? claimedAt : null;
      item.claim = { agent, start, end, outcome };
    };
    /** The time of an event about the claim the labels name, not about an earlier one. */
    const sinceClaim = (type: string) => {
      const at = events.get(type + "\n" + id)?.at;
      return at !== undefined && (claimedAt === null || at >= claimedAt) ? at : null;
    };
    const ranOut = (agent: string, at: number | null) => {
      item.state = "ready";
      item.reason = "lease ended";
      if (agent) item.lapsed = { agent, at };
      record(agent, at, "lapsed");
    };

    const ending = ENDED.get(stored);
    if (ending) {
      const event = events.get("task." + stored + "\n" + id);
      const named = label("ended-by");
      const by = event ? agentOf(event.actor, named) : named;
      const at = event?.at ?? time(labels["ended-at"]);
      item.state = ending;
      item.note = boardText(ending === "done" ? task.result : task.reason, 2000);
      item.ended = { by, you: event?.actor === PRINCIPAL, at };
      // Only a claimant's name shows that canceled work was claimed at all.
      if (at !== null) record(claimedBy || (ending === "canceled" ? "" : by), at, ending);
    } else if (stored === "claimed") {
      const claim = obj(task.claim);
      const agent = agentOf(claim?.actor, claimedBy);
      const until = time(claim?.until);
      if (until !== null && until <= now) {
        ranOut(agent || claimedBy, until);
      } else {
        item.state = "claimed";
        if (agent) item.holder = { agent, machine: label("machine") };
        item.leaseEndsAt = until;
        item.expiring = until !== null && until - now < EXPIRING_MS;
        record(agent, null, "open");
      }
    } else if (stored === "ready") {
      // A claimant still named on ready work: its lease ran out.
      if (claimedBy) ranOut(claimedBy, sinceClaim("task.expired"));
      else item.state = "ready";
    } else if (stored === "waiting") {
      item.state = "waiting";
      // What is needed and not listed as open has ended.
      item.waitsFor = (Array.isArray(task.needs) ? task.needs : []).flatMap((need) => {
        const other = boardText(need, 40);
        const needed = cards.get(other);
        return needed && !ENDED.has(str(needed.task.state)) ? [titleOf(other, needed)] : [];
      });
    } else if (stored === "blocked") {
      const blocked = obj(task.blocked);
      item.state = "blocked";
      item.note = [boardText(blocked?.kind), boardText(blocked?.reason, 2000)].filter(Boolean).join(": ");
      item.stuck = label("blocked-by");
      record(item.stuck, sinceClaim("task.blocked"), "blocked");
    }
    return item;
  });
}

/**
 * The lanes and the board's tasks as one list, without the lanes that
 * `scripts/lanes-to-board.py` moved. One it closed says so in its note. A
 * blocked one it cannot close, so that is left out while its task is here: the
 * one the script made, or the one with the lane's key, which it kept instead. A
 * key that names a finding is not matched: the lanes do not say theirs.
 */
export function joinWork(lanes: WorkItem[], tasks: WorkItem[]): WorkItem[] {
  const standIns = new Set<WorkItem>();
  const kept = lanes.filter((lane) => {
    if (lane.claimRuns) return true;
    if ((lane.state === "done" || lane.state === "canceled") && MOVED_NOTE.test(lane.note)) return false;
    if (lane.state !== "blocked") return true;
    const key = lane.focus ? `${lane.id}/focus=${lane.focus}` : lane.id;
    const found = tasks.filter((t) => t.movedFrom === lane.id || t.key === key);
    for (const task of found) standIns.add(task);
    return !found.length;
  });
  return [
    ...kept,
    // The script blocks its task without claiming it: the lane's events have that claim already.
    ...tasks.map((t) => (standIns.has(t) && t.claim?.outcome === "blocked" && t.claim.start === null ? { ...t, claim: null } : t)),
  ];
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

/** The span of the claim a task records itself, if its times are known. */
function recordedSpan(item: WorkItem, now: number): ClaimSpan | null {
  const claim = item.claim;
  if (!claim) return null;
  const span = { agent: claim.agent, workId: item.id, kind: item.kind, hunt: item.hunt, start: claim.start, end: claim.end, outcome: claim.outcome, note: "" };
  if (claim.outcome === "open") {
    // The lease may have run out since the task was read.
    return claimLive(item, now) ? span : { ...span, outcome: "lapsed", end: item.lapsed?.at ?? item.leaseEndsAt ?? now };
  }
  if (claim.end === null) return null;
  return claim.outcome === "lapsed" ? span : { ...span, note: item.note };
}

/**
 * Pairs claims with their results. Plain releases and ended leases are not
 * logged: `work` says which claims are still held and which ran out, any other
 * claim without a result ends at its expiry or at the next claim of the work.
 * Board tasks record their newest claim themselves and need no events.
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

  const logged = work.filter((w) => w.claim === undefined);
  const held = new Map<string, string>();
  const lapsed = new Map<string, WorkItem>();
  for (const item of logged) {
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
  for (const item of logged) {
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
  for (const item of work) {
    const span = recordedSpan(item, now);
    if (span) out.push(span);
  }
  // The script claims a lane only to close it, which is no agent's claim. One it
  // still holds, or let run out, is a lane left half moved.
  const drawn = out.filter((s) => s.agent !== SWITCH_AGENT || (s.outcome !== "done" && s.outcome !== "unknown"));
  return drawn.sort((a, b) => (a.start ?? a.end ?? 0) - (b.start ?? b.end ?? 0));
}
