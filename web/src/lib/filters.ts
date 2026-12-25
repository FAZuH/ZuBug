// URL-param helpers shared by the list-page filter controls. The URL is the
// single source of truth: components read it and write it, never a local
// copy. Token filters serialize as repeated params, with one value kept as a
// single param so older links keep working.

/** The "no filter" value of a select. */
export const ALL_FILTER = "all";
/** Rows on one page of a list. */
export const PAGE_SIZE = 50;

export type SortDir = "asc" | "desc";

export interface SortState {
  column: string;
  dir: SortDir;
  /** Whether sort/dir are actually in the URL (vs the page default). */
  explicit: boolean;
}

/** All values of a token filter: repeated params plus comma-joined values. */
export function multiValues(params: URLSearchParams, key: string): string[] {
  const out: string[] = [];
  for (const raw of params.getAll(key)) {
    for (const part of raw.split(",")) {
      const value = part.trim();
      if (value && !out.includes(value)) out.push(value);
    }
  }
  return out;
}

/** Write a token filter: one value stays a single param, more are repeated. */
export function writeMulti(params: URLSearchParams, key: string, values: string[]): void {
  params.delete(key);
  const clean = values.map((v) => v.trim()).filter(Boolean);
  if (clean.length === 1) params.set(key, clean[0]);
  else for (const value of clean) params.append(key, value);
}

/** Read sort state, falling back to the page's default order. */
export function sortOf(
  params: URLSearchParams,
  defaultColumn: string,
  defaultDir: SortDir,
): SortState {
  const column = (params.get("sort") ?? "").trim();
  const dir = (params.get("dir") ?? "").trim();
  if (!column) return { column: defaultColumn, dir: defaultDir, explicit: false };
  return {
    column,
    dir: dir === "asc" || dir === "desc" ? dir : defaultDir,
    explicit: true,
  };
}

/** Write sort state; null clears back to the endpoint default. */
export function writeSort(params: URLSearchParams, sort: SortState | null): void {
  params.delete("sort");
  params.delete("dir");
  if (sort) {
    params.set("sort", sort.column);
    params.set("dir", sort.dir);
  }
}

/** The next state when a sortable header for `column` is clicked. */
export function nextSort(current: SortState, column: string, defaultDir: SortDir): SortState {
  const active = current.column === column;
  return {
    column,
    dir: active ? (current.dir === "asc" ? "desc" : "asc") : defaultDir,
    explicit: true,
  };
}

/** Append a token filter to an API query, repeated like the URL. */
export function appendMulti(params: URLSearchParams, key: string, values: string[]): void {
  for (const value of values) {
    const v = value.trim();
    if (v) params.append(key, v);
  }
}

/** Append the explicit sort, if any, to an API query. */
export function appendSort(params: URLSearchParams, sort: SortState): void {
  if (!sort.explicit) return;
  params.set("sort", sort.column);
  params.set("dir", sort.dir);
}

export interface FindingsFilters {
  state: string | string[];
  severity: string | string[];
  program: string;
  sort?: string;
  dir?: string;
}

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
