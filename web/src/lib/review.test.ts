import { describe, expect, test } from "bun:test";
import {
  reviewPath,
  fileGroups,
  openTarget,
  parseForm,
  queuePosition,
  safeHref,
  shownDocument,
  splitChecks,
  verdictTone,
  videoFiles,
  viewerKind,
  type ReviewFile,
} from "./review";
import { parseRoute } from "./router";

const file = (path: string, over: Partial<ReviewFile> = {}): ReviewFile => ({
  path,
  size: 12,
  kind: "text",
  write: false,
  target: null,
  outside: false,
  ...over,
});

const FORM = [
  "---",
  "# Platform form fields. Never pasted.",
  "platform: hackerone",
  'title: "Invite link: any member reads private notes"',
  "severity: high; 7.5 (CVSS 3.1 AV:N/AC:L)",
  "---",
  "",
  "## Summary",
  "",
  "A second account reads the note.",
  "",
].join("\n");

describe("parseForm", () => {
  test.each([
    ["LF", FORM],
    ["CRLF", FORM.split("\n").join("\r\n")],
    ["BOM and CRLF", "\uFEFF" + FORM.split("\n").join("\r\n")],
  ] as [string, string][])("reads fields and body with %s", (_name, text) => {
    expect(parseForm(text)).toEqual({
      frontMatter: "present",
      fields: [
        { key: "platform", value: "hackerone" },
        { key: "title", value: "Invite link: any member reads private notes" },
        { key: "severity", value: "high; 7.5 (CVSS 3.1 AV:N/AC:L)" },
      ],
      body: "## Summary\n\nA second account reads the note.\n",
    });
  });

  test("takes the whole text as body without front matter", () => {
    expect(parseForm("## Summary\r\nx")).toEqual({ frontMatter: "missing", fields: [], body: "## Summary\nx" });
  });

  test("gives no body to copy when front matter is not closed", () => {
    expect(parseForm("---\ntitle: x\n## Summary")).toEqual({ frontMatter: "unclosed", fields: [], body: "" });
  });

  test("keeps the last value of a repeated key", () => {
    expect(parseForm("---\nasset: a.example.com\nasset: b.example.com\n---\n").fields).toEqual([
      { key: "asset", value: "b.example.com" },
    ]);
  });

  test("keeps a --- rule inside the body", () => {
    expect(parseForm("---\ncwe: CWE-1\n---\none\n---\ntwo").body).toBe("one\n---\ntwo");
  });
});

describe("safeHref", () => {
  test.each([
    ["https://example.com/a?b=1", "https://example.com/a?b=1"],
    ["HTTP://Example.com", "http://example.com/"],
    ["mailto:team@example.com", "mailto:team@example.com"],
    ["https://bank.example.com@evil.example.net/", "https://bank.example.com@evil.example.net/"],
    ["https://exаmple.com/", "https://xn--exmple-4nf.com/"],
  ])("allows %s and shows where it really goes", (href, shown) => {
    expect(safeHref(href)).toBe(shown);
  });

  test.each([
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "java\tscript:alert(1)",
    " javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:x",
    "file:///etc/passwd",
    "//evil.example.net/x",
    "/api/settings/mcp-token",
    "evidence/repro.py",
    "#top",
    "",
  ])("refuses %j", (href) => {
    expect(safeHref(href)).toBeNull();
  });
});

describe("files", () => {
  test("lists attachments apart from the rest, each sorted by path", () => {
    const groups = fileGroups([file("NOTES.md"), file("attachments/b"), file("FORM.md"), file("attachments/a")]);
    expect(groups.attachments.map((f) => f.path)).toEqual(["attachments/a", "attachments/b"]);
    expect(groups.files.map((f) => f.path)).toEqual(["FORM.md", "NOTES.md"]);
  });

  test("opens the target of a link", () => {
    const link = file("attachments/repro.py", { target: "evidence/repro.py" });
    const target = file("evidence/repro.py", { size: 640 });
    expect(openTarget(link, [link, target])).toEqual(target);
  });

  test("opens a target that the list does not have under the target path", () => {
    const link = file("attachments/x.zip", { kind: "other", target: ".scratch/x.zip", size: 9 });
    expect(openTarget(link, [link])).toEqual({ ...link, path: ".scratch/x.zip", target: null });
  });

  test("never opens a link that leaves the finding", () => {
    const link = file("attachments/key", { outside: true, target: "evidence/a.txt" });
    expect(openTarget(link, [link, file("evidence/a.txt")])).toBeNull();
  });

  test("plays POC.mp4 first, then the final cut, and skips an outside link", () => {
    const files = [
      file(".scratch/video/final.mp4", { kind: "video" }),
      file("POC.mp4", { kind: "video" }),
      file("evidence/other.mp4", { kind: "video" }),
    ];
    expect(videoFiles(files).map((f) => f.path)).toEqual(["POC.mp4", ".scratch/video/final.mp4"]);
    expect(videoFiles([file("POC.mp4", { kind: "video", outside: true })])).toEqual([]);
  });

  test.each([
    ["FORM.md", "text", "markdown"],
    ["evidence/page.html", "text", "source"],
    ["evidence/logo.svg", "image", "download"],
    ["evidence/shot.PNG", "image", "image"],
    ["POC.mp4", "video", "video"],
    ["x.zip", "other", "download"],
  ] as const)("shows %s (%s) as %s", (path, kind, expected) => {
    expect(viewerKind(file(path, { kind }))).toBe(expected);
  });

  test("does not load text over 1 MiB into the page", () => {
    expect(viewerKind(file("evidence/big.log", { size: 1024 * 1024 + 1 }))).toBe("download");
  });
});

