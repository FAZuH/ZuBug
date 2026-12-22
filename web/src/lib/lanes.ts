export type AnyObj = Record<string, unknown>;

export const ALL_FILTER = "all";

function strValue(v: unknown): string {
  if (v == null) return "";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

export type LaneGroupKey = "claimable" | "working" | "blocked" | "other";

// Precedence mirrors zb's board: blocked first (even when claim-eligible),
// then claimable, then working.
export function laneGroup(lane: AnyObj): LaneGroupKey {
  const ds = strValue(lane.display_state ?? lane.state);
  if (ds === "blocked") return "blocked";
  if (lane.available === true) return "claimable";
  if (ds === "working" || ds === "claimed") return "working";
  return "other";
}

export type ExpiryBand = "none" | "expired" | "urgent" | "soon" | "normal";

// Band from zb's expiry fields. elapsedSeconds is time since the lane data
// was fetched, so labels tick down between polls.
export function expiryBand(lane: AnyObj, elapsedSeconds = 0): ExpiryBand {
  const rawSecs = lane.expires_in_seconds;
  const secs = typeof rawSecs === "number" ? rawSecs - elapsedSeconds : undefined;
  if (secs !== undefined && secs <= 0) return "expired";
  if (strValue(lane.display_state ?? lane.state) === "expired") return "expired";
  if (lane.expiring === false) return "normal";
  if (lane.expiring === true)
    return secs !== undefined && secs < 300 ? "urgent" : "soon";
  if (secs !== undefined)
    return secs < 300 ? "urgent" : secs < 900 ? "soon" : "normal";
  return "none";
}

export type ExpiryInfo = { text: string; level: "normal" | "soon" | "urgent" };

export function expiryInfo(lane: AnyObj, elapsedSeconds = 0): ExpiryInfo | null {
  const band = expiryBand(lane, elapsedSeconds);
  if (band === "none") return null;
  if (band === "normal" && lane.expiring === false) return null;
  if (band === "expired") return { text: "expired", level: "urgent" };
  const rawSecs = lane.expires_in_seconds;
  const secs = typeof rawSecs === "number" ? rawSecs - elapsedSeconds : undefined;
  if (typeof secs === "number") {
    let text: string;
    if (secs >= 3600) text = "expires in " + (secs / 3600).toFixed(1) + "h";
    else if (secs >= 60) text = "expires in " + Math.round(secs / 60) + "m";
    else text = "expires in " + secs + "s";
    return { text, level: band };
  }
  return { text: "expiring soon", level: "soon" };
}

export interface LaneOverviewGroups {
  claimable: number;
  working: number;
  blocked: number;
  expired: number;
  other: number;
}

// Overview breakdown partition: laneGroup buckets first; expired-lane
// leftovers (grouped "other") get their own bucket so they stay visible.
export function laneOverviewGroups(lanes: AnyObj[]): LaneOverviewGroups {
  const counts: LaneOverviewGroups = { claimable: 0, working: 0, blocked: 0, expired: 0, other: 0 };
  for (const lane of lanes) {
    const group = laneGroup(lane);
    if (group === "blocked") counts.blocked += 1;
    else if (group === "claimable") counts.claimable += 1;
    else if (strValue(lane.display_state ?? lane.state) === "expired") counts.expired += 1;
    else if (group === "working") counts.working += 1;
    else counts.other += 1;
  }
  return counts;
}

export interface LaneStripCounts {
  claimable: number;
  claimed: number;
  working: number;
  blocked: number;
  expired: number;
}

// Live strip counts: display_state buckets counted directly, claimable via
// laneGroup (available and not blocked), matching the Board semantics.
export function laneStripCounts(lanes: AnyObj[]): LaneStripCounts {
  const counts: LaneStripCounts = { claimable: 0, claimed: 0, working: 0, blocked: 0, expired: 0 };
  for (const lane of lanes) {
    if (laneGroup(lane) === "claimable") counts.claimable += 1;
    const ds = strValue(lane.display_state ?? lane.state);
    if (ds === "claimed") counts.claimed += 1;
    else if (ds === "working") counts.working += 1;
    else if (ds === "blocked") counts.blocked += 1;
    else if (ds === "expired") counts.expired += 1;
  }
  return counts;
}

export type FeedState = "filled" | "hollow" | "tick";

// Diagram dot vocabulary: filled = feed returns items, hollow = feed
// checked and verified empty, tick = no verified feed (or feed failed /
// still loading). Negative counts are treated as no feed, never hollow.
export function feedState(count: number | null | undefined): FeedState {
  if (count == null || !Number.isFinite(count) || count < 0) return "tick";
  return count > 0 ? "filled" : "hollow";
}

// Agent stage names from the bounty workflow, matched against lane `kind`.
export const AGENT_STAGE_KINDS = [
  "scout",
  "environment",
  "hunter",
  "poc",
  "poc-video",
  "drafter",
  "critic",
] as const;

export type AgentStageKind = (typeof AGENT_STAGE_KINDS)[number];

export function lanesByKind(lanes: AnyObj[], kind: string): AnyObj[] {
  return lanes.filter((l) => l.kind === kind);
}

export function unmappedKindLanes(lanes: AnyObj[]): AnyObj[] {
  const mapped = new Set<string>(AGENT_STAGE_KINDS);
  return lanes.filter((l) => !(typeof l.kind === "string" && mapped.has(l.kind)));
}

export interface FindingsFilters {
  state: string | string[];
  severity: string | string[];
  program: string;
  sort?: string;
  dir?: string;
}

export const PAGE_SIZE = 50;

/** Trimmed, sentinel-free, de-duplicated values for a token filter. */
function filterValues(value: string | string[] | undefined): string[] {
  const list = Array.isArray(value) ? value : value === undefined ? [] : [value];
  const out: string[] = [];
  for (const raw of list) {
    for (const part of String(raw).split(",")) {
      const v = part.trim();
      if (v && v !== ALL_FILTER && !out.includes(v)) out.push(v);
    }
  }
  return out;
}

export function findingsParams(filters: FindingsFilters, page = 1): URLSearchParams {
  const safePage = Number.isFinite(page) && page >= 1 ? Math.floor(page) : 1;
  const qs = new URLSearchParams();
  qs.set("limit", String(PAGE_SIZE));
  qs.set("offset", String((safePage - 1) * PAGE_SIZE));
  const put = (key: string, value: string) => {
    if (value !== "" && value !== ALL_FILTER && value.trim() !== "") qs.set(key, value);
  };
  // Token filters repeat: one value stays a single param (legacy links).
  for (const key of ["state", "severity"] as const) {
    const values = filterValues(filters[key]);
    const single = values.length === 1;
    for (const v of values) {
      if (single) qs.set(key, v);
      else qs.append(key, v);
    }
  }
  put("program", filters.program);
  if (filters.sort && filters.dir) {
    qs.set("sort", filters.sort);
    qs.set("dir", filters.dir);
  }
  return qs;
}
