import { describe, expect, test } from "bun:test";

import {
  ASK_POLL_MS,
  MAX_QUESTION,
  askBlocksNewQuestion,
  assistantPresence,
  askStatus,
  askTaskBody,
  askText,
  cancelAsk,
  createAsk,
  isAutomaticReply,
  needsPoll,
  newAskId,
  parseAskTask,
  parseAskText,
  parseAsks,
  parseThread,
  previousAskId,
  readAsks,
  readAskThread,
  replaceAsk,
  shownAsk,
  type Ask,
  type FetchLike,
} from "./ask";
import type { BoardReply } from "./api";
import type { FindingRef } from "./review";

const FINDING: FindingRef = { platform: "example", handle: "example-program", slug: "app-example-test" };
const REF = "example/example-program/app-example-test";
const OPERATOR = "zubug:user:hunt";
const ASSISTANT = "zubug:user:hunt+review-assistant-one";
const SHA = "a".repeat(64);
const AT = "2026-12-25T19:15:54.679Z";

function card(
  id: string,
  options: {
    text?: string;
    actor?: string;
    state?: string;
    labels?: Record<string, string>;
    reason?: string | null;
    createdAt?: string;
    deleted?: boolean;
  } = {},
) {
  const text = options.text ?? askText({ finding: FINDING, question: "Why is the summary weak?", path: "FORM.md", sha: SHA });
  return {
    message: {
      id,
      channel: "hunts/review",
      text,
      by: { actor: options.actor ?? OPERATOR },
      labels: { kind: "review-ask", hunt: "review", finding: REF, ...options.labels },
      createdAt: options.createdAt ?? AT,
      deleted: options.deleted ?? false,
      task: { state: options.state ?? "ready", reason: options.reason ?? null, result: null, claim: null },
    },
    replies: 0,
    last: null,
  };
}

const askOf = (raw: unknown) => parseAskTask(raw, REF)!;

describe("ask text and task body", () => {
  test("builds the exact text with the ask block and the question", () => {
    const text = askText({ finding: FINDING, question: "Why is the summary weak?", path: "FORM.md", sha: SHA, follows: "812" });

    expect(text).toBe(
      `Question about ${REF}\n\n\`\`\`zb-ask\n{"v":1,"finding":"${REF}","path":"FORM.md","sha":"${SHA}","edit":false,"follows":"812"}\n\`\`\`\n\nWhy is the summary weak?`,
    );
  });

  test("omits path, sha and follows when there is no open file or previous ask", () => {
    const text = askText({ finding: FINDING, question: "Does this need another check?" });

    expect(text).toContain(`\`\`\`zb-ask\n{"v":1,"finding":"${REF}","edit":false}\n\`\`\``);
    expect(text).not.toContain('"path"');
    expect(text).not.toContain('"sha"');
    expect(text).not.toContain('"follows"');
  });

  test("does not send a path without a full sha256", () => {
    const text = askText({ finding: FINDING, question: "q", path: "FORM.md", sha: "abc123" });

    expect(text).not.toContain('"path"');
    expect(text).not.toContain('"sha"');
  });

  test("keeps a question to at most 4000 characters", () => {
    const text = askText({ finding: FINDING, question: "x".repeat(MAX_QUESTION + 7) });

    expect(parseAskText(text)?.question).toBe("x".repeat(MAX_QUESTION));
  });

  test("a task body has the review channel, three labels and no program label", () => {
    const body = askTaskBody({ finding: FINDING, question: "q" }, { now: 1798272000000, rand: 0.5 });

    expect(body).toEqual({
      channel: "hunts/review",
      id: newAskId(1798272000000, 0.5),
      labels: { kind: "review-ask", hunt: "review", finding: REF },
      text: askText({ finding: FINDING, question: "q" }),
    });
    expect(Object.keys(body as Record<string, unknown>).sort()).toEqual(["channel", "id", "labels", "text"]);
  });

  test("ask ids are deterministic from clock and random, and differ with either", () => {
    expect(newAskId(1798272000000, 0.5)).toBe(newAskId(1798272000000, 0.5));
    expect(newAskId(1798272000001, 0.5)).not.toBe(newAskId(1798272000000, 0.5));
    expect(newAskId(1798272000000, 0.6)).not.toBe(newAskId(1798272000000, 0.5));
    expect(newAskId(1798272000000, 0.5)).toMatch(/^ask-1798272000000-[a-z0-9]+$/);
  });
});

