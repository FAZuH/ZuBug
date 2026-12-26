// The pure rules of /overview: which column a finding stands in, how big its
// square is and where it sits, the three activity series on one time axis, and
// what waits for the operator.
import type { AnyObj } from "./api";
import { snap } from "./device-pixels";
import { plural } from "./format";

/** Worst first: the order from the bottom of a pile to its top. */
export const SEVERITIES = ["critical", "high", "medium", "low", "info", "unknown"] as const;
export type Severity = (typeof SEVERITIES)[number];

export interface Finding {
  /** Unique on the board. */
  key: string;
  platform: string;
  handle: string;
  slug: string;
  id: string;
  title: string;
  program: string;
  state: string;
  severity: Severity;
}

export type Group = "way" | "outcome" | "stuck" | "other";

export const GROUP_LABELS: Record<Group, string> = { way: "On the way", outcome: "Outcome", stuck: "Stuck", other: "Other" };

export interface Column {
  id: string;
  label: string;
  group: Group;
  /** Worst severity first. */
  findings: Finding[];
}

const COLUMNS: [string, string, Group][] = [
  ["provisional", "Provisional", "way"],
  ["poc", "PoC", "way"],
  ["poc_verified", "PoC verified", "way"],
  ["verified", "Verified", "way"],
  ["draft", "Draft", "way"],
  ["reportable", "Reportable", "way"],
  ["submitted", "Submitted", "way"],
  ["resolved", "Resolved", "outcome"],
  ["duplicate", "Duplicate", "outcome"],
  ["informative", "Informative", "outcome"],
  ["not_applicable", "Not applicable", "outcome"],
  ["blocked", "Blocked", "stuck"],
  ["stale", "Stale", "stuck"],
];
/** Unknown states with a column of their own; the rest share one. */
const OWN_UNKNOWN = 3;
export const OTHER_ID = "";

export function stateLabel(state: string): string {
  return COLUMNS.find(([id]) => id === state)?.[1] ?? state;
}

function text(v: unknown): string {
  return typeof v === "string" ? v : typeof v === "number" ? String(v) : "";
}

function record(v: unknown): AnyObj | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as AnyObj) : null;
}

/** The answer of `/api/findings`; throws when it holds no list. */
export function parseFindings(body: unknown): { total: number; findings: Finding[] } {
  const list = record(body)?.findings;
  if (!Array.isArray(list)) throw new Error("unexpected response: no findings list");
  const seen = new Set<string>();
  const findings: Finding[] = [];
  for (const raw of list) {
    const row = record(raw);
    if (!row) continue;
    const platform = text(row.platform);
    const handle = text(row.handle);
    const slug = text(row.slug);
    const id = text(row.id);
    const address = platform + "/" + handle + "/" + (slug || id);
    const key = seen.has(address) ? address + " " + findings.length : address;
    seen.add(key);
    const bucket = record(row.severity_normalized)?.bucket;
    findings.push({
      key,
      platform,
      handle,
      slug,
      id,
      title: text(row.title) || slug || id || "(untitled)",
      program: text(row.program) || (platform && handle ? platform + "/" + handle : ""),
      state: text(row.state) || "no state",
      severity: SEVERITIES.find((s) => s === bucket) ?? "unknown",
    });
  }
  return { total: Math.max(Number(record(body)?.total) || 0, findings.length), findings };
}

/** Every finding in exactly one column; the known columns are always there. */
export function boardColumns(findings: Finding[]): Column[] {
  const byState = new Map<string, Finding[]>();
  for (const f of findings) {
    const list = byState.get(f.state);
    if (list) list.push(f);
    else byState.set(f.state, [f]);
  }
  const worstFirst = (list: Finding[]) =>
    list.sort((a, b) => SEVERITIES.indexOf(a.severity) - SEVERITIES.indexOf(b.severity));
  const columns: Column[] = COLUMNS.map(([id, label, group]) => ({
    id,
    label,
    group,
    findings: worstFirst(byState.get(id) ?? []),
  }));
  const unknown = [...byState.keys()].filter((state) => !COLUMNS.some(([id]) => id === state)).sort();
  const own = unknown.length > OWN_UNKNOWN + 1 ? OWN_UNKNOWN : unknown.length;
  for (const state of unknown.slice(0, own)) {
    columns.push({ id: state, label: state, group: "other", findings: worstFirst(byState.get(state)!) });
  }
  if (unknown.length > own) {
    const rest = unknown.slice(own).flatMap((state) => byState.get(state)!);
    columns.push({ id: OTHER_ID, label: "Other", group: "other", findings: worstFirst(rest) });
  }
  return columns;
}

export interface Square {
  severity: Severity;
  findings: Finding[];
}

