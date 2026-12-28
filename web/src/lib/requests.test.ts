import { describe, expect, test } from "bun:test";

import {
  allowWords,
  answersOf,
  canApprove,
  mergeCards,
  messageOf,
  outcomeText,
  parseRequestList,
  refusedWith,
  type PendingRequest,
  type Question,
} from "./requests";
import { pendingRequest as request } from "./test-request";

test("a request is read exactly as sent", () => {
  const target = "  curl https://app.example.com/a \u202e\n\n";
  const list = parseRequestList({
    total: 9,
    requests: [{ id: "r-1", campaign: "c-3", kind: "permission", tool: "shell", target, deadline: null }],
  });

  expect(list?.total).toBe(9);
  expect(list?.requests[0].campaign).toBe("c-3");
  expect(list?.requests[0].target).toBe(target);
});

test("an entry without an id or with an unknown kind is left out", () => {
  const list = parseRequestList({ total: 2, requests: [{ kind: "permission" }, { id: "r-2", kind: "secret" }] });
  expect(list?.requests).toEqual([]);
});

test("a request's status reads as stale only when the server says so", () => {
  const list = parseRequestList({
    total: 2,
    requests: [
      { id: "r-1", kind: "permission", status: "stale" },
      { id: "r-2", kind: "permission" },
    ],
  });
  expect(list?.requests.map((request) => request.status)).toEqual(["stale", "pending"]);
});

test.each([[{ requests: [] }], [{ total: 1 }], [null]])("%p is not a request list", (body) => {
  expect(parseRequestList(body)).toBeNull();
});

test.each<[string, Partial<PendingRequest>, boolean]>([
  ["shown in full", {}, true],
  ["with hidden secrets", { target_redacted: true }, true],
  ["whose target is cut off", { target_truncated: true }, false],
  ["without a target", { target: "" }, false],
  ["without a tool", { tool: "" }, false],
])("a permission %s can be approved: %p", (_name, over, expected) => {
  expect(canApprove(request(over))).toBe(expected);
});

test.each([
  ["shell", "Allow this command for the campaign"],
  ["edit", "Allow any change to these files for the campaign"],
  ["external_directory", "Allow any command on this path for the campaign"],
  ["webfetch", "Allow for the campaign"],
])("a %s grant reads %p", (tool, words) => {
  expect(allowWords(tool)).toBe(words);
});

test("a refusal closes the other permissions of the same campaign, machine and session", () => {
  const first = request({ id: "r-1" });
  const pending = [
    first,
    request({ id: "r-2" }),
    request({ id: "r-3", campaign: "c-4" }),
    request({ id: "r-4", machine: "hunt-box-2" }),
    request({ id: "r-5", session: "ses_b" }),
    request({ id: "r-6", kind: "question" }),
  ];
  expect(refusedWith(first, pending)).toBe(1);
  expect(refusedWith(first, [request({ id: "r-2", campaign: "c-4" })])).toBe(0);
  expect(refusedWith(first, [request({ id: "r-2", machine: "hunt-box-2" })])).toBe(0);
  expect(refusedWith(first, [request({ id: "r-2", session: "ses_b" })])).toBe(0);
  expect(refusedWith(first, [request({ id: "r-2", kind: "question" })])).toBe(0);
  expect(refusedWith(first, [request({ id: "r-2", status: "stale" })])).toBe(0);
  expect(refusedWith(first, [first])).toBe(0);
});

test("a message is kept as typed when it has text, and left out when blank", () => {
  expect(messageOf(" Use the test account. ")).toEqual({ message: " Use the test account. " });
  expect(messageOf(" \t\n ")).toEqual({});
  expect(messageOf("")).toEqual({});
});

test("only the admin's own refusal reads as refused", () => {
  expect(outcomeText("refused", "Refused")).toBe("Refused");
  expect(outcomeText("done", "Done")).toBe("Done");
  expect(outcomeText(undefined, "Approved once")).toBe("Approved once");
  expect(outcomeText("refused_with_other", "Refused")).toBe("Closed");
});

describe("answersOf", () => {
  const question = (over: Partial<Question> = {}): Question => ({
    header: "Account",
    question: "Which?",
    options: [
      { label: "account A", description: "" },
      { label: "account B", description: "" },
    ],
    multiple: false,
    custom: false,
    ...over,
  });

  test("every question needs an answer", () => {
    expect(answersOf([question(), question()], new Map([[0, { picked: ["account A"], typed: "" }]]))).toBeNull();
  });

  test("labels are sent as they are, in the offered order, with typed text last", () => {
    const answers = answersOf(
      [question({ multiple: true, custom: true })],
      new Map([[0, { picked: ["account B", "account A"], typed: " account C " }]]),
    );
    expect(answers).toEqual([["account A", "account B", " account C "]]);
  });

  test("blank typed text is not an answer", () => {
    expect(answersOf([question({ custom: true })], new Map([[0, { picked: [], typed: " \t " }]]))).toBeNull();
  });

  test("a single choice takes exactly one", () => {
    expect(
      answersOf([question()], new Map([[0, { picked: ["account A", "account B"], typed: "" }]])),
    ).toBeNull();
  });

  test("typed text counts only where the question takes it", () => {
    expect(answersOf([question()], new Map([[0, { picked: [], typed: "mine" }]]))).toBeNull();
    expect(answersOf([question({ custom: true })], new Map([[0, { picked: [], typed: "mine" }]]))).toEqual([["mine"]]);
  });

  test("a label that is not offered is not an answer", () => {
    expect(answersOf([question()], new Map([[0, { picked: ["account Z"], typed: "" }]]))).toBeNull();
  });

  test("no questions, no answer", () => {
    expect(answersOf([], new Map())).toBeNull();
  });
});

describe("mergeCards", () => {
  const ids = (cards: ReturnType<typeof mergeCards>) => cards.map((c) => [c.request.id, c.gone]);
  const start = mergeCards([], [request({ id: "r-1" }), request({ id: "r-2" })]);

  test("a new request goes to the end even when the server sorts it first", () => {
    const next = mergeCards(start, [request({ id: "r-0" }), request({ id: "r-1" }), request({ id: "r-2" })]);
    expect(ids(next)).toEqual([
      ["r-1", false],
      ["r-2", false],
      ["r-0", false],
    ]);
  });

  test("a request that is no longer pending keeps its place", () => {
    expect(ids(mergeCards(start, [request({ id: "r-2" })]))).toEqual([
      ["r-1", true],
      ["r-2", false],
    ]);
  });

  test("a pending request that turns stale updates in place", () => {
    const next = mergeCards(start, [request({ id: "r-1", status: "stale" }), request({ id: "r-2" })]);
    expect(ids(next)).toEqual([
      ["r-1", false],
      ["r-2", false],
    ]);
    expect(next[0].request.status).toBe("stale");
  });

  test("a changed command under the same id is a new card, and the old one closes unchanged", () => {
    const next = mergeCards(start, [request({ id: "r-1", target: "rm -rf build" }), request({ id: "r-2" })]);

    expect(ids(next)).toEqual([
      ["r-1", true],
      ["r-2", false],
      ["r-1", false],
    ]);
    expect(next[0].request.target).toBe(request().target);
    expect(next[2].key).not.toBe(next[0].key);
  });

  test("a new deadline is the same card", () => {
    const next = mergeCards(start, [request({ id: "r-1", deadline: "2026-01-05T12:00:00Z" }), request({ id: "r-2" })]);
    expect(next.map((c) => c.key)).toEqual(start.map((c) => c.key));
    expect(next[0].request.deadline).toBe("2026-01-05T12:00:00Z");
  });
});