describe("parseAskText", () => {
  const valid = askText({ finding: FINDING, question: "Is the token checked?", path: "NOTES.md", sha: SHA, follows: "812" });

  test("reads the finding, path, sha, edit flag, follows and question from the text", () => {
    expect(parseAskText(valid)).toEqual({
      meta: { v: 1, finding: REF, path: "NOTES.md", sha: SHA, edit: false, follows: "812" },
      question: "Is the token checked?",
    });
  });

  test("reads CRLF line endings", () => {
    expect(parseAskText(valid.replace(/\n/g, "\r\n"))?.question).toBe("Is the token checked?");
  });

  test.each([
    ["a plain message", "Please look at this."],
    ["a missing zb-ask fence", `Question about ${REF}\n\nWhy?`],
    ["a json# fence", `Question about ${REF}\n\n\`\`\`json#ask@1\n{"v":1,"finding":"${REF}","edit":false}\n\`\`\`\n\nWhy?`],
    ["broken json", `Question about ${REF}\n\n\`\`\`zb-ask\n{nope}\n\`\`\`\n\nWhy?`],
    ["another version", `Question about ${REF}\n\n\`\`\`zb-ask\n{"v":2,"finding":"${REF}","edit":false}\n\`\`\`\n\nWhy?`],
    ["a missing finding", `Question about ${REF}\n\n\`\`\`zb-ask\n{"v":1,"edit":false}\n\`\`\`\n\nWhy?`],
    ["a missing edit flag", `Question about ${REF}\n\n\`\`\`zb-ask\n{"v":1,"finding":"${REF}"}\n\`\`\`\n\nWhy?`],
  ])("refuses %s", (_name, text) => {
    expect(parseAskText(text)).toBeNull();
  });
});

describe("parseAsks", () => {
  test("keeps operator asks of this finding, oldest first", () => {
    const tasks = [
      card("12", { createdAt: "2026-12-25T19:16:00.000Z" }),
      card("9", { createdAt: "2026-12-25T19:15:00.000Z" }),
      card("15", { createdAt: "2026-12-25T19:17:00.000Z", actor: ASSISTANT }),
      card("16", { text: askText({ finding: { platform: "other", handle: "p", slug: "s" }, question: "Elsewhere?" }) }),
    ];

    expect(parseAsks({ tasks }, REF).map((a) => a.id)).toEqual(["9", "12"]);
  });

  test("takes the metadata from the operator message, not from the labels", () => {
    const text = askText({ finding: FINDING, question: "From the text", path: "FORM.md", sha: SHA, follows: "812" });
    const ask = askOf(
      card("4", {
        text,
        labels: {
          kind: "scout",
          finding: "other/other-program/other-finding",
          path: "NOTES.md",
          sha: "b".repeat(64),
          edit: "true",
          follows: "1",
        },
      }),
    );

    expect(ask).toMatchObject({
      meta: { finding: REF, path: "FORM.md", sha: SHA, edit: false, follows: "812" },
      question: "From the text",
      state: "ready",
    });
  });

  test("ignores a deleted ask", () => {
    expect(parseAskTask(card("3", { deleted: true }), REF)).toBeNull();
  });

  test("rejects a body that is not a task list", () => {
    expect(() => parseAsks({ error: { code: "internal" } }, REF)).toThrow("no tasks list");
  });
});

describe("one question at a time", () => {
  test.each([
    ["waiting", "ready", undefined, true],
    ["being answered", "claimed", undefined, true],
    ["stopped before answering", "ready", "review-assistant-one", false],
    ["completed", "completed", undefined, false],
    ["failed", "failed", undefined, false],
  ])("a %s ask blocks a new question: %s", (_name, state, claimedBy, blocked) => {
    const ask = askOf(card("1", { state, labels: claimedBy ? { "claimed-by": claimedBy } : {} }));

    expect(askBlocksNewQuestion(ask)).toBe(blocked);
  });

  test("no ask blocks a new question", () => {
    expect(askBlocksNewQuestion(null)).toBe(false);
  });
});

