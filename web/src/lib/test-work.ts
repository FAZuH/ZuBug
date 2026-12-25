// Work items as `workFromBoard` makes them, for the tests of what reads them.
import type { WorkItem } from "./work";

/** Ready work nobody has claimed. */
export function workItem(id: string, over: Partial<WorkItem> = {}): WorkItem {
  return { id, hunt: "h", kind: "poc", title: id, program: "", state: "ready", reason: "", holder: null, lapsed: null, leaseEndsAt: null, expiring: false, priority: "normal", focus: "", note: "", thread: "", claim: null, ...over };
}

export function claimedWork(id: string, agent: string, leaseEndsAt: number, over: Partial<WorkItem> = {}): WorkItem {
  return workItem(id, { state: "claimed", holder: { agent, machine: "seedbox-7" }, leaseEndsAt, claim: { agent, start: null, end: null, outcome: "open" }, ...over });
}

/** Ready again because the lease ran out; `at` null: the time is not known. */
export function ranOutWork(id: string, agent: string, at: number | null, over: Partial<WorkItem> = {}): WorkItem {
  return workItem(id, { reason: "lease ended", lapsed: { agent, at }, claim: { agent, start: null, end: at, outcome: "lapsed" }, ...over });
}
