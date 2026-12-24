// What the work list shows and in which order; its filters live in the URL.
import { multiValues, writeMulti } from "@/lib/filters";
import type { WorkItem } from "@/lib/work";

export type Filter = "ready" | "waiting" | "claimed" | "blocked" | "failed" | "done" | "canceled" | "other";

/** Order of the toggles. */
export const FILTERS: readonly Filter[] = ["ready", "waiting", "claimed", "blocked", "failed", "done", "canceled", "other"];
export const DEFAULT_STATES: readonly Filter[] = ["ready", "waiting", "claimed", "blocked", "failed", "other"];
/** Offered even when the list has none; the others only while it has some. */
export const ALWAYS: ReadonlySet<Filter> = new Set<Filter>(["ready", "claimed", "blocked", "done"]);
/** Order of the list: what is stuck, what runs, what can be taken, the rest. */
const BLOCKS: readonly Filter[] = ["blocked", "failed", "claimed", "ready", "waiting", "other", "done", "canceled"];

const RECENT_MS = 24 * 3_600_000;
const PRIORITY = { high: 0, normal: 1, low: 2 };

export interface Filters {
  states: ReadonlySet<Filter>;
  kinds: string[];
}

export function filterOf({ state, thread }: Pick<WorkItem, "state" | "thread">): Filter {
  switch (state) {
    case "ready":
    case "claimed":
    case "blocked":
    case "done":
      return state;
    case "waiting":
    case "failed":
    case "canceled":
      // Lanes keep their old grouping: without a board the list looks as before.
      return thread === undefined ? "other" : state;
    default:
      return "other";
  }
}

/** A lease that ran out in the last day; an unknown time counts as recent. */
export function ranOutRecently(item: WorkItem, now: number): boolean {
  return item.lapsed !== null && (item.lapsed.at === null || now - item.lapsed.at <= RECENT_MS);
}

export function orderWork(items: readonly WorkItem[], now: number): WorkItem[] {
  const within = (a: WorkItem, b: WorkItem): number => {
    switch (filterOf(a)) {
      case "claimed":
        return (a.leaseEndsAt ?? Infinity) - (b.leaseEndsAt ?? Infinity) || 0;
      case "ready": {
        const fresh = Number(ranOutRecently(b, now)) - Number(ranOutRecently(a, now));
        if (fresh) return fresh;
        if (ranOutRecently(a, now)) return (b.lapsed!.at ?? 0) - (a.lapsed!.at ?? 0);
        return PRIORITY[a.priority] - PRIORITY[b.priority];
      }
      case "waiting":
      case "blocked":
        return PRIORITY[a.priority] - PRIORITY[b.priority];
      case "failed":
      case "done":
      case "canceled":
        // Newest ending first; lanes do not say when.
        return (b.ended?.at ?? 0) - (a.ended?.at ?? 0);
      default:
        return 0;
    }
  };
  const rank = (w: WorkItem) => BLOCKS.indexOf(filterOf(w));
  return [...items].sort((a, b) => rank(a) - rank(b) || within(a, b) || a.id.localeCompare(b.id));
}

/** The runs of one state in an ordered list. */
export function groupWork(ordered: readonly WorkItem[]): { filter: Filter; rows: WorkItem[] }[] {
  const out: { filter: Filter; rows: WorkItem[] }[] = [];
  for (const item of ordered) {
    const filter = filterOf(item);
    const last = out[out.length - 1];
    if (last?.filter === filter) last.rows.push(item);
    else out.push({ filter, rows: [item] });
  }
  return out;
}

/** `work=` chooses states ("none": nothing), `kind=` kinds (absent: all). */
export function readFilters(search: string): Filters {
  const params = new URLSearchParams(search);
  const wanted = multiValues(params, "work");
  const known = FILTERS.filter((f) => wanted.includes(f));
  const states = wanted.includes("none") ? [] : known.length ? known : DEFAULT_STATES;
  return { states: new Set(states), kinds: multiValues(params, "kind") };
}

function isDefault(states: ReadonlySet<Filter>): boolean {
  return states.size === DEFAULT_STATES.length && DEFAULT_STATES.every((f) => states.has(f));
}

export function writeFilters(params: URLSearchParams, states: ReadonlySet<Filter>, kinds: readonly string[]): void {
  const chosen = FILTERS.filter((f) => states.has(f));
  if (isDefault(states)) params.delete("work");
  else writeMulti(params, "work", chosen.length ? [chosen.join(",")] : ["none"]);
  writeMulti(params, "kind", kinds.length ? [kinds.join(",")] : []);
}

export function filtersActive(filters: Filters): boolean {
  return filters.kinds.length > 0 || !isDefault(filters.states);
}

function kindMatches(item: WorkItem, kinds: readonly string[]): boolean {
  return kinds.length === 0 || kinds.includes(item.kind);
}

export function matches(item: WorkItem, filters: Filters): boolean {
  return filters.states.has(filterOf(item)) && kindMatches(item, filters.kinds);
}

export interface Facets {
  /** Per state, among the chosen kinds. */
  states: Record<Filter, number>;
  /** The kinds to offer: those with work in the chosen states and the chosen ones, biggest first. */
  kinds: KindCount[];
}

export type KindCount = [kind: string, count: number];

export function facets(items: readonly WorkItem[], filters: Filters): Facets {
  const states: Record<Filter, number> = { ready: 0, waiting: 0, claimed: 0, blocked: 0, failed: 0, done: 0, canceled: 0, other: 0 };
  const kinds = new Map<string, number>(filters.kinds.map((k) => [k, 0]));
  for (const item of items) {
    const filter = filterOf(item);
    if (kindMatches(item, filters.kinds)) states[filter]++;
    kinds.set(item.kind, (kinds.get(item.kind) ?? 0) + (filters.states.has(filter) ? 1 : 0));
  }
  const offered = [...kinds].filter(([kind, count]) => count > 0 || filters.kinds.includes(kind));
  return { states, kinds: offered.sort(([a, m], [b, n]) => n - m || a.localeCompare(b)) };
}

const ROW_MOST = 8;
/** A toggle beside its letters: padding, the gap to its count and to the next one. */
const TOGGLE_EDGE = 40;
const LETTER = 7;

/**
 * Which kinds stand in the row, and which wait behind "more": the biggest that
 * fit into `room` px, at least one, then every `kept` kind that is not among them.
 */
export function kindRow(offered: readonly KindCount[], kept: ReadonlySet<string>, room: number): { row: KindCount[]; rest: KindCount[] } {
  let used = 0;
  let fit = 0;
  for (const [kind, count] of offered.slice(0, ROW_MOST)) {
    used += TOGGLE_EDGE + LETTER * (kind.length + String(count).length);
    if (fit > 0 && used > room) break;
    fit++;
  }
  const row = offered.slice(0, fit);
  const counts = new Map(offered);
  for (const kind of kept) {
    if (!row.some(([name]) => name === kind)) row.push([kind, counts.get(kind) ?? 0]);
  }
  return { row, rest: offered.slice(fit).filter(([kind]) => !kept.has(kind)) };
}
