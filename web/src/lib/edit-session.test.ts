import { expect, test } from "bun:test";
import { blocksApply, isDirty, isEvidence, openSession, rebase, sessionRaw, withServerText } from "./edit-session";

const server = { raw: "\uFEFFa\r\nb\r\n", sha: "s1" };

test("opening without a draft is clean and saves the same bytes", () => {
  const s = openSession(server, null);
  expect([s.text, isDirty(s), s.conflict, sessionRaw(s)]).toEqual(["a\nb\n", false, false, server.raw]);
});

test("a draft on the same version is restored without a conflict", () => {
  const s = openSession(server, { base: "s1", text: "a\nB\n" });
  expect([s.conflict, isDirty(s), sessionRaw(s)]).toEqual([false, true, "\uFEFFa\r\nB\r\n"]);
});

test("a draft on an older version opens as a conflict and keeps its base", () => {
  const s = openSession(server, { base: "s0", text: "mine\n" });
  expect([s.conflict, s.text, s.draftBase, s.server.sha]).toEqual([true, "mine\n", "s0", "s1"]);
});

test("a draft equal to the server text is not a conflict", () => {
  const s = openSession(server, { base: "s0", text: "a\nb\n" });
  expect([s.conflict, isDirty(s)]).toEqual([false, false]);
});

test("after a refused save the text is kept and the next save names the new version", () => {
  const s = rebase({ ...openSession(server, null), text: "mine\n" }, { raw: "theirs\n", sha: "s2" });
  expect([s.conflict, s.text, s.server.sha, s.draftBase, sessionRaw(s)]).toEqual([true, "mine\n", "s2", "s1", "mine\n"]);
});

test("taking the server version ends the conflict", () => {
  const s = withServerText(openSession(server, { base: "s0", text: "mine\n" }));
  expect([s.conflict, isDirty(s), s.draftBase]).toEqual([false, false, "s1"]);
});

test.each([
  ["evidence/repro.py", true],
  ["attachments/repro.py", true],
  ["FORM.md", false],
  ["evidence-notes.md", false],
])("%s counts as captured evidence: %p", (path, expected) => {
  expect(isEvidence(path)).toBe(expected);
});

test("apply waits while the same file is saving, and not for another file", () => {
  expect(blocksApply({ path: "FORM.md", saving: true }, "FORM.md")).toBe(true);
  expect(blocksApply({ path: "FORM.md", saving: true }, "NOTES.md")).toBe(false);
  expect(blocksApply({ path: "FORM.md", saving: false }, "FORM.md")).toBe(false);
  expect(blocksApply(null, "FORM.md")).toBe(false);
});
