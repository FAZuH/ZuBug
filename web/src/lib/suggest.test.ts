import { describe, expect, test } from "bun:test";

import type { Ask, AskMeta } from "./ask";
import type { ReviewFile } from "./review";
import {
  ALREADY_APPLIED_TEXT,
  FILE_CHANGED_TEXT,
  NO_LONGER_FITS_TEXT,
  UNSAFE_TEXT,
  acceptSuggestion,
  applySuggestedEdits,
  assistantReadable,
  editStatus,
  fileChanged,
  hasUnsafeText,
  parseSuggestion,
  showText,
  suggestionApplied,
  writableFile,
  type SuggestedEdit,
} from "./suggest";

const FINDING = "example/example-program/app-example-test";
const SHA = "a".repeat(64);
const NEXT_SHA = "b".repeat(64);
const ASSISTANT = "review-assistant-one";

const FILES: ReviewFile[] = [
  { path: "FORM.md", size: 120, kind: "text", write: true, target: null, outside: false },
  { path: "NOTES.md", size: 80, kind: "text", write: true, target: null, outside: false },
  { path: "attachments/foo.md", size: 20, kind: "text", write: false, target: ".scratch/foo.md", outside: false },
  { path: ".scratch/foo.md", size: 20, kind: "text", write: false, target: null, outside: false },
  { path: "evidence/run.sh", size: 20, kind: "text", write: false, target: null, outside: false },
  { path: "attachments/big.md", size: 2 * 1024 * 1024, kind: "text", write: true, target: null, outside: false },
];

function ask(meta: Partial<AskMeta> = {}): Pick<Ask, "meta"> {
  return {
    meta: {
      v: 1,
      finding: FINDING,
      path: "FORM.md",
      sha: SHA,
      edit: true,
      ...meta,
    },
  };
}

function replyBlock(body: unknown): string {
  return "Here is a suggestion.\n\n```zb-suggest\n" + JSON.stringify(body) + "\n```\n\nRead it first.";
}

const VALID = {
  v: 1,
  path: "FORM.md",
  edits: [{ old: "The summary is weak.", new: "The summary names the route.", why: "One line." }],
};

const EDIT: SuggestedEdit = { old: "alpha", new: "beta", why: "clearer" };

describe("parseSuggestion", () => {
  test("parses one zb-suggest block in the reply", () => {
    expect(parseSuggestion(replyBlock(VALID))).toEqual({
      path: "FORM.md",
      edits: [{ old: "The summary is weak.", new: "The summary names the route.", why: "One line." }],
    });
  });

  test("parses CRLF replies and the real assistant shape", () => {
    const text =
      "One-sentence summary suggestion for `FORM.md`:\r\n\r\n```zb-suggest\r\n" +
      '{"v":1,"path":"FORM.md","edits":[{"old":"Old sentence.","new":"New sentence.","why":"One line."}]}\r\n' +
      "```\r\n\r\nThe `old` text is current.";
    expect(parseSuggestion(text)).toEqual({
      path: "FORM.md",
      edits: [{ old: "Old sentence.", new: "New sentence.", why: "One line." }],
    });
  });

  test.each([
    ["no block", "Just an answer with no suggestion."],
    ["a json# fence", "```json#suggest@1\n" + JSON.stringify(VALID) + "\n```"],
    ["broken json", "```zb-suggest\n{nope}\n```"],
    ["a wrong version", replyBlock({ ...VALID, v: 2 })],
    ["no path", replyBlock({ v: 1, edits: VALID.edits })],
    ["no edits", replyBlock({ ...VALID, edits: [] })],
    ["an edit with no old text", replyBlock({ ...VALID, edits: [{ old: "", new: "x", why: "y" }] })],
    ["an edit without new text", replyBlock({ ...VALID, edits: [{ old: "x", why: "y" }] })],
    ["a numeric reason", replyBlock({ ...VALID, edits: [{ old: "x", new: "y", why: 1 }] })],
    ["two blocks", replyBlock(VALID) + "\n\n" + replyBlock(VALID)],
    [
      "an example inside an outer fence",
      "Format example:\n\n````text\n```zb-suggest\n" + JSON.stringify(VALID) + "\n```\n````\n\nDone.",
    ],
  ])("refuses %s", (_name, text) => {
    expect(parseSuggestion(text)).toBeNull();
  });

  test("parses a real block after another code fence", () => {
    const text = "Example:\n\n```text\nnot a suggestion\n```\n\n" + replyBlock(VALID);

    expect(parseSuggestion(text)).toEqual({ path: "FORM.md", edits: VALID.edits });
  });
});