describe("ask status", () => {
  test.each([
    ["ready", "waiting", "Waiting"],
    ["claimed", "answering", "Being answered"],
    ["completed", "done", ""],
    ["canceled", "canceled", ""],
  ] as const)("a %s task shows %s", (state, kind, text) => {
    const status = askStatus(askOf(card("1", { state })));
    expect(status).toEqual({ kind, text });
  });

  test("a ready task still labelled claimed-by stopped before answering", () => {
    const ask = askOf(card("1", { state: "ready", labels: { "claimed-by": "review-assistant-one" } }));

    expect(askStatus(ask)).toEqual({ kind: "stopped", text: "The assistant stopped before answering." });
  });

  test("a failed task shows its reason", () => {
    const ask = askOf(card("1", { state: "failed", reason: "The model stopped." }));

    expect(askStatus(ask)).toEqual({ kind: "failed", text: "The model stopped." });
  });
});

describe("choosing the ask and its predecessor", () => {
  test("shows the newest ask that was not canceled", () => {
    const asks = [askOf(card("5", { state: "failed" })), askOf(card("7", { state: "ready" })), askOf(card("8", { state: "canceled" }))];

    expect(shownAsk(asks)?.id).toBe("7");
  });

  test("a follow-up names the newest ask that was not canceled", () => {
    const asks = [askOf(card("5", { state: "completed" })), askOf(card("8", { state: "canceled" }))];

    expect(previousAskId(asks)).toBe("5");
  });

  test("there is no follow-up target without an ask", () => {
    expect(previousAskId([])).toBeUndefined();
    expect(shownAsk([])).toBeNull();
  });
});

describe("replies", () => {
  const reply = (id: string, text: string, actor = ASSISTANT, extra: Record<string, unknown> = {}) => ({
    id,
    text,
    by: { actor },
    createdAt: AT,
    deleted: false,
    ...extra,
  });

  test("shows the author's name and keeps ordinary replies", () => {
    const replyBody = {
      message: card("7").message,
      replies: [reply("6", "The summary has no evidence."), reply("7", "I could not read NOTES.md.")],
    };

    expect(parseThread(replyBody)).toEqual([
      { id: "6", actor: ASSISTANT, author: "review-assistant-one", text: "The summary has no evidence.", createdAt: AT },
      { id: "7", actor: ASSISTANT, author: "review-assistant-one", text: "I could not read NOTES.md.", createdAt: AT },
    ]);
  });

  test("hides the automatic Done and Failed replies and deleted replies", () => {
    const replyBody = {
      message: {},
      replies: [
        reply("6", "The summary has no evidence."),
        reply("8", "@[zubug:user:hunt] Done. answered"),
        reply("9", "Failed. model stopped"),
        reply("10", "Done."),
        reply("11", "Done? yes"),
        reply("12", "deleted", ASSISTANT, { deleted: true }),
      ],
    };

    expect(parseThread(replyBody).map((r) => r.text)).toEqual(["The summary has no evidence.", "Done? yes"]);
  });

  test.each([
    ["@[zubug:user:hunt] Done. answered", true],
    ["Done. answered", true],
    ["Failed. the target was gone", true],
    ["Done, with a comma", false],
    ["Done? yes", false],
    ["Why is Done. in a sentence?", false],
  ])("%j is automatic: %s", (text, automatic) => {
    expect(isAutomaticReply(text)).toBe(automatic);
  });
});

describe("assistant presence", () => {
  test.each([
    [[], "none"],
    [[{ agent: "hunter-one", state: "busy" }], "none"],
    [[{ agent: "review-assistant-one", state: "offline" }], "none"],
    [[{ agent: "review-assistant-one", state: "paused" }], "paused"],
    [[{ agent: "review-assistant-one", state: "paused" }, { agent: "review-assistant-two", state: "idle" }], "online"],
    [[{ agent: "review-assistant-two", state: "working" }, { agent: "hunter-one", state: "busy" }], "online"],
  ] as const)("%j is %s", (agents, expected) => {
    expect(assistantPresence({ agents })).toBe(expected);
  });

  test("accepts the rows directly", () => {
    expect(assistantPresence([{ agent: "review-assistant-one", state: "busy" }])).toBe("online");
  });
});

