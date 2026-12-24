// Operator commands as a hook, shared by /agents and /active.
import { useState } from "react";

import {
  commandAttempt,
  commandKey,
  sendAgentControl,
  type AgentControlAction,
  type AgentControlArgs,
  type AgentControlResult,
  type CommandAttempt,
} from "./agents";

export interface AgentControl {
  pending: boolean;
  notice: string;
  error: string;
  run: (agent: string, action: AgentControlAction, args?: AgentControlArgs) => Promise<void>;
}

/** `onSuccess` runs after the server accepted the command. */
export function useAgentControl(onSuccess: (agent: string, result: AgentControlResult) => void): AgentControl {
  const [notice, setNotice] = useState("");
  const [commandErr, setCommandErr] = useState("");
  const [pending, setPending] = useState(false);
  const [lastAttempt, setLastAttempt] = useState<CommandAttempt | null>(null);

  const run = async (agent: string, action: AgentControlAction, args: AgentControlArgs = {}) => {
    setPending(true);
    setNotice("");
    setCommandErr("");
    // A retry of the same command must reuse its id (the server applies it
    // exactly once per id); a different command mints a fresh one.
    const attempt = commandAttempt(lastAttempt, commandKey(agent, action, args));
    setLastAttempt(attempt);
    try {
      const result = await sendAgentControl(fetch, agent, action, attempt.commandId, args);
      if (!result.ok) {
        setCommandErr(result.error || action + " failed (" + result.status + ")");
        return;
      }
      setLastAttempt(null);
      const seq = result.eventSeq === null ? "" : " (event #" + result.eventSeq + ")";
      setNotice(
        result.deduplicated
          ? action + " was already queued for " + agent + seq
          : action + " queued for " + agent + seq,
      );
      onSuccess(agent, result);
    } catch (e) {
      setCommandErr(String(e));
    } finally {
      setPending(false);
    }
  };

  return { pending, notice, error: commandErr, run };
}