/** `findings` (worst first) as squares of at most `per`, one severity each. */
export function squaresOf(findings: Finding[], per: number): Square[] {
  const out: Square[] = [];
  for (const f of findings) {
    const last = out[out.length - 1];
    if (last && last.severity === f.severity && last.findings.length < per) last.findings.push(f);
    else out.push({ severity: f.severity, findings: [f] });
  }
  return out;
}

/** Columns as wide as each other, but none narrower than its label needs. */
export function columnWidths(mins: number[], width: number): number[] {
  let share = width / mins.length;
  for (;;) {
    const wide = mins.filter((min) => min > share);
    const next = (width - wide.reduce((sum, min) => sum + min, 0)) / (mins.length - wide.length);
    if (wide.length === mins.length || next >= share) break;
    share = next;
  }
  return mins.map((min) => Math.floor(Math.max(min, share)));
}

export type BoardMode = "columns" | "bands" | "rows";

export interface PlacedSquare extends Square {
  /** From the left of the pile. */
  x: number;
  /** From the floor in "columns" and "bands", from the top in "rows". */
  y: number;
}

export interface PlacedColumn {
  column: Column;
  /** Of the column, from the left of its band; 0 in "rows". */
  x: number;
  width: number;
  /** Squares beside each other: the same in every column of the board. */
  across: number;
  /** Height of its own pile. */
  height: number;
  squares: PlacedSquare[];
}

export interface Band {
  columns: PlacedColumn[];
  /** Height of the pile area, the same for every column of the band. */
  height: number;
}

export interface BoardLayout {
  mode: BoardMode;
  size: number;
  pitch: number;
  /** Findings one square stands for. */
  perSquare: number;
  bands: Band[];
}

/** [side, gap] of the squares, largest first. */
const SIZES: [number, number][] = [
  [33, 3],
  [22, 3],
  [16, 2],
  [11, 2],
  [7, 1],
  [5, 1],
];
/** Below this the columns turn into rows. */
export const ROWS_BELOW = 760;
export const COLUMN_GAP = 8;
export const GROUP_GAP = 32;
/** What a row spends on its name and its count. */
export const ROW_LABEL = 106;
export const ROW_COUNT = 44;
const LIMIT: Record<BoardMode, number> = { columns: 220, bands: 154, rows: 66 };
/** The pile area of a board with next to nothing on it. */
const FLOOR_ROOM: Record<BoardMode, number> = { columns: 64, bands: 44, rows: 0 };
/** Of the pixel font at 11 px. */
export const CHAR = 7;

/** The width the label of a column needs, words on their own lines. */
export function labelWidth(label: string): number {
  const longest = Math.max(...label.split(" ").map((word) => word.length));
  return Math.min(84, Math.max(44, longest * CHAR));
}

function bandWidth(columns: Column[]): number {
  return columns.reduce((sum, c, i) => sum + labelWidth(c.label) + (i ? gapBefore(columns, i) : 0), 0);
}

function gapBefore(columns: Column[], i: number): number {
  return columns[i].group === columns[i - 1].group ? COLUMN_GAP : GROUP_GAP;
}

function arrange(columns: Column[], width: number): { mode: BoardMode; rows: Column[][] } {
  if (width >= ROWS_BELOW) {
    if (bandWidth(columns) <= width) return { mode: "columns", rows: [columns] };
    const way = columns.filter((c) => c.group === "way");
    const rest = columns.filter((c) => c.group !== "way");
    if (bandWidth(way) <= width && bandWidth(rest) <= width) return { mode: "bands", rows: [way, rest] };
  }
  return { mode: "rows", rows: [columns] };
}

/** Left edge and width of every column of a band. */
function placeColumns(columns: Column[], width: number, slots: number): { x: number; width: number }[] {
  const gaps = columns.reduce((sum, _, i) => sum + (i ? gapBefore(columns, i) : 0), 0);
  // A shorter band keeps the column width of the longer one.
  const widths =
    columns.length === slots
      ? columnWidths(
          columns.map((c) => labelWidth(c.label)),
          width - gaps,
        )
      : columns.map((c) => Math.max(labelWidth(c.label), Math.floor((width - (slots - 1) * COLUMN_GAP) / slots)));
  const over = widths.reduce((sum, w) => sum + w, gaps) - width;
  const scale = over > 0 ? (width - gaps) / (width - gaps + over) : 1;
  let x = 0;
  return widths.map((w, i) => {
    if (i) x += gapBefore(columns, i);
    const at = { x, width: Math.floor(w * scale) };
    x += at.width;
    return at;
  });
}

/** 1, 2, 5, 10, 20, 50 and so on. */
function round(step: number): number {
  return [1, 2, 5][step % 3] * 10 ** Math.floor(step / 3);
}

