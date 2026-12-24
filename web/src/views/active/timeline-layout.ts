// Geometry and shaping of the claim timeline: window, rows, tracks, bars, axis.
import { ROSTER_ORDER, type AgentStateId, type LiveAgent } from "@/lib/agent-machine";
import { clock, timeLeft } from "@/lib/format";
import type { ClaimSpan } from "@/lib/work";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** Width of one character of the pixel font at 11 px. */
export const CHAR = 7;
export const MIN_BAR = 3;
/** With fewer px for an hour, short bars stay bare. */
export const ROOMY_HOUR = 20;
/** More overlapping claims than this share the last track. */
export const MAX_TRACKS = 5;
/** Side of the result glyph, and the block a failed claim ends in. */
export const GLYPH = 9;
export const CHIP = 13;
/** How long an end or start that was never logged is drawn. */
const STUB: Record<Days, number> = { 1: HOUR, 7: 3 * HOUR };

export type Days = 1 | 7;

export interface TimeWindow {
  start: number;
  end: number;
  days: Days;
}

export function timeWindow(now: number, days: Days): TimeWindow {
  return { start: now - days * DAY, end: now, days };
}

export interface Bar {
  span: ClaimSpan;
  /** The drawn part, inside the window. */
  from: number;
  to: number;
  /** It began before the window. */
  cut: boolean;
  track: number;
}

export interface TimelineRow {
  agent: string;
  state: AgentStateId;
  /** Oldest first. */
  bars: Bar[];
  tracks: number;
  /** The newest moment of its claims. */
  last: number;
}

/** For intervals sorted by start: the first track that is free again. */
export function assignTracks(sorted: readonly { from: number; to: number }[]): number[] {
  const busyUntil: number[] = [];
  return sorted.map(({ from, to }) => {
    let track = busyUntil.findIndex((until) => until <= from);
    if (track < 0) track = Math.min(busyUntil.length, MAX_TRACKS - 1);
    busyUntil[track] = Math.max(to, busyUntil[track] ?? to);
    return track;
  });
}

function drawn(span: ClaimSpan, view: TimeWindow): Omit<Bar, "track"> | null {
  const to = Math.min(span.end ?? view.end, view.end);
  const from = span.start ?? to - STUB[view.days];
  if (to < view.start || from > view.end) return null;
  return { span, from: Math.max(from, view.start), to: Math.max(to, view.start), cut: from < view.start };
}

/**
 * One row per agent with a claim in the window: who is active now first, in the
 * roster's order, then by last activity.
 */
export function timelineRows(spans: readonly ClaimSpan[], agents: readonly LiveAgent[], view: TimeWindow): TimelineRow[] {
  const states = new Map(agents.map((a) => [a.name, a.state]));
  const byAgent = new Map<string, Omit<Bar, "track">[]>();
  for (const span of spans) {
    const bar = drawn(span, view);
    if (!bar) continue;
    const list = byAgent.get(span.agent);
    if (list) list.push(bar);
    else byAgent.set(span.agent, [bar]);
  }
  const rows: TimelineRow[] = [];
  for (const [agent, list] of byAgent) {
    list.sort((a, b) => a.from - b.from || a.to - b.to || a.span.workId.localeCompare(b.span.workId));
    const tracks = assignTracks(list);
    rows.push({
      agent,
      state: states.get(agent) ?? "offline",
      bars: list.map((bar, i) => ({ ...bar, track: tracks[i] })),
      tracks: Math.max(...tracks) + 1,
      last: list.reduce((last, b) => Math.max(last, b.to), 0),
    });
  }
  const rank = (row: TimelineRow) => ROSTER_ORDER.indexOf(row.state);
  return rows.sort((a, b) => rank(a) - rank(b) || b.last - a.last || a.agent.localeCompare(b.agent));
}

export interface Tally {
  total: number;
  done: number;
  blocked: number;
  failed: number;
  canceled: number;
  lapsed: number;
  open: number;
  unknown: number;
}

export function tally(rows: readonly TimelineRow[]): Tally {
  const out: Tally = { total: 0, done: 0, blocked: 0, failed: 0, canceled: 0, lapsed: 0, open: 0, unknown: 0 };
  for (const row of rows) {
    for (const bar of row.bars) {
      out.total++;
      out[bar.span.outcome]++;
    }
  }
  return out;
}

export function xOf(t: number, view: TimeWindow, width: number): number {
  const share = (t - view.start) / (view.end - view.start);
  return Math.round(Math.max(0, Math.min(1, share)) * width);
}

export interface BarGeometry {
  left: number;
  width: number;
  /** Where the result glyph goes; failed ends draw their own block. */
  glyph: "inside" | "after" | "none";
  /** The kind fits inside. */
  label: boolean;
}

/** A claim that did not work out ends in a warm block with its sign. */
export function endsInBlock(outcome: ClaimSpan["outcome"]): boolean {
  return outcome === "blocked" || outcome === "failed" || outcome === "lapsed";
}