describe("acceptSuggestion", () => {
  test("accepts a block when edit is true, path matches, file is writable and author is an assistant", () => {
    const accepted = acceptSuggestion(replyBlock(VALID), ask(), ASSISTANT, FILES);

    expect(accepted).toEqual({
      prose: "Here is a suggestion.\n\nRead it first.",
      path: "FORM.md",
      edits: VALID.edits,
    });
  });

  test("refuses when the ask did not request an edit", () => {
    expect(acceptSuggestion(replyBlock(VALID), ask({ edit: false }), ASSISTANT, FILES)).toBeNull();
  });

  test("refuses a block for another path than the ask", () => {
    const block = replyBlock({ ...VALID, path: "NOTES.md" });
    expect(acceptSuggestion(block, ask(), ASSISTANT, FILES)).toBeNull();
  });

  test("refuses when the ask has no path", () => {
    expect(acceptSuggestion(replyBlock(VALID), ask({ path: undefined, sha: undefined }), ASSISTANT, FILES)).toBeNull();
  });

  test("refuses when the file is not writable", () => {
    expect(acceptSuggestion(replyBlock(VALID), ask(), ASSISTANT, FILES.filter((f) => f.path !== "FORM.md"))).toBeNull();
    const readonly = FILES.map((f) => (f.path === "FORM.md" ? { ...f, write: false } : f));
    expect(acceptSuggestion(replyBlock(VALID), ask(), ASSISTANT, readonly)).toBeNull();
  });

  test.each([
    ["the operator", "you"],
    ["a hunter", "hunter-one"],
    ["a look-alike", "review-lookalike"],
    ["an assistant without the dash", "review-assistant"],
    ["an empty author", ""],
  ])("refuses a reply from %s", (_name, author) => {
    expect(acceptSuggestion(replyBlock(VALID), ask(), author, FILES)).toBeNull();
  });
});

describe("writable and readable files", () => {
  test.each([
    ["FORM.md", true],
    ["NOTES.md", true],
    [".scratch/foo.md", true],
    [".scratch/video/review/01/REVIEW.md", true],
    ["attachments/foo.md", false],
    ["evidence/run.sh", false],
    ["POC.mp4", false],
    [".scratch/foo.txt", false],
    [".scratch/.git/HEAD.md", false],
    [".scratch", false],
  ])("%s is readable by the assistant: %s", (path, readable) => {
    expect(assistantReadable(path)).toBe(readable);
  });

  test.each([
    ["FORM.md", true],
    ["NOTES.md", true],
    ["attachments/foo.md", false],
    [".scratch/foo.md", false],
    ["attachments/big.md", false],
    ["missing.md", false],
  ])("%s is writable: %s", (path, writable) => {
    expect(writableFile(FILES, path)).toBe(writable);
  });

  test("nothing is writable without a file listing", () => {
    expect(writableFile(null, "FORM.md")).toBe(false);
  });
});