/**
 * The largest square whose tallest pile stays under the limit; when even the
 * smallest does not, one square stands for several findings.
 */
export function layoutBoard(columns: Column[], width: number, dpr: number): BoardLayout {
  const { mode, rows } = arrange(columns, width);
  const limit = LIMIT[mode];
  const slots = Math.max(...rows.map((r) => r.length));
  const spots =
    mode === "rows"
      ? [columns.map(() => ({ x: 0, width: Math.max(SIZES[1][0], width - ROW_LABEL - ROW_COUNT) }))]
      : rows.map((r) => placeColumns(r, width, slots).map((s) => ({ ...s, x: Math.floor(s.x * dpr) / dpr })));

  const grid = ([side, space]: [number, number]) => {
    const size = snap(side, dpr);
    const gap = snap(space, dpr);
    return { size, pitch: size + gap, across: (w: number) => Math.max(1, Math.floor((w + gap) / (size + gap) + 1e-9)) };
  };
  // One width for all piles, or their heights would not compare.
  const narrowest = Math.min(...spots.flat().map((s) => s.width));
  const tall = (n: number, across: number, size: number, pitch: number) =>
    n === 0 ? 0 : (Math.ceil(n / across) - 1) * pitch + size;

  let perSquare = 1;
  let piles = rows.map((r) => r.map((c) => squaresOf(c.findings, 1)));
  const fits = (g: ReturnType<typeof grid>) =>
    piles.every((band, b) =>
      band.every((squares) => tall(squares.length, g.across(narrowest), g.size, g.pitch) <= limit),
    );

  const smallest = grid(SIZES[SIZES.length - 1]);
  // At most six squares (one a severity) once `perSquare` holds a whole pile.
  for (let step = 1; !fits(smallest) && perSquare <= 1e6; step++) {
    perSquare = round(step);
    piles = rows.map((r) => r.map((c) => squaresOf(c.findings, perSquare)));
  }
  // The largest one is for piles that stand; a row would grow too tall with it.
  const chosen = SIZES.slice(mode === "rows" ? 1 : 0).map(grid).find(fits) ?? smallest;

  const bands = rows.map((r, b): Band => {
    const placed = r.map((column, i): PlacedColumn => {
      const spot = spots[b][i];
      const across = chosen.across(narrowest);
      const squares = piles[b][i].map((square, n) => ({
        ...square,
        x: (n % across) * chosen.pitch,
        y: Math.floor(n / across) * chosen.pitch,
      }));
      return {
        column,
        x: spot.x,
        width: spot.width,
        across,
        height: tall(squares.length, across, chosen.size, chosen.pitch),
        squares,
      };
    });
    const room = FLOOR_ROOM[mode] && snap(FLOOR_ROOM[mode], dpr);
    return { columns: placed, height: Math.max(room, ...placed.map((c) => c.height)) };
  });

  return { mode, size: chosen.size, pitch: chosen.pitch, perSquare, bands };
}

/**
 * The square an arrow key leads to from square `at` of a pile, null for other
 * keys. A standing pile counts from the floor, a row from the top; up or down
 * past the pile stays put.
 */
export function stepSquare(key: string, at: number, count: number, across: number, standing: boolean): number | null {
  const up = standing ? across : -across;
  const vertical = key === "ArrowUp" ? at + up : key === "ArrowDown" ? at - up : null;
  if (vertical !== null) return vertical >= 0 && vertical < count ? vertical : at;
  const along: Record<string, number> = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: count - 1 };
  return key in along ? Math.max(0, Math.min(count - 1, along[key])) : null;
}

// ------- activity -------

export type SeriesId = "events" | "hunts" | "submitted";

export interface ActivityRow {
  id: SeriesId;
  counts: number[];
  total: number;
  /** The newest day with a record, inside the window or not. */
  last: string | null;
  dated: number;
  records: number;
}

export interface Activity {
  /** 30 days, oldest first; empty when nothing is dated. */
  dates: string[];
  rows: ActivityRow[];
}

const SERIES: [SeriesId, string][] = [
  ["events", "events_per_day"],
  ["hunts", "hunts_per_day"],
  ["submitted", "findings_submitted_per_day"],
];
const DAY_MS = 86_400_000;
export const WINDOW_DAYS = 30;

const dayNumber = (date: string) => Math.round(Date.parse(date + "T00:00:00Z") / DAY_MS);
const dayText = (day: number) => new Date(day * DAY_MS).toISOString().slice(0, 10);

/**
 * The three series of `/api/overview` on the same 30 days. Each of them ends at
 * its own newest record, so the window ends at the newest day of all three.
 */
