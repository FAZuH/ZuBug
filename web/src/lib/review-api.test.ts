import { afterEach, expect, test } from "bun:test";
import { fileUrl, getFiles, getReview } from "./review-api";

const finding = { platform: "demo", handle: "example", slug: "a b" };
const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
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
  expect(await getFiles(finding)).toEqual([
    { path: "x", size: 0, kind: "other", write: false, target: null, outside: false },
  ]);
});
