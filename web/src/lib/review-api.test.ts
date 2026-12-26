import { afterAll, afterEach, beforeAll, expect, test } from "bun:test";
import { reviewerMayRequest } from "./access";
import {
  FINDING_UNASSIGNED_MESSAGE,
  checkFindingAccess,
  describeFileFailure,
  fileUrl,
  getDocument,
  getFiles,
  getQueue,
  getReview,
  isFindingUnavailableError,
  probeFile,
  recordUrl,
  saveBrief,
  saveFile,
} from "./review-api";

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

test("a busy save says nothing was written and to try again in plain words", async () => {
  reply("", 503, {});
  const result = await saveFile(finding, "FORM.md", "a", "old");
  expect(result).toEqual({
    kind: "failed",
    message: "The finding's folder is busy, so nothing was written. Try again in a moment.",
  });
  expect(result.kind === "failed" && result.message).not.toMatch(/lane|expired|lapsed/i);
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
  [503, "nothing was written"],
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

const answers = (...responses: { body: BodyInit; status: number; headers?: Record<string, string> }[]) => {
  const calls: { url: string; init: RequestInit }[] = [];
  let index = 0;
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    const next = responses[Math.min(index++, responses.length - 1)];
    return new Response(next.body, { status: next.status, headers: next.headers ?? {} });
  }) as unknown as typeof fetch;
  return calls;
};

const briefUrl = (path: string) => fileUrl(finding, path);

test("saves comments as the first brief, not committed, and reports that as a normal answer", async () => {
  const calls = answers({
    body: '{"sha256":"new","committed":false,"commit_error":"not in the finding\'s history"}',
    status: 201,
    headers: { "content-type": "application/json" },
  });
  const result = await saveBrief(finding, [{ at: 12, text: "token off screen" }]);
  expect(result).toEqual({
    kind: "saved",
    path: ".scratch/video/feedback/01.md",
    sha: "new",
    committed: false,
    commitError: "not in the finding's history",
  });
  expect([calls.length, calls[0].url, calls[0].init.method]).toEqual([
    1,
    briefUrl(".scratch/video/feedback/01.md"),
    "PUT",
  ]);
  expect(new Headers(calls[0].init.headers).get("if-none-match")).toBe("*");
  expect(calls[0].init.body).toBe("# Video feedback\n\n- 0:12 — token off screen\n");
});

test("a taken round is skipped for the next one with the same comments", async () => {
  const calls = answers(
    { body: '{"sha256":"first"}', status: 412 },
    { body: '{"sha256":"second","committed":true}', status: 201 },
  );
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect(result).toEqual({
    kind: "saved",
    path: ".scratch/video/feedback/02.md",
    sha: "second",
    committed: true,
    commitError: "",
  });
  expect(calls.map((call) => new URL(call.url, "http://zb.test").searchParams.get("path"))).toEqual([
    ".scratch/video/feedback/01.md",
    ".scratch/video/feedback/02.md",
  ]);
  expect(calls[1].init.body).toBe(calls[0].init.body);
});

test("a failure after a taken round does not try a later number", async () => {
  const calls = answers({ body: '{"sha256":"first"}', status: 412 }, { body: "{}", status: 503 });
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect([result.kind, calls.length]).toEqual(["failed", 2]);
  expect(result.kind === "failed" && result.message).toContain("busy");
});

test("when all 99 numbers are taken the save stops there", async () => {
  const calls = answers(...Array.from({ length: 99 }, () => ({ body: '{"sha256":"taken"}', status: 412 })));
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect([result, calls.length]).toEqual([
    { kind: "failed", message: "Every feedback brief number, 01 to 99, is taken." },
    99,
  ]);
  expect(new URL(calls[98].url, "http://zb.test").searchParams.get("path")).toBe(".scratch/video/feedback/99.md");
});

test("there is nothing to save without a comment", async () => {
  let asked = false;
  globalThis.fetch = (async () => {
    asked = true;
    return new Response("{}");
  }) as unknown as typeof fetch;
  const result = await saveBrief(finding, []);
  expect([result.kind, asked]).toEqual(["failed", false]);
  expect(result.kind === "failed" && result.message).toContain("no comments");
});

