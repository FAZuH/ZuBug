// The only file that knows what work is: the tasks of the board.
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
  title: string;
  program: string;
  state: WorkState;
  reason: "" | "lease ended";
  /** Set only while the claim is live. */
  holder: { agent: string; machine: string } | null;
  /** Who held the claim that ran out, and when it did (epoch ms). */
  lapsed: { agent: string; at: number | null } | null;
  /** Epoch ms. */
  leaseEndsAt: number | null;
  expiring: boolean;
  priority: "high" | "normal" | "low";
  focus: string;
  note: string;
  /** The address of the task's thread, "" if it has none. */
  thread: string;
  /** Waiting work: titles of the open work it needs. */
  waitsFor?: string[];
  /** Blocked work: who got stuck on it, "" if it does not say. */
  stuck?: string;
  /** Blocked work: when the server ends the block (epoch ms), absent if it never does or does not say. */
  reopensAt?: number;
  /** Done, failed or canceled work. `you`: ended by the operator, on the board's page. */
  ended?: { by: string; you: boolean; at: number | null };
  /** The newest claim, as the task records it. `end` null and not "open": the time is not known. */
  claim: { agent: string; start: number | null; end: number | null; outcome: ClaimSpan["outcome"] } | null;
}

export interface ClaimSpan {
  agent: string;
  workId: string;
  kind: string;
  hunt: string;
  /** null: the task does not say when. */
  start: number | null;
  /** null: still held. */
  end: number | null;
  /** "lapsed": the lease ran out. */
  outcome: "done" | "blocked" | "failed" | "canceled" | "open" | "lapsed";
  note: string;
}

function obj(v: unknown): AnyObj | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

const PRINCIPAL = "zubug:user:hunt";
/** The name the script that moved work onto the board claimed under. */
const SWITCH_AGENT = "switch";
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

  const items = [...cards].map(([id, card]) => {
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
      // The board's own safety hold, on text somebody else changed, never ends.
      const until = blocked?.kind === "edited" ? null : time(labels["block-until"]);
      if (until !== null) item.reopensAt = until;
      record(item.stuck, sinceClaim("task.blocked"), "blocked");
    }
    return item;
  });
  return items.filter((item) => item.kind !== "review-ask");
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

/** The newest claim of each task, oldest first. */
export function claimHistory(work: WorkItem[], now: number): ClaimSpan[] {
  return (
    work
      .flatMap((item) => recordedSpan(item, now) ?? [])
      // The script that moved work onto the board claimed tasks, which is no
      // agent's claim. This filter can go after 2026-12-31.
      .filter((s) => s.agent !== SWITCH_AGENT)
      .sort((a, b) => (a.start ?? a.end ?? 0) - (b.start ?? b.end ?? 0))
  );
}