/** `next` is the following bar on the same track. */
export function barGeometry(bar: Bar, next: Bar | null, view: TimeWindow, width: number): BarGeometry {
  const left = Math.min(xOf(bar.from, view, width), width - MIN_BAR);
  const w = Math.max(MIN_BAR, xOf(bar.to, view, width) - left);
  const room = (next ? xOf(next.from, view, width) : width) - (left + w);
  const { outcome, kind } = bar.span;
  const chip = endsInBlock(outcome);
  let glyph: BarGeometry["glyph"] = "none";
  // Where an hour is narrow, a tick beside every short bar is a field of ticks
  // that hides the failures.
  if (outcome === "done") glyph = w >= GLYPH + 6 ? "inside" : width >= view.days * 24 * ROOMY_HOUR && room >= GLYPH + 2 ? "after" : "none";
  const taken = chip ? CHIP : glyph === "inside" ? GLYPH + 5 : 0;
  return { left, width: w, glyph, label: w - taken >= kind.length * CHAR + 10 };
}

/** How much of the plot, from the left, is older than what has been loaded. */
export function unloadedWidth(view: TimeWindow, from: number, width: number): number {
  return from > view.start ? xOf(from, view, width) : 0;
}

export interface Tick {
  at: number;
  x: number;
  label: string;
  /** null: a line without a label. */
  labelX: number | null;
  /** A day begins. */
  major: boolean;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function dayLabel(t: number): string {
  const d = new Date(t);
  return d.getDate() + " " + MONTHS[d.getMonth()];
}

/** Room the "now" label needs at the right edge. */
export const NOW_LABEL = 3 * CHAR;

/**
 * A line every 3 h of local time, or every midnight over a week, and as many
 * labels as fit. A midnight carries the date; over a day it is centred on its
 * line, over a week it stands right of it.
 */
export function axisTicks(view: TimeWindow, width: number): Tick[] {
  const step = view.days === 1 ? 3 : 24;
  const cursor = new Date(view.start);
  cursor.setHours(0, 0, 0, 0);
  const times: number[] = [];
  // Set the wall-clock hour each time: a day is not always 24 h long.
  for (let day = 0; day <= view.days + 1; day++) {
    for (let hour = 0; hour < 24; hour += step) {
      const t = new Date(cursor.getFullYear(), cursor.getMonth(), cursor.getDate() + day, hour).getTime();
      if (t > view.start && t <= view.end && t !== times[times.length - 1]) times.push(t);
    }
  }
  const ticks = times.map((at): Tick => {
    const d = new Date(at);
    const major = d.getHours() === 0;
    return { at, x: xOf(at, view, width), label: major || view.days === 7 ? dayLabel(at) : clock(at), labelX: null, major };
  });

  // The coarsest thinning needed: every label, every 2nd, every 4th, every 8th.
  const spacing = (width * step) / (view.days * 24);
  // The widest label, "31 Dec", and two characters of air.
  const widest = 8 * CHAR;
  const every = [1, 2, 4, 8].find((k) => spacing * k >= widest) ?? 8;
  const order = ticks.map((_, i) => i).filter((i) => {
    const d = new Date(ticks[i].at);
    if (view.days === 1) return d.getHours() % (every * 3) === 0;
    return (ticks.length - 1 - i) % every === 0;
  });
  // Midnights first: a date is worth more than an hour.
  order.sort((a, b) => Number(ticks[b].major) - Number(ticks[a].major) || b - a);

  const taken: [number, number][] = [[width - NOW_LABEL, width]];
  for (const i of order) {
    const tick = ticks[i];
    const w = tick.label.length * CHAR;
    if (w > width) continue;
    // A date that "now" is in the way of stands before its line instead.
    const places = view.days === 1 ? [tick.x - Math.round(w / 2)] : [tick.x + 4];
    if (tick.major) places.push(tick.x - w);
    const free = (left: number) => !taken.some(([l, r]) => left < r + CHAR && left + w + CHAR > l);
    const left = places.map((x) => Math.max(0, Math.min(x, width - w))).find(free);
    if (left === undefined) continue;
    taken.push([left, left + w]);
    tick.labelX = left;
  }
  return ticks;
}

function sameDay(a: number, b: number): boolean {
  return new Date(a).toDateString() === new Date(b).toDateString();
}

/** "14:05" today, "23 Dec 20:20" else. */
export function stamp(t: number, now: number): string {
  return sameDay(t, now) ? clock(t) : dayLabel(t) + " " + clock(t);
}

export const OUTCOME_WORDS: Record<ClaimSpan["outcome"], string> = {
  done: "done",
  blocked: "blocked",
  failed: "failed",
  canceled: "canceled",
  lapsed: "lease ran out",
  open: "still held",
  unknown: "end not logged",
};

/** "14:05 to 14:50, 45 min", "ended 15:20", "14:05 to now, 2 h 15 min". */
export function spanTimes(span: ClaimSpan, now: number): string {
  const { start, end } = span;
  if (start === null) return end === null ? "since before what is loaded, until now" : "ended " + stamp(end, now);
  // The day is not said twice.
  const until = end === null ? "now" : sameDay(start, end) ? clock(end) : stamp(end, now);
  return stamp(start, now) + " to " + until + ", " + timeLeft((end ?? now) - start);
}

/** What a screen reader hears for one bar. */
export function spanSentence(span: ClaimSpan, now: number, program: string): string {
  const parts = [span.kind, spanTimes(span, now), OUTCOME_WORDS[span.outcome]];
  if (program) parts.push(program);
  if (span.note) parts.push("note: " + span.note);
  return parts.join(", ");
}
