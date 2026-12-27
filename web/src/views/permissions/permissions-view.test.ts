import { afterEach, describe, expect, test } from "bun:test";

import { mergeCards, type Decision } from "@/lib/requests";
import { pendingRequest } from "@/lib/test-request";

import { cardClosed, clearClosedCards, decideCard } from "./permissions-view";
import { decisionFor, type CardAction } from "./request-card";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

function capture() {
  const calls: { url: string; method: string; body: unknown }[] = [];
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    calls.push({ url, method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined });
    return new Response(JSON.stringify({ id: "r-1", status: "decided", outcome: "done" }), { status: 200 });
  }) as typeof fetch;
  return calls;
}

const card = { key: "k", request: pendingRequest({ id: "r-hunt-box-1-per 1" }), gone: false };

test.each<[CardAction, string, string[][] | null, Decision, string]>([
  ["approve_once", "", null, { decision: "approve_once" }, "Approved once"],
  ["approve_campaign", "", null, { decision: "approve_campaign" }, "Allowed for the campaign"],
  [
    "refuse",
    " Use the test account. ",
    null,
    { decision: "refuse", message: " Use the test account. " },
    "Refused",
  ],
  ["answer", "", [["account A"], ["exports", "uploads"]], { decision: "answer", answers: [["account A"], ["exports", "uploads"]] }, "Answered"],
  [
    "done",
    " Account created: deadbolt://example-vault/example-item/password ",
    null,
    { decision: "done", message: " Account created: deadbolt://example-vault/example-item/password " },
    "Done",
  ],
  ["dismiss", "Task dropped.", null, { decision: "refuse", message: "Task dropped." }, "Dismissed"],
  ["refuse", "   ", null, { decision: "refuse" }, "Refused"],
])("decision wiring for %s sends its exact body for that request", async (action, message, answers, body, outcome) => {
  const calls = capture();
  const payload = decisionFor(action, message, answers);
  expect(payload).toEqual({ decision: body, outcome });
  await decideCard(card, payload!.decision);
  expect(calls).toEqual([
    { url: "/api/requests/r-hunt-box-1-per%201/decision", method: "POST", body },
  ]);
});

test("answer needs answers, and approve once does not carry a message", () => {
  expect(decisionFor("answer")).toBeNull();
  expect(decisionFor("approve_once", "Use the test account.")).toEqual({
    decision: { decision: "approve_once" },
    outcome: "Approved once",
  });
});

test("merge keeps decided and gone cards until cleared", () => {
  const start = mergeCards(
    [],
    [pendingRequest({ id: "r-1" }), pendingRequest({ id: "r-2" }), pendingRequest({ id: "r-3" })],
  );
  const decided = new Map([[start[0].key, "Refused"]]);
  const refreshed = mergeCards(start, [pendingRequest({ id: "r-2" })]);

  expect(refreshed.map((c) => [c.request.id, c.gone])).toEqual([
    ["r-1", true],
    ["r-2", false],
    ["r-3", true],
  ]);
  expect(cardClosed(refreshed[0], decided)).toBe("Refused");
  expect(cardClosed(refreshed[1], decided)).toBeNull();
  expect(cardClosed(refreshed[2], decided)).toBe("Closed");
  expect(clearClosedCards(refreshed, decided).map((c) => c.request.id)).toEqual(["r-2"]);
});
