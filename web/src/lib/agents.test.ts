import { describe, expect, test } from "bun:test";
import {
  agentControllable,
  agentLanesText,
  applyPresenceOverrides,
  commandAttempt,
  commandKey,
  controlBody,
  controlPath,
  newCommandId,
  sendAgentControl,
  type FetchLike,
} from "./agents";

describe("controlBody", () => {
  test("carries the action and command id for a plain control", () => {
    expect(controlBody("pause", "cmd-1")).toEqual({ action: "pause", command_id: "cmd-1" });
    expect(controlBody("resume", "cmd-2")).toEqual({ action: "resume", command_id: "cmd-2" });
  });

  test("trims and carries the text of a message", () => {
    expect(controlBody("message", "cmd-3", { text: "  tighten the PoC  " })).toEqual({
      action: "message",
      command_id: "cmd-3",
      text: "tighten the PoC",
    });
  });

  test("carries the lane of a focus command and ignores unrelated args", () => {
    expect(controlBody("focus_lane", "cmd-4", { lane: " hunt1/video ", text: "ignored" })).toEqual({
      action: "focus_lane",
      command_id: "cmd-4",
      lane: "hunt1/video",
    });
  });
});

describe("controlPath", () => {
  test("encodes the agent name into one path segment", () => {
    expect(controlPath("hunter a/b")).toBe("/api/agents/hunter%20a%2Fb/control");
  });
});

describe("newCommandId", () => {
  test("is deterministic from its clock and random inputs", () => {
    expect(newCommandId(1000, 0.5)).toBe(newCommandId(1000, 0.5));
  });

  test("differs when the clock or the random input differs", () => {
    expect(newCommandId(1000, 0.5)).not.toBe(newCommandId(1001, 0.5));
    expect(newCommandId(1000, 0.5)).not.toBe(newCommandId(1000, 0.6));
  });

  test("is prefixed and URL/JSON safe", () => {
    const id = newCommandId(123456789, 0.123456);
    expect(id.startsWith("web-")).toBe(true);
    expect(id).toMatch(/^[a-z0-9-]+$/);
  });
});

interface Call {
  url: string;
  init?: RequestInit;
}

function recordingFetch(response: Response, calls: Call[]): FetchLike {
  return async (url, init) => {
    calls.push({ url, init });
    return response;
  };
}

