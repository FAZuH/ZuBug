import { describe, expect, test } from "bun:test";
import {
  briefPath,
  briefText,
  byTime,
  encodeComments,
  formatStamp,
  newComment,
  oneLine,
  parseComments,
} from "./video-feedback";

describe("formatStamp", () => {
  test.each([
    [0, "0:00"],
    [5, "0:05"],
    [59, "0:59"],
    [60, "1:00"],
    [84, "1:24"],
    [6005, "100:05"],
  ])("formats %d seconds as %s", (seconds, stamp) => {
    expect(formatStamp(seconds)).toBe(stamp);
  });

  test("floors a fraction and treats a missing or negative time as zero", () => {
    expect([formatStamp(12.9), formatStamp(-3), formatStamp(Number.NaN)]).toEqual(["0:12", "0:00", "0:00"]);
  });
});

test("oneLine folds the text into one trimmed line", () => {
  expect(oneLine("  first line\r\nsecond\tline  ")).toBe("first line second line");
});

test("a new comment takes the whole current second and one line of text", () => {
  expect(newComment(12.6, "  zoom in\r\non the token ")).toEqual({ at: 12, text: "zoom in on the token" });
});

test("a new comment with only whitespace is dropped", () => {
  expect(newComment(12, " \n\t ")).toBeNull();
});

test("a brief has a one-line heading and one line per comment", () => {
  const text = briefText([
    { at: 12, text: "token off screen" },
    { at: 84, text: "say which account is the attacker" },
  ]);
  expect(text).toBe("# Video feedback\n\n- 0:12 — token off screen\n- 1:24 — say which account is the attacker\n");
});

test("comments sort by video time and keep their order at the same second", () => {
  expect(
    byTime([
      { at: 25, text: "later" },
      { at: 12, text: "first at twelve" },
      { at: 12, text: "second at twelve" },
    ]).map((comment) => comment.text),
  ).toEqual(["first at twelve", "second at twelve", "later"]);
});

test("a brief puts an earlier comment before a later-added one", () => {
  const text = briefText([
    { at: 25, text: "later" },
    { at: 12, text: "earlier" },
  ]);
  expect(text).toBe("# Video feedback\n\n- 0:12 — earlier\n- 0:25 — later\n");
});

test("stored comments come back in video-time order", () => {
  const raw = JSON.stringify([
    { at: 25, text: "later" },
    { at: 12, text: "earlier" },
  ]);
  expect(parseComments(raw).map((comment) => comment.text)).toEqual(["earlier", "later"]);
});

test("a brief text keeps each comment even when its text has line breaks", () => {
  expect(briefText([{ at: 5, text: "zoom in\non the token" }])).toBe(
    "# Video feedback\n\n- 0:05 — zoom in on the token\n",
  );
});

test.each([
  [1, ".scratch/video/feedback/01.md"],
  [9, ".scratch/video/feedback/09.md"],
  [10, ".scratch/video/feedback/10.md"],
  [99, ".scratch/video/feedback/99.md"],
])("round %d is %s", (round, path) => {
  expect(briefPath(round)).toBe(path);
});

test.each([0, 100, -1, 1.5])("round %p has no brief path", (round) => {
  expect(() => briefPath(round)).toThrow(RangeError);
});

test("comments round-trip through their stored draft text", () => {
  const comments = [
    { at: 5, text: "zoom in" },
    { at: 61, text: "caught the response body" },
  ];
  expect(parseComments(encodeComments(comments))).toEqual(comments);
});

test.each([
  ["empty", ""],
  ["not JSON", "{not json"],
  ["a JSON object", "{}"],
  ["nothing", null],
])("stored comment text that is %s has no comments", (_name, raw) => {
  expect(parseComments(raw)).toEqual([]);
});

test("stored comment text drops the entries that are not a comment", () => {
  const raw = JSON.stringify([
    null,
    { at: "5", text: "not a time" },
    { at: 5, text: "kept" },
    { at: -2, text: "negative" },
    { at: 8, text: "   " },
    { at: 9, text: "wrapped\r\nline" },
  ]);
  expect(parseComments(raw)).toEqual([
    { at: 5, text: "kept" },
    { at: 9, text: "wrapped line" },
  ]);
});
