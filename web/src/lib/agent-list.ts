// The filters of /agents: which agents a query string shows, in what order.
import { AGENT_STATES, ROSTER_ORDER, type AgentStateId, type LiveAgent } from "./agent-machine";
import { multiValues } from "./filters";

export type StatusFilter = "all" | "online" | AgentStateId;
export const STATUS_FILTERS: readonly StatusFilter[] = ["all", "online", ...ROSTER_ORDER];

export const STATUS_LABELS: Record<StatusFilter, string> = {
  all: "All",
  online: "Online",
  idle: AGENT_STATES.idle.label,
  busy: AGENT_STATES.busy.label,
  working: AGENT_STATES.working.label,
  holding: AGENT_STATES.holding.label,
  paused: AGENT_STATES.paused.label,
  offline: AGENT_STATES.offline.label,
};

export const SEEN_FILTERS = {
  any: { label: "Seen any time", ms: Infinity },
  "1h": { label: "Seen in the last hour", ms: 3_600_000 },
  "24h": { label: "Seen in the last 24 hours", ms: 24 * 3_600_000 },
  "7d": { label: "Seen in the last 7 days", ms: 7 * 24 * 3_600_000 },
} as const;
export type SeenFilter = keyof typeof SEEN_FILTERS;

export const SORTS = {
  status: "Status",
  name: "Name",
  seen: "Last seen",
  lease: "Lease ending",
} as const;
export type SortId = keyof typeof SORTS;

export interface AgentQuery {
  q: string;
  status: StatusFilter;
  machines: string[];
  projects: string[];
  seen: SeenFilter;
  sort: SortId;
}

const has = (table: object, key: string) => Object.prototype.hasOwnProperty.call(table, key);

/** Sort names that links made by the old table still carry. */
const OLD_SORTS: Record<string, SortId> = { state: "status", last_seen: "seen" };

export function queryOf(search: string): AgentQuery {
  const params = new URLSearchParams(search);
  const status = params.get("status") as StatusFilter;
  const seen = params.get("seen") ?? "";
  const sort = params.get("sort") ?? "";
  return {
    q: params.get("q") ?? "",
    status: STATUS_FILTERS.includes(status) ? status : "all",
    machines: multiValues(params, "machine"),
    projects: multiValues(params, "project"),
    seen: has(SEEN_FILTERS, seen) ? (seen as SeenFilter) : "any",
    sort: has(SORTS, sort) ? (sort as SortId) : has(OLD_SORTS, sort) ? OLD_SORTS[sort] : "status",
  };
}

/** The URL params of every filter; the sort is not one. */
export const FILTER_PARAMS = ["q", "status", "machine", "project", "seen"] as const;

function matchesSearch(agent: LiveAgent, needle: string): boolean {
  if (!needle) return true;
  const texts = [agent.name, agent.machine, agent.project, agent.session];
  for (const w of agent.work) texts.push(w.title, w.program);
  return texts.some((t) => t.toLowerCase().includes(needle));
}

/** Everything but the status: what the counts on the status tabs are taken from. */
export function narrow(agents: LiveAgent[], query: AgentQuery, now: number): LiveAgent[] {
  const needle = query.q.trim().toLowerCase();
  const window = SEEN_FILTERS[query.seen].ms;
  return agents.filter(
    (a) =>
      matchesSearch(a, needle) &&
      (!query.machines.length || query.machines.includes(a.machine)) &&
      (!query.projects.length || query.projects.includes(a.project)) &&
      (window === Infinity || (a.lastSeen !== null && now - a.lastSeen <= window)),
  );
}

export function hasStatus(agent: LiveAgent, status: StatusFilter): boolean {
  if (status === "all") return true;
  if (status === "online") return agent.state !== "offline";
  return agent.state === status;
}

export function statusCounts(agents: LiveAgent[]): Record<StatusFilter, number> {
  return Object.fromEntries(
    STATUS_FILTERS.map((status) => [status, agents.filter((a) => hasStatus(a, status)).length]),
  ) as Record<StatusFilter, number>;
}

const leaseEnd = (a: LiveAgent) => a.work[0]?.leaseEndsAt ?? Infinity;

export function sortAgents(agents: LiveAgent[], sort: SortId): LiveAgent[] {
  const byName = (a: LiveAgent, b: LiveAgent) => a.name.localeCompare(b.name);
  const compare: Record<SortId, (a: LiveAgent, b: LiveAgent) => number> = {
    status: (a, b) => ROSTER_ORDER.indexOf(a.state) - ROSTER_ORDER.indexOf(b.state),
    name: byName,
    seen: (a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0),
    // Infinity - Infinity is NaN, so equal ends are decided first.
    lease: (a, b) => (leaseEnd(a) === leaseEnd(b) ? 0 : leaseEnd(a) < leaseEnd(b) ? -1 : 1),
  };
  return [...agents].sort((a, b) => compare[sort](a, b) || byName(a, b));
}

/** The values a facet offers: those of the agents, and any already chosen. */
export function facetValues(agents: LiveAgent[], of: "machine" | "project", chosen: string[]): string[] {
  const values = new Set([...agents.map((a) => a[of]), ...chosen]);
  values.delete("");
  return [...values].sort((a, b) => a.localeCompare(b));
}