export function alignSeries(series: unknown): Activity {
  const read = SERIES.map(([id, key]) => {
    const raw = record(record(series)?.[key]);
    const points = (Array.isArray(raw?.points) ? raw.points : []).flatMap((p): [number, number][] => {
      const day = dayNumber(text(record(p)?.date));
      const count = Number(record(p)?.count) || 0;
      return Number.isFinite(day) ? [[day, count]] : [];
    });
    return { id, points, dated: Number(raw?.dated) || 0, records: Number(raw?.total_records) || 0 };
  });
  const newest = Math.max(-Infinity, ...read.flatMap((s) => s.points.map(([day]) => day)));
  const first = newest - WINDOW_DAYS + 1;
  const dates = Number.isFinite(newest) ? Array.from({ length: WINDOW_DAYS }, (_, i) => dayText(first + i)) : [];
  return {
    dates,
    rows: read.map(({ id, points, dated, records }) => {
      const counts = dates.map(() => 0);
      let last = -Infinity;
      for (const [day, count] of points) {
        if (count <= 0) continue;
        if (day > last) last = day;
        if (day >= first) counts[day - first] += count;
      }
      const total = counts.reduce((sum, n) => sum + n, 0);
      return { id, counts, total, last: Number.isFinite(last) ? dayText(last) : null, dated, records };
    }),
  };
}

/**
 * How many events and hunts have a date, naming only a kind where some have
 * none. Findings are left out: theirs is the submit date, and a finding that was
 * never submitted is not missing one.
 */
export function datedNote(rows: ActivityRow[]): string {
  const parts = rows.flatMap((r) =>
    r.id !== "submitted" && r.dated < r.records ? [r.dated + " of " + plural(r.records, r.id.slice(0, -1), r.id)] : [],
  );
  return parts.length ? "Dated: " + parts.join(", ") + "." : "";
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "3 Dec", with the year when it is not the one of `today`. */
export function dayLabel(date: string, today: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(date);
  if (!m || !MONTHS[Number(m[2]) - 1]) return date;
  return Number(m[3]) + " " + MONTHS[Number(m[2]) - 1] + (today.startsWith(m[1]) ? "" : " " + m[1]);
}

// ------- what waits -------

/**
 * Findings in `state`: the server's count, which covers the whole store, else a
 * count of the listed ones, which stop at the server's page limit. Null while
 * neither is known.
 */
export function findingsInState(state: string, byState: Record<string, number> | null, list: Finding[] | null): number | null {
  if (byState) return Number(byState[state]) || 0;
  return list ? list.filter((f) => f.state === state).length : null;
}

export interface Waiting {
  /** Permissions, questions and requests for the admin. */
  requests: number;
  ready: number;
  blockedFindings: number;
  blockedHunts: number;
  blockedWork: number;
  /** Agents that need a look. */
  agents: number;
}

export interface WaitingItem {
  id: keyof Waiting;
  n: number;
  words: string;
  to: string;
}

const WAITING: [keyof Waiting, string, string, string][] = [
  ["requests", "request waiting for you", "requests waiting for you", "/permissions"],
  ["ready", "finding ready to submit", "findings ready to submit", "/findings?state=reportable"],
  ["blockedFindings", "blocked finding", "blocked findings", "/findings?state=blocked"],
  ["blockedHunts", "blocked hunt", "blocked hunts", "/hunts?state=blocked"],
  ["blockedWork", "piece of work blocked", "pieces of work blocked", "/active?work=blocked"],
  ["agents", "agent needs a look", "agents need a look", "/active"],
];

export function waitingItems(waiting: Waiting): WaitingItem[] {
  return WAITING.flatMap(([id, one, many, to]) =>
    waiting[id] > 0 ? [{ id, n: waiting[id], words: waiting[id] === 1 ? one : many, to }] : [],
  );
}

export function summarySentence({ requests, ready, blockedFindings, blockedHunts, blockedWork, agents }: Waiting): string {
  const out: string[] = [];
  if (requests) out.push(plural(requests, "request is", "requests are") + " waiting for you.");
  if (ready) out.push(plural(ready, "finding is", "findings are") + " ready to submit.");
  if (blockedFindings || blockedHunts) {
    const what = [
      blockedFindings && plural(blockedFindings, "finding", "findings"),
      blockedHunts && plural(blockedHunts, "hunt", "hunts"),
    ];
    out.push(what.filter(Boolean).join(" and ") + (blockedFindings + blockedHunts === 1 ? " is" : " are") + " blocked.");
  }
  if (!out.length) {
    if (blockedWork) out.push(plural(blockedWork, "piece of work is", "pieces of work are") + " blocked.");
    if (agents) out.push(plural(agents, "agent needs", "agents need") + " a look.");
  }
  return out.join(" ") || "Nothing is waiting for you.";
}
