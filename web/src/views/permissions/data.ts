// The waiting count of the navigation and the Overview, refreshed about every
// ten seconds while visible.
import { useSyncExternalStore } from "react";

import { browserHost } from "@/lib/poller";
import { loadWaitingCount } from "@/lib/requests-api";
import { ResourceStore } from "@/views/overview/resource-store";

export const REQUEST_POLL_MS = 10_000;

export const waitingStore = new ResourceStore<number>(browserHost, loadWaitingCount, REQUEST_POLL_MS);

/** null until the server has said. */
export function useWaitingCount(): number | null {
  return useSyncExternalStore(waitingStore.subscribe, waitingStore.getSnapshot).data;
}