describe("safety and fit", () => {
  test.each([
    ["NUL", "a\u0000b"],
    ["escape", "a\u001bb"],
    ["carriage return", "a\rb"],
    ["bidi override", "a\u202eb"],
    ["bidi isolate", "a\u2066b"],
    ["zero-width space", "a\u200bb"],
    ["byte-order mark", "a\ufeffb"],
    ["soft hyphen", "a\u00adb"],
  ])("rejects %s", (_name, text) => {
    expect(hasUnsafeText(text)).toBe(true);
  });

  test("allows tabs and newlines", () => {
    expect(hasUnsafeText("line one\n\tline two")).toBe(false);
  });

  test("escapes unsafe characters for display", () => {
    expect(showText("a\u202eb\u200b")).toBe("a\\u202Eb\\u200B");
  });

  test("a fitting edit can be accepted", () => {
    expect(editStatus("one alpha two", EDIT)).toMatchObject({ fit: "fits", unsafe: false, canAccept: true, applied: false });
  });

  test("old text missing does not fit", () => {
    expect(editStatus("one gamma two", EDIT)).toMatchObject({ fit: "missing", applied: false, canAccept: false });
  });

  test("a replacement whose old text is gone and new text is present is already applied", () => {
    expect(editStatus("one beta two", EDIT)).toMatchObject({ fit: "missing", applied: true, canAccept: false });
  });

  test("a deletion whose old text is gone is already applied", () => {
    expect(editStatus("one two", { old: "alpha", new: "", why: "" })).toMatchObject({ applied: true, canAccept: false });
  });

  test("a deletion whose old text is still present still fits", () => {
    expect(editStatus("one alpha two", { old: "alpha", new: "", why: "" })).toMatchObject({
      fit: "fits",
      applied: false,
      canAccept: true,
    });
  });

  test("an insertion is not applied while its old text is present", () => {
    expect(editStatus("line one\nline two", { old: "line one", new: "line one\nline new", why: "" })).toMatchObject({
      fit: "fits",
      applied: false,
      canAccept: true,
    });
  });

  test("an insertion never counts as applied because its new text keeps the old text", () => {
    expect(editStatus("line one\nline new\nline two", { old: "line one", new: "line one\nline new", why: "" })).toMatchObject({
      applied: false,
    });
  });

  test("a replacement keeping part of the old text is applied once the full old text is gone", () => {
    expect(editStatus("one alpha gamma", { old: "alpha beta", new: "alpha", why: "" })).toMatchObject({
      applied: true,
      canAccept: false,
    });
  });

  test("an edit whose new text is already there while the old text remains is not applied", () => {
    expect(editStatus("alpha beta alpha", { old: "alpha", new: "beta", why: "" })).toMatchObject({
      applied: false,
      canAccept: false,
    });
  });

  test("a suggestion is already applied when every edit is in the file", () => {
    const edits = [
      { old: "alpha", new: "beta", why: "" },
      { old: "gamma", new: "delta", why: "" },
    ];
    expect(suggestionApplied("beta and delta", edits)).toBe(true);
  });

  test("a partly applied suggestion is not already applied", () => {
    const edits = [
      { old: "alpha", new: "beta", why: "" },
      { old: "gamma", new: "delta", why: "" },
    ];
    expect(suggestionApplied("beta and gamma", edits)).toBe(false);
  });

  test("an empty suggestion is not already applied", () => {
    expect(suggestionApplied("anything", [])).toBe(false);
  });

  test("old text repeated does not fit", () => {
    expect(editStatus("alpha then alpha", EDIT)).toMatchObject({ fit: "doubled", canAccept: false });
  });

  test("overlapping repeats do not fit", () => {
    expect(editStatus("ababa", { old: "aba", new: "x", why: "" })).toMatchObject({ fit: "doubled", canAccept: false });
  });

  test("an unsafe edit cannot be accepted even when old fits", () => {
    const status = editStatus("one alpha two", { old: "alpha", new: "be\u202eta", why: "ok" });
    expect(status).toMatchObject({ fit: "fits", unsafe: true, canAccept: false });
    expect(status.newText).toBe("be\\u202Eta");
  });

  test("an unsafe character in the reason does not block accepting a safe edit", () => {
    const status = editStatus("one alpha two", { old: "alpha", new: "beta", why: "soft\u00adhyphen" });

    expect(status).toMatchObject({ fit: "fits", unsafe: false, canAccept: true });
    expect(status.whyText).toBe("soft\\u00ADhyphen");
  });

  test("CRLF in the suggestion matches LF editor text", () => {
    expect(editStatus("one\nalpha\ntwo", { old: "one\r\nalpha", new: "one\r\nbeta", why: "" })).toMatchObject({
      fit: "fits",
      unsafe: false,
      canAccept: true,
    });
  });

  test("a changed file sha is reported against the ask's sha", () => {
    expect(fileChanged(SHA, NEXT_SHA)).toBe(true);
    expect(fileChanged(SHA, SHA)).toBe(false);
    expect(fileChanged(undefined, NEXT_SHA)).toBe(false);
  });
});

describe("applySuggestedEdits", () => {
  test("applies accepted edits and produces the expected bytes", () => {
    expect(
      applySuggestedEdits("alpha here\nkeep\nomega", [
        { old: "alpha", new: "beta" },
        { old: "omega", new: "done" },
      ]),
    ).toEqual({ ok: true, text: "beta here\nkeep\ndone" });
  });

  test("adds text by repeating a line as old and in new", () => {
    expect(applySuggestedEdits("line one\nline two", [{ old: "line one", new: "line one\nline new" }])).toEqual({
      ok: true,
      text: "line one\nline new\nline two",
    });
  });

  test("refuses a missing old text and changes nothing", () => {
    expect(applySuggestedEdits("alpha here", [{ old: "missing", new: "x" }])).toEqual({
      ok: false,
      error: NO_LONGER_FITS_TEXT,
    });
  });

  test("refuses a repeated old text", () => {
    expect(applySuggestedEdits("alpha alpha", [{ old: "alpha", new: "x" }])).toEqual({
      ok: false,
      error: NO_LONGER_FITS_TEXT,
    });
  });

  test("refuses an unsafe edit", () => {
    expect(applySuggestedEdits("alpha", [{ old: "alpha", new: "be\u202eta" }])).toEqual({
      ok: false,
      error: UNSAFE_TEXT,
    });
  });

  test("is all-or-nothing when a later edit no longer fits", () => {
    expect(
      applySuggestedEdits("alpha\nbeta", [
        { old: "alpha", new: "done" },
        { old: "gone", new: "x" },
      ]),
    ).toEqual({ ok: false, error: NO_LONGER_FITS_TEXT });
  });

  test("applies edits to LF text after CRLF in the suggestion", () => {
    expect(applySuggestedEdits("one\r\ntwo", [{ old: "one\r\ntwo", new: "three\r\nfour" }])).toEqual({
      ok: true,
      text: "three\nfour",
    });
  });

  test("reports the changed-file text as a constant for the cards", () => {
    expect(FILE_CHANGED_TEXT).toBe("The file changed since you asked.");
    expect(NO_LONGER_FITS_TEXT).toBe("No longer fits.");
    expect(ALREADY_APPLIED_TEXT).toBe("Already applied.");
    expect(UNSAFE_TEXT).toBe("Text with control, bidi or zero-width characters cannot be accepted.");
  });
});
