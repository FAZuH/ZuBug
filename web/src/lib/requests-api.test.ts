import { afterEach, expect, test } from "bun:test";

import { decide, loadRequests, loadWaitingCount } from "./requests-api";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

type Body = Record<string, unknown> | ((url: string) => unknown);

function answer(body: Body, status = 200) {
  const calls: { url: string; method: string; body: unknown }[] = [];
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    calls.push({ url, method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined });
    const payload = typeof body === "function" ? body(String(url)) : body;
    return new Response(JSON.stringify(payload), { status });
  }) as typeof fetch;
  return calls;
}

const empty = { count: 0, total: 0, requests: [] };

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
  const calls = answer((url) => (url.includes("status=stale") ? empty : empty));
  expect(await loadRequests()).toEqual({ total: 0, requests: [] });
  expect(calls.map((call) => call.url)).toEqual([
    "/api/requests?status=pending&limit=500&offset=0",
    "/api/requests?status=stale&limit=20",
  ]);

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
    const body = String(url).includes("status=stale") ? empty : pages[urls.filter((u) => u.includes("status=pending")).length - 1];
    return new Response(JSON.stringify(body), {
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
    "/api/requests?status=stale&limit=20",
  ]);
});

test("a pending page that advances nothing stops instead of looping", async () => {
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(String(url));
    const body = String(url).includes("status=stale")
      ? empty
      : { count: 1, total: 3, requests: [{ id: "r-1", kind: "needs_you", deadline: null }] };
    return new Response(JSON.stringify(body), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as unknown as typeof fetch;
  const list = await loadRequests();
  expect(list.requests.map((request) => request.id)).toEqual(["r-1"]);
  expect(urls).toHaveLength(3);
});

test("stale requests come after pending, newest first, in one capped page", async () => {
  const calls = answer((url) =>
    url.includes("status=stale")
      ? {
          count: 2,
          total: 9,
          requests: [
            { id: "r-s2", kind: "permission", status: "stale" },
            { id: "r-s1", kind: "permission", status: "stale" },
          ],
        }
      : { count: 1, total: 1, requests: [{ id: "r-p1", kind: "permission", status: "pending" }] },
  );
  const list = await loadRequests();
  expect(list.total).toBe(1);
  expect(list.requests.map((request) => [request.id, request.status])).toEqual([
    ["r-p1", "pending"],
    ["r-s2", "stale"],
    ["r-s1", "stale"],
  ]);
  expect(calls.map((call) => call.url)).toEqual([
    "/api/requests?status=pending&limit=500&offset=0",
    "/api/requests?status=stale&limit=20",
  ]);
});

test("the waiting count is the server's total, not the length of one page", async () => {
  const calls = answer({ total: 7, requests: [] });
  expect(await loadWaitingCount()).toBe(7);
  expect(calls[0].url).toBe("/api/requests?status=pending&limit=1");
});
