import { afterAll, afterEach, beforeAll, expect, test } from "bun:test";

import { reviewerMayRequest } from "./access";
import { postJSON } from "./api";
import { changeOwnPassword } from "./accounts-api";
import { findingsParams } from "./filters";
import {
  fileUrl,
  filesUrl,
  getDocument,
  getFileText,
  getFiles,
  getQueue,
  getReview,
  recordUrl,
  saveFile,
} from "./review-api";

const finding = { platform: "example", handle: "acme", slug: "export-idor" };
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

const seen: { method: string; url: string }[] = [];

function fakeServer() {
  seen.length = 0;
  globalThis.fetch = (async (url: string, init: RequestInit = {}) => {
    seen.push({ method: init.method ?? "GET", url });
    const parsed = new URL(url, "http://zb.invalid");
    const path = parsed.pathname;
    if (path === "/api/files/finding/example/acme/export-idor") {
      const file = parsed.searchParams.get("path");
      if (file === "FORM.md" || file === "NOTES.md") {
        return new Response("---\ntitle: x\n---\nbody", {
          status: 200,
          headers: { "content-type": "text/plain", etag: '"sha-old"' },
        });
      }
      return Response.json({
        files: [
          { path: "FORM.md", size: 10, kind: "text", write: true },
          { path: "NOTES.md", size: 10, kind: "text", write: true },
        ],
      });
    }
    if (path === "/api/files/finding/example/acme/export-idor?path=FORM.md") {
      return new Response("x", { status: 200, headers: { etag: '"sha-old"' } });
    }
    if (path.endsWith("/review")) return Response.json({ verdicts: [], checks: [] });
    if (path === "/api/findings/example/acme/export-idor") {
      return Response.json({
        id: "42",
        platform: "example",
        handle: "acme",
        slug: "export-idor",
        title: "Export IDOR",
        state: "reportable",
      });
    }
    if (path === "/api/findings") {
      return Response.json({
        total: 1,
        findings: [{ platform: "example", handle: "acme", slug: "export-idor" }],
      });
    }
    if (init.method === "PUT") return Response.json({ sha256: "sha-new", committed: true });
    if (path === "/api/auth/password") return Response.json({ ok: true });
    if (path === "/api/auth/logout") return Response.json({ ok: true });
    return new Response("{}", { status: 404, headers: { "content-type": "application/json" } });
  }) as unknown as typeof fetch;
}

test("every request the reviewer pages' API code makes is allowed for a reviewer", async () => {
  fakeServer();
  const findingsQuery = findingsParams(
    { state: "reportable", severity: "", program: "" },
    1,
  );
  await getReview(finding);
  await getFiles(finding);
  await getFileText(finding, "FORM.md");
  await getDocument(finding, "NOTES.md");
  await getQueue();
  await saveFile(finding, "FORM.md", "x", "sha-old");
  await changeOwnPassword("old", "new");
  await postJSON("/api/auth/logout", {});
  seen.push({ method: "GET", url: recordUrl(finding) });
  seen.push({ method: "GET", url: "/api/findings?" + findingsQuery.toString() });
  seen.push({ method: "GET", url: filesUrl(finding) });
  seen.push({ method: "GET", url: fileUrl(finding, "NOTES.md") });

  const refused = seen.filter((r) => !reviewerMayRequest(r.method, r.url));
  expect(refused).toEqual([]);
  expect(seen.length).toBeGreaterThan(8);
});

test("a refused route added to a reviewer flow is caught by the allowlist", () => {
  const requests = [
    { method: "GET", url: recordUrl(finding) },
    { method: "GET", url: "/api/overview" },
  ];
  const refused = requests.filter((r) => !reviewerMayRequest(r.method, r.url));
  expect(refused).toEqual([{ method: "GET", url: "/api/overview" }]);
});