describe("queuePosition", () => {
  const queue = ["a", "b", "c"].map((slug) => ({ platform: "p", handle: "h", slug }));

  test("finds the neighbours", () => {
    expect(queuePosition(queue, queue[1])).toEqual({ index: 1, total: 3, previous: queue[0], next: queue[2] });
  });

  test("has no previous on the first", () => {
    expect(queuePosition(queue, queue[0]).previous).toBeNull();
  });

  test("offers the first finding when this one is not in the queue", () => {
    expect(queuePosition(queue, { platform: "p", handle: "h", slug: "z" })).toEqual({
      index: -1,
      total: 3,
      previous: null,
      next: queue[0],
    });
  });
});

test.each([
  ["PASS", "good"],
  ["ready", "good"],
  ["REWORK", "bad"],
  ["UNKNOWN", "plain"],
] as const)("verdict %s is %s", (result, tone) => {
  expect(verdictTone(result)).toBe(tone);
});

test("the review route is apart from the finding route", () => {
  expect(parseRoute("/findings/p/h/s/review").name).toBe("findingReview");
  expect(parseRoute("/findings/p/h/review").name).toBe("findingDetail");
  expect(reviewPath("p", "h", "a b")).toBe("/findings/p/h/a%20b/review");
});

describe("splitChecks", () => {
  const item = (code: string, level: string) => ({ code, level, message: code });

  test("counts only what is not explained", () => {
    expect(splitChecks([item("B5", "unjustified"), item("B21", "justified")])).toEqual({
      failed: [],
      evidence: [],
      warnings: [item("B5", "unjustified")],
      explained: [item("B21", "justified")],
    });
  });

  test("sets an evidence warning apart so the page can show each one on its own", () => {
    const changed = { code: "EVIDENCE", level: "warning", message: "evidence changed since the PoC receipt: .scratch/evidence/run.txt" };
    const missing = { code: "EVIDENCE", level: "warning", message: "evidence missing since the PoC receipt: .scratch/evidence/gone.txt" };
    const other = item("B5", "unjustified");
    expect(splitChecks([changed, other, missing])).toEqual({
      failed: [],
      evidence: [changed, missing],
      warnings: [other],
      explained: [],
    });
  });

  test("keeps a check that could not run apart from warnings", () => {
    expect(splitChecks([item("CHECK", "error")])).toEqual({
      failed: [item("CHECK", "error")],
      evidence: [],
      warnings: [],
      explained: [],
    });
  });

  test("warns about a level it does not know", () => {
    const unknown = item("B9", "new-level");
    expect(splitChecks([unknown])).toEqual({
      failed: [],
      evidence: [],
      warnings: [unknown],
      explained: [],
    });
  });
});

const MIB = 1024 * 1024;

test.each([
  ["a text file up to 1 MiB", [file("FORM.md", { size: MIB })], "text"],
  ["one over 1 MiB", [file("FORM.md", { size: MIB + 1 })], "download"],
  ["one that is not text", [file("FORM.md", { kind: "other" })], "download"],
  ["a link to a huge file", [file("FORM.md", { target: "big.md" }), file("big.md", { size: MIB + 1 })], "download"],
  ["a link out of the finding", [file("FORM.md", { outside: true })], "absent"],
  ["no such file", [file("NOTES.md")], "absent"],
])("FORM.md shown in the page: %s", (_name, files, kind) => {
  expect(shownDocument(files, "FORM.md").kind).toBe(kind as "text");
});
