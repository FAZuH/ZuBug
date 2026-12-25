import { beforeEach, expect, test } from "bun:test";
import { draftStore, VIDEO_COMMENTS_DRAFT, type DraftStorage } from "./drafts";

const finding = { platform: "demo", handle: "example", slug: "one" };
const other = { ...finding, slug: "two" };

function memory() {
  const map = new Map<string, string>();
  const storage: DraftStorage = {
    get length() {
      return map.size;
    },
    key: (i) => [...map.keys()][i] ?? null,
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => void map.set(k, v),
    removeItem: (k) => void map.delete(k),
  };
  return { map, storage };
}
const full = (): DraftStorage => ({
  ...memory().storage,
  setItem: () => {
    throw new Error("QuotaExceededError");
  },
});

let mem = memory();
beforeEach(() => {
  mem = memory();
});

test("a draft survives a new store over the same storage", () => {
  draftStore(() => mem.storage).put(finding, "FORM.md", { base: "s1", text: "mine" }, "");
  expect(draftStore(() => mem.storage).get(finding, "FORM.md")).toEqual({ base: "s1", text: "mine" });
});

test("lists only the drafts of one finding", () => {
  const drafts = draftStore(() => mem.storage);
  drafts.put(finding, "NOTES.md", { base: "s", text: "a" }, "");
  drafts.put(other, "FORM.md", { base: "s", text: "b" }, "");
  expect(drafts.paths(finding)).toEqual(["NOTES.md"]);
});

test("clearing removes every draft and nothing else", () => {
  mem.map.set("unrelated", "kept");
  const drafts = draftStore(() => mem.storage);
  drafts.put(finding, "NOTES.md", { base: "s", text: "a" }, "");
  drafts.put(other, "FORM.md", { base: "s", text: "b" }, "");
  drafts.clear();
  expect([[...mem.map.keys()].sort(), drafts.paths(finding), drafts.paths(other)]).toEqual([["unrelated", "zb-logout"], [], []]);
});

test.each([
  ["full", () => full()],
  [
    "unavailable",
    (): DraftStorage => {
      throw new Error("SecurityError");
    },
  ],
])("with storage %s the text stays in memory and the caller is told", (_name, open) => {
  const drafts = draftStore(open);
  const kept = drafts.put(finding, "FORM.md", { base: "s", text: "mine" }, "");
  expect([kept, drafts.get(finding, "FORM.md")?.text, drafts.paths(finding)]).toEqual([false, "mine", ["FORM.md"]]);
});

test("a stored value that is not a draft is ignored", () => {
  const drafts = draftStore(() => mem.storage);
  drafts.put(finding, "FORM.md", { base: "s", text: "a" }, "");
  mem.map.set([...mem.map.keys()][0], "{not json");
  expect(draftStore(() => mem.storage).get(finding, "FORM.md")).toBeNull();
});

test("after a logout in another tab, an open editor cannot bring its text back", () => {
  const here = draftStore(() => mem.storage);
  const since = here.epoch();
  here.put(finding, "FORM.md", { base: "s", text: "mine" }, since);
  draftStore(() => mem.storage).clear();
  const kept = here.put(finding, "FORM.md", { base: "s", text: "mine, more" }, since);
  expect([kept, here.get(finding, "FORM.md")]).toEqual([false, null]);
});

test("a file opened after a logout is kept again", () => {
  const here = draftStore(() => mem.storage);
  here.clear();
  expect(here.put(finding, "FORM.md", { base: "s", text: "new" }, here.epoch())).toBe(true);
});

test("a logout in another tab also forgets what only memory held", () => {
  const shared = mem.storage;
  const here = draftStore(() => ({
    ...shared,
    setItem: () => {
      throw new Error("QuotaExceededError");
    },
  }));
  here.put(finding, "FORM.md", { base: "s", text: "mine" }, here.epoch());
  expect(here.lasting(finding, "FORM.md")).toBe(false);
  draftStore(() => shared).clear();
  expect(here.paths(finding)).toEqual([]);
});

test("unsaved video comments are cleared on logout but not listed as file drafts", () => {
  const drafts = draftStore(() => mem.storage);
  drafts.put(finding, "NOTES.md", { base: "s", text: "a" }, "");
  drafts.put(finding, VIDEO_COMMENTS_DRAFT, { base: "", text: '[{"at":5,"text":"zoom"}]' }, "");
  const paths = drafts.paths(finding);
  drafts.clear();
  expect([paths, drafts.get(finding, VIDEO_COMMENTS_DRAFT), drafts.paths(finding)]).toEqual([
    ["NOTES.md"],
    null,
    [],
  ]);
});
