import { expect, test } from "bun:test";
import { copyText } from "./clipboard";

test("copies with the Clipboard API when it works", async () => {
  let copied = "";
  const ok = await copyText("## Summary", {
    writeText: async (t) => void (copied = t),
    copyBySelection: () => false,
  });
  expect([ok, copied]).toEqual([true, "## Summary"]);
});

test.each([
  ["there is no Clipboard API", undefined],
  ["the Clipboard API refuses", () => Promise.reject(new Error("denied"))],
])("copies by selection when %s", async (_name, writeText) => {
  let copied = "";
  const ok = await copyText("x", { writeText, copyBySelection: (t) => ((copied = t), true) });
  expect([ok, copied]).toEqual([true, "x"]);
});

test("says so when nothing can copy", async () => {
  expect(await copyText("x", { copyBySelection: () => false })).toBe(false);
});