describe("sendAgentControl", () => {
  test("posts same-origin JSON to the control path and maps the response", async () => {
    const calls: Call[] = [];
    const fetchImpl = recordingFetch(
      new Response(JSON.stringify({ ok: true, deduplicated: true, event_seq: 7 }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
      calls,
    );

    const result = await sendAgentControl(fetchImpl, "hunter-a", "pause", "cmd-9");

    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/agents/hunter-a/control");
    expect(calls[0].init?.method).toBe("POST");
    expect(calls[0].init?.credentials).toBe("same-origin");
    expect(calls[0].init?.headers).toEqual({ "Content-Type": "application/json" });
    expect(JSON.parse(String(calls[0].init?.body))).toEqual({
      action: "pause",
      command_id: "cmd-9",
    });
    expect(result).toEqual({
      status: 200,
      ok: true,
      deduplicated: true,
      eventSeq: 7,
      presence: null,
      error: "",
    });
  });

  test("surfaces the API error message of a rejected command", async () => {
    const fetchImpl = recordingFetch(
      new Response(JSON.stringify({ error: "agent not found" }), { status: 404 }),
      [],
    );

    const result = await sendAgentControl(fetchImpl, "nobody", "pause", "cmd-10");

    expect(result.status).toBe(404);
    expect(result.ok).toBe(false);
    expect(result.error).toBe("agent not found");
    expect(result.deduplicated).toBe(false);
    expect(result.eventSeq).toBeNull();
  });

  test("tolerates an empty or non-JSON body", async () => {
    const fetchImpl = recordingFetch(new Response("", { status: 500 }), []);

    const result = await sendAgentControl(fetchImpl, "hunter-a", "stop", "cmd-11");

    expect(result).toEqual({
      status: 500,
      ok: false,
      deduplicated: false,
      eventSeq: null,
      presence: null,
      error: "",
    });
  });
});

describe("commandAttempt", () => {
  test("a retry of the same command reuses its command id", () => {
    const key = commandKey("hunter-a", "message", { text: "hold" });
    const minted = [commandAttempt(null, key, () => "cmd-1"), commandAttempt({ key, commandId: "cmd-1" }, key, () => "cmd-2")];

    expect(minted[0].commandId).toBe("cmd-1");
    expect(minted[1].commandId).toBe("cmd-1");
  });

  test("a different command mints a fresh id", () => {
    const first = commandAttempt(null, commandKey("hunter-a", "pause"), () => "cmd-1");
    const next = commandAttempt(first, commandKey("hunter-a", "resume"), () => "cmd-2");

    expect(next.commandId).toBe("cmd-2");
  });

  test("the key distinguishes agent, action and argument", () => {
    const base = commandKey("hunter-a", "message", { text: "hold" });

    expect(commandKey("hunter-b", "message", { text: "hold" })).not.toBe(base);
    expect(commandKey("hunter-a", "pause", { text: "hold" })).not.toBe(base);
    expect(commandKey("hunter-a", "message", { text: "go" })).not.toBe(base);
  });

  test("a retry after a failed POST sends the same command_id", async () => {
    const sent: string[] = [];
    let fail = true;
    const fetchImpl: FetchLike = async (_url, init) => {
      sent.push(String((JSON.parse(String(init?.body)) as { command_id: string }).command_id));
      if (fail) {
        fail = false;
        return new Response("{}", { status: 500 });
      }
      return new Response(JSON.stringify({ ok: true, event_seq: 3 }), { status: 200 });
    };
    const key = commandKey("hunter-a", "message", { text: "hold" });
    const first = commandAttempt(null, key);
    const failed = await sendAgentControl(fetchImpl, "hunter-a", "message", first.commandId, { text: "hold" });
    const retry = commandAttempt(first, key);
    const retried = await sendAgentControl(fetchImpl, "hunter-a", "message", retry.commandId, { text: "hold" });

    expect(failed.ok).toBe(false);
    expect(retried.ok).toBe(true);
    expect(sent).toHaveLength(2);
    expect(sent[0]).toBe(sent[1]);
  });
});

describe("agentControllable", () => {
  test("a named, parsed presence row is controllable", () => {
    expect(agentControllable({ agent: "hunter-a", state: "busy" })).toBe(true);
  });

  test("a corrupt or nameless row is not", () => {
    expect(agentControllable({ agent: "broken", _raw: "not-json" })).toBe(false);
    expect(agentControllable({ _raw: "not-json" })).toBe(false);
    expect(agentControllable({ agent: "  " })).toBe(false);
  });
});

describe("agentLanesText", () => {
  test("joins held lanes and falls back to a dash", () => {
    expect(agentLanesText({ agent: "a", lanes: ["hunt1/video", "hunt1/web"] })).toBe("hunt1/video, hunt1/web");
    expect(agentLanesText({ agent: "a" })).toBe("-");
    expect(agentLanesText({ agent: "a", lanes: [] })).toBe("-");
  });
});

describe("applyPresenceOverrides", () => {
  const row = { agent: "hunter-a", state: "busy", last_seen: "2026-12-17T10:00:00Z" };
  const after = { agent: "hunter-a", state: "paused", last_control: { action: "pause" } };
  const override = { agent: "hunter-a", before: JSON.stringify(row), after };

  test("shows the command presence while the server row is unchanged", () => {
    const applied = applyPresenceOverrides([row], [override]);

    expect(applied.agents[0].state).toBe("paused");
    expect(applied.agents[0].last_seen).toBe(row.last_seen);
    expect(applied.overrides).toEqual([override]);
  });

  test("drops the override once the server row moves", () => {
    const moved = { ...row, state: "paused" };
    const applied = applyPresenceOverrides([moved], [override]);

    expect(applied.agents[0]).toEqual(moved);
    expect(applied.overrides).toEqual([]);
  });

  test("drops the override when the agent is no longer listed", () => {
    const applied = applyPresenceOverrides([], [override]);

    expect(applied.agents).toEqual([]);
    expect(applied.overrides).toEqual([]);
  });
});
