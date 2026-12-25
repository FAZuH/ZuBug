import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import {
  evidenceZipUrl,
  parseEvidenceZip,
  rebuiltMessage,
  rebuildEvidenceZip,
  zipStatus,
} from "./evidence-zip";
import { UNAUTH_EVENT } from "./api";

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

const answer = (body: string, status: number, headers: Record<string, string> = {}) => {
  const calls: { url: string; init: RequestInit }[] = [];
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(body, { status, headers: { "content-type": "application/json", ...headers } });
  }) as unknown as typeof fetch;
  return calls;
};

describe("parseEvidenceZip", () => {
  test("reads the path and whether it is stale", () => {
    expect(parseEvidenceZip({ path: ".scratch/a-evidence.zip", stale: true })).toEqual({
      path: ".scratch/a-evidence.zip",
      stale: true,
    });
    expect(parseEvidenceZip({ path: ".scratch/a-evidence.zip", stale: false })).toEqual({
      path: ".scratch/a-evidence.zip",
      stale: false,
    });
  });

  test.each([
    ["missing", undefined],
    ["null", null],
    ["no path", { stale: true }],
    ["empty path", { path: "", stale: true }],
    ["no stale", { path: ".scratch/a-evidence.zip" }],
    ["stale not a bool", { path: ".scratch/a-evidence.zip", stale: "yes" }],
    ["an array", []],
  ])("is null for %s", (_name, value) => {
    expect(parseEvidenceZip(value)).toBeNull();
  });
});

test("the rebuild posts to the finding's evidence zip route on this origin", async () => {
  const calls = answer('{"path":".scratch/a b-evidence.zip","size":123,"sha256":"abc"}', 200);
  const result = await rebuildEvidenceZip(finding);
  expect(result).toEqual({ kind: "rebuilt", path: ".scratch/a b-evidence.zip", size: 123, sha256: "abc" });
  expect(evidenceZipUrl(finding)).toBe("/api/findings/demo/example/a%20b/evidence-zip");
  expect(calls[0].url).toBe("/api/findings/demo/example/a%20b/evidence-zip");
  expect(calls[0].init.method).toBe("POST");
  expect(calls[0].init.credentials).toBe("same-origin");
});

test.each([
  [401, "logged out"],
  [403, "reload the page"],
  [404, "evidence folder"],
  [405, "older"],
  [409, "link is in the way"],
  [413, "over 256 mib"],
  [500, "could not be built"],
  [503, "busy"],
  [418, "418"],
])("status %d gives plain words", async (status, words) => {
  answer("", status);
  const result = await rebuildEvidenceZip(finding);
  expect(result.kind).toBe("failed");
  expect(result.kind === "failed" && result.message.toLowerCase()).toContain(words);
});

test("a 401 flags the logged-out event", async () => {
  answer("", 401);
  let heard = false;
  const listener = () => (heard = true);
  globalThis.window.addEventListener(UNAUTH_EVENT, listener);
  await rebuildEvidenceZip(finding);
  globalThis.window.removeEventListener(UNAUTH_EVENT, listener);
  expect(heard).toBe(true);
});

test("a success without the zip details is a failure, not a rebuild", async () => {
  for (const body of ["", "<html>", '{"path":"x"}', '{"path":"x","size":1}', '{"path":"x","size":1,"sha256":2}']) {
    answer(body, 200, body.startsWith("{") ? {} : { "content-type": "text/html" });
    const result = await rebuildEvidenceZip(finding);
    expect(result.kind).toBe("failed");
  }
});

test("an unreachable server is a failure", async () => {
  globalThis.fetch = (async () => {
    throw new TypeError("network down");
  }) as unknown as typeof fetch;
  expect(await rebuildEvidenceZip(finding)).toEqual({ kind: "failed", message: "Couldn't reach the server." });
});

test("the status and result lines say whether the zip is current", () => {
  expect(zipStatus(true)).toBe("The evidence zip is out of date.");
  expect(zipStatus(false)).toBe("The evidence zip is up to date.");
  expect(rebuiltMessage(1536)).toBe("Evidence zip rebuilt (1.5 KB).");
});
