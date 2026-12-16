export type AnyObj = Record<string, unknown>;

// Operator control commands (#225). The server validates the same list and
// queues each accepted command as one `control` agent event.
export const AGENT_CONTROL_ACTIONS = [
  "pause",
  "resume",
  "stop",
  "message",
  "focus_lane",
] as const;
export type AgentControlAction = (typeof AGENT_CONTROL_ACTIONS)[number];

export interface AgentControlArgs {
  text?: string;
  lane?: string;
}

export interface AgentControlResult {
  status: number;
  ok: boolean;
  deduplicated: boolean;
  eventSeq: number | null;
  /** Presence after the command; null on a replay or a rejected command. */
  presence: AnyObj | null;
  error: string;
}

/**
 * Idempotency key for one operator command. The panel keeps it across
 * retries (commandAttempt), so a retried request can never queue the
 * command twice. Inputs are injectable for tests.
 */
export function newCommandId(now: number = Date.now(), rand: number = Math.random()): string {
  return "web-" + now.toString(36) + "-" + Math.floor(rand * 0x100000000).toString(36);
}

export interface CommandAttempt {
  key: string;
  commandId: string;
}

/** Identity of one operator command: retrying it must reuse its id. */
export function commandKey(
  agent: string,
  action: AgentControlAction,
  args: AgentControlArgs = {},
): string {
  return JSON.stringify([agent, action, args.text ?? "", args.lane ?? ""]);
}

/**
 * The attempt to send for `key`: the previous one when this is a retry of
 * the same command (same agent, action and argument), a fresh id otherwise.
 */
export function commandAttempt(
  previous: CommandAttempt | null,
  key: string,
  mint: () => string = newCommandId,
): CommandAttempt {
  if (previous !== null && previous.key === key) return previous;
  return { key, commandId: mint() };
}

export function controlPath(agent: string): string {
  return "/api/agents/" + encodeURIComponent(agent) + "/control";
}

/** Request body: the action, the idempotency key and the action's argument. */
export function controlBody(
  action: AgentControlAction,
  commandId: string,
  args: AgentControlArgs = {},
): AnyObj {
  const body: AnyObj = { action, command_id: commandId };
  if (action === "message") body.text = (args.text ?? "").trim();
  if (action === "focus_lane") body.lane = (args.lane ?? "").trim();
  return body;
}

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** POST one control command and project the API response. */
export async function sendAgentControl(
  fetchImpl: FetchLike,
  agent: string,
  action: AgentControlAction,
  commandId: string,
  args: AgentControlArgs = {},
): Promise<AgentControlResult> {
  const response = await fetchImpl(controlPath(agent), {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(controlBody(action, commandId, args)),
  });
  let data: AnyObj = {};
  try {
    data = (await response.json()) as AnyObj;
  } catch {
    // Empty or non-JSON body: callers only read optional fields.
  }
  return {
    status: response.status,
    ok: response.ok,
    deduplicated: data.deduplicated === true,
    eventSeq: typeof data.event_seq === "number" ? data.event_seq : null,
    presence:
      data.presence !== null && typeof data.presence === "object"
        ? (data.presence as AnyObj)
        : null,
    error: typeof data.error === "string" ? data.error : "",
  };
}

/** A presence row is controllable only when it names an agent and parsed. */
export function agentControllable(agent: AnyObj): boolean {
  const name = agent.agent;
  return typeof name === "string" && name.trim() !== "" && agent._raw === undefined;
}

export interface PresenceOverride {
  agent: string;
  /** JSON of the server row when the command was sent. */
  before: string;
  /** Presence returned by the command. */
  after: AnyObj;
}

/**
 * Show a command's returned presence over the fetched rows until the
 * server row moves (then the fetch is newer and wins). Snapshot-mode reads
 * never move, so the command stays visible there instead of waiting for a
 * restart.
 */
export function applyPresenceOverrides(
  agents: AnyObj[],
  overrides: PresenceOverride[],
): { agents: AnyObj[]; overrides: PresenceOverride[] } {
  const kept: PresenceOverride[] = [];
  const shown = agents.map((row) => {
    const name = typeof row.agent === "string" ? row.agent : "";
    const override = overrides.find((o) => o.agent === name);
    if (!override) return row;
    if (JSON.stringify(row) !== override.before) return row;
    kept.push(override);
    return { ...row, ...override.after };
  });
  return { agents: shown, overrides: kept };
}

/** One line of held lanes for the panel: joined, or a dash. */
export function agentLanesText(agent: AnyObj): string {
  const lanes = Array.isArray(agent.lanes) ? agent.lanes.filter((l) => typeof l === "string" && l) : [];
  return lanes.length > 0 ? lanes.join(", ") : "-";
}
