import { afterEach, expect, test } from "bun:test";

import { decide, loadRequests, loadWaitingCount } from "./requests-api";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

function answer(body: unknown, status = 200) {
  const calls: { url: string; method: string; body: unknown }[] = [];
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    calls.push({ url, method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined });
    return new Response(JSON.stringify(body), { status });
  }) as typeof fetch;
  return calls;
}

test("a decision is posted for the request on the card", async () => {
  const calls = answer({ id: "r-hunt-box-1-per 1", status: "decided" });
  await decide("r-hunt-box-1-per 1", { decision: "approve_campaign" });

  expect(calls).toEqual([
    { url: "/api/requests/r-hunt-box-1-per%201/decision", method: "POST", body: { decision: "approve_campaign" } },
  ]);
});

test("a late decision shows what the server said", async () => {
  answer({ error: "the request ran out" }, 409);
  expect(await decide("r-1", { decision: "refuse" })).toEqual({ kind: "failed", message: "the request ran out" });
});

test("the pending list reads its route and keeps a server refusal", async () => {
  const calls = answer({ count: 0, total: 0, requests: [] });
  expect(await loadRequests()).toEqual({ total: 0, requests: [] });
  expect(calls[0]).toEqual({
    url: "/api/requests?status=pending&limit=500&offset=0",
    method: "GET",
    body: undefined,
  });

  answer({ error: "admin only" }, 403);
  await expect(loadRequests()).rejects.toThrow("admin only");
});

test("the pending list pages until total is covered, keeping server order", async () => {
  const pages = [
    { count: 2, total: 5, requests: [{ id: "r-5", kind: "needs_you", deadline: null }, { id: "r-4", kind: "permission" }] },
    { count: 2, total: 5, requests: [{ id: "r-3", kind: "permission" }, { id: "r-2", kind: "question" }] },
    { count: 1, total: 5, requests: [{ id: "r-1", kind: "needs_you", deadline: null }] },
  ];
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    return new Response(JSON.stringify(pages[urls.length - 1]), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as unknown as typeof fetch;

  const list = await loadRequests();
  expect(list.total).toBe(5);
  expect(list.requests.map((request) => request.id)).toEqual(["r-5", "r-4", "r-3", "r-2", "r-1"]);
  expect(urls).toEqual([
    "/api/requests?status=pending&limit=500&offset=0",
    "/api/requests?status=pending&limit=500&offset=2",
    "/api/requests?status=pending&limit=500&offset=4",
  ]);
});

test("a pending page that advances nothing stops instead of looping", async () => {
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    return new Response(
      JSON.stringify({ count: 1, total: 3, requests: [{ id: "r-1", kind: "needs_you", deadline: null }] }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  }) as unknown as typeof fetch;
  const list = await loadRequests();
  expect(list.requests.map((request) => request.id)).toEqual(["r-1"]);
  expect(urls).toHaveLength(2);
});

test("the waiting count is the server's total, not the length of one page", async () => {
  const calls = answer({ total: 7, requests: [] });
  expect(await loadWaitingCount()).toBe(7);
  expect(calls[0].url).toBe("/api/requests?status=pending&limit=1");
});
