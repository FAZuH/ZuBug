// What is selected on /active lives in the URL: ?agent=<name> or ?state=<id>.
import { STATE_ORDER, type AgentStateId } from "@/lib/agent-machine";

export type Selection = { kind: "agent"; name: string } | { kind: "state"; id: AgentStateId } | null;

export function selectionFromSearch(search: string): Selection {
  const params = new URLSearchParams(search);
  const name = params.get("agent");
  if (name) return { kind: "agent", name };
  const id = params.get("state") as AgentStateId | null;
  return id && STATE_ORDER.includes(id) ? { kind: "state", id } : null;
}

export function writeSelection(params: URLSearchParams, selection: Selection): void {
  params.delete("agent");
  params.delete("state");
  if (selection?.kind === "agent") params.set("agent", selection.name);
  else if (selection?.kind === "state") params.set("state", selection.id);
}
