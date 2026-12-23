// What the work list shows and in which order; its filters live in the URL.
import { multiValues, writeMulti } from "@/lib/filters";
import type { WorkItem, WorkState } from "@/lib/work";

export type Filter = "ready" | "claimed" | "blocked" | "done" | "other";

/** Order of the toggles. */
export const FILTERS: readonly Filter[] = ["ready", "claimed", "blocked", "done", "other"];
export const DEFAULT_STATES: readonly Filter[] = ["ready", "claimed", "blocked", "other"];
/** Order of the list: what is stuck, what runs, what can be taken, the rest. */
const BLOCKS: readonly Filter[] = ["blocked", "claimed", "ready", "other", "done"];

const RECENT_MS = 24 * 3_600_000;
const PRIORITY = { high: 0, normal: 1, low: 2 };

export interface Filters {
  states: ReadonlySet<Filter>;
  kinds: string[];
}

export function filterOf(state: WorkState): Filter {
  switch (state) {
    case "ready":
    case "claimed":
    case "blocked":
    case "done":
      return state;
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
    switch (filterOf(a.state)) {
      case "claimed":
        return (a.leaseEndsAt ?? Infinity) - (b.leaseEndsAt ?? Infinity) || 0;
      case "ready": {
        const fresh = Number(ranOutRecently(b, now)) - Number(ranOutRecently(a, now));
        if (fresh) return fresh;
        if (ranOutRecently(a, now)) return (b.lapsed!.at ?? 0) - (a.lapsed!.at ?? 0);
        return PRIORITY[a.priority] - PRIORITY[b.priority];
      }
      case "blocked":
        return PRIORITY[a.priority] - PRIORITY[b.priority];
      default:
        return 0;
    }
  };
  const rank = (w: WorkItem) => BLOCKS.indexOf(filterOf(w.state));
  return [...items].sort((a, b) => rank(a) - rank(b) || within(a, b) || a.id.localeCompare(b.id));
}

/** The runs of one state in an ordered list. */
export function groupWork(ordered: readonly WorkItem[]): { filter: Filter; rows: WorkItem[] }[] {
  const out: { filter: Filter; rows: WorkItem[] }[] = [];
  for (const item of ordered) {
    const filter = filterOf(item.state);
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
  return filters.states.has(filterOf(item.state)) && kindMatches(item, filters.kinds);
}

export interface Facets {
  /** Per state, among the chosen kinds. */
  states: Record<Filter, number>;
  /** Every kind that exists, with its count among the chosen states. */
  kinds: [string, number][];
}

export function facets(items: readonly WorkItem[], filters: Filters): Facets {
  const states: Record<Filter, number> = { ready: 0, claimed: 0, blocked: 0, done: 0, other: 0 };
  const kinds = new Map<string, number>(filters.kinds.map((k) => [k, 0]));
  for (const item of items) {
    const filter = filterOf(item.state);
    if (kindMatches(item, filters.kinds)) states[filter]++;
    kinds.set(item.kind, (kinds.get(item.kind) ?? 0) + (filters.states.has(filter) ? 1 : 0));
  }
  return { states, kinds: [...kinds].sort(([a], [b]) => a.localeCompare(b)) };
}
