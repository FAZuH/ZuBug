import { useEffect, useState } from "react";
import type { AnchorHTMLAttributes, MouseEvent } from "react";

// Tiny history router: full URLs per view, pushState navigation through real
// anchors, popstate support, query-string state for list filters.

export type RouteName =
  | "overview"
  | "active"
  | "agents"
  | "programs"
  | "programDetail"
  | "findings"
  | "findingDetail"
  | "findingReview"
  | "findingById"
  | "hunts"
  | "events"
  | "campaigns"
  | "campaignNew"
  | "campaignDetail"
  | "campaignBudgets"
  | "machines"
  | "permissions"
  | "settings";

export interface Route {
  name: RouteName;
  platform?: string;
  handle?: string;
  slug?: string;
  id?: string;
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

export function parseRoute(pathname: string): Route {
  const seg = pathname.split("/").filter(Boolean).map(safeDecode);
  if (seg.length === 0 || seg[0] === "overview") return { name: "overview" };
  if (seg[0] === "active") return { name: "active" };
  if (seg[0] === "agents") return { name: "agents" };
  if (seg[0] === "events") return { name: "events" };
  if (seg[0] === "settings") return { name: "settings" };
  if (seg[0] === "campaigns") {
    if (seg[1] === "new") return { name: "campaignNew" };
    if (seg[1] === "budgets") return { name: "campaignBudgets" };
    if (seg[1]) return { name: "campaignDetail", id: seg[1] };
    return { name: "campaigns" };
  }
  if (seg[0] === "machines") return { name: "machines" };
  if (seg[0] === "permissions") return { name: "permissions" };
  if (seg[0] === "programs") {
    if (seg.length >= 3) return { name: "programDetail", platform: seg[1], handle: seg[2] };
    return { name: "programs" };
  }
  if (seg[0] === "findings") {
    if (seg[1] === "by-id" && seg.length >= 3)
      return { name: "findingById", slug: seg[2] };
    if (seg.length === 5 && seg[4] === "review")
      return { name: "findingReview", platform: seg[1], handle: seg[2], slug: seg[3] };
    if (seg.length >= 4)
      return { name: "findingDetail", platform: seg[1], handle: seg[2], slug: seg[3] };
    return { name: "findings" };
  }
  if (seg[0] === "hunts") return { name: "hunts" };
  return { name: "overview" };
}

export type NavType = "push" | "replace" | "pop";

export interface LocationState {
  pathname: string;
  search: string;
  navType: NavType;
  /** history.state of the current entry (may carry scrollY / findingId). */
  state: Record<string, unknown> | null;
}

let lastNav: NavType = "push";
const listeners = new Set<() => void>();
let popRegistered = false;
const HISTORY_MARKER = "__zbHistoryMarker";

function markerState(state: Record<string, unknown>): Record<string, unknown> {
  return { ...state, [HISTORY_MARKER]: true };
}

/** Whether the current history entry is the same-page marker pushed on open. */
export function hasHistoryMarker(): boolean {
  const state = window.history.state as Record<string, unknown> | null;
  return state?.[HISTORY_MARKER] === true;
}

/** Push a same-URL entry so Back closes the overlay instead of leaving the page. */
export function pushHistoryMarker(): void {
  if (hasHistoryMarker()) return;
  saveScroll();
  window.history.pushState(markerState((window.history.state ?? {}) as Record<string, unknown>), "", window.location.href);
}

/** Move back off the marker, if it is still the current entry. */
export function dismissHistoryMarker(): void {
  if (hasHistoryMarker()) window.history.back();
}

function snapshot(): LocationState {
  return {
    pathname: window.location.pathname,
    search: window.location.search,
    navType: lastNav,
    state: (window.history.state ?? null) as Record<string, unknown> | null,
  };
}

function notify() {
  for (const fn of listeners) fn();
}

function saveScroll() {
  const state = { ...((window.history.state ?? {}) as Record<string, unknown>) };
  state.scrollY = window.scrollY;
  window.history.replaceState(state, "", window.location.href);
}

let guard: { allow: () => boolean; url: string; state: unknown } | null = null;

/** Ask before the current page is left. Returns the function that removes the guard. */
export function setLeaveGuard(allow: () => boolean): () => void {
  const own = { allow, url: window.location.href, state: window.history.state as unknown };
  guard = own;
  return () => {
    if (guard === own) guard = null;
  };
}

function ensurePopListener() {
  if (popRegistered || typeof window === "undefined") return;
  popRegistered = true;
  window.addEventListener("popstate", () => {
    // The address has already changed: put the guarded one back.
    if (guard && !guard.allow()) {
      window.history.pushState(guard.state, "", guard.url);
      return;
    }
    saveScroll();
    lastNav = "pop";
    notify();
  });
}

export function useLocation(): LocationState {
  const [loc, setLoc] = useState<LocationState>(() => snapshot());
  useEffect(() => {
    ensurePopListener();
    const fn = () => setLoc(snapshot());
    listeners.add(fn);
    fn();
    return () => {
      listeners.delete(fn);
    };
  }, []);
  return loc;
}

export function navigate(to: string, opts?: { state?: Record<string, unknown> }) {
  if (guard && !guard.allow()) return;
  saveScroll();
  const state = { ...(opts?.state ?? {}) };
  // A marker is a duplicate of the page it opened over: replace it, so Back
  // after the new page goes to the previous page with no dead step.
  if (hasHistoryMarker()) window.history.replaceState(state, "", to);
  else window.history.pushState(state, "", to);
  lastNav = "push";
  notify();
}

/** Replace the current URL in place: resolver redirects, no new history entry. */
export function replacePath(to: string, opts?: { state?: Record<string, unknown> }) {
  window.history.replaceState({ ...(opts?.state ?? {}) }, "", to);
  lastNav = "replace";
  notify();
}

/** Replace the query string in place (filter/page edits): no new history entry. */
export function updateSearch(mutate: (p: URLSearchParams) => void) {
  const p = new URLSearchParams(window.location.search);
  mutate(p);
  const qs = p.toString();
  const url = window.location.pathname + (qs ? "?" + qs : "");
  const state = { ...((window.history.state ?? {}) as Record<string, unknown>) };
  state.scrollY = window.scrollY;
  window.history.replaceState(state, "", url);
  lastNav = "replace";
  notify();
}

export function currentScrollY(state: Record<string, unknown> | null): number {
  const y = state?.scrollY;
  return typeof y === "number" && Number.isFinite(y) ? y : 0;
}

interface LinkProps extends AnchorHTMLAttributes<HTMLAnchorElement> {
  to: string;
  state?: Record<string, unknown>;
}

export function Link({ to, state, onClick, ...rest }: LinkProps) {
  const handleClick = (e: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(e);
    if (e.defaultPrevented) return;
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigate(to, { state });
  };
  return <a {...rest} href={to} onClick={handleClick} />;
}
