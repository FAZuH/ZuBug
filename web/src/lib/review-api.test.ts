import { afterAll, afterEach, beforeAll, expect, test } from "bun:test";
import { fileUrl, getDocument, getFiles, getQueue, getReview, probeFile, saveFile } from "./review-api";

const finding = { platform: "demo", handle: "example", slug: "a b" };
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
const answer = (body: string, status: number, type: string) => {
  globalThis.fetch = (async () => new Response(body, { status, headers: { "content-type": type } })) as unknown as typeof fetch;
};

test("encodes the file path as one query value", () => {
  expect(fileUrl(finding, "evidence/a&b #1.txt")).toBe(
    "/api/files/finding/demo/example/a%20b?path=evidence%2Fa%26b%20%231.txt",
  );
});

test.each([
  ["404", 404, "application/json"],
  ["the app's own page", 200, "text/html"],
])("a server that answers with %s has no files and no review", async (_name, status, type) => {
  answer("{}", status, type);
  expect([await getFiles(finding), await getReview(finding)]).toEqual([null, null]);
});

test("a server error is an error, not an old server", async () => {
  answer("{}", 500, "application/json");
  await expect(getReview(finding)).rejects.toThrow("500");
});

test("reads a file list with fields missing", async () => {
  answer('{"files":[{"path":"x","kind":"exe"},null]}', 200, "application/json");
  expect(await getFiles(finding)).toEqual({
    files: [{ path: "x", size: 0, kind: "other", write: false, target: null, outside: false }],
    evidenceZip: null,
  });
});

test("reads the evidence zip state, and hides it when the server has no such field", async () => {
  answer('{"files":[],"evidence_zip":{"path":".scratch/a b-evidence.zip","stale":true}}', 200, "application/json");
  expect((await getFiles(finding))?.evidenceZip).toEqual({ path: ".scratch/a b-evidence.zip", stale: true });

  answer('{"files":[],"evidence_zip":null}', 200, "application/json");
  expect((await getFiles(finding))?.evidenceZip).toBeNull();

  answer('{"files":[]}', 200, "application/json");
  expect((await getFiles(finding))?.evidenceZip).toBeNull();
});

const reply = (body: BodyInit, status: number, headers: Record<string, string>) => {
  const calls: RequestInit[] = [];
  globalThis.fetch = (async (_url: string, init: RequestInit) => {
    calls.push(init);
    return new Response(body, { status, headers });
  }) as unknown as typeof fetch;
  return calls;
};

test("reads a document with its byte-order mark, line endings and version", async () => {
  reply(new Uint8Array([0xef, 0xbb, 0xbf, 0x61, 0x0d, 0x0a]), 200, { etag: '"abc"' });
  expect(await getDocument(finding, "FORM.md")).toEqual({ raw: "\uFEFFa\r\n", sha: "abc" });
});

test("a document that is not UTF-8 is not opened for editing", async () => {
  reply(new Uint8Array([0xff, 0xfe]), 200, { etag: '"abc"' });
  await expect(getDocument(finding, "x.txt")).rejects.toThrow();
});

test("a document without a version cannot be saved, so it is not opened", async () => {
  reply("a", 200, {});
  await expect(getDocument(finding, "x.txt")).rejects.toThrow("version");
});

test("saves the text as given, against the version it was read at", async () => {
  const calls = reply('{"sha256":"new","committed":true}', 200, { "content-type": "application/json" });
  const result = await saveFile(finding, "FORM.md", "\uFEFFa\r\n", "old");
  expect([result, calls[0].method, calls[0].body, new Headers(calls[0].headers).get("if-match")]).toEqual([
    { kind: "saved", sha: "new", committed: true, commitError: "" },
    "PUT",
    "\uFEFFa\r\n",
    '"old"',
  ]);
});

test("reports a save that was not committed", async () => {
  reply('{"sha256":"new","committed":false,"commit_error":"index locked"}', 200, { "content-type": "application/json" });
  expect(await saveFile(finding, "FORM.md", "a", "old")).toEqual({
    kind: "saved",
    sha: "new",
    committed: false,
    commitError: "index locked",
  });
});

test("reports a file that changed on the server", async () => {
  reply('{"error":"changed","sha256":"theirs"}', 412, { "content-type": "application/json" });
  expect(await saveFile(finding, "FORM.md", "a", "old")).toEqual({ kind: "changed" });
});

test.each([
  [401, "Log in"],
  [403, "not allowed"],
  [404, "not found"],
  [405, "cannot save"],
  [409, "original file"],
  [413, "too large"],
  [422, "UTF-8"],
  [428, "version"],
  [500, "500"],
])("status %d is a plain failure", async (status, words) => {
  reply("", status, {});
  const result = await saveFile(finding, "FORM.md", "a", "old");
  expect(result.kind === "failed" && result.message).toContain(words);
});

test("a success without the new version is a failure, not a save", async () => {
  reply("<html>", 200, { "content-type": "text/html" });
  expect((await saveFile(finding, "FORM.md", "a", "old")).kind).toBe("failed");
});

test("an unreachable server is a failure", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch;
  expect((await saveFile(finding, "FORM.md", "a", "old")).kind).toBe("failed");
});

const row = (n: number) => ({ platform: "demo", handle: "example", slug: "f" + n });

test("the queue is read past the server's page size", async () => {
  const all = Array.from({ length: 5001 }, (_, n) => row(n));
  globalThis.fetch = (async (url: string) => {
    const q = new URL(url, "http://zb.test").searchParams;
    const offset = Number(q.get("offset") ?? 0);
    const limit = Math.min(Number(q.get("limit") ?? 500), 5000);
    return Response.json({ total: all.length, findings: all.slice(offset, offset + limit) });
  }) as unknown as typeof fetch;
  const queue = await getQueue();
  expect([queue?.length, queue?.[5000]?.slug]).toEqual([5001, "f5000"]);
});

test("a server without the findings list has no queue, not an empty one", async () => {
  answer("{}", 404, "application/json");
  expect(await getQueue()).toBeNull();
});

test("a file probe that cannot reach the server does not reject", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("network down");
  }) as unknown as typeof fetch;
  expect(await probeFile("/api/files/finding/demo/example/a?path=x.png")).toBeUndefined();
});
