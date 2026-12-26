import { afterAll, afterEach, beforeAll, expect, test } from "bun:test";

import { UNAUTH_EVENT } from "./api";
import {
  accountPasswordUrl,
  accountUrl,
  accountsUrl,
  assignReviewer,
  assignmentsUrl,
  changeOwnPassword,
  createAccount,
  loadAccounts,
  loadAssignments,
  removeAssignment,
  removeAssignmentUrl,
  setAccountDisabled,
  setAccountPassword,
} from "./accounts-api";

const finding = { platform: "example", handle: "acme", slug: "export idor" };
const realFetch = globalThis.fetch;
const realWindow = globalThis.window;

beforeAll(() => {
  globalThis.window = new EventTarget() as Window & typeof globalThis;
});
afterEach(() => {
  globalThis.fetch = realFetch;
});
afterAll(() => {
  globalThis.window = realWindow;
});

const calls: { url: string; init: RequestInit }[] = [];
function answer(body: string, status: number, type = "application/json") {
  calls.length = 0;
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(body, { status, headers: { "content-type": type } });
  }) as unknown as typeof fetch;
}

test("URLs encode every path part", () => {
  expect(accountUrl("dana")).toBe("/api/accounts/dana");
  expect(accountPasswordUrl("dana")).toBe("/api/accounts/dana/password");
  expect(assignmentsUrl(finding)).toBe("/api/findings/example/acme/export%20idor/assignments");
  expect(removeAssignmentUrl(finding, "dana")).toBe("/api/findings/example/acme/export%20idor/assignments/dana/remove");
});

test.each([
  ["a 404", 404, "application/json"],
  ["the app's own page", 200, "text/html"],
])("a server that answers with %s has no account list, so the section hides", async (_name, status, type) => {
  answer("{}", status, type);
  expect(await loadAccounts()).toBeNull();
});

test("reads the account list and its fields", async () => {
  answer(
    JSON.stringify({
      accounts: [
        { name: "admin", role: "admin", disabled: false, created_at: "2026-12-26T10:00:00Z" },
        { name: "dana", role: "reviewer", disabled: true },
        null,
      ],
    }),
    200,
  );
  expect(await loadAccounts()).toEqual([
    { name: "admin", role: "admin", disabled: false, createdAt: "2026-12-26T10:00:00Z" },
    { name: "dana", role: "reviewer", disabled: true, createdAt: "" },
  ]);
});

test("an account with a missing or unknown role fails closed as a reviewer", async () => {
  answer(
    JSON.stringify({
      accounts: [
        { name: "len", disabled: false },
        { name: "max", role: "operator", disabled: false },
      ],
    }),
    200,
  );
  expect((await loadAccounts())?.map((a) => a.role)).toEqual(["reviewer", "reviewer"]);
});

test("a server error on the account list is an error, not an old server", async () => {
  answer("{}", 500);
  await expect(loadAccounts()).rejects.toThrow("500");
});

test("changing own password sends current and new, and reports ok", async () => {
  answer('{"ok":true}', 200);
  expect(await changeOwnPassword("old-secret", "new-secret")).toEqual({ kind: "ok" });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    "/api/auth/password",
    "POST",
    JSON.stringify({ current_password: "old-secret", new_password: "new-secret" }),
  ]);
});

test("a wrong current password is 403, says so plainly and keeps the session signed in", async () => {
  let signedOut = 0;
  const onUnauth = () => {
    signedOut++;
  };
  window.addEventListener(UNAUTH_EVENT, onUnauth);
  answer('{"error":"wrong current password"}', 403);
  const result = await changeOwnPassword("wrong", "new-secret");
  window.removeEventListener(UNAUTH_EVENT, onUnauth);
  expect(result).toEqual({
    kind: "failed",
    message: "The current password is wrong, so it was not changed.",
  });
  expect(signedOut).toBe(0);
  expect(result.kind === "failed" && result.message).not.toMatch(/lane|expired|lapsed/i);
});

test("a server without the own-password route answers 404 and the section hides", async () => {
  answer("{}", 404);
  expect(await changeOwnPassword("old-secret", "new-secret")).toEqual({ kind: "missing" });
});

test("a short new password shows the server's plain reason", async () => {
  answer('{"error":"password must be at least 8 characters"}', 400);
  expect(await changeOwnPassword("old-secret", "short")).toEqual({
    kind: "failed",
    message: "password must be at least 8 characters",
  });
});

test("a password change that cannot reach the server is a plain failure", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch;
  expect(await changeOwnPassword("old-secret", "new-secret")).toEqual({
    kind: "failed",
    message: "Could not reach the server.",
  });
});

test("creating a reviewer posts the name and first password and returns the account", async () => {
  answer(
    '{"account":{"name":"dana","role":"reviewer","disabled":false,"created_at":"2026-12-26T10:00:00Z"}}',
    201,
  );
  expect(await createAccount("dana", "first-secret")).toEqual({
    kind: "ok",
    account: { name: "dana", role: "reviewer", disabled: false, createdAt: "2026-12-26T10:00:00Z" },
  });
  expect([calls[0].url, calls[0].init.method, calls[0].init.body]).toEqual([
    accountsUrl,
    "POST",
    JSON.stringify({ name: "dana", password: "first-secret" }),
  ]);
});

