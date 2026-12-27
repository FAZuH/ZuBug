// The machine list store: refreshed about every ten seconds while visible.
import { useSyncExternalStore } from "react";

import { loadMachines } from "@/lib/campaigns-api";
import type { Machine } from "@/lib/machines";
import { browserHost } from "@/lib/poller";
import { ResourceStore, type Resource } from "@/views/overview/resource-store";

export const MACHINE_POLL_MS = 10_000;

export const machinesStore = new ResourceStore<Machine[]>(browserHost, loadMachines, MACHINE_POLL_MS);

export function useMachines(): Resource<Machine[]> {
  return useSyncExternalStore(machinesStore.subscribe, machinesStore.getSnapshot);
}