test.each([
  [401, "Log in"],
  [403, "allow"],
  [404, "not found"],
  [405, "cannot save"],
  [409, "folder"],
  [413, "too large"],
  [422, "UTF-8"],
  [500, "500"],
])("a brief save status %d is a plain failure", async (status, words) => {
  answers({ body: "", status });
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect(result.kind === "failed" && result.message).toContain(words);
});

test("a new brief on a server before the create route says the server is older, not to reload", async () => {
  answers({ body: "", status: 428 });
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect(result).toEqual({
    kind: "failed",
    message: "This server cannot save a feedback brief. It may be older than this page; update it, then save again.",
  });
});

test("a brief save without the new version is a failure, not a save", async () => {
  answers({ body: "<html>", status: 201, headers: { "content-type": "text/html" } });
  expect((await saveBrief(finding, [{ at: 5, text: "zoom in" }])).kind).toBe("failed");
});

test("a brief save that cannot reach the server is a failure", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("fetch failed");
  }) as unknown as typeof fetch;
  const result = await saveBrief(finding, [{ at: 5, text: "zoom in" }]);
  expect([result.kind, result.kind === "failed" && result.message]).toEqual(["failed", "Couldn't reach the server."]);
});

const recordCall = (status: number) => {
  const calls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    calls.push(url);
    return new Response("{}", { status, headers: { "content-type": "application/json" } });
  }) as unknown as typeof fetch;
  return calls;
};

test("a reviewer's missing finding is reported as unassigned, not a deleted file", async () => {
  const calls = recordCall(404);
  const result = await describeFileFailure(finding, "FORM.md is not on the server any more.", true);
  expect(result).toEqual({ message: FINDING_UNASSIGNED_MESSAGE, findingUnassigned: true });
  expect(result.message).not.toContain("on the server");
  expect(calls).toEqual([recordUrl(finding)]);
  expect(reviewerMayRequest("GET", calls[0])).toBe(true);
});

test.each([403, 404])("a reviewer finding answered %d is unassigned", async (status) => {
  recordCall(status);
  expect(await checkFindingAccess(finding)).toBe("unassigned");
  expect(await describeFileFailure(finding, "The file was not found on the server.", true)).toEqual({
    message: FINDING_UNASSIGNED_MESSAGE,
    findingUnassigned: true,
  });
});

test("a deleted file on a finding the reviewer still has keeps its file message", async () => {
  recordCall(200);
  expect(await describeFileFailure(finding, "FORM.md is not on the server any more.", true)).toEqual({
    message: "FORM.md is not on the server any more.",
    findingUnassigned: false,
  });
});

test("an admin failure and an unknown server answer do not probe or claim the finding is unassigned", async () => {
  const calls = recordCall(404);
  expect(await describeFileFailure(finding, "The file was not found on the server.", false)).toEqual({
    message: "The file was not found on the server.",
    findingUnassigned: false,
  });
  expect(calls).toEqual([]);

  recordCall(500);
  expect(await checkFindingAccess(finding)).toBe("unknown");
  expect(await describeFileFailure(finding, "The file was not found on the server.", true)).toEqual({
    message: "The file was not found on the server.",
    findingUnassigned: false,
  });
});

test("a finding record load error is unassigned only for 403/404", () => {
  expect(isFindingUnavailableError("404 /api/findings/demo/example/x: not found")).toBe(true);
  expect(isFindingUnavailableError("403 /api/findings/demo/example/x: forbidden")).toBe(true);
  expect(isFindingUnavailableError("Error: 404 /api/findings/demo/example/x: not found")).toBe(true);
  expect(isFindingUnavailableError("Error: 403 /api/findings/demo/example/x: forbidden")).toBe(true);
  expect(isFindingUnavailableError("Error: 500 /api/findings/demo/example/x: failed")).toBe(false);
  expect(isFindingUnavailableError("500 /api/findings/demo/example/x: failed")).toBe(false);
  expect(isFindingUnavailableError("TypeError: network down")).toBe(false);
});