test("a taken name answers 409 and keeps the server's reason, or says it is taken", async () => {
  answer('{"error":"name is taken"}', 409);
  expect(await createAccount("dana", "first-secret")).toEqual({ kind: "failed", message: "name is taken" });
  answer("{}", 409);
  expect(await createAccount("dana", "first-secret")).toEqual({ kind: "failed", message: "That name is taken." });
});

test("a bad account create answers 400 and shows the server's reason", async () => {
  answer('{"error":"password must be at least 8 characters"}', 400);
  expect(await createAccount("dana", "short")).toEqual({
    kind: "failed",
    message: "password must be at least 8 characters",
  });
});

test("disabling a reviewer posts the new state and returns the changed account", async () => {
  answer('{"account":{"name":"dana","role":"reviewer","disabled":true,"created_at":"2026-12-26T10:00:00Z"}}', 200);
  expect(await setAccountDisabled("dana", true)).toEqual({
    kind: "ok",
    account: { name: "dana", role: "reviewer", disabled: true, createdAt: "2026-12-26T10:00:00Z" },
  });
  expect([calls[0].url, calls[0].init.body]).toEqual(["/api/accounts/dana", JSON.stringify({ disabled: true })]);
});

test.each([
  [400, "The admin account cannot be disabled."],
  [404, "That account was not found."],
])("disabling answers %d with a plain message", async (status, message) => {
  answer("{}", status);
  expect(await setAccountDisabled("dana", true)).toEqual({ kind: "failed", message });
});

test("setting a reviewer's new password posts it to the account and reports ok", async () => {
  answer('{"ok":true}', 200);
  expect(await setAccountPassword("dana", "new-secret")).toEqual({ kind: "ok" });
  expect([calls[0].url, calls[0].init.body]).toEqual([
    "/api/accounts/dana/password",
    JSON.stringify({ password: "new-secret" }),
  ]);
});

test.each([
  [400, "Set the admin password under Your password instead."],
  [404, "That account was not found."],
])("setting a reviewer's password answers %d with a plain message", async (status, message) => {
  answer("{}", status);
  expect(await setAccountPassword("dana", "new-secret")).toEqual({ kind: "failed", message });
});

test.each([
  ["a 404", 404, "application/json"],
  ["the app's own page", 200, "text/html"],
])("assignment routes answering %s have no list, so the section hides", async (_name, status, type) => {
  answer("{}", status, type);
  expect(await loadAssignments(finding)).toBeNull();
});

test("reads the assignment list with its history", async () => {
  answer(
    JSON.stringify({
      assignments: [
        { name: "dana", assigned_by: "admin", assigned_at: "2026-12-26T10:00:00Z", removed_by: "", removed_at: null },
        {
          name: "noah",
          assigned_by: "admin",
          assigned_at: "2026-12-25T09:00:00Z",
          removed_by: "admin",
          removed_at: "2026-12-26T11:00:00Z",
        },
      ],
    }),
    200,
  );
  expect(await loadAssignments(finding)).toEqual([
    { name: "dana", assignedBy: "admin", assignedAt: "2026-12-26T10:00:00Z", removedBy: "", removedAt: null },
    {
      name: "noah",
      assignedBy: "admin",
      assignedAt: "2026-12-25T09:00:00Z",
      removedBy: "admin",
      removedAt: "2026-12-26T11:00:00Z",
    },
  ]);
});

const assignedList = JSON.stringify({
  assignments: [
    { name: "dana", assigned_by: "admin", assigned_at: "2026-12-26T10:00:00Z", removed_by: "", removed_at: null },
  ],
});

test("assigning a reviewer posts the name and reads the returned list", async () => {
  answer(assignedList, 200);
  expect(await assignReviewer(finding, "dana")).toEqual({
    kind: "ok",
    assignments: [
      { name: "dana", assignedBy: "admin", assignedAt: "2026-12-26T10:00:00Z", removedBy: "", removedAt: null },
    ],
  });
  expect([calls[0].url, calls[0].init.body]).toEqual([
    "/api/findings/example/acme/export%20idor/assignments",
    JSON.stringify({ name: "dana" }),
  ]);
});

test.each([
  [404, "That account was not found."],
  [409, "That reviewer is disabled."],
  [400, "The admin account cannot be assigned."],
])("assigning answers %d with a plain message", async (status, message) => {
  answer("{}", status);
  expect(await assignReviewer(finding, "dana")).toEqual({ kind: "failed", message });
});

test("taking back posts to the remove route and reads the returned list", async () => {
  answer(assignedList, 200);
  expect((await removeAssignment(finding, "dana")).kind).toBe("ok");
  expect([calls[0].url, calls[0].init.method]).toEqual([
    "/api/findings/example/acme/export%20idor/assignments/dana/remove",
    "POST",
  ]);
});

test("taking back an unassigned reviewer answers 404 with a plain message", async () => {
  answer("{}", 404);
  expect(await removeAssignment(finding, "dana")).toEqual({
    kind: "failed",
    message: "That reviewer is not assigned to this finding.",
  });
});

test("network failures on accounts and assignments are plain", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch;
  const results = await Promise.all([
    createAccount("dana", "first-secret"),
    setAccountDisabled("dana", true),
    setAccountPassword("dana", "new-secret"),
    assignReviewer(finding, "dana"),
    removeAssignment(finding, "dana"),
  ]);
  expect(results.map((r) => (r.kind === "failed" ? r.message : r.kind))).toEqual([
    "Could not reach the server.",
    "Could not reach the server.",
    "Could not reach the server.",
    "Could not reach the server.",
    "Could not reach the server.",
  ]);
});
