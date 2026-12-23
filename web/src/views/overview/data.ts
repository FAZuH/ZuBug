// The two requests of the page. They live outside the component, so coming back
// to the page shows the last data at once.
import { useSyncExternalStore } from "react";

import { getJSON, type AnyObj } from "@/lib/api";
import { parseFindings, type Finding } from "@/lib/overview";
import { browserHost } from "@/lib/poller";

import { ResourceStore, type Resource } from "./resource-store";

/** The server's largest page. */
export const FINDINGS_LIMIT = 5000;

export const overviewStore = new ResourceStore<AnyObj>(browserHost, (signal) =>
  getJSON("/api/overview", signal),
);

export const findingsStore = new ResourceStore<{ total: number; findings: Finding[] }>(browserHost, async (signal) =>
  parseFindings(await getJSON("/api/findings?limit=" + FINDINGS_LIMIT, signal)),
);

export function useResource<T>(store: ResourceStore<T>): Resource<T> {
  return useSyncExternalStore(store.subscribe, store.getSnapshot);
}