describe("polling", () => {
  const open = (state: string) => askOf(card("1", { state }));

  test("polls every 5 seconds", () => {
    expect(ASK_POLL_MS).toBe(5000);
  });

  test.each([
    ["ready", true, true],
    ["claimed", true, true],
    ["ready", false, false],
    ["completed", true, false],
    ["failed", true, false],
  ] as const)("state %s while visible %s polls: %s", (state, visible, expected) => {
    expect(needsPoll(open(state), visible)).toBe(expected);
  });

  test("polls nothing when no ask is shown", () => {
    expect(needsPoll(null, true)).toBe(false);
  });
});

describe("board calls", () => {
  function recording(response: Response | Error) {
    const calls: { url: string; init?: RequestInit }[] = [];
    const fetchImpl: FetchLike = async (url, init) => {
      calls.push({ url, init });
      if (response instanceof Error) throw response;
      return response.clone();
    };
    return { calls, fetchImpl };
  }

  test("create posts the task body to the board without a board profile", async () => {
    const { calls, fetchImpl } = recording(Response.json({ task: { id: "7" } }, { status: 201 }));
    const body = askTaskBody({ finding: FINDING, question: "Why?" });

    expect(await createAsk(fetchImpl, body)).toEqual({ ok: true, status: 201, error: "", taskId: "7" });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/board/api/tasks");
    expect(calls[0].init?.method).toBe("POST");
    expect(calls[0].init?.credentials).toBe("same-origin");
    expect(calls[0].init?.headers).toEqual({ "Content-Type": "application/json" });
    expect(JSON.parse(String(calls[0].init?.body))).toEqual(body);
  });

  test("create reports the board's error message", async () => {
    const { fetchImpl } = recording(Response.json({ error: { code: "invalid_request", message: "no such channel" } }, { status: 400 }));

    expect(await createAsk(fetchImpl, askTaskBody({ finding: FINDING, question: "Why?" }))).toEqual({
      ok: false,
      status: 400,
      error: "no such channel",
      taskId: "",
    });
  });

  test("create reports an unreachable server", async () => {
    const { fetchImpl } = recording(new Error("offline"));

    expect(await createAsk(fetchImpl, askTaskBody({ finding: FINDING, question: "Why?" }))).toEqual({
      ok: false,
      status: 0,
      error: "Couldn't reach the server.",
      taskId: "",
    });
  });

  test("cancel posts the reason to the task's cancel route, without a board profile", async () => {
    const { calls, fetchImpl } = recording(Response.json({ task: { id: "7" } }));

    expect(await cancelAsk(fetchImpl, "7", "Ask again")).toEqual({ ok: true, status: 200, error: "" });
    expect(calls[0].url).toBe("/board/api/tasks/7/cancel");
    expect(calls[0].init?.method).toBe("POST");
    expect(calls[0].init?.credentials).toBe("same-origin");
    expect(calls[0].init?.headers).toEqual({ "Content-Type": "application/json" });
    expect(JSON.parse(String(calls[0].init?.body))).toEqual({ reason: "Ask again" });
  });

  test("cancel encodes the task id and reports a refusal", async () => {
    const { calls, fetchImpl } = recording(Response.json({ error: { code: "task_finished", message: "already completed" } }, { status: 409 }));

    expect(await cancelAsk(fetchImpl, "ask/7", "Canceled on the review page.")).toEqual({
      ok: false,
      status: 409,
      error: "already completed",
    });
    expect(calls[0].url).toBe("/board/api/tasks/ask%2F7/cancel");
  });
});

describe("replaceAsk", () => {
  const body = askTaskBody({ finding: FINDING, question: "Why?" });
  const old = (state: string) => ({ id: "7", state });

  function routes(create: Response, cancel?: Response) {
    const calls: string[] = [];
    const fetchImpl: FetchLike = async (url) => {
      calls.push(url);
      if (url === "/board/api/tasks") return create.clone();
      if (cancel && url === "/board/api/tasks/7/cancel") return cancel.clone();
      throw new Error("unexpected request " + url);
    };
    return { calls, fetchImpl };
  }

  test("creates the new ask before cancelling the old open one", async () => {
    const { calls, fetchImpl } = routes(
      Response.json({ task: { id: "8" } }, { status: 201 }),
      Response.json({ task: { id: "7" } }),
    );

    expect(await replaceAsk(fetchImpl, old("ready"), body)).toEqual({
      ok: true,
      status: 201,
      error: "",
      taskId: "8",
      canceled: true,
    });
    expect(calls).toEqual(["/board/api/tasks", "/board/api/tasks/7/cancel"]);
  });

  test("keeps the old ask when creating the new one fails", async () => {
    const { calls, fetchImpl } = routes(
      Response.json({ error: { code: "internal", message: "board unavailable" } }, { status: 500 }),
    );

    expect(await replaceAsk(fetchImpl, old("ready"), body)).toEqual({
      ok: false,
      status: 500,
      error: "board unavailable",
      taskId: "",
      canceled: false,
    });
    expect(calls).toEqual(["/board/api/tasks"]);
  });

  test("does not cancel a finished ask", async () => {
    const { calls, fetchImpl } = routes(Response.json({ task: { id: "8" } }, { status: 201 }));

    expect(await replaceAsk(fetchImpl, old("completed"), body)).toEqual({
      ok: true,
      status: 201,
      error: "",
      taskId: "8",
      canceled: false,
    });
    expect(calls).toEqual(["/board/api/tasks"]);
  });

  test("reports a cancel refusal after the new ask exists", async () => {
    const { calls, fetchImpl } = routes(
      Response.json({ task: { id: "8" } }, { status: 201 }),
      Response.json({ error: { code: "task_finished", message: "already completed" } }, { status: 409 }),
    );

    expect(await replaceAsk(fetchImpl, old("claimed"), body)).toEqual({
      ok: true,
      status: 409,
      error: "already completed",
      taskId: "8",
      canceled: false,
    });
    expect(calls).toEqual(["/board/api/tasks", "/board/api/tasks/7/cancel"]);
  });
});

describe("board reads", () => {
  const boardBody = (body: unknown): Promise<BoardReply> => Promise.resolve({ body: body as BoardReply["body"], date: 0 });

  test("readAsks asks for every ask of this finding and returns null without a board", async () => {
    const paths: string[] = [];
    const asks = await readAsks(
      async (path) => {
        paths.push(path);
        return { body: { tasks: [card("7")] }, date: 0 };
      },
      REF,
      new AbortController().signal,
    );
    const url = new URL(paths[0], "http://zubug.example");

    expect(asks?.map((a) => a.id)).toEqual(["7"]);
    expect(url.pathname).toBe("/board/api/tasks");
    expect(url.searchParams.get("channel")).toBe("hunts/review");
    expect(url.searchParams.get("state")).toBe("all");
    expect(url.searchParams.get("latest")).toBe("true");
    expect(url.searchParams.getAll("label")).toEqual(["kind=review-ask", "finding=" + REF]);
    expect(await readAsks(async () => null, REF, new AbortController().signal)).toBeNull();
  });

  test("readAskThread reads the thread at limit 50 and returns the updated ask", async () => {
    const paths: string[] = [];
    const ask = askOf(card("7", { state: "ready" }));
    const thread = await readAskThread(
      async (path) => {
        paths.push(path);
        return boardBody({
          message: card("7", { state: "completed" }).message,
          replies: [{ id: "6", text: "Answer", by: { actor: ASSISTANT }, createdAt: AT, deleted: false }],
        });
      },
      ask,
      new AbortController().signal,
    );

    expect(paths).toEqual(["/board/api/messages/7?limit=50"]);
    expect(thread?.ask?.state).toBe("completed");
    expect(thread?.replies.map((r) => r.text)).toEqual(["Answer"]);
    expect(await readAskThread(async () => null, ask, new AbortController().signal)).toBeNull();
  });
});
